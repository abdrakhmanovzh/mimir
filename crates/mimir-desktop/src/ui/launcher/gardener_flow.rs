use gpui::{Context, Window};
use mimir_protocol::{PluginInfo, UpdatePluginRequest};

use super::super::gardener::{GardenReview, GardenerChoice, GardenerForm, Review, ReviewPhase};
use super::super::text_input::InputEvent;
use super::{Launcher, Page, Pending};
use crate::error::DesktopResult;
use crate::garden::{ApplyReport, GardenTarget, apply_proposal};
use crate::plugin_settings::{
    CLASSIFIER_PLUGIN, GARDENER_PLUGIN, SavedClassifier, SavedGardener, classifier_settings,
    find_plugin, gardener_request, gardener_settings, missing_plugin,
};
use crate::recall::{ConnectionStatus, RecallCommand, RecallHandle, Toast, Tone};

impl Launcher {
    pub(super) fn open_garden(&mut self, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::CancelDelete);
        self.with_server_plugins(Pending::Garden, cx);
    }

    pub fn open_gardener_settings(&mut self, cx: &mut Context<Self>) {
        self.with_server_plugins(Pending::Gardener, cx);
    }

    pub(super) fn show_garden(&mut self, saved: SavedGardener, cx: &mut Context<Self>) {
        if saved.settings.enabled {
            let phase = ReviewPhase::Idle {
                model: saved.settings.model,
                max_items: saved.settings.max_items,
            };
            let review = GardenReview::new(phase, cx);
            self.set_page(Page::Garden(review), cx);
        } else {
            self.show_gardener_form(saved, cx);
        }
    }

    pub(super) fn show_gardener_form(&mut self, saved: SavedGardener, cx: &mut Context<Self>) {
        let form = GardenerForm::new(saved, cx);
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
        let change = match form.change(runs, cx) {
            Ok(change) => change,
            Err(problem) => {
                form.problem = Some(problem);
                return;
            }
        };
        form.is_saving = true;

        let updated = self
            .recall
            .update_plugin(GARDENER_PLUGIN.to_string(), gardener_request(&change));
        let serial = self.page_serial;
        cx.spawn(async move |this, cx| {
            let updated = updated.await;
            let finished = this.update(cx, |this, cx| {
                this.finish_gardener_save(serial, runs, updated, cx);
            });
            if finished.is_err() {
                tracing::debug!("launcher closed before the gardener settings were saved");
            }
        })
        .detach();
    }

    fn finish_gardener_save(
        &mut self,
        serial: u64,
        runs: bool,
        updated: DesktopResult<PluginInfo>,
        cx: &mut Context<Self>,
    ) {
        let is_current = self.page_serial == serial;
        match updated {
            Ok(plugin) => {
                if is_current && runs {
                    self.start_garden_review(cx);
                } else if is_current {
                    self.show_gardener_form(gardener_settings(&plugin), cx);
                }
                let state = if plugin.enabled { "on" } else { "off" };
                let message = format!("The gardener is {state}");
                self.show_toast(Toast::new(Tone::Success, message), cx);
            }
            Err(err) => {
                if is_current && let Some(form) = self.gardener_form() {
                    form.is_saving = false;
                    form.problem = Some(err.to_string());
                    cx.notify();
                    return;
                }
                let message = format!("The gardener settings were not saved: {err}");
                self.show_toast(Toast::new(Tone::Error, message), cx);
            }
        }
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
        let phase = if let ConnectionStatus::Error(reason) = self.recall.state().connection {
            ReviewPhase::Failed(reason)
        } else {
            let proposed = self.recall.garden_propose();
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
        };
        let review = GardenReview::new(phase, cx);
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
        let mut target = LauncherGarden(self.recall.clone());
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
            let applied = apply_proposal(&accepted, reprocesses, &mut target).await;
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

struct LauncherGarden(RecallHandle);

impl GardenTarget for LauncherGarden {
    async fn taxonomy(&mut self) -> DesktopResult<SavedClassifier> {
        let plugins = self.0.fetch_plugins().await?;
        find_plugin(&plugins, CLASSIFIER_PLUGIN)
            .map(classifier_settings)
            .ok_or_else(|| missing_plugin(CLASSIFIER_PLUGIN))
    }

    async fn update_classifier(
        &mut self,
        request: UpdatePluginRequest,
    ) -> DesktopResult<PluginInfo> {
        self.0
            .update_plugin(CLASSIFIER_PLUGIN.to_string(), request)
            .await
    }

    async fn create_collections(&mut self, names: Vec<String>) -> DesktopResult<usize> {
        self.0.garden_apply_collections(names).await
    }

    async fn reprocess(&mut self, item_ids: Vec<String>) -> DesktopResult<usize> {
        self.0.reprocess_items(item_ids).await
    }
}

fn applied_toast(report: &ApplyReport) -> Toast {
    if report.notices.is_empty() {
        return Toast::new(Tone::Success, report.summary());
    }
    let notices = report.notices.join(". ");
    Toast::new(Tone::Warning, format!("{}. {notices}", report.summary()))
}
