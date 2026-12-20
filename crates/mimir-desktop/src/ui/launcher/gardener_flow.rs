use gpui::{Context, Window};
use mimir_platform::{
    GardenerSettings, ProfileConfig, load_ai_settings, load_gardener_settings,
    save_gardener_settings,
};

use super::super::gardener::{GardenReview, GardenerChoice, GardenerForm, Review, ReviewPhase};
use super::super::text_input::InputEvent;
use super::{Launcher, Page};
use crate::error::DesktopResult;
use crate::garden::{ApplyReport, GardenTarget, apply_proposal};
use crate::recall::{ConnectionStatus, RecallCommand, RecallHandle, Toast, Tone};
use crate::services::ProfileSwitcher;

impl Launcher {
    pub(super) fn open_garden(&mut self, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::CancelDelete);
        self.panes.close_drawer();
        let Some(saved) = self.gardener_settings(cx) else {
            return;
        };
        if saved.enabled {
            let phase = ReviewPhase::Idle {
                model: saved.model,
                max_items: saved.max_items,
            };
            let review = GardenReview::new(phase, self.uses_remote_profile(), cx);
            self.set_page(Page::Garden(review), cx);
        } else {
            self.show_gardener_form(saved, cx);
        }
    }

    pub fn open_gardener_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(saved) = self.gardener_settings(cx) {
            self.show_gardener_form(saved, cx);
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
        self.set_page(Page::Gardener(Box::new(form)), cx);
    }

    fn gardener_form(&mut self) -> Option<&mut GardenerForm> {
        match &mut self.page {
            Page::Gardener(form) => Some(form),
            _ => None,
        }
    }

    const fn garden_review(&mut self) -> Option<&mut GardenReview> {
        match &mut self.page {
            Page::Garden(review) => Some(review),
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

    pub fn save_gardener(&mut self, runs: bool, cx: &mut Context<Self>) {
        let path = self.profiles.local_server_config(&self.state.profile);
        let Some(form) = self.gardener_form() else {
            return;
        };
        if form.is_saving {
            return;
        }
        if runs && form.is_ready_to_run(cx) {
            self.start_garden_review(cx);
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

        let serial = self.page_serial;
        let profiles = self.profiles.clone();
        cx.spawn(async move |this, cx| {
            let restarted = profiles.restart_managed_server().await;
            let finished = this.update(cx, |this, cx| {
                let is_current = this.page_serial == serial;
                if is_current && runs {
                    this.start_garden_review(cx);
                } else if is_current {
                    this.open_gardener_settings(cx);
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
        self.set_page(Page::Garden(review), cx);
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

        let serial = self.page_serial;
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
        let is_current = self.page_serial == serial;
        let toast = match applied {
            Ok(report) => {
                if is_current {
                    self.set_page(Page::Browse, cx);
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
