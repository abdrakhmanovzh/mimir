use std::cell::Cell;
use std::mem;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Context, Div, Entity, ExternalPaths, FocusHandle, Focusable, Image, KeyBinding,
    ScrollHandle, ScrollStrategy, Subscription, Task, UniformListScrollHandle, Window, actions,
    div, prelude::*, px, rgb,
};
use tokio::sync::watch;

use super::ai_form::AiForm;
use super::canvas::TopBar;
use super::capture_form::CaptureForm;
use super::form::{CHOICE_KEY_CONTEXT, focus_neighbor};
use super::gardener::{GardenReview, GardenerForm, REVIEW_KEY_CONTEXT};
use super::inspector::Inspector;
use super::plugin_form::PluginForm;
use super::preview::RecentImages;
use super::profile_form::ProfileForm;
use super::profiles::{PICKER_KEY_CONTEXT, ProfilePicker};
use super::rail::Rail;
use super::text_input::{InputEvent, TextInput};
use super::theme::{self, Fonts};
use super::{commands, masonry, plugins, results, toast, trash};
use crate::palette::{CommandEffect, PaletteHandle, PaletteState, command_input};
use crate::plugins::ClientPluginStatus;
use crate::recall::{ConnectionStatus, RecallCommand, RecallHandle, RecallState, Toast, Tone};
use crate::route::{Route, SettingsSection};
use crate::services::{ProfileSwitcher, WindowCommand, WindowRequests};
use mimir_cli::profile::ProfileSummary;

mod ai_flow;
mod browse_flow;
mod capture_flow;
mod edit_flow;
mod gardener_flow;
mod plugin_flow;
mod profile_flow;

const KEY_CONTEXT: &str = "Launcher";
const SEARCH_KEY_CONTEXT: &str = "Launcher && !TextInput";
const TOAST_DURATION: Duration = Duration::from_secs(4);
const ERROR_TOAST_DURATION: Duration = Duration::from_secs(8);
const SAVED_FEEDBACK: Duration = Duration::from_millis(700);
const SHEET_WIDTH: f32 = 540.;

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
        FocusSearch,
        NewProfile,
        NextChoice,
        OpenGardener,
        OpenUrl,
        PreviousChoice,
        Quit,
        Reprocess,
        SelectLeft,
        SelectNext,
        SelectPrevious,
        SelectRight,
        TestConnection,
        ToggleProfiles,
        ToggleSuggestion,
    ]
);

pub fn key_bindings() -> [KeyBinding; 32] {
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
        KeyBinding::new("ctrl-k", FocusSearch, context),
        KeyBinding::new("/", FocusSearch, Some(SEARCH_KEY_CONTEXT)),
        KeyBinding::new("ctrl-o", OpenUrl, context),
        KeyBinding::new("ctrl-q", Quit, context),
        KeyBinding::new("ctrl-r", Reprocess, context),
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("ctrl-n", SelectNext, context),
        KeyBinding::new("up", SelectPrevious, context),
        KeyBinding::new("ctrl-p", SelectPrevious, context),
        KeyBinding::new("left", SelectLeft, context),
        KeyBinding::new("right", SelectRight, context),
        KeyBinding::new("ctrl-t", TestConnection, context),
        KeyBinding::new("ctrl-shift-p", ToggleProfiles, context),
        KeyBinding::new("ctrl-n", NewProfile, Some(PICKER_KEY_CONTEXT)),
        KeyBinding::new("space", ToggleSuggestion, Some(REVIEW_KEY_CONTEXT)),
        KeyBinding::new("right", NextChoice, choice),
        KeyBinding::new("space", NextChoice, choice),
        KeyBinding::new("left", PreviousChoice, choice),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Classifier,
    Gardener,
    Garden,
}

impl Pending {
    const fn section(self) -> SettingsSection {
        match self {
            Self::Classifier => SettingsSection::Classifier,
            Self::Gardener | Self::Garden => SettingsSection::Gardener,
        }
    }
}

enum Page {
    Browse,
    Trash,
    Capture(CaptureForm),
    Garden(GardenReview),
    Classifier(Box<AiForm>),
    Profiles(ProfilePicker),
    ProfileForm(Box<ProfileForm>),
    Gardener(Box<GardenerForm>),
    Plugins,
    PluginConfig(Box<PluginForm>),
    Loading(Pending),
}

impl Page {
    const fn route(&self) -> Route {
        match self {
            Self::Browse | Self::Capture(_) => Route::Browse,
            Self::Trash => Route::Trash,
            Self::Classifier(_) => Route::Settings(SettingsSection::Classifier),
            Self::Profiles(_) | Self::ProfileForm(_) => Route::Settings(SettingsSection::Profiles),
            Self::Garden(_) | Self::Gardener(_) => Route::Settings(SettingsSection::Gardener),
            Self::Plugins | Self::PluginConfig(_) => Route::Settings(SettingsSection::Plugins),
            Self::Loading(pending) => Route::Settings(pending.section()),
        }
    }

    const fn title(&self) -> &'static str {
        match self {
            Self::Browse => "",
            Self::Capture(_) => "Capture",
            Self::Trash => "Trash",
            Self::Garden(_)
            | Self::Classifier(_)
            | Self::Profiles(_)
            | Self::ProfileForm(_)
            | Self::Gardener(_)
            | Self::Plugins
            | Self::PluginConfig(_)
            | Self::Loading(_) => "Settings",
        }
    }

    const fn pending(&self) -> Option<Pending> {
        match self {
            Self::Classifier(_) => Some(Pending::Classifier),
            Self::Gardener(_) => Some(Pending::Gardener),
            Self::Loading(pending) => Some(*pending),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refocus {
    Page,
    LeaveFields,
}

pub struct Launcher {
    page: Page,
    page_serial: u64,
    inspector: Inspector,
    unfinished_saves: watch::Sender<usize>,
    blur_listeners: Vec<Subscription>,
    focus: FocusHandle,
    refocus: Option<Refocus>,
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
    list_scroll: ScrollHandle,
    wall: results::Wall,
    reveal_selected: Rc<Cell<bool>>,
    is_detail_open: bool,
    commands_scroll: UniformListScrollHandle,
    trash_scroll: UniformListScrollHandle,
    rail_scroll: ScrollHandle,
    plugins_scroll: ScrollHandle,
    client_plugins: Vec<ClientPluginStatus>,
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
        client_plugins: Vec<ClientPluginStatus>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| TextInput::single_line("Search...", "", cx));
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

        let state = recall.state();
        let mut inspector = Inspector::new(cx);
        inspector.show(&state, cx);
        Self {
            page: Page::Browse,
            page_serial: 0,
            inspector,
            unfinished_saves: watch::Sender::new(0),
            blur_listeners: Vec::new(),
            focus: cx.focus_handle(),
            refocus: None,
            resets_on_open: false,
            state,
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
            list_scroll: ScrollHandle::new(),
            wall: results::Wall::default(),
            reveal_selected: Rc::new(Cell::new(false)),
            is_detail_open: false,
            commands_scroll: UniformListScrollHandle::new(),
            trash_scroll: UniformListScrollHandle::new(),
            rail_scroll: ScrollHandle::new(),
            plugins_scroll: ScrollHandle::new(),
            client_plugins,
            images: RecentImages::default(),
            has_stale_images: false,
            fonts: Fonts::detect(cx),
        }
    }

    pub fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if mem::take(&mut self.resets_on_open) {
            self.set_page(Page::Browse, cx);
        }
        self.blur_listeners = self.watch_fields(window, cx);
        let mut was_active = window.is_window_active();
        let activation = cx.observe_window_activation(window, move |this, window, cx| {
            if window.is_window_active() {
                was_active = true;
            } else if was_active && matches!(this.page, Page::Browse | Page::Trash) {
                this.commit_edits(cx);
                this.close_window();
            }
        });
        self.blur_listeners.push(activation);
        let launcher = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            if launcher.update(cx, Self::commit_edits).is_err() {
                tracing::debug!("launcher was gone before its window closed");
            }
            true
        });
        self.search.update(cx, |search, cx| {
            search.select_all(window, cx);
        });
        window.focus(&self.focus_handle(cx), cx);
    }

    const fn is_slip(&self) -> bool {
        matches!(&self.page, Page::Capture(form) if form.hides_window)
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
        let serial = self.page_serial;
        let typed = self.search.read(cx).text().to_string();
        cx.spawn(async move |this, cx| {
            let Some(outcome) = outcome.await else {
                return;
            };
            let finished = this.update(cx, |this, cx| {
                let is_current = this.page_serial == serial && this.search.read(cx).text() == typed;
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
            CommandEffect::Navigate(route) => self.navigate(route, cx),
            CommandEffect::OpenGardener => self.open_garden(cx),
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
        matches!(self.page, Page::Browse) && command_input(self.search.read(cx).text()).is_some()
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

    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.commit_edits(cx);
        self.page = page;
        self.page_serial += 1;
        self.refocus = Some(Refocus::Page);
        self.resets_on_open = false;
        self.is_detail_open = false;
        self.inspector.is_enlarged = false;
        cx.notify();
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::CancelDelete);
        match route {
            Route::Browse => self.set_page(Page::Browse, cx),
            Route::Trash => {
                self.recall.send(RecallCommand::LoadTrash);
                self.set_page(Page::Trash, cx);
            }
            Route::Settings(SettingsSection::Classifier) => self.open_ai_form(cx),
            Route::Settings(SettingsSection::Profiles) => self.pick_profile(cx),
            Route::Settings(SettingsSection::Gardener) => self.open_gardener_settings(cx),
            Route::Settings(SettingsSection::Plugins) => {
                self.reload_plugins();
                self.set_page(Page::Plugins, cx);
            }
        }
    }

    pub fn reload_plugins(&self) {
        self.recall.send(RecallCommand::LoadPlugins);
    }

    fn toggle_route(&mut self, route: Route, cx: &mut Context<Self>) {
        if matches!(self.page, Page::Capture(_)) {
            return;
        }
        let is_shown = self.page.route() == route;
        self.navigate(if is_shown { Route::Browse } else { route }, cx);
    }

    fn toggle_gardener(&mut self, cx: &mut Context<Self>) {
        match self.page {
            Page::Capture(_) => {}
            Page::Garden(_)
            | Page::Gardener(_)
            | Page::Loading(Pending::Gardener | Pending::Garden) => {
                self.navigate(Route::Browse, cx);
            }
            _ => self.open_garden(cx),
        }
    }

    pub(super) fn close_window(&mut self) {
        self.page_serial += 1;
        self.is_detail_open = false;
        self.resets_on_open = true;
        self.window_requests.send(WindowCommand::Hide);
    }

    fn apply(&mut self, state: RecallState, cx: &mut Context<Self>) {
        let is_new_session = state.session != self.state.session;
        let is_same_item = !is_new_session
            && state.selected_item().map(|item| &*item.id) == self.inspector.item_id();
        let reopens = is_new_session.then(|| self.page.pending()).flatten();
        if is_new_session {
            self.has_stale_images = true;
            self.set_search("", cx);
            match self.page {
                Page::Trash => self.recall.send(RecallCommand::LoadTrash),
                Page::Plugins => self.reload_plugins(),
                Page::PluginConfig(_) => {
                    self.reload_plugins();
                    self.set_page(Page::Plugins, cx);
                }
                _ => {}
            }
        } else if !is_same_item {
            self.commit_edits(cx);
        }
        if !is_same_item {
            self.refocus.get_or_insert(Refocus::LeaveFields);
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
        if state.selected.is_some() && (!is_same_item || state.selected != self.state.selected) {
            self.reveal_selected.set(true);
        }
        let has_new_context = self.shows_commands(cx) && state.detail != self.state.detail;
        self.state = state;
        if let Some(pending) = reopens {
            self.with_server_plugins(pending, cx);
        }
        if !is_same_item || !self.is_saving() {
            self.inspector.show(&self.state, cx);
        }
        if has_new_context {
            self.search_edited(self.search.read(cx).text());
        }
        cx.notify();
    }

    fn item_action(&self, command: RecallCommand, window: &Window, cx: &App) {
        let is_available = matches!(self.page, Page::Browse)
            && !self.shows_commands(cx)
            && !self.inspector.has_focus(window, cx);
        if is_available {
            self.recall.send(command);
        }
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.page {
            Page::Browse => self.peel_browse(window, cx),
            Page::Trash
                if self.state.trash.pending_purge.is_some() || self.state.trash.pending_empty =>
            {
                self.recall.send(RecallCommand::CancelDelete);
            }
            Page::PluginConfig(_) => self.leave_plugin_form(cx),
            Page::Capture(_) => self.cancel_capture(cx),
            Page::Profiles(picker) if picker.pending_delete.is_some() => {
                picker.pending_delete = None;
                cx.notify();
            }
            Page::ProfileForm(_) => self.leave_profile_form(cx),
            Page::Trash
            | Page::Profiles(_)
            | Page::Classifier(_)
            | Page::Garden(_)
            | Page::Gardener(_)
            | Page::Plugins
            | Page::Loading(_) => self.navigate(Route::Browse, cx),
        }
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        match &self.page {
            Page::Browse if self.inspector.has_focus(window, cx) => {
                self.confirm_field(window, cx);
            }
            Page::Browse if self.shows_commands(cx) => self.run_command(cx),
            Page::Browse if self.is_detail_open => self.recall.send(RecallCommand::Copy),
            Page::Browse => self.open_detail(cx),
            Page::Trash | Page::Plugins | Page::Loading(_) => {}
            Page::PluginConfig(_) => self.save_plugin_form(cx),
            Page::Capture(_) => self.save_capture(cx),
            Page::Profiles(_) => {
                if let Some(name) = self.picked_profile() {
                    self.switch_profile(name, cx);
                }
            }
            Page::ProfileForm(_) => self.save_profile(cx),
            Page::Classifier(_) => self.save_ai_form(cx),
            Page::Garden(_) => self.apply_garden(false, cx),
            Page::Gardener(_) => self.save_gardener(false, cx),
        }
    }

    fn confirm_and_run(&mut self, _: &ConfirmAndRun, window: &mut Window, cx: &mut Context<Self>) {
        match &self.page {
            Page::Browse if self.inspector.has_focus(window, cx) => {
                self.commit_edits(cx);
                window.focus(&self.focus, cx);
            }
            Page::Garden(_) => self.apply_garden(true, cx),
            Page::Gardener(_) => self.save_gardener(true, cx),
            _ => {}
        }
    }

    fn edit(&mut self, _: &Edit, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = self.picked_profile() {
            self.edit_profile(&name, cx);
        } else if self.shows_items(cx) && self.is_detail_open {
            self.edit_item(window, cx);
        } else if self.shows_items(cx) {
            self.open_detail(cx);
            cx.on_next_frame(window, Self::edit_item);
        }
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        match self.picked_profile() {
            Some(name) => self.delete_profile(name, cx),
            None => self.item_action(RecallCommand::Delete, window, cx),
        }
    }

    fn reprocess(&mut self, _: &Reprocess, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.page, Page::Garden(_)) {
            self.rerun_gardener(cx);
        } else {
            self.item_action(RecallCommand::Reprocess, window, cx);
        }
    }

    fn move_wall(&self, direction: masonry::Direction, window: &Window, cx: &App) {
        let is_available = matches!(self.page, Page::Browse)
            && !self.shows_commands(cx)
            && !self.inspector.has_focus(window, cx);
        if !is_available {
            return;
        }
        let target = match self.state.selected {
            Some(current) => self.wall.neighbor(current, direction),
            None => (!self.state.items.is_empty()).then_some(0),
        };
        if let Some(item) = target.and_then(|index| self.state.items.get(index)) {
            self.recall.send(RecallCommand::Select(item.id.clone()));
        }
    }

    fn move_selection(&mut self, is_next: bool, window: &Window, cx: &mut Context<Self>) {
        let shows_commands = self.shows_commands(cx);
        let step = if is_next { 1 } else { -1 };
        match &mut self.page {
            Page::Browse if shows_commands && is_next => self.palette.select_next(),
            Page::Browse if shows_commands => self.palette.select_previous(),
            Page::Browse if is_next => self.move_wall(masonry::Direction::Down, window, cx),
            Page::Browse => self.move_wall(masonry::Direction::Up, window, cx),
            Page::Profiles(picker) => {
                let last = self.profile_list.len().saturating_sub(1);
                picker.select(picker.selected().saturating_add_signed(step).min(last));
                cx.notify();
            }
            Page::Garden(review) => {
                review.move_cursor(step);
                cx.notify();
            }
            Page::Trash
            | Page::Plugins
            | Page::PluginConfig(_)
            | Page::Loading(_)
            | Page::Capture(_)
            | Page::ProfileForm(_)
            | Page::Classifier(_)
            | Page::Gardener(_) => {}
        }
    }

    pub fn keep_image(&mut self, image: &Arc<Image>, window: &mut Window, cx: &mut App) {
        self.images.retain(image, window, cx);
    }

    fn cycle(&mut self, is_forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let targets = match &self.page {
            Page::Browse if self.shows_commands(cx) => return,
            Page::Browse if self.inspector.has_focus(window, cx) => {
                self.inspector.focus_targets(cx).to_vec()
            }
            Page::Browse => {
                self.recall.send(if is_forward {
                    RecallCommand::NextCollection
                } else {
                    RecallCommand::PreviousCollection
                });
                return;
            }
            Page::Capture(form) => {
                let inputs = form.inputs().into_iter();
                inputs.map(|input| input.focus_handle(cx)).collect()
            }
            Page::ProfileForm(form) => form.focus_targets(cx),
            Page::Classifier(form) => form.focus_targets(cx),
            Page::Gardener(form) => form.focus_targets(cx),
            Page::PluginConfig(form) => form.focus_targets(cx),
            Page::Trash
            | Page::Plugins
            | Page::Loading(_)
            | Page::Garden(_)
            | Page::Profiles(_) => return,
        };
        let steps = if is_forward { 1 } else { targets.len() - 1 };
        focus_neighbor(&targets, steps, window, cx);
        cx.notify();
    }

    fn shows_items(&self, cx: &App) -> bool {
        matches!(self.page, Page::Browse) && !self.shows_commands(cx)
    }

    fn render_detail(&self, window: &Window, cx: &Context<Self>) -> Option<Div> {
        let is_shown =
            self.is_detail_open && self.shows_items(cx) && self.inspector.item_id().is_some();
        is_shown.then(|| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .child(
                    div()
                        .id("sheet-backdrop")
                        .flex_1()
                        .h_full()
                        .occlude()
                        .cursor_pointer()
                        .bg(gpui::black().opacity(0.45))
                        .on_click(cx.listener(|launcher, _, _, cx| launcher.close_detail(cx))),
                )
                .child(
                    div()
                        .id("reading-sheet")
                        .flex()
                        .flex_none()
                        .w(px(SHEET_WIDTH))
                        .h_full()
                        .occlude()
                        .border_l_1()
                        .border_color(rgb(theme::BORDER))
                        .bg(rgb(theme::BACKGROUND))
                        .child(
                            self.inspector
                                .render(&self.state, &self.fonts.mono, window, cx),
                        ),
                )
        })
    }

    fn layout_wall(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows_items(cx) {
            return;
        }
        let is_near_end = self.wall.measure(&self.state.items, &self.list_scroll);
        if is_near_end && self.state.next_cursor.is_some() {
            self.load_more();
        }
        let shown: Vec<Arc<Image>> = self.wall.shown_images(&self.state).cloned().collect();
        for image in &shown {
            self.keep_image(image, window, cx);
        }
    }

    fn render_page(&self, window: &Window, cx: &Context<Self>) -> Div {
        match &self.page {
            Page::Browse if self.shows_commands(cx) => {
                commands::render(&self.palette_state, &self.commands_scroll, cx)
            }
            Page::Browse => results::Canvas {
                state: &self.state,
                wall: &self.wall,
                scroll: &self.list_scroll,
                reveal: &self.reveal_selected,
                mono: &self.fonts.mono,
            }
            .render(cx),
            Page::Trash => trash::render(&self.state.trash, &self.trash_scroll, cx),
            Page::Capture(form) => form.render(window, cx),
            Page::Garden(review) => review.render(cx),
            Page::Classifier(form) => form.render(window, cx),
            Page::Profiles(picker) => picker.render(&self.profile_list, &self.state.profile, cx),
            Page::ProfileForm(form) => form.render(window, cx),
            Page::Gardener(form) => form.render(window, cx),
            Page::Plugins => plugins::render(
                &self.state.plugins,
                &self.client_plugins,
                &self.plugins_scroll,
                cx,
            ),
            Page::PluginConfig(form) => form.render(window, cx),
            Page::Loading(_) => results::centered("Loading..."),
        }
    }

    fn render_rail(&self, cx: &Context<Self>) -> Div {
        let rail = Rail {
            state: &self.state,
            route: self.page.route(),
            query: self.search.read(cx).text(),
            scroll: &self.rail_scroll,
        };
        rail.render(cx)
    }

    fn render_workspace(&self, message: Option<Div>, window: &Window, cx: &Context<Self>) -> Div {
        let top_bar = TopBar {
            route: self.page.route(),
            title: self.page.title(),
            search: matches!(self.page, Page::Browse).then_some(&self.search),
        };
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.render_rail(cx))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(top_bar.render(cx))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .child(self.render_page(window, cx))
                            .children(self.render_detail(window, cx)),
                    )
                    .children(message.map(|message| self.place_toast(message))),
            )
    }

    fn place_toast(&self, message: Div) -> Div {
        if matches!(self.page, Page::Capture(_)) {
            message
        } else {
            message.absolute().left_0().right_0().bottom_0()
        }
    }

    fn sync_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if mem::take(&mut self.has_stale_images) {
            self.images.clear(window, cx);
        }
        let image = match &self.page {
            Page::Capture(form) => form.preview(),
            _ => self.state.preview.ready(),
        };
        if let Some(image) = image {
            self.images.retain(image, window, cx);
        }
        let target = match self.refocus.take() {
            Some(Refocus::Page) => self.focus_handle(cx),
            Some(Refocus::LeaveFields) if self.inspector.has_focus(window, cx) => {
                self.focus.clone()
            }
            _ => return,
        };
        if !target.is_focused(window) {
            cx.defer_in(window, move |_, window, cx| window.focus(&target, cx));
        }
    }
    fn bind_actions(root: Div, cx: &Context<Self>) -> Div {
        root.key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::edit))
            .on_action(cx.listener(|this, _: &CloseWindow, _, _| this.close_window()))
            .on_action(cx.listener(|this, _: &Quit, _, _| {
                this.window_requests.send(WindowCommand::Quit);
            }))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| {
                this.move_selection(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectPrevious, window, cx| {
                this.move_selection(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLeft, window, cx| {
                this.move_wall(masonry::Direction::Left, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectRight, window, cx| {
                this.move_wall(masonry::Direction::Right, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusNext, window, cx| {
                this.cycle(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusPrevious, window, cx| {
                this.cycle(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.focus_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Copy, window, cx| {
                this.item_action(RecallCommand::Copy, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenUrl, window, cx| {
                this.item_action(RecallCommand::OpenUrl, window, cx);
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
            .on_action(cx.listener(|this, _: &ToggleProfiles, _, cx| {
                this.toggle_route(Route::Settings(SettingsSection::Profiles), cx);
            }))
            .on_action(cx.listener(|this, _: &ConfigureAi, _, cx| {
                this.toggle_route(Route::Settings(SettingsSection::Classifier), cx);
            }))
            .on_action(cx.listener(|this, _: &OpenGardener, _, cx| {
                this.toggle_gardener(cx);
            }))
            .on_action(cx.listener(Self::confirm_and_run))
            .on_action(cx.listener(|this, _: &ToggleSuggestion, _, cx| {
                this.toggle_suggestion(None, cx);
            }))
            .on_action(cx.listener(|this, _: &CaptureClipboard, _, _| {
                this.window_requests.send(WindowCommand::Capture);
            }))
            .on_action(cx.listener(|this, _: &CaptureScreenshot, _, _| {
                this.window_requests.send(WindowCommand::CaptureScreenshot);
            }))
    }
}

impl Focusable for Launcher {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.page {
            Page::Browse => self.search.focus_handle(cx),
            Page::Trash | Page::Plugins | Page::Loading(_) => self.focus.clone(),
            Page::PluginConfig(form) => form.initial_focus(cx),
            Page::Capture(form) => form.initial_input(cx).focus_handle(cx),
            Page::Garden(review) => review.focus.clone(),
            Page::Classifier(form) => form.initial_focus().clone(),
            Page::Profiles(picker) => picker.focus.clone(),
            Page::ProfileForm(form) => form.initial_input().focus_handle(cx),
            Page::Gardener(form) => form.initial_focus().clone(),
        }
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.layout_wall(window, cx);
        self.sync_window(window, cx);

        let message = toast::message(
            &self.state,
            self.toast.as_ref(),
            self.switching_to.as_deref(),
        );
        let message = message.map(toast::render);
        let (content, message) = if self.is_slip() {
            (self.render_page(window, cx), message)
        } else {
            (self.render_workspace(message, window, cx), None)
        };
        let keeps_focus = matches!(
            self.page,
            Page::Browse | Page::Trash | Page::Plugins | Page::Loading(_)
        );

        Self::bind_actions(div(), cx)
            .on_drop(cx.listener(|_, paths, _, cx| Self::drop_files(paths, cx)))
            .drag_over::<ExternalPaths>(|style, _, _, _| style.border_color(rgb(theme::ACCENT)))
            .when(keeps_focus, |root| root.track_focus(&self.focus))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(theme::OVERLAY_RADIUS))
            .border_1()
            .border_color(rgb(theme::BORDER))
            .bg(rgb(theme::BACKGROUND))
            .font_family(self.fonts.sans.clone())
            .text_size(px(13.))
            .text_color(rgb(theme::TEXT))
            .child(content)
            .children(message.map(|message| self.place_toast(message)))
            .children(self.inspector.render_lightbox(&self.state, cx))
    }
}
