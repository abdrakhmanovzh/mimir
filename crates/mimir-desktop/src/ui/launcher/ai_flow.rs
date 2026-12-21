use gpui::{Context, Window};
use mimir_protocol::PluginInfo;

use super::super::ai_form::{AiChoice, AiForm};
use super::super::text_input::InputEvent;
use super::{Launcher, Page, Pending};
use crate::recall::{Toast, Tone};
use mimir_cli::error::MimirResult;
use mimir_cli::plugin_settings::{
    CLASSIFIER_PLUGIN, SavedClassifier, classifier_request, classifier_settings,
};

impl Launcher {
    pub(super) fn open_ai_form(&mut self, cx: &mut Context<Self>) {
        self.with_server_plugins(Pending::Classifier, cx);
    }

    pub(super) fn show_ai_form(&mut self, saved: SavedClassifier, cx: &mut Context<Self>) {
        let form = AiForm::new(saved, cx);
        for input in form.inputs() {
            cx.subscribe(input, |this, _, event, cx| {
                if let (InputEvent::Edited(_), Page::Classifier(form)) = (event, &mut this.page) {
                    form.problem = None;
                    cx.notify();
                }
            })
            .detach();
        }
        self.set_page(Page::Classifier(Box::new(form)), cx);
    }

    pub fn choose_in_ai_form(
        &mut self,
        choice: AiChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Page::Classifier(form) = &mut self.page {
            form.choose(choice, window, cx);
            cx.notify();
        }
    }

    pub fn save_ai_form(&mut self, cx: &mut Context<Self>) {
        let Page::Classifier(form) = &mut self.page else {
            return;
        };
        if form.is_saving {
            return;
        }
        cx.notify();
        let change = match form.change(cx) {
            Ok(change) => change,
            Err(problem) => {
                form.problem = Some(problem);
                return;
            }
        };
        form.is_saving = true;

        let updated = self
            .recall
            .update_plugin(CLASSIFIER_PLUGIN.to_string(), classifier_request(&change));
        let serial = self.page_serial;
        cx.spawn(async move |this, cx| {
            let updated = updated.await;
            let finished = this.update(cx, |this, cx| this.finish_ai_save(serial, updated, cx));
            if finished.is_err() {
                tracing::debug!("launcher closed before the classifier settings were saved");
            }
        })
        .detach();
    }

    fn finish_ai_save(
        &mut self,
        serial: u64,
        updated: MimirResult<PluginInfo>,
        cx: &mut Context<Self>,
    ) {
        let is_current = self.page_serial == serial;
        match updated {
            Ok(plugin) => {
                if is_current {
                    self.show_ai_form(classifier_settings(&plugin), cx);
                }
                let state = if plugin.enabled { "on" } else { "off" };
                let message = format!("The AI classifier is {state}");
                self.show_toast(Toast::new(Tone::Success, message), cx);
            }
            Err(err) => {
                if is_current && let Page::Classifier(form) = &mut self.page {
                    form.is_saving = false;
                    form.problem = Some(err.to_string());
                    cx.notify();
                    return;
                }
                let message = format!("The AI classifier settings were not saved: {err}");
                self.show_toast(Toast::new(Tone::Error, message), cx);
            }
        }
    }
}
