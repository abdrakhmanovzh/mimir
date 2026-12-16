use gpui::{AppContext, Context, ExternalPaths};

use super::super::capture_form::{CaptureForm, Phase};
use super::{Launcher, Page, SAVED_FEEDBACK};
use crate::capture::{CaptureDraft, CaptureSeed};
use crate::error::DesktopResult;
use crate::recall::{RecallCommand, Toast, Tone};
use crate::route::Route;
use crate::services::WindowCommand;

impl Launcher {
    pub fn begin_capture(&mut self, seed: CaptureSeed, hides_window: bool, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::CancelDelete);
        let form = CaptureForm::new(seed, hides_window || self.is_slip(), cx);
        self.set_page(Page::Capture(form), cx);
    }

    pub fn leave_slip(&mut self, cx: &mut Context<Self>) {
        let Page::Capture(form) = &mut self.page else {
            return;
        };
        if form.phase == Phase::Saved {
            self.set_page(Page::Browse, cx);
        } else {
            form.hides_window = false;
        }
    }

    pub fn cancel_capture(&mut self, cx: &mut Context<Self>) {
        if self.is_slip() {
            self.close_window();
        } else {
            self.navigate(Route::Browse, cx);
        }
    }

    pub fn save_capture(&mut self, cx: &mut Context<Self>) {
        let Page::Capture(form) = &mut self.page else {
            return;
        };
        if form.phase != Phase::Editing {
            return;
        }
        let Some(capture) = form.capture(cx) else {
            self.show_toast(
                Toast::new(Tone::Warning, "There is nothing to save yet"),
                cx,
            );
            return;
        };
        form.phase = Phase::Saving;
        cx.notify();

        let serial = self.page_serial;
        let saved = self.recall.capture(capture);
        cx.spawn(async move |this, cx| {
            let outcome = saved.await;
            let closes = this.update(cx, |this, cx| this.finish_capture(serial, &outcome, cx));
            if !matches!(closes, Ok(true)) {
                return;
            }
            cx.background_executor().timer(SAVED_FEEDBACK).await;
            let hidden = this.update(cx, |this, _| {
                if this.page_serial == serial {
                    this.close_window();
                }
            });
            if hidden.is_err() {
                tracing::debug!("launcher closed before the capture was confirmed");
            }
        })
        .detach();
    }

    fn finish_capture(
        &mut self,
        serial: u64,
        outcome: &DesktopResult<()>,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_current = self.page_serial == serial;
        if let Err(err) = outcome {
            let message = format!("Capture was not saved: {err}");
            self.show_toast(Toast::new(Tone::Error, message), cx);
            if !is_current {
                self.window_requests.send(WindowCommand::Show);
            }
        }
        let Page::Capture(form) = &mut self.page else {
            return false;
        };
        if !is_current {
            return false;
        }
        cx.notify();
        match outcome {
            Ok(()) if form.hides_window => {
                form.phase = Phase::Saved;
                true
            }
            Ok(()) => {
                self.set_page(Page::Browse, cx);
                false
            }
            Err(_) => {
                form.phase = Phase::Editing;
                false
            }
        }
    }

    pub(super) fn drop_files(paths: &ExternalPaths, cx: &Context<Self>) {
        let paths = paths.paths().to_vec();
        let staged = cx.background_spawn(async move { CaptureDraft::from_paths(&paths) });
        cx.spawn(async move |this, cx| {
            let staged = staged.await;
            let shown = this.update(cx, |this, cx| match staged {
                Ok(draft) => this.begin_capture(draft.into(), false, cx),
                Err(err) => this.show_toast(Toast::new(Tone::Error, err.to_string()), cx),
            });
            if shown.is_err() {
                tracing::debug!("launcher closed before the dropped files were read");
            }
        })
        .detach();
    }
}
