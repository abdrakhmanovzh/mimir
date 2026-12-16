use gpui::{Context, Focusable, Window};
use mimir_platform::{ProfileConfig, load_ai_settings, save_ai_settings};

use super::super::ai_form::{AiChoice, AiForm};
use super::super::text_input::InputEvent;
use super::{Launcher, Mode};
use crate::error::DesktopResult;
use crate::recall::{RecallCommand, Toast, Tone};

impl Launcher {
    pub(super) fn toggle_ai_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Recall | Mode::Profiles(_) => self.open_ai_form(cx),
            Mode::AiForm(_) => self.leave_ai_form(cx),
            Mode::Capture(_) | Mode::Edit(_) | Mode::ProfileForm(_) | Mode::Gardener(_) => return,
        }
        window.focus(&self.focus_handle(cx), cx);
    }

    pub(super) fn open_ai_form(&mut self, cx: &mut Context<Self>) {
        let active = &self.state.profile;
        let is_remote = matches!(self.profiles.get(active), Some(ProfileConfig::Remote(_)));
        let saved = match load_ai_settings(&self.profiles.local_server_config(active)) {
            Ok(saved) => saved,
            Err(err) => {
                self.show_toast(Toast::new(Tone::Error, err.to_string()), cx);
                return;
            }
        };
        self.recall.send(RecallCommand::CancelDelete);
        let form = AiForm::new(saved, is_remote, cx);
        for input in form.inputs() {
            cx.subscribe(input, |this, _, event, cx| {
                if let (InputEvent::Edited(_), Mode::AiForm(form)) = (event, &mut this.mode) {
                    form.problem = None;
                    cx.notify();
                }
            })
            .detach();
        }
        self.set_mode(Mode::AiForm(Box::new(form)), cx);
    }

    pub fn leave_ai_form(&mut self, cx: &mut Context<Self>) {
        if matches!(self.mode, Mode::AiForm(_)) {
            self.set_mode(Mode::Recall, cx);
        }
    }

    pub fn choose_in_ai_form(
        &mut self,
        choice: AiChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Mode::AiForm(form) = &mut self.mode {
            form.choose(choice, window, cx);
            cx.notify();
        }
    }

    pub fn save_ai_form(&mut self, cx: &mut Context<Self>) {
        let Mode::AiForm(form) = &mut self.mode else {
            return;
        };
        if form.is_saving {
            return;
        }
        cx.notify();
        let path = self.profiles.local_server_config(&self.state.profile);
        let saved = form.settings(cx).and_then(|settings| {
            save_ai_settings(&path, &settings).map_err(|err| err.to_string())?;
            Ok(settings)
        });
        let settings = match saved {
            Ok(settings) => settings,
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
                if this.mode_serial == serial {
                    this.set_mode(Mode::Recall, cx);
                }
                this.show_toast(saved_toast(settings.enabled, restarted), cx);
            });
            if finished.is_err() {
                tracing::debug!("launcher closed before the server restarted");
            }
        })
        .detach();
    }
}

fn saved_toast(is_enabled: bool, restarted: DesktopResult<bool>) -> Toast {
    let state = if is_enabled { "on" } else { "off" };
    match restarted {
        Ok(true) => Toast::new(Tone::Success, format!("The AI classifier is {state}")),
        Ok(false) => Toast::new(
            Tone::Success,
            format!("The AI classifier is {state} for the local server"),
        ),
        Err(err) => Toast::new(Tone::Warning, format!("Saved, but {err}")),
    }
}
