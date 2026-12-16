use std::cell::RefCell;
use std::future::pending;
use std::ops::ControlFlow;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AsyncApp, Entity, Focusable, QuitMode, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowHandle, WindowKind, WindowOptions, prelude::*, px, size,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::launcher::{self, Launcher};
use super::text_input;
use crate::capture::CaptureDraft;
use crate::error::{DesktopError, DesktopResult};
use crate::palette::PaletteHandle;
use crate::recall::{RecallCommand, RecallHandle, Toast, Tone};
use crate::services::{
    CaptureSources, ProfileSwitcher, ShutdownHandle, WindowCommand, WindowRequest, WindowRequests,
};

const APP_ID: &str = "sinus";
const WIDTH: f32 = 880.;
const HEIGHT: f32 = 580.;
const UNMAP_DELAY: Duration = Duration::from_millis(150);

#[derive(Debug)]
pub struct LauncherSession {
    pub initial: WindowCommand,
    pub recall: RecallHandle,
    pub palette: PaletteHandle,
    pub startup_warning: Option<String>,
    pub profiles: ProfileSwitcher,
    pub sources: CaptureSources,
    pub requests: WindowRequests,
    pub inbox: mpsc::UnboundedReceiver<WindowRequest>,
    pub shutdown: ShutdownHandle,
}

pub fn run(session: LauncherSession) -> DesktopResult<()> {
    let failure = Rc::new(RefCell::new(None));
    let reported = Rc::clone(&failure);
    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            cx.bind_keys(launcher::key_bindings());
            cx.bind_keys(text_input::key_bindings());
            cx.spawn(async move |cx| {
                let shutdown = session.shutdown.clone();
                if let Err(err) = serve_window(session, cx).await {
                    reported.replace(Some(err));
                }
                shutdown.finish().await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    failure.take().map_or(Ok(()), Err)
}

async fn serve_window(session: LauncherSession, cx: &mut AsyncApp) -> DesktopResult<()> {
    let LauncherSession {
        initial,
        recall,
        palette,
        startup_warning,
        profiles,
        sources,
        requests,
        mut inbox,
        ..
    } = session;
    let launcher = cx.update(|cx| {
        if cx.compositor_name() == "headless" {
            return Err(DesktopError::Window(
                "no Wayland or X11 display is available".to_string(),
            ));
        }
        Ok(cx.new(|cx| {
            let mut launcher =
                Launcher::new(recall.clone(), palette, profiles, requests.clone(), cx);
            if let Some(warning) = startup_warning {
                launcher.show_toast(Toast::new(Tone::Warning, warning), cx);
            }
            launcher
        }))
    })?;
    let mut window = LauncherWindow {
        launcher,
        recall,
        sources,
        handle: None,
        staging: None,
    };

    if initial == WindowCommand::Show {
        window.show(cx).await?;
    } else {
        requests.send(initial);
    }
    loop {
        tokio::select! {
            draft = staged_draft(&mut window.staging) => window.finish_staging(draft, cx).await,
            request = inbox.recv() => {
                let flow = match request {
                    Some(request) => window.serve(request, cx).await,
                    None => ControlFlow::Break(()),
                };
                if flow.is_break() {
                    return Ok(());
                }
            }
        }
    }
}

struct Staging {
    draft: JoinHandle<DesktopResult<Option<CaptureDraft>>>,
    fallback: Option<CaptureDraft>,
    was_open: bool,
    request: Option<WindowRequest>,
}

async fn staged_draft(staging: &mut Option<Staging>) -> DesktopResult<Option<CaptureDraft>> {
    let Some(staging) = staging else {
        return pending().await;
    };
    (&mut staging.draft)
        .await
        .unwrap_or_else(|err| Err(DesktopError::Capture(format!("capture failed: {err}"))))
}

struct LauncherWindow {
    launcher: Entity<Launcher>,
    recall: RecallHandle,
    sources: CaptureSources,
    handle: Option<WindowHandle<Launcher>>,
    staging: Option<Staging>,
}

impl LauncherWindow {
    async fn serve(&mut self, request: WindowRequest, cx: &mut AsyncApp) -> ControlFlow<()> {
        let outcome = match request.command {
            WindowCommand::Toggle if self.is_open(cx) => {
                self.hide(cx);
                Ok(())
            }
            WindowCommand::Toggle | WindowCommand::Show => self.show(cx).await,
            WindowCommand::Hide => {
                self.hide(cx);
                Ok(())
            }
            WindowCommand::Capture => {
                let was_staged_open = self.cancel_staging();
                self.staging = Some(Staging {
                    draft: self.sources.stage_clipboard(),
                    fallback: Some(CaptureDraft::Text(String::new())),
                    was_open: was_staged_open || self.is_open(cx),
                    request: Some(request),
                });
                return ControlFlow::Continue(());
            }
            WindowCommand::CaptureScreenshot => {
                let was_staged_open = self.cancel_staging();
                let was_open = was_staged_open || self.is_open(cx);
                if was_open {
                    self.hide(cx);
                    cx.background_executor().timer(UNMAP_DELAY).await;
                }
                self.staging = Some(Staging {
                    draft: self.sources.stage_screenshot(),
                    fallback: None,
                    was_open,
                    request: None,
                });
                Ok(())
            }
            WindowCommand::Quit => {
                self.cancel_staging();
                self.hide(cx);
                request.complete(Ok(()));
                return ControlFlow::Break(());
            }
        };
        request.complete(outcome.map_err(|err| err.to_string()));
        ControlFlow::Continue(())
    }

    fn cancel_staging(&mut self) -> bool {
        let Some(replaced) = self.staging.take() else {
            return false;
        };
        replaced.draft.abort();
        if let Some(request) = replaced.request {
            request.complete(Ok(()));
        }
        replaced.was_open
    }

    async fn finish_staging(
        &mut self,
        draft: DesktopResult<Option<CaptureDraft>>,
        cx: &mut AsyncApp,
    ) {
        let Some(staging) = self.staging.take() else {
            return;
        };
        let shown = self
            .present_draft(draft, staging.fallback, staging.was_open, cx)
            .await;
        if let Some(request) = staging.request {
            request.complete(shown.map_err(|err| err.to_string()));
        } else if let Err(err) = shown {
            tracing::error!(error = %err, "failed to show the capture");
        }
    }

    fn is_open(&self, cx: &mut AsyncApp) -> bool {
        self.handle
            .is_some_and(|handle| handle.update(cx, |_, _, _| ()).is_ok())
    }

    async fn present_draft(
        &mut self,
        draft: DesktopResult<Option<CaptureDraft>>,
        fallback: Option<CaptureDraft>,
        was_open: bool,
        cx: &mut AsyncApp,
    ) -> DesktopResult<()> {
        let draft = match draft {
            Ok(None) if !was_open => return Ok(()),
            Ok(draft) => draft,
            Err(err) => {
                tracing::warn!(error = %err, "capture failed");
                self.launcher.update(cx, |launcher, cx| {
                    launcher.show_toast(Toast::new(Tone::Error, err.to_string()), cx);
                });
                fallback
            }
        };
        if let Some(draft) = draft {
            self.launcher.update(cx, |launcher, cx| {
                launcher.begin_capture(draft.into(), !was_open, cx);
            });
        }
        self.show(cx).await
    }

    async fn show(&mut self, cx: &mut AsyncApp) -> DesktopResult<()> {
        if let Some(handle) = self.handle {
            let activated = handle.update(cx, |launcher, window, cx| {
                window.activate_window();
                window.focus(&launcher.focus_handle(cx), cx);
            });
            if activated.is_ok() {
                return Ok(());
            }
        }

        self.recall.send(RecallCommand::Refresh);
        let opened = match open_window(&self.launcher, overlay_kind(), cx).await {
            Ok(handle) => Ok(handle),
            Err(err) => {
                tracing::info!(error = %err, "overlay is unavailable, opening a normal window");
                open_window(&self.launcher, WindowKind::Normal, cx).await
            }
        };
        let handle = opened.map_err(|err| DesktopError::Window(err.to_string()))?;
        self.handle = Some(handle);
        cx.update(|cx| cx.activate(true));
        Ok(())
    }

    fn hide(&mut self, cx: &mut AsyncApp) {
        if let Some(handle) = self.handle.take()
            && let Err(err) = handle.update(cx, |_, window, _| window.remove_window())
        {
            tracing::debug!(error = %err, "launcher window was already closed");
        }
    }
}

async fn open_window(
    launcher: &Entity<Launcher>,
    kind: WindowKind,
    cx: &mut AsyncApp,
) -> gpui::Result<WindowHandle<Launcher>> {
    let root = launcher.clone();
    let opening = cx.update(|cx| {
        let window_size = size(px(WIDTH), px(HEIGHT));
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, window_size, cx)),
                window_min_size: Some(window_size),
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                titlebar: None,
                is_resizable: false,
                is_minimizable: false,
                app_id: Some(APP_ID.to_string()),
                kind,
                ..WindowOptions::default()
            },
            move |window, cx| {
                root.update(cx, |launcher, cx| launcher.prepare(window, cx));
                root
            },
        )
    });
    opening.await
}

#[cfg(target_os = "linux")]
fn overlay_kind() -> WindowKind {
    use gpui::layer_shell::{KeyboardInteractivity, Layer, LayerShellOptions};

    WindowKind::LayerShell(LayerShellOptions {
        namespace: APP_ID.to_string(),
        layer: Layer::Overlay,
        keyboard_interactivity: KeyboardInteractivity::Exclusive,
        ..LayerShellOptions::default()
    })
}

#[cfg(not(target_os = "linux"))]
const fn overlay_kind() -> WindowKind {
    WindowKind::PopUp
}
