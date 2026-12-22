use std::path::PathBuf;

use mimir_cli::capture::parse_tags;
use mimir_cli::error::MimirError;
use mimir_platform::paths::home_dir;
use mimir_platform::{open_file, opened_files_dir};
use mimir_protocol::BlobSummary;
use rune::{FileDialogOptions, Key, KeyEvent, Tx};

use super::browse::{self, Direction};
use super::state::Ui;
use crate::files::{file_name, opened_path};
use crate::palette::{CommandEffect, command_input};
use crate::recall::{ConnectionStatus, RecallCommand, RecallState, Tone};
use crate::route::{Route, SettingsSection};
use crate::services::WindowCommand;

pub const SEARCH: &str = "search";
pub const TITLE: &str = "reading-title";
pub const NOTE: &str = "reading-note";
pub const TAG: &str = "reading-tag";

#[must_use]
pub fn card_key(item_id: &str) -> String {
    format!("card-{item_id}")
}

impl Ui {
    pub fn apply_recall(&mut self, state: RecallState, tx: &mut Tx) {
        let is_new_session = state.session != self.recall.session;
        let is_same_item = !is_new_session
            && state.selected_item().map(|item| item.id.as_str()) == self.reading.item_id();
        if is_new_session {
            self.search.clear();
            self.settings.forget_server();
            self.reading.forget();
            self.sheet_open = false;
            self.lightbox = None;
            match self.route {
                Route::Trash => self.send(RecallCommand::LoadTrash),
                Route::Settings(_) => self.send(RecallCommand::LoadPlugins),
                Route::Browse => {}
            }
        } else if !is_same_item {
            self.commit_edits();
        }
        if state.connection != self.recall.connection
            && let ConnectionStatus::Error(reason) = &state.connection
        {
            self.fail_garden_review(reason);
        }
        if state.toast != self.recall.toast
            && let Some(toast) = state.toast.clone()
        {
            self.show_toast(toast);
        }
        let items_changed = state.items.len() != self.recall.items.len()
            || state
                .items
                .iter()
                .zip(self.recall.items.iter())
                .any(|(left, right)| left.id != right.id);
        if is_new_session || items_changed {
            self.nav_y = None;
        }
        let reveals =
            state.selected.is_some() && (!is_same_item || state.selected != self.recall.selected);
        let has_new_context =
            command_input(&self.search.text).is_some() && state.detail != self.recall.detail;
        self.images.sync(&state);
        self.recall = state;
        if self.recall.selected.is_none() {
            self.sheet_open = false;
            self.lightbox = None;
            self.reading.forget();
        } else if !is_same_item || !self.is_saving() {
            let detail = self.recall.selected_detail().cloned();
            self.reading.show(detail.as_deref());
        }
        self.ensure_forms();
        if reveals && let Some(item) = self.recall.selected_item() {
            tx.scroll_into_view(card_key(&item.id));
        }
        if has_new_context {
            self.search_edited();
        }
    }

    pub fn navigate(&mut self, route: Route, tx: &mut Tx) {
        self.commit_edits();
        self.menu = None;
        self.nav_y = None;
        self.send(RecallCommand::CancelDelete);
        self.lightbox = None;
        self.settings.profile_form = None;
        self.settings.profile_delete = None;
        self.settings.plugin_form = None;
        match route {
            Route::Browse => {}
            Route::Trash => {
                self.sheet_open = false;
                self.send(RecallCommand::LoadTrash);
            }
            Route::Settings(section) => {
                self.sheet_open = false;
                if section == SettingsSection::Profiles {
                    self.refresh_profiles();
                } else {
                    self.reload_plugins();
                    self.ensure_forms();
                }
            }
        }
        self.route = route;
        tx.blur();
    }

    pub fn search_edited(&mut self) {
        let Some(live) = &self.live else {
            return;
        };
        if let Some(input) = command_input(&self.search.text) {
            live.palette
                .open(input, self.recall.selected_detail().cloned());
        } else {
            live.palette.close();
            live.recall
                .send(RecallCommand::SetQuery(self.search.text.clone()));
        }
    }

    pub fn set_search(&mut self, text: &str) {
        self.search.replace_text(text);
        self.search_edited();
    }

    #[must_use]
    pub fn shows_commands(&self) -> bool {
        command_input(&self.search.text).is_some()
    }

    pub fn focus_search(&mut self, tx: &mut Tx) {
        if self.route != Route::Browse {
            self.navigate(Route::Browse, tx);
        }
        tx.focus(SEARCH, false);
        tx.select_all_text(SEARCH);
    }

    pub fn click_command(&mut self, id: String) {
        if let Some(live) = &self.live {
            live.palette.select(id);
        }
        self.run_command();
    }

    pub fn run_command(&mut self) {
        let Some(live) = self.live.clone() else {
            return;
        };
        live.then(live.palette.run(), |ui, outcome, tx| match outcome {
            None => {}
            Some(Ok(effect)) => ui.apply_effect(effect, tx),
            Some(Err(err)) => ui.notify(Tone::Error, err.to_string()),
        });
    }

    fn apply_effect(&mut self, effect: CommandEffect, tx: &mut Tx) {
        if let CommandEffect::Search(query) = effect {
            self.set_search(&query);
            return;
        }
        self.set_search("");
        match effect {
            CommandEffect::Window(command) => self.request(command),
            CommandEffect::Recall(command) => self.send(command),
            CommandEffect::Navigate(route) => self.navigate(route, tx),
            CommandEffect::OpenGardener => self.open_garden(tx),
            CommandEffect::Capture(seed) => self.begin_capture(seed, tx),
            CommandEffect::Notify(message) => self.notify(Tone::Success, message),
            CommandEffect::Search(_) => {}
        }
    }

    pub fn open_item(&mut self, item_id: &str) {
        self.nav_y = None;
        self.send(RecallCommand::Select(item_id.to_string()));
        self.sheet_open = true;
    }

    pub fn close_sheet(&mut self) {
        self.commit_edits();
        self.send(RecallCommand::CancelDelete);
        self.sheet_open = false;
        self.lightbox = None;
    }

    pub fn add_typed_tags(&mut self) {
        let tags = parse_tags(&self.reading.tag.text);
        self.reading.tag.clear();
        let update = self.reading.add_tags(&tags);
        self.save_item(update);
    }

    pub fn accept_tag(&mut self, tag: &str) {
        let update = self.reading.add_tags(&[tag.to_string()]);
        self.save_item(update);
    }

    pub fn remove_tag(&mut self, tag: &str) {
        let update = self.reading.remove_tag(tag);
        self.save_item(update);
    }

    pub fn open_blob(&mut self, blob: &BlobSummary) {
        let Some(live) = self.live.clone() else {
            return;
        };
        let blob = blob.clone();
        let recall = live.recall.clone();
        let stopped = |err| MimirError::Rejected(format!("the file was not opened: {err}"));
        let opened = async move {
            let staged = blob.clone();
            let path = tokio::task::spawn_blocking(move || {
                opened_files_dir().map(|dir| opened_path(&dir, &staged))
            })
            .await
            .map_err(stopped)??;
            recall
                .save_blob(blob.item_id, blob.id, path.clone())
                .await?;
            tokio::task::spawn_blocking(move || open_file(&path))
                .await
                .map_err(stopped)??;
            Ok::<_, MimirError>(())
        };
        live.then(opened, |ui, opened, _| {
            if let Err(err) = opened {
                ui.notify(Tone::Error, err.to_string());
            }
        });
    }

    pub fn save_blob(blob: &BlobSummary, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Save a copy".to_string(),
            directory: Some(home_dir().unwrap_or_else(|| PathBuf::from("."))),
            file_name: Some(file_name(blob)),
            ..FileDialogOptions::default()
        };
        let (item_id, blob_id) = (blob.item_id.clone(), blob.id.clone());
        tx.save_file(options, move |ui: &mut Ui, chosen, _| {
            let path = match chosen {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(err) => {
                    ui.notify(Tone::Error, format!("The file was not saved: {err:?}"));
                    return;
                }
            };
            let Some(live) = ui.live.clone() else {
                return;
            };
            let saved = live.recall.save_blob(item_id, blob_id, path);
            live.then(saved, |ui, saved, _| match saved {
                Ok(()) => ui.notify(Tone::Success, "File saved"),
                Err(err) => ui.notify(Tone::Error, err.to_string()),
            });
        });
    }

    fn escape(&mut self, tx: &mut Tx) -> bool {
        if self.lightbox.take().is_some() || self.menu.take().is_some() {
            return true;
        }
        if self.capture.is_some() {
            self.close_capture();
            return true;
        }
        if self.settings.profile_form.take().is_some() || self.settings.plugin_form.take().is_some()
        {
            return true;
        }
        if self.settings.profile_delete.take().is_some() {
            return true;
        }
        if self.recall.pending_delete.is_some()
            || self.recall.trash.pending_purge.is_some()
            || self.recall.trash.pending_empty
        {
            self.send(RecallCommand::CancelDelete);
            return true;
        }
        if tx.text_focused() {
            let in_search = tx.focused() == Some(SEARCH);
            if tx.focused() == Some(TAG) {
                self.reading.tag.clear();
            }
            if in_search && !self.search.text.is_empty() {
                self.set_search("");
            } else {
                tx.blur();
            }
            return true;
        }
        if self.sheet_open {
            self.close_sheet();
            return true;
        }
        if self.route != Route::Browse {
            self.navigate(Route::Browse, tx);
            return true;
        }
        if !self.search.text.is_empty() {
            self.set_search("");
            return true;
        }
        if self.recall.has_rail_filter() {
            self.send(RecallCommand::ClearFilters);
            return true;
        }
        false
    }

    fn confirm(&mut self, runs: bool, tx: &mut Tx) -> bool {
        if self.capture.is_some() {
            if runs || tx.focused() == Some("capture-tags") {
                self.save_capture();
                return true;
            }
            return false;
        }
        match self.route {
            Route::Settings(SettingsSection::Classifier) if runs => self.save_classifier(),
            Route::Settings(SettingsSection::Gardener) if runs => {
                if matches!(
                    self.settings.garden,
                    super::settings::gardener::Garden::Ready(_)
                ) {
                    self.apply_garden(true);
                } else {
                    self.save_gardener(true);
                }
            }
            Route::Settings(SettingsSection::Profiles)
                if runs && self.settings.profile_form.is_some() =>
            {
                self.save_profile();
            }
            Route::Settings(SettingsSection::Plugins)
                if runs && self.settings.plugin_form.is_some() =>
            {
                self.save_plugin_form();
            }
            Route::Browse => return self.confirm_browse(tx),
            _ => return false,
        }
        true
    }

    fn confirm_browse(&mut self, tx: &mut Tx) -> bool {
        match tx.focused() {
            Some(SEARCH) if self.shows_commands() => self.run_command(),
            Some(SEARCH) | None => {
                if self.recall.selected.is_none() {
                    self.send(RecallCommand::SelectNext);
                }
                self.sheet_open = true;
            }
            Some(TITLE) => {
                self.commit_edits();
                tx.blur();
            }
            Some(TAG) => self.add_typed_tags(),
            Some(_) => return false,
        }
        true
    }

    fn move_grid(&mut self, direction: Direction, tx: &mut Tx) -> bool {
        let in_search = tx.focused() == Some(SEARCH);
        if self.route != Route::Browse
            || self.capture.is_some()
            || self.lightbox.is_some()
            || self.menu.is_some()
        {
            return false;
        }
        if tx.text_focused() && !in_search {
            return false;
        }
        if in_search {
            if matches!(direction, Direction::Left | Direction::Right) {
                return false;
            }
            if self.shows_commands() {
                return self.step(direction == Direction::Down, tx);
            }
            if direction == Direction::Up {
                return false;
            }
        }
        if self.sheet_open {
            self.nav_y = None;
            return self.step(matches!(direction, Direction::Right | Direction::Down), tx);
        }
        let Some(next) = browse::navigate_wall(
            &self.recall.items,
            self.wall_width(),
            self.recall.selected,
            direction,
            &mut self.nav_y,
        ) else {
            return false;
        };
        if tx
            .focused()
            .is_some_and(|key| key.starts_with("card-") || key == SEARCH)
        {
            tx.blur();
        }
        if self.recall.selected == Some(next) {
            if direction == Direction::Down
                && self.recall.next_cursor.is_some()
                && !self.recall.searching
            {
                self.send(RecallCommand::LoadMore);
            }
            return true;
        }
        if let Some(item) = self.recall.items.get(next) {
            let item_id = item.id.clone();
            self.recall.selected = Some(next);
            tx.scroll_into_view(card_key(&item_id));
            self.send(RecallCommand::Select(item_id));
        }
        true
    }

    fn step(&mut self, forward: bool, tx: &Tx) -> bool {
        let in_search = tx.focused() == Some(SEARCH);
        if self.route != Route::Browse || self.capture.is_some() || self.lightbox.is_some() {
            return false;
        }
        if tx.text_focused() && !in_search {
            return false;
        }
        if in_search
            && self.shows_commands()
            && let Some(live) = &self.live
        {
            if forward {
                live.palette.select_next();
            } else {
                live.palette.select_previous();
            }
            return true;
        }
        self.send(if forward {
            RecallCommand::SelectNext
        } else {
            RecallCommand::SelectPrevious
        });
        true
    }

    fn shortcut(&mut self, letter: char, shift: bool, tx: &mut Tx) -> bool {
        let in_browse = self.route == Route::Browse && self.capture.is_none();
        let has_item = in_browse && self.recall.selected.is_some();
        match (letter, shift) {
            ('n' | 'v', true) => self.request(WindowCommand::Capture),
            ('s', true) => self.request(WindowCommand::CaptureScreenshot),
            ('a', true) | (',', false) => {
                self.navigate(Route::Settings(SettingsSection::Classifier), tx);
            }
            ('g', true) => self.open_garden(tx),
            ('p', true) => self.navigate(Route::Settings(SettingsSection::Profiles), tx),
            ('k', false) => self.focus_search(tx),
            ('w', false) => self.request(WindowCommand::Hide),
            ('q', false) => self.request(WindowCommand::Quit),
            ('n', false) => return self.step(true, tx),
            ('p', false) => return self.step(false, tx),
            ('d', false) if has_item => self.send(RecallCommand::Delete),
            ('o', false) if has_item => self.send(RecallCommand::OpenUrl),
            ('e', false) if has_item => {
                self.sheet_open = true;
                tx.focus_when_shown(TITLE, false);
            }
            ('c', false) if has_item && !tx.text_focused() => self.send(RecallCommand::Copy),
            ('r', false) if has_item => self.send(RecallCommand::Reprocess),
            ('r', false) if self.route == Route::Settings(SettingsSection::Gardener) => {
                self.start_garden_review();
            }
            ('t', false) if self.settings.profile_form.is_some() => self.test_profile(),
            _ => return false,
        }
        true
    }
}

pub fn on_key(ui: &mut Ui, event: &KeyEvent, tx: &mut Tx) -> bool {
    match &event.key {
        Key::Escape => ui.escape(tx),
        Key::Enter => ui.confirm(event.mods.cmd, tx),
        Key::Command(letter) => ui.shortcut(*letter, event.mods.shift, tx),
        Key::Down => ui.move_grid(Direction::Down, tx),
        Key::Up => ui.move_grid(Direction::Up, tx),
        Key::Right => ui.move_grid(Direction::Right, tx),
        Key::Left => ui.move_grid(Direction::Left, tx),
        Key::Delete
            if !tx.text_focused() && ui.route == Route::Browse && ui.recall.selected.is_some() =>
        {
            ui.send(RecallCommand::Delete);
            true
        }
        Key::Text(typed) if typed == "/" && !tx.text_focused() && ui.capture.is_none() => {
            ui.focus_search(tx);
            true
        }
        _ => false,
    }
}
