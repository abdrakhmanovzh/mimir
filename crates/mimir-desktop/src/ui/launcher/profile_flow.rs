use gpui::{Context, Focusable, Window};

use super::super::gardener::GardenerModal;
use super::super::profile_form::{Check, Choice, Original, ProfileForm};
use super::super::profiles::ProfilePicker;
use super::super::text_input::InputEvent;
use super::{Launcher, Mode};
use crate::recall::{RecallCommand, Toast, Tone};
use crate::services::{SaveOutcome, SwitchOutcome};

impl Launcher {
    pub fn toggle_profiles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Recall => self.pick_profile(cx),
            Mode::Profiles(_) => self.set_mode(Mode::Recall, cx),
            Mode::Capture(_)
            | Mode::Edit(_)
            | Mode::ProfileForm(_)
            | Mode::AiForm(_)
            | Mode::Gardener(_) => return,
        }
        window.focus(&self.focus_handle(cx), cx);
    }

    pub(super) fn pick_profile(&mut self, cx: &mut Context<Self>) {
        let active = self.state.profile.clone();
        self.show_picker(&active, cx);
    }

    fn show_picker(&mut self, selected: &str, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::CancelDelete);
        let selected = self
            .profile_list
            .iter()
            .position(|profile| profile.name == selected);
        let picker = ProfilePicker::new(selected.unwrap_or_default(), cx);
        self.set_mode(Mode::Profiles(picker), cx);
    }

    pub(super) fn refresh_profiles(&mut self, cx: &mut Context<Self>) {
        let current = self.profiles.profiles();
        if let Mode::Profiles(picker) = &mut self.mode {
            picker.keep_selection(&self.profile_list, &current);
        }
        self.profile_list = current;
        cx.notify();
    }

    pub(super) fn picked_profile(&self) -> Option<String> {
        let Mode::Profiles(picker) = &self.mode else {
            return None;
        };
        self.profile_list
            .get(picker.selected())
            .map(|profile| profile.name.clone())
    }

    pub fn switch_profile(&mut self, name: String, cx: &mut Context<Self>) {
        self.set_mode(Mode::Recall, cx);
        if name == self.state.profile || self.switching_to.is_some() {
            return;
        }
        self.switching_to = Some(name.clone());
        let profiles = self.profiles.clone();
        cx.spawn(async move |this, cx| {
            let toast = match profiles.switch(name.clone()).await {
                Ok(SwitchOutcome::Switched) => {
                    Toast::new(Tone::Success, format!("Switched to {name}"))
                }
                Ok(SwitchOutcome::NotPersisted(reason)) => Toast::new(
                    Tone::Warning,
                    format!("Switched to {name}, but it was not remembered: {reason}"),
                ),
                Err(err) => Toast::new(Tone::Error, err.to_string()),
            };
            let finished = this.update(cx, |this, cx| {
                this.switching_to = None;
                this.show_toast(toast, cx);
            });
            if finished.is_err() {
                tracing::debug!("launcher closed during a profile switch");
            }
        })
        .detach();
    }

    pub fn delete_profile(&mut self, name: String, cx: &mut Context<Self>) {
        let is_last = self.profile_list.len() <= 1;
        let was_active = name == self.state.profile;
        let position = self
            .profile_list
            .iter()
            .position(|profile| profile.name == name);
        let Mode::Profiles(picker) = &mut self.mode else {
            return;
        };
        if is_last {
            let message = format!("{name} is your only profile, so it cannot be deleted");
            self.show_toast(Toast::new(Tone::Warning, message), cx);
            return;
        }
        cx.notify();
        if picker.pending_delete.as_ref() != Some(&name) {
            picker.select(position.unwrap_or_else(|| picker.selected()));
            picker.pending_delete = Some(name);
            return;
        }
        picker.pending_delete = None;

        let profiles = self.profiles.clone();
        cx.spawn(async move |this, cx| {
            let toast = match profiles.remove(name.clone()).await {
                Ok(active) if was_active => {
                    Toast::new(Tone::Success, format!("Deleted {name}, now using {active}"))
                }
                Ok(_) => Toast::new(Tone::Success, format!("Deleted {name}")),
                Err(err) => Toast::new(Tone::Error, err.to_string()),
            };
            if this
                .update(cx, |this, cx| this.show_toast(toast, cx))
                .is_err()
            {
                tracing::debug!("launcher closed before the profile was deleted");
            }
        })
        .detach();
    }

    pub fn add_profile(&mut self, cx: &mut Context<Self>) {
        if matches!(self.mode, Mode::Profiles(_)) {
            self.open_profile_form(None, cx);
        }
    }

    pub fn edit_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(profile) = self.profiles.get(name) {
            let name = name.to_string();
            self.open_profile_form(Some(Original { name, profile }), cx);
        }
    }

    fn open_profile_form(&mut self, original: Option<Original>, cx: &mut Context<Self>) {
        let form = ProfileForm::new(original, cx);
        for input in form.inputs() {
            cx.subscribe(input, |this, _, event, cx| {
                if let (InputEvent::Edited(_), Mode::ProfileForm(form)) = (event, &mut this.mode) {
                    form.check = Check::Idle;
                    cx.notify();
                }
            })
            .detach();
        }
        self.set_mode(Mode::ProfileForm(Box::new(form)), cx);
    }

    pub fn leave_profile_form(&mut self, cx: &mut Context<Self>) {
        let Mode::ProfileForm(form) = &self.mode else {
            return;
        };
        let selected = form.original_name().unwrap_or(&self.state.profile);
        let selected = selected.to_string();
        self.show_picker(&selected, cx);
    }

    pub fn choose_in_profile_form(
        &mut self,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Mode::ProfileForm(form) = &mut self.mode {
            form.choose(choice, window, cx);
            cx.notify();
        }
    }

    pub(super) fn step_choice(
        &mut self,
        is_forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &self.mode {
            Mode::ProfileForm(form) => {
                if let Some(choice) = form.neighbor_choice(is_forward, window) {
                    self.choose_in_profile_form(choice, window, cx);
                }
            }
            Mode::AiForm(form) => {
                if let Some(choice) = form.neighbor_choice(is_forward, window, cx) {
                    self.choose_in_ai_form(choice, window, cx);
                }
            }
            Mode::Gardener(modal) => {
                if let GardenerModal::Settings(form) = modal.as_ref()
                    && let Some(choice) = form.neighbor_choice(is_forward, window, cx)
                {
                    self.choose_in_gardener_form(choice, window, cx);
                }
            }
            Mode::Recall | Mode::Capture(_) | Mode::Edit(_) | Mode::Profiles(_) => {}
        }
    }

    pub fn test_profile(&mut self, cx: &mut Context<Self>) {
        let Mode::ProfileForm(form) = &mut self.mode else {
            return;
        };
        cx.notify();
        let profile = match form.profile(cx) {
            Ok(profile) => profile,
            Err(message) => {
                form.check = Check::Failed(message);
                return;
            }
        };
        let profiles = self.profiles.clone();
        let task = cx.spawn(async move |this, cx| {
            let check = match profiles.test_connection(profile).await {
                Ok(check) => Check::Passed(format!(
                    "Connected to mimir-server {} · {} · signed in as {}",
                    check.server_version, check.auth_plugin, check.actor_id
                )),
                Err(err) => Check::Failed(err.to_string()),
            };
            let shown = this.update(cx, |this, cx| {
                if let Mode::ProfileForm(form) = &mut this.mode {
                    form.check = check;
                    cx.notify();
                }
            });
            if shown.is_err() {
                tracing::debug!("launcher closed during a connection test");
            }
        });
        form.check = Check::Running { _task: task };
    }

    pub fn save_profile(&mut self, cx: &mut Context<Self>) {
        let Mode::ProfileForm(form) = &mut self.mode else {
            return;
        };
        if form.is_saving {
            return;
        }
        cx.notify();
        let profile = match form.profile(cx) {
            Ok(profile) => profile,
            Err(message) => {
                form.check = Check::Failed(message);
                return;
            }
        };
        let name = form.name(cx);
        let original = form.original_name().map(str::to_string);
        let is_running = original.as_ref() == Some(&self.state.profile);
        let activates = original.is_none() || is_running;
        form.is_saving = true;
        form.check = Check::Idle;

        let serial = self.mode_serial;
        let profiles = self.profiles.clone();
        cx.spawn(async move |this, cx| {
            let outcome = profiles
                .upsert(original, name.clone(), profile, activates)
                .await;
            let finished = this.update(cx, |this, cx| {
                let is_current = this.mode_serial == serial;
                let toast = match outcome {
                    Err(err) => {
                        let message = err.to_string();
                        if let Mode::ProfileForm(form) = &mut this.mode
                            && is_current
                        {
                            form.is_saving = false;
                            form.check = Check::Failed(message);
                            cx.notify();
                        } else {
                            let message = format!("{name} was not saved: {message}");
                            this.show_toast(Toast::new(Tone::Error, message), cx);
                        }
                        return;
                    }
                    Ok(SaveOutcome::Activated) => {
                        if is_current {
                            this.set_mode(Mode::Recall, cx);
                        }
                        let message = if is_running {
                            format!("Saved {name}")
                        } else {
                            format!("Saved and switched to {name}")
                        };
                        Toast::new(Tone::Success, message)
                    }
                    Ok(saved) => {
                        this.refresh_profiles(cx);
                        if is_current {
                            this.show_picker(&name, cx);
                        }
                        match saved {
                            SaveOutcome::Unusable(reason) => Toast::new(
                                Tone::Warning,
                                format!("Saved {name}, but it cannot connect: {reason}"),
                            ),
                            SaveOutcome::Saved | SaveOutcome::Activated => {
                                Toast::new(Tone::Success, format!("Saved {name}"))
                            }
                        }
                    }
                };
                this.show_toast(toast, cx);
            });
            if finished.is_err() {
                tracing::debug!("launcher closed before the profile was saved");
            }
        })
        .detach();
    }
}
