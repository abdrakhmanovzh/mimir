use std::mem;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Context, Div, Entity, ExternalPaths, FocusHandle, Focusable, KeyBinding, ScrollHandle,
    ScrollStrategy, Task, UniformListScrollHandle, Window, actions, div, point, prelude::*, px,
    rgb,
};

use super::ai_form::AiForm;
use super::capture_form::{CaptureForm, Phase};
use super::edit_form::EditForm;
use super::footer::Footer;
use super::form::{CHOICE_KEY_CONTEXT, focus_neighbor};
use super::gardener::{GardenerModal, REVIEW_KEY_CONTEXT};
use super::preview::{self, RecentImages};
use super::profile_form::ProfileForm;
use super::profiles::{PICKER_KEY_CONTEXT, ProfilePicker};
use super::text_input::{InputEvent, TextInput};
use super::theme::{self, Fonts};
use super::{collections, commands, results};
use crate::capture::{CaptureDraft, CaptureSeed};
use crate::error::DesktopResult;
use crate::palette::{CommandEffect, PaletteHandle, PaletteState, command_input};
use crate::profile::ProfileSummary;
use crate::recall::{ConnectionStatus, RecallCommand, RecallHandle, RecallState, Toast, Tone};
use crate::services::{ProfileSwitcher, WindowCommand, WindowRequests};

mod ai_flow;
mod gardener_flow;
mod profile_flow;

const KEY_CONTEXT: &str = "Launcher";
const SEARCH_PLACEHOLDER: &str = "Search vault... (e.g. kind:screenshot tag:rust, > for commands)";
const TOAST_DURATION: Duration = Duration::from_secs(4);
const ERROR_TOAST_DURATION: Duration = Duration::from_secs(8);
const SAVED_FEEDBACK: Duration = Duration::from_millis(700);

actions!(
    launcher,
    [
        CaptureClipboard,
        CaptureScreenshot,
        CloseWindow,
        ConfigureAi,
        Confirm,
        ConfirmAndRun,
        Copy,
        Delete,
        Dismiss,
        Edit,
        FocusNext,
        FocusPrevious,
        NewProfile,
        NextChoice,
        OpenGardener,
        OpenUrl,
        PreviousChoice,
        Quit,
        Reprocess,
        SelectNext,
        SelectPrevious,
        TestConnection,
        ToggleProfiles,
        ToggleSuggestion,
    ]
);

pub fn key_bindings() -> [KeyBinding; 28] {
    let context = Some(KEY_CONTEXT);
    let choice = Some(CHOICE_KEY_CONTEXT);
    [
        KeyBinding::new("ctrl-shift-n", CaptureClipboard, context),
        KeyBinding::new("ctrl-shift-v", CaptureClipboard, context),
        KeyBinding::new("ctrl-shift-s", CaptureScreenshot, context),
        KeyBinding::new("ctrl-w", CloseWindow, context),
        KeyBinding::new("ctrl-shift-a", ConfigureAi, context),
        KeyBinding::new("ctrl-shift-g", OpenGardener, context),
        KeyBinding::new("enter", Confirm, context),
        KeyBinding::new("ctrl-enter", ConfirmAndRun, context),
        KeyBinding::new("ctrl-c", Copy, context),
        KeyBinding::new("ctrl-d", Delete, context),
        KeyBinding::new("escape", Dismiss, context),
        KeyBinding::new("ctrl-e", Edit, context),
        KeyBinding::new("tab", FocusNext, context),
        KeyBinding::new("shift-tab", FocusPrevious, context),
        KeyBinding::new("ctrl-o", OpenUrl, context),
        KeyBinding::new("ctrl-q", Quit, context),
        KeyBinding::new("ctrl-r", Reprocess, context),
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("ctrl-n", SelectNext, context),
        KeyBinding::new("up", SelectPrevious, context),
        KeyBinding::new("ctrl-p", SelectPrevious, context),
        KeyBinding::new("ctrl-t", TestConnection, context),
        KeyBinding::new("ctrl-shift-p", ToggleProfiles, context),
        KeyBinding::new("ctrl-n", NewProfile, Some(PICKER_KEY_CONTEXT)),
        KeyBinding::new("space", ToggleSuggestion, Some(REVIEW_KEY_CONTEXT)),
        KeyBinding::new("right", NextChoice, choice),
        KeyBinding::new("space", NextChoice, choice),
        KeyBinding::new("left", PreviousChoice, choice),
    ]
}

enum Mode {
    Recall,
    Capture(CaptureForm),
    Edit(EditForm),
    Profiles(ProfilePicker),
    ProfileForm(Box<ProfileForm>),
    AiForm(Box<AiForm>),
    Gardener(Box<GardenerModal>),
}

pub struct Launcher {
    mode: Mode,
    mode_serial: u64,
    needs_focus: bool,
    resets_on_open: bool,
    recall: RecallHandle,
    state: RecallState,
    palette: PaletteHandle,
    palette_state: PaletteState,
    profiles: ProfileSwitcher,
    profile_list: Vec<ProfileSummary>,
    switching_to: Option<String>,
    window_requests: WindowRequests,
    toast: Option<Toast>,
    toast_expiry: Task<()>,
    search: Entity<TextInput>,
    list_scroll: UniformListScrollHandle,
    commands_scroll: UniformListScrollHandle,
    preview_scroll: ScrollHandle,
    collections_scroll: ScrollHandle,
    images: RecentImages,
    has_stale_images: bool,
    fonts: Fonts,
}

impl Launcher {
    pub fn new(
        recall: RecallHandle,
        palette: PaletteHandle,
        profiles: ProfileSwitcher,
        window_requests: WindowRequests,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| TextInput::single_line(SEARCH_PLACEHOLDER, "", cx));
        cx.subscribe(&search, |this, _, event, _| match event {
            InputEvent::Edited(text) => this.search_edited(text),
            InputEvent::ImagePasted => this.window_requests.send(WindowCommand::Capture),
        })
        .detach();

        let mut updates = recall.subscribe();
        cx.spawn(async move |this, cx| {
            while updates.changed().await.is_ok() {
                let state = updates.borrow_and_update().clone();
                if this.update(cx, |this, cx| this.apply(state, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let mut palette_updates = palette.subscribe();
        cx.spawn(async move |this, cx| {
            while palette_updates.changed().await.is_ok() {
                let state = palette_updates.borrow_and_update().clone();
                let applied = this.update(cx, |this, cx| this.apply_palette(state, cx));
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();

        let mut profile_updates = profiles.subscribe();
        cx.spawn(async move |this, cx| {
            while profile_updates.changed().await.is_ok() {
                if this.update(cx, Self::refresh_profiles).is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            mode: Mode::Recall,
            mode_serial: 0,
            needs_focus: false,
            resets_on_open: false,
            state: recall.state(),
            recall,
            palette_state: palette.state(),
            palette,
            profile_list: profiles.profiles(),
            profiles,
            switching_to: None,
            window_requests,
            toast: None,
            toast_expiry: Task::ready(()),
            search,
            list_scroll: UniformListScrollHandle::new(),
            commands_scroll: UniformListScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            collections_scroll: ScrollHandle::new(),
            images: RecentImages::default(),
            has_stale_images: false,
            fonts: Fonts::detect(cx),
        }
    }

    pub fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if mem::take(&mut self.resets_on_open) {
            self.set_mode(Mode::Recall, cx);
        }
        self.search.update(cx, |search, cx| {
            search.select_all(window, cx);
        });
        window.focus(&self.focus_handle(cx), cx);
    }

    pub fn begin_capture(&mut self, seed: CaptureSeed, hides_window: bool, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::CancelDelete);
        let form = CaptureForm::new(seed, hides_window || self.is_slip(), cx);
        self.set_mode(Mode::Capture(form), cx);
    }

    pub fn leave_slip(&mut self, cx: &mut Context<Self>) {
        let Mode::Capture(form) = &mut self.mode else {
            return;
        };
        if form.phase == Phase::Saved {
            self.set_mode(Mode::Recall, cx);
        } else {
            form.hides_window = false;
        }
    }

    const fn is_slip(&self) -> bool {
        matches!(&self.mode, Mode::Capture(form) if form.hides_window)
    }

    pub fn show_toast(&mut self, toast: Toast, cx: &mut Context<Self>) {
        let duration = match toast.tone {
            Tone::Success | Tone::Warning => TOAST_DURATION,
            Tone::Error => ERROR_TOAST_DURATION,
        };
        self.toast = Some(toast);
        self.toast_expiry = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let cleared = this.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            });
            if cleared.is_err() {
                tracing::debug!("launcher closed before its toast expired");
            }
        });
        cx.notify();
    }

    pub fn click_command(&mut self, id: String, cx: &mut Context<Self>) {
        self.palette.select(id);
        self.run_command(cx);
    }

    fn run_command(&mut self, cx: &mut Context<Self>) {
        let outcome = self.palette.run();
        let serial = self.mode_serial;
        let typed = self.search.read(cx).text().to_string();
        cx.spawn(async move |this, cx| {
            let Some(outcome) = outcome.await else {
                return;
            };
            let finished = this.update(cx, |this, cx| {
                let is_current = this.mode_serial == serial && this.search.read(cx).text() == typed;
                match outcome {
                    Ok(effect) => this.apply_effect(effect, is_current, cx),
                    Err(err) => this.show_toast(Toast::new(Tone::Error, err.to_string()), cx),
                }
            });
            if finished.is_err() {
                tracing::debug!("launcher closed before the command finished");
            }
        })
        .detach();
    }

    fn apply_effect(&mut self, effect: CommandEffect, is_current: bool, cx: &mut Context<Self>) {
        if is_current {
            let next_search = match &effect {
                CommandEffect::Search(query) => query.as_str(),
                _ => "",
            };
            self.set_search(next_search, cx);
        }
        match effect {
            CommandEffect::Notify(message) => {
                self.show_toast(Toast::new(Tone::Success, message), cx);
            }
            CommandEffect::Search(_) => {}
            _ if !is_current => {}
            CommandEffect::Window(command) => self.window_requests.send(command),
            CommandEffect::Recall(command) => self.recall.send(command),
            CommandEffect::PickProfile => self.pick_profile(cx),
            CommandEffect::ConfigureAi => self.open_ai_form(cx),
            CommandEffect::OpenGardener => self.open_gardener(cx),
            CommandEffect::Capture(seed) => self.begin_capture(seed, false, cx),
        }
    }

    fn set_search(&self, text: &str, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.set_text(text, cx));
    }

    fn search_edited(&self, text: &str) {
        if let Some(input) = command_input(text) {
            self.recall.send(RecallCommand::CancelDelete);
            let selected_item = self.state.detail.ready().map(Arc::clone);
            self.palette.open(input, selected_item);
        } else {
            self.palette.close();
            self.recall.send(RecallCommand::SetQuery(text.to_string()));
        }
    }

    fn shows_commands(&self, cx: &App) -> bool {
        command_input(self.search.read(cx).text()).is_some()
    }

    fn apply_palette(&mut self, state: PaletteState, cx: &mut Context<Self>) {
        if state.selected != self.palette_state.selected
            || state.entries != self.palette_state.entries
        {
            self.commands_scroll
                .scroll_to_item(state.selected, ScrollStrategy::Nearest);
        }
        self.palette_state = state;
        cx.notify();
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.mode_serial += 1;
        self.needs_focus = true;
        self.resets_on_open = false;
        cx.notify();
    }

    fn enter_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(mode, cx);
        window.focus(&self.focus_handle(cx), cx);
    }

    fn close_window(&mut self) {
        self.mode_serial += 1;
        self.resets_on_open = true;
        self.window_requests.send(WindowCommand::Hide);
    }

    fn apply(&mut self, state: RecallState, cx: &mut Context<Self>) {
        if state.session != self.state.session {
            self.has_stale_images = true;
            self.set_search("", cx);
            if matches!(self.mode, Mode::Edit(_)) {
                self.set_mode(Mode::Recall, cx);
            }
        }
        if state.connection != self.state.connection
            && let ConnectionStatus::Error(reason) = &state.connection
        {
            self.fail_garden_review(reason);
        }
        if state.toast != self.state.toast
            && let Some(toast) = state.toast.clone()
        {
            self.show_toast(toast, cx);
        }
        if state.active_collection != self.state.active_collection {
            self.collections_scroll
                .scroll_to_item(collections::active_index(&state));
        }
        let is_same_item = state.selected_item().map(|item| &item.id)
            == self.state.selected_item().map(|item| &item.id);
        if !is_same_item {
            self.preview_scroll.set_offset(point(px(0.), px(0.)));
        }
        if let Some(index) = state.selected
            && (!is_same_item || state.selected != self.state.selected)
        {
            self.list_scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        let has_new_context = self.shows_commands(cx) && state.detail != self.state.detail;
        self.state = state;
        if has_new_context {
            self.search_edited(self.search.read(cx).text());
        }
        cx.notify();
    }

    fn recall_action(&self, command: RecallCommand, cx: &App) {
        if matches!(self.mode, Mode::Recall) && !self.shows_commands(cx) {
            self.recall.send(command);
        }
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.mode {
            Mode::Capture(form) if form.hides_window => self.close_window(),
            Mode::Profiles(picker) if picker.pending_delete.is_some() => {
                picker.pending_delete = None;
                cx.notify();
            }
            Mode::ProfileForm(_) => self.leave_profile_form(cx),
            Mode::Capture(_)
            | Mode::Edit(_)
            | Mode::Profiles(_)
            | Mode::AiForm(_)
            | Mode::Gardener(_) => {
                self.enter_mode(Mode::Recall, window, cx);
            }
            Mode::Recall if self.state.pending_delete.is_some() => {
                self.recall.send(RecallCommand::CancelDelete);
            }
            Mode::Recall if self.search.read(cx).is_empty() => {}
            Mode::Recall => self
                .search
                .update(cx, |search, cx| search.clear(window, cx)),
        }
    }

    fn confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        match &self.mode {
            Mode::Recall if self.shows_commands(cx) => self.run_command(cx),
            Mode::Recall => self.recall.send(RecallCommand::Copy),
            Mode::Capture(_) => self.save_capture(cx),
            Mode::Edit(_) => self.save_edit(cx),
            Mode::Profiles(_) => {
                if let Some(name) = self.picked_profile() {
                    self.switch_profile(name, cx);
                }
            }
            Mode::ProfileForm(_) => self.save_profile(cx),
            Mode::AiForm(_) => self.save_ai_form(cx),
            Mode::Gardener(_) => self.confirm_gardener(false, cx),
        }
    }

    fn edit(&mut self, _: &Edit, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = self.picked_profile() {
            self.edit_profile(&name, cx);
            return;
        }
        if !matches!(self.mode, Mode::Recall) || self.shows_commands(cx) {
            return;
        }
        if let Some(item) = self.state.selected_item().cloned() {
            self.recall.send(RecallCommand::CancelDelete);
            let form = EditForm::new(item, cx);
            self.enter_mode(Mode::Edit(form), window, cx);
        }
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        match self.picked_profile() {
            Some(name) => self.delete_profile(name, cx),
            None => self.recall_action(RecallCommand::Delete, cx),
        }
    }

    fn reprocess(&mut self, _: &Reprocess, _: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.mode, Mode::Gardener(_)) {
            self.rerun_gardener(cx);
        } else {
            self.recall_action(RecallCommand::Reprocess, cx);
        }
    }

    fn move_selection(&mut self, step: isize, command: RecallCommand, cx: &mut Context<Self>) {
        let shows_commands = self.shows_commands(cx);
        match &mut self.mode {
            Mode::Recall if shows_commands && step < 0 => self.palette.select_previous(),
            Mode::Recall if shows_commands => self.palette.select_next(),
            Mode::Recall => self.recall.send(command),
            Mode::Profiles(picker) => {
                let last = self.profile_list.len().saturating_sub(1);
                picker.select(picker.selected().saturating_add_signed(step).min(last));
                cx.notify();
            }
            Mode::Gardener(modal) => {
                if let GardenerModal::Review(review) = modal.as_mut() {
                    review.move_cursor(step);
                    cx.notify();
                }
            }
            Mode::Capture(_) | Mode::Edit(_) | Mode::ProfileForm(_) | Mode::AiForm(_) => {}
        }
    }

    fn cycle(&mut self, is_forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let handles = |inputs: Vec<&Entity<TextInput>>| -> Vec<_> {
            let handles = inputs.into_iter().map(|input| input.focus_handle(cx));
            handles.collect()
        };
        let targets = match &self.mode {
            Mode::Recall if self.shows_commands(cx) => return,
            Mode::Recall => {
                self.recall.send(if is_forward {
                    RecallCommand::NextCollection
                } else {
                    RecallCommand::PreviousCollection
                });
                return;
            }
            Mode::Capture(form) => handles(form.inputs()),
            Mode::Edit(form) => handles(form.inputs()),
            Mode::ProfileForm(form) => form.focus_targets(cx),
            Mode::AiForm(form) => form.focus_targets(cx),
            Mode::Gardener(modal) => modal.focus_targets(cx),
            Mode::Profiles(_) => return,
        };
        let steps = if is_forward { 1 } else { targets.len() - 1 };
        focus_neighbor(&targets, steps, window, cx);
        cx.notify();
    }

    fn save_capture(&mut self, cx: &mut Context<Self>) {
        let Mode::Capture(form) = &mut self.mode else {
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

        let serial = self.mode_serial;
        let saved = self.recall.capture(capture);
        cx.spawn(async move |this, cx| {
            let outcome = saved.await;
            let closes = this.update(cx, |this, cx| this.finish_capture(serial, &outcome, cx));
            if !matches!(closes, Ok(true)) {
                return;
            }
            cx.background_executor().timer(SAVED_FEEDBACK).await;
            let hidden = this.update(cx, |this, _| {
                if this.mode_serial == serial {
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
        let is_current = self.mode_serial == serial;
        if let Err(err) = outcome {
            let message = format!("Capture was not saved: {err}");
            self.show_toast(Toast::new(Tone::Error, message), cx);
            if !is_current {
                self.window_requests.send(WindowCommand::Show);
            }
        }
        let Mode::Capture(form) = &mut self.mode else {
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
                self.set_mode(Mode::Recall, cx);
                false
            }
            Err(_) => {
                form.phase = Phase::Editing;
                false
            }
        }
    }

    fn save_edit(&mut self, cx: &mut Context<Self>) {
        let Mode::Edit(form) = &mut self.mode else {
            return;
        };
        if form.is_saving {
            return;
        }
        let Some(request) = form.request(cx) else {
            self.set_mode(Mode::Recall, cx);
            return;
        };
        form.is_saving = true;

        let serial = self.mode_serial;
        let saved = self.recall.update_item(form.item_id().to_string(), request);
        cx.spawn(async move |this, cx| {
            let outcome = saved.await;
            let finished = this.update(cx, |this, cx| {
                let is_current = this.mode_serial == serial;
                match (outcome, &mut this.mode) {
                    (Ok(()), _) if is_current => this.set_mode(Mode::Recall, cx),
                    (Ok(()), _) => {}
                    (Err(err), mode) => {
                        if let Mode::Edit(form) = mode
                            && is_current
                        {
                            form.is_saving = false;
                        }
                        let message = format!("Changes were not saved: {err}");
                        this.show_toast(Toast::new(Tone::Error, message), cx);
                    }
                }
            });
            if finished.is_err() {
                tracing::debug!("launcher closed before the edit was confirmed");
            }
        })
        .detach();
    }

    fn drop_files(paths: &ExternalPaths, cx: &Context<Self>) {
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

    fn hints(&self, cx: &App) -> &'static str {
        match &self.mode {
            Mode::Recall if self.shows_commands(cx) => "↑↓ Navigate · Enter Run · Esc Close",
            Mode::Recall => {
                "Enter Copy · Ctrl+O Open · Ctrl+E Edit · Ctrl+R Reprocess · Ctrl+D Delete"
            }
            Mode::Capture(form) if form.hides_window => "Enter Save · Esc Cancel",
            Mode::Capture(_) => "Enter Save · Shift+Enter New line · Tab Next field · Esc Cancel",
            Mode::Edit(_) => "Enter Save · Tab Next field · Esc Cancel",
            Mode::Profiles(picker) if picker.pending_delete.is_some() => {
                "Ctrl+D Delete · Esc Cancel"
            }
            Mode::Profiles(_) => {
                "Enter Switch · Ctrl+N New · Ctrl+E Edit · Ctrl+D Delete · Esc Close"
            }
            Mode::ProfileForm(_) => {
                "Enter Save · Ctrl+T Test · Tab Next field · ←→ Choose · Esc Back"
            }
            Mode::AiForm(_) => "Enter Save · Tab Next field · ←→ Choose · Esc Cancel",
            Mode::Gardener(modal) => modal.hints(),
        }
    }

    fn render_vault(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let vault = div().flex().flex_col().flex_1().min_h_0().child(
            div()
                .flex_none()
                .px_5()
                .py_3()
                .border_b_1()
                .border_color(rgb(theme::BORDER))
                .text_size(px(18.))
                .line_height(px(26.))
                .child(self.search.clone()),
        );
        if self.shows_commands(cx) {
            return vault.child(commands::render(
                &self.palette_state,
                &self.commands_scroll,
                cx,
            ));
        }
        vault
            .children(collections::render(
                &self.state,
                &self.recall,
                &self.collections_scroll,
            ))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(results::render(
                        &self.state,
                        &self.recall,
                        &self.list_scroll,
                    ))
                    .children(preview::render(
                        &self.state,
                        &self.fonts.mono,
                        &self.preview_scroll,
                    )),
            )
    }

    fn render_overlay(&self, window: &Window, cx: &Context<Self>) -> Option<Div> {
        match &self.mode {
            Mode::Recall | Mode::Capture(_) => None,
            Mode::Edit(form) => Some(form.render(window, cx)),
            Mode::Profiles(picker) => {
                Some(picker.render(&self.profile_list, &self.state.profile, cx))
            }
            Mode::ProfileForm(form) => Some(form.render(window, cx)),
            Mode::AiForm(form) => Some(form.render(window, cx)),
            Mode::Gardener(modal) => Some(modal.render(window, cx)),
        }
    }

    fn sync_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if mem::take(&mut self.has_stale_images) {
            self.images.clear(window, cx);
        }
        let image = match &self.mode {
            Mode::Capture(form) => form.preview(),
            Mode::Recall
            | Mode::Edit(_)
            | Mode::Profiles(_)
            | Mode::ProfileForm(_)
            | Mode::AiForm(_)
            | Mode::Gardener(_) => self.state.preview.ready(),
        };
        if let Some(image) = image {
            self.images.retain(image, window, cx);
        }
        if mem::take(&mut self.needs_focus) {
            cx.defer_in(window, |this, window, cx| {
                window.focus(&this.focus_handle(cx), cx);
            });
        }
    }
}

impl Focusable for Launcher {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.mode {
            Mode::Recall => self.search.focus_handle(cx),
            Mode::Capture(form) => form.initial_input(cx).focus_handle(cx),
            Mode::Edit(form) => form.initial_input().focus_handle(cx),
            Mode::Profiles(picker) => picker.focus.clone(),
            Mode::ProfileForm(form) => form.initial_input().focus_handle(cx),
            Mode::AiForm(form) => form.initial_focus().clone(),
            Mode::Gardener(modal) => modal.initial_focus(),
        }
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_window(window, cx);

        let footer = Footer {
            state: &self.state,
            toast: self.toast.as_ref(),
            switching_to: self.switching_to.as_deref(),
            command_count: self
                .shows_commands(cx)
                .then(|| self.palette_state.entries.len()),
            hints: self.hints(cx),
        };
        let content = match &self.mode {
            Mode::Capture(form) => form.render(window, cx).into_any_element(),
            Mode::Recall
            | Mode::Edit(_)
            | Mode::Profiles(_)
            | Mode::ProfileForm(_)
            | Mode::AiForm(_)
            | Mode::Gardener(_) => self.render_vault(cx).into_any_element(),
        };
        let overlay = self.render_overlay(window, cx);

        div()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::edit))
            .on_action(cx.listener(|this, _: &CloseWindow, _, _| this.close_window()))
            .on_action(cx.listener(|this, _: &Quit, _, _| {
                this.window_requests.send(WindowCommand::Quit);
            }))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                this.move_selection(1, RecallCommand::SelectNext, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                this.move_selection(-1, RecallCommand::SelectPrevious, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusNext, window, cx| {
                this.cycle(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusPrevious, window, cx| {
                this.cycle(false, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &Copy, _, cx| this.recall_action(RecallCommand::Copy, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenUrl, _, cx| {
                this.recall_action(RecallCommand::OpenUrl, cx);
            }))
            .on_action(cx.listener(Self::reprocess))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(|this, _: &NewProfile, _, cx| this.add_profile(cx)))
            .on_action(cx.listener(|this, _: &TestConnection, _, cx| this.test_profile(cx)))
            .on_action(cx.listener(|this, _: &NextChoice, window, cx| {
                this.step_choice(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousChoice, window, cx| {
                this.step_choice(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleProfiles, window, cx| {
                this.toggle_profiles(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ConfigureAi, window, cx| {
                this.toggle_ai_form(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenGardener, window, cx| {
                this.toggle_gardener(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ConfirmAndRun, _, cx| {
                if matches!(this.mode, Mode::Gardener(_)) {
                    this.confirm_gardener(true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleSuggestion, _, cx| {
                this.toggle_suggestion(None, cx);
            }))
            .on_action(cx.listener(|this, _: &CaptureClipboard, _, _| {
                this.window_requests.send(WindowCommand::Capture);
            }))
            .on_action(cx.listener(|this, _: &CaptureScreenshot, _, _| {
                this.window_requests.send(WindowCommand::CaptureScreenshot);
            }))
            .on_drop(cx.listener(|_, paths, _, cx| Self::drop_files(paths, cx)))
            .drag_over::<ExternalPaths>(|style, _, _, _| style.border_color(rgb(theme::ACCENT)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(theme::BACKGROUND))
            .when(self.is_slip(), |slip| {
                slip.rounded(px(12.)).border_color(rgb(theme::BORDER))
            })
            .bg(rgb(theme::BACKGROUND))
            .font_family(self.fonts.sans.clone())
            .text_size(px(13.))
            .text_color(rgb(theme::TEXT))
            .child(content)
            .child(footer.render(cx))
            .children(overlay)
    }
}
