use gpui::{Context, Focusable, Window};
use mimir_platform::{
    GardenerSettings, ProfileConfig, load_ai_settings, load_gardener_settings,
    save_gardener_settings,
};

use super::super::gardener::{
    GardenReview, GardenerChoice, GardenerForm, GardenerModal, Review, ReviewPhase,
};
use super::super::text_input::InputEvent;
use super::{Launcher, Mode};
use crate::error::DesktopResult;
use crate::garden::{ApplyReport, GardenTarget, apply_proposal};
use crate::recall::{ConnectionStatus, RecallCommand, RecallHandle, Toast, Tone};
use crate::services::ProfileSwitcher;

impl Launcher {
    pub(super) fn toggle_gardener(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Recall | Mode::Profiles(_) => self.open_gardener(cx),
            Mode::Gardener(_) => self.leave_gardener(cx),
            Mode::Capture(_) | Mode::Edit(_) | Mode::ProfileForm(_) | Mode::AiForm(_) => return,
        }
        window.focus(&self.focus_handle(cx), cx);
    }

    pub(super) fn open_gardener(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.gardener_settings(cx) else {
            return;
        };
        self.recall.send(RecallCommand::CancelDelete);
        if saved.enabled {
            self.start_garden_review(cx);
        } else {
            self.show_gardener_form(saved, cx);
        }
    }

    pub fn open_gardener_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(saved) = self.gardener_settings(cx) {
            self.show_gardener_form(saved, cx);
        }
    }

    pub fn leave_gardener(&mut self, cx: &mut Context<Self>) {
        if matches!(self.mode, Mode::Gardener(_)) {
            self.set_mode(Mode::Recall, cx);
        }
    }

    fn gardener_settings(&mut self, cx: &mut Context<Self>) -> Option<GardenerSettings> {
        let path = self.profiles.local_server_config(&self.state.profile);
        match load_gardener_settings(&path) {
            Ok(saved) => Some(saved),
            Err(err) => {
                self.show_toast(Toast::new(Tone::Error, err.to_string()), cx);
                None
            }
        }
    }

    fn uses_remote_profile(&self) -> bool {
        matches!(
            self.profiles.get(&self.state.profile),
            Some(ProfileConfig::Remote(_))
        )
    }

    fn show_gardener_form(&mut self, saved: GardenerSettings, cx: &mut Context<Self>) {
        let form = GardenerForm::new(saved, self.uses_remote_profile(), cx);
        for input in form.inputs() {
            cx.subscribe(input, |this, _, event, cx| {
                if let (InputEvent::Edited(_), Some(form)) = (event, this.gardener_form()) {
                    form.problem = None;
                    cx.notify();
                }
            })
            .detach();
        }
        self.set_mode(Mode::Gardener(Box::new(GardenerModal::Settings(form))), cx);
    }

    fn gardener_form(&mut self) -> Option<&mut GardenerForm> {
        match &mut self.mode {
            Mode::Gardener(modal) => match modal.as_mut() {
                GardenerModal::Settings(form) => Some(form),
                GardenerModal::Review(_) => None,
            },
            _ => None,
        }
    }

    pub(super) fn garden_review(&mut self) -> Option<&mut GardenReview> {
        match &mut self.mode {
            Mode::Gardener(modal) => match modal.as_mut() {
                GardenerModal::Review(review) => Some(review),
                GardenerModal::Settings(_) => None,
            },
            _ => None,
        }
    }

    pub fn choose_in_gardener_form(
        &mut self,
        choice: GardenerChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.gardener_form() {
            form.choose(choice, window, cx);
            cx.notify();
        }
    }

    pub(super) fn confirm_gardener(&mut self, runs: bool, cx: &mut Context<Self>) {
        if self.gardener_form().is_some() {
            self.save_gardener(runs, cx);
        } else {
            self.apply_garden(runs, cx);
        }
    }

    pub fn save_gardener(&mut self, runs: bool, cx: &mut Context<Self>) {
        let path = self.profiles.local_server_config(&self.state.profile);
        let Some(form) = self.gardener_form() else {
            return;
        };
        if form.is_saving {
            return;
        }
        cx.notify();
        let saved = form.settings(runs, cx).and_then(|settings| {
            save_gardener_settings(&path, &settings).map_err(|err| err.to_string())?;
            Ok(settings.enabled)
        });
        let is_enabled = match saved {
            Ok(is_enabled) => is_enabled,
            Err(problem) => {
                form.problem = Some(problem);
                return;
            }
        };
        form.is_saving = true;

        let serial = self.mode_serial;
        let profiles = self.profiles.clone();
        cx.spawn(async move |this, cx| {
            let restarted = profiles.restart_managed_server().await;
            let finished = this.update(cx, |this, cx| {
                let is_current = this.mode_serial == serial;
                if is_current && runs {
                    this.start_garden_review(cx);
                } else if is_current {
                    this.set_mode(Mode::Recall, cx);
                }
                this.show_toast(saved_toast(is_enabled, restarted), cx);
            });
            if finished.is_err() {
                tracing::debug!("launcher closed before the server restarted");
            }
        })
        .detach();
    }

    pub fn rerun_gardener(&mut self, cx: &mut Context<Self>) {
        let can_rerun = self.garden_review().is_some_and(|review| {
            !review.is_applying() && !matches!(review.phase, ReviewPhase::Analyzing { .. })
        });
        if can_rerun {
            self.start_garden_review(cx);
        }
    }

    fn start_garden_review(&mut self, cx: &mut Context<Self>) {
        let path = self.profiles.local_server_config(&self.state.profile);
        let phase = match (load_ai_settings(&path), self.recall.state().connection) {
            (Err(err), _) => ReviewPhase::Failed(err.to_string()),
            (Ok(_), ConnectionStatus::Error(reason)) => ReviewPhase::Failed(reason),
            (Ok(taxonomy), _) => {
                let proposed = self.recall.garden_propose(taxonomy);
                let task = cx.spawn(async move |this, cx| {
                    let phase = match proposed.await {
                        Ok(proposal) => ReviewPhase::Ready(Review::new(proposal)),
                        Err(err) => ReviewPhase::Failed(err.to_string()),
                    };
                    let shown = this.update(cx, |this, cx| {
                        if let Some(review) = this.garden_review() {
                            review.phase = phase;
                            cx.notify();
                        }
                    });
                    if shown.is_err() {
                        tracing::debug!("launcher closed before the gardener answered");
                    }
                });
                ReviewPhase::Analyzing { _task: task }
            }
        };
        let review = GardenReview::new(phase, self.uses_remote_profile(), cx);
        self.set_mode(Mode::Gardener(Box::new(GardenerModal::Review(review))), cx);
    }

    pub(super) fn fail_garden_review(&mut self, reason: &str) {
        if let Some(review) = self.garden_review()
            && matches!(review.phase, ReviewPhase::Analyzing { .. })
        {
            review.phase = ReviewPhase::Failed(reason.to_string());
        }
    }

    pub fn toggle_suggestion(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if let Some(review) = self.garden_review() {
            match index {
                Some(index) => review.toggle_at(index),
                None => review.toggle_current(),
            }
            cx.notify();
        }
    }

    pub fn apply_garden(&mut self, reprocesses: bool, cx: &mut Context<Self>) {
        let path = self.profiles.local_server_config(&self.state.profile);
        let mut target = LauncherGarden {
            profiles: self.profiles.clone(),
            recall: self.recall.clone(),
        };
        let Some(GardenReview {
            phase: ReviewPhase::Ready(review),
            ..
        }) = self.garden_review()
        else {
            return;
        };
        if review.is_applying {
            return;
        }
        let accepted = review.accepted();
        if accepted.is_empty() {
            self.show_toast(Toast::new(Tone::Warning, "Nothing is selected"), cx);
            return;
        }
        review.is_applying = true;
        review.problem = None;
        cx.notify();

        let serial = self.mode_serial;
        cx.spawn(async move |this, cx| {
            let applied = apply_proposal(&accepted, &path, reprocesses, &mut target).await;
            let finished = this.update(cx, |this, cx| this.finish_garden(serial, applied, cx));
            if finished.is_err() {
                tracing::debug!("launcher closed before the suggestions were applied");
            }
        })
        .detach();
    }

    fn finish_garden(
        &mut self,
        serial: u64,
        applied: DesktopResult<ApplyReport>,
        cx: &mut Context<Self>,
    ) {
        let is_current = self.mode_serial == serial;
        let toast = match applied {
            Ok(report) => {
                if is_current {
                    self.set_mode(Mode::Recall, cx);
                }
                applied_toast(&report)
            }
            Err(err) => {
                let message = format!("Not everything was applied: {err}");
                if is_current
                    && let Some(GardenReview {
                        phase: ReviewPhase::Ready(review),
                        ..
                    }) = self.garden_review()
                {
                    review.is_applying = false;
                    review.problem = Some(message);
                    cx.notify();
                    return;
                }
                Toast::new(Tone::Error, message)
            }
        };
        self.show_toast(toast, cx);
    }
}

struct LauncherGarden {
    profiles: ProfileSwitcher,
    recall: RecallHandle,
}

impl GardenTarget for LauncherGarden {
    async fn reload_taxonomy(&mut self) -> DesktopResult<bool> {
        self.profiles.restart_managed_server().await
    }

    async fn create_collections(&mut self, names: Vec<String>) -> DesktopResult<usize> {
        self.recall.garden_apply_collections(names).await
    }

    async fn reprocess(&mut self, item_ids: Vec<String>) -> DesktopResult<usize> {
        self.recall.reprocess_items(item_ids).await
    }
}

fn applied_toast(report: &ApplyReport) -> Toast {
    if report.notices.is_empty() {
        return Toast::new(Tone::Success, report.summary());
    }
    let notices = report.notices.join(". ");
    Toast::new(Tone::Warning, format!("{}. {notices}", report.summary()))
}

fn saved_toast(is_enabled: bool, restarted: DesktopResult<bool>) -> Toast {
    let state = if is_enabled { "on" } else { "off" };
    match restarted {
        Ok(true) => Toast::new(Tone::Success, format!("The gardener is {state}")),
        Ok(false) => Toast::new(
            Tone::Success,
            format!("The gardener is {state} for the local server"),
        ),
        Err(err) => Toast::new(Tone::Warning, format!("Saved, but {err}")),
    }
}
