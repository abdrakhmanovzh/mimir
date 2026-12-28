use std::path::PathBuf;

use mimir_cli::capture::parse_tags;
use mimir_cli::error::MimirError;
use mimir_cli::presentation;
use mimir_platform::paths::home_dir;
use mimir_platform::{open_file, opened_files_dir};
use mimir_protocol::BlobSummary;
use rune::{FileDialogOptions, Key, KeyEvent, Tx};

use super::content;
use super::masonry::Direction;
use super::state::Ui;
use crate::files::{attached, file_name, opened_path};
use crate::palette::{CommandEffect, command_input};
use crate::recall::{ConnectionStatus, Loadable, RecallCommand, RecallState, Tone};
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

pub enum EnterTarget {
    Source,
    Picture,
    File(BlobSummary),
    Text,
}

impl Ui {
    pub fn apply_recall(&mut self, state: RecallState, tx: &mut Tx) {
        let is_new_session = state.session != self.recall.session;
        let is_same_item = !is_new_session
            && state.selected_item().map(|item| item.id.as_str()) == self.reading.item_id();
        if is_new_session {
            self.search.clear();
            self.browsing.get_mut().is_searching = false;
            self.settings.forget_server();
            self.reading.forget();
            self.focus_open = false;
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
        if state.connection == ConnectionStatus::Connected
            && matches!(state.plugins, Loadable::Empty)
            && (is_new_session || state.connection != self.recall.connection)
        {
            self.send(RecallCommand::LoadPlugins);
        }
        if state.toast != self.recall.toast
            && let Some(toast) = state.toast.clone()
        {
            self.show_toast(toast);
        }
        let items_changed = state.items.len() < self.recall.items.len()
            || state
                .items
                .iter()
                .zip(self.recall.items.iter())
                .any(|(left, right)| left.id != right.id);
        let is_new_list = is_new_session
            || state.results_query != self.recall.results_query
            || state.results_kind != self.recall.results_kind
            || state.results_tag != self.recall.results_tag
            || state.results_collection != self.recall.results_collection;
        let reveals = self.browsing.get_mut().is_marking
            && !self.focus_open
            && (!is_same_item || state.selected != self.recall.selected);
        let has_new_context =
            command_input(&self.search.text).is_some() && state.detail != self.recall.detail;
        let is_waiting = state.results_query.is_none() || !state.is_showing_current_results();
        if !is_waiting {
            self.search_wait = 0;
            self.is_search_slow = false;
        } else if is_new_session || self.search_wait == 0 || state.query != self.recall.query {
            self.watch_search();
        }
        if !is_same_item
            || items_changed
            || state.items.len() != self.recall.items.len()
            || state.detail != self.recall.detail
        {
            tx.instant();
        }
        self.images.sync(&state);
        self.recall = state;
        if self.recall.selected.is_none() {
            self.focus_open = false;
            self.lightbox = None;
            self.reading.forget();
        } else if !is_same_item || !self.is_saving() {
            if let Some(detail) = self.recall.selected_detail() {
                self.reading.show(&detail.summary);
            } else if let Some(item) = self.recall.selected_item()
                && self.reading.item_id() != Some(item.id.as_str())
            {
                self.reading.show(item);
            }
        }
        self.ensure_forms();
        if is_new_list {
            self.rewind_wall(tx);
        }
        if reveals {
            self.reveal_selected(tx);
        }
        if has_new_context {
            self.search_edited();
        }
    }

    pub fn navigate(&mut self, route: Route, tx: &mut Tx) {
        self.commit_edits();
        self.menu = None;
        self.send(RecallCommand::CancelDelete);
        self.lightbox = None;
        self.settings.profile_form = None;
        self.settings.profile_delete = None;
        self.settings.plugin_form = None;
        match route {
            Route::Browse => {}
            Route::Trash => {
                self.focus_open = false;
                self.send(RecallCommand::LoadTrash);
            }
            Route::Settings(section) => {
                self.focus_open = false;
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
        self.browsing.get_mut().is_marking = false;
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
        if self.focus_open {
            self.close_focus(tx);
        }
        self.menu = None;
        self.browsing.get_mut().is_searching = true;
        tx.instant();
        tx.focus_when_shown(SEARCH, false);
        tx.select_all_text(SEARCH);
    }

    #[must_use]
    pub fn shows_search(&self) -> bool {
        self.route == Route::Browse
            && (self.browsing.borrow().is_searching || !self.search.text.is_empty())
    }

    pub fn close_search(&mut self, tx: &mut Tx) {
        self.browsing.get_mut().is_searching = false;
        if !self.search.text.is_empty() {
            self.set_search("");
        }
        tx.instant();
        if tx.focused() == Some(SEARCH) {
            tx.blur();
        }
    }

    fn type_to_search(&mut self, typed: &str, tx: &mut Tx) -> bool {
        let is_browsing = self.route == Route::Browse
            && !self.focus_open
            && self.capture.is_none()
            && self.menu.is_none()
            && !tx.text_focused();
        if !is_browsing || typed.trim().is_empty() || typed.contains(char::is_control) {
            return false;
        }
        self.browsing.get_mut().is_searching = true;
        let query = format!("{}{typed}", self.search.text);
        self.set_search(&query);
        tx.instant();
        tx.focus_when_shown(SEARCH, false);
        true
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
        self.close_search(tx);
        match effect {
            CommandEffect::Window(command) => self.request(command),
            CommandEffect::Recall(command) => self.send(command),
            CommandEffect::Navigate(route) => self.navigate(route, tx),
            CommandEffect::OpenGardener => self.open_garden(tx),
            CommandEffect::CheckForUpdates => self.check_for_updates(),
            CommandEffect::Capture(seed) => self.begin_capture(seed, tx),
            CommandEffect::Notify(message) => self.notify(Tone::Success, message),
            CommandEffect::Search(_) => {}
        }
    }

    fn enter_focus(&mut self, index: usize, tx: &mut Tx) {
        if index >= self.recall.items.len() {
            return;
        }
        self.opened = Some(self.recall.items[index].id.clone());
        self.focus_open = true;
        self.select_index(index, tx);
    }

    pub fn select_index(&mut self, index: usize, tx: &mut Tx) {
        let Some(item) = self.recall.items.get(index) else {
            return;
        };
        let item_id = item.id.clone();
        if self.reading.item_id() != Some(item_id.as_str()) {
            self.commit_edits();
        }
        self.menu = None;
        self.recall.selected = Some(index);
        self.reading.show(&self.recall.items[index]);
        tx.instant();
        if self.live.is_none() {
            super::sample::select_item(self, index);
        } else {
            self.send(RecallCommand::Select(item_id));
        }
        if tx
            .focused()
            .is_some_and(|key| key.starts_with("card-") || key == SEARCH)
        {
            tx.blur();
        }
        if self.focus_open {
            tx.scroll_to_y("focus-scroll", 0.0);
        } else {
            self.reveal_selected(tx);
        }
        if index + 4 >= self.recall.items.len() {
            self.load_more();
        }
    }

    pub fn open_item(&mut self, item_id: &str, tx: &mut Tx) {
        if let Some(index) = self.recall.items.iter().position(|item| item.id == item_id) {
            self.enter_focus(index, tx);
            return;
        }
        self.send(RecallCommand::Select(item_id.to_string()));
        self.focus_open = true;
    }

    pub fn close_focus(&mut self, tx: &mut Tx) {
        self.commit_edits();
        self.send(RecallCommand::CancelDelete);
        self.focus_open = false;
        self.lightbox = None;
        tx.instant();
        tx.blur();
        let selected = self.recall.selected_item().map(|item| &item.id);
        if selected != self.opened.as_ref() {
            self.reveal_selected(tx);
        }
    }

    #[must_use]
    pub fn enter_target(&self) -> Option<EnterTarget> {
        let item = self.recall.selected_item()?;
        if presentation::present(item.source_url.as_deref()).is_some() {
            return Some(EnterTarget::Source);
        }
        if content::is_picture(item) {
            return Some(EnterTarget::Picture);
        }
        let file = self
            .recall
            .selected_detail()
            .and_then(|detail| attached(detail).into_iter().next().cloned());
        Some(file.map_or(EnterTarget::Text, EnterTarget::File))
    }

    pub fn open_lightbox(&mut self) {
        if super::reading::lightbox_image(self).is_some() {
            self.lightbox = Some(false);
        }
    }

    fn open_active_target(&mut self) {
        match self.enter_target() {
            Some(EnterTarget::Source) => self.send(RecallCommand::OpenUrl),
            Some(EnterTarget::Picture) => self.open_lightbox(),
            Some(EnterTarget::File(blob)) => self.open_blob(&blob),
            Some(EnterTarget::Text) => self.send(RecallCommand::Copy),
            None => {}
        }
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
            self.leave_capture();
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
            if in_search {
                self.close_search(tx);
            } else {
                tx.blur();
            }
            return true;
        }
        if self.focus_open {
            self.browsing.get_mut().is_marking = true;
            self.close_focus(tx);
            return true;
        }
        if self.route != Route::Browse {
            self.navigate(Route::Browse, tx);
            return true;
        }
        if self.shows_search() {
            self.close_search(tx);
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
            if runs || tx.focused() == Some(super::capture::TAGS) {
                self.save_capture();
                return true;
            }
            return false;
        }
        match self.route {
            Route::Settings(SettingsSection::Classifier) if runs => self.save_classifier(),
            Route::Settings(SettingsSection::Gardener) if runs => self.confirm_gardener(),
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
            Some(SEARCH) => {
                let is_marking = self.browsing.get_mut().is_marking;
                let index = self.recall.selected.filter(|_| is_marking).unwrap_or(0);
                tx.blur();
                self.enter_focus(index, tx);
            }
            None if self.focus_open => self.open_active_target(),
            None if !self.browsing.get_mut().is_marking => return self.mark_selected(tx),
            None => self.enter_focus(self.recall.selected.unwrap_or(0), tx),
            Some(TITLE) => {
                self.commit_edits();
                tx.blur();
            }
            Some(TAG) => self.add_typed_tags(),
            Some(_) => return false,
        }
        true
    }

    pub fn add_note(&mut self, tx: &mut Tx) {
        self.menu = None;
        self.reading.is_adding_note = true;
        tx.focus_when_shown(NOTE, false);
    }

    pub fn step_focus(&mut self, forward: bool, tx: &mut Tx) -> bool {
        if self.recall.items.is_empty() {
            return false;
        }
        let current = self
            .recall
            .selected
            .filter(|&i| i < self.recall.items.len())
            .unwrap_or(0);
        let next = if forward {
            (current + 1).min(self.recall.items.len() - 1)
        } else {
            current.saturating_sub(1)
        };
        if next == current {
            if forward {
                self.load_more();
            }
            return true;
        }
        self.select_index(next, tx);
        true
    }

    fn move_along(&mut self, direction: Direction, tx: &mut Tx) -> bool {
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
            if direction == Direction::Down {
                tx.blur();
                return self.mark_selected(tx);
            }
            return false;
        }
        if self.focus_open {
            return match direction {
                Direction::Left => self.step_focus(false, tx),
                Direction::Right => self.step_focus(true, tx),
                Direction::Up | Direction::Down => false,
            };
        }
        tx.blur();
        if !self.browsing.get_mut().is_marking {
            return self.mark_selected(tx);
        }
        let Some(next) = self.neighbor(direction) else {
            return false;
        };
        if self.recall.selected == Some(next) {
            if direction == Direction::Down {
                self.load_more();
            }
            return true;
        }
        self.select_index(next, tx);
        true
    }

    fn step(&mut self, forward: bool, tx: &mut Tx) -> bool {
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
        if self.focus_open {
            return self.step_focus(forward, tx);
        }
        if !self.browsing.get_mut().is_marking {
            return self.mark_selected(tx);
        }
        self.send(if forward {
            RecallCommand::SelectNext
        } else {
            RecallCommand::SelectPrevious
        });
        true
    }

    fn acts_on_hidden_item(&mut self) -> bool {
        !self.focus_open
            && self.recall.pending_delete.is_none()
            && !self.browsing.get_mut().is_marking
    }

    fn delete_selected(&mut self, tx: &mut Tx) -> bool {
        if self.acts_on_hidden_item() {
            return self.mark_selected(tx);
        }
        self.send(RecallCommand::Delete);
        true
    }

    fn shortcut(&mut self, letter: char, shift: bool, tx: &mut Tx) -> bool {
        if self.capture.is_some() && !matches!((letter, shift), ('w' | 'q', false)) {
            return false;
        }
        let in_browse = self.route == Route::Browse;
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
            ('d', false) if has_item => return self.delete_selected(tx),
            ('o' | 'e' | 'c' | 'r', false)
                if has_item && !tx.text_focused() && self.acts_on_hidden_item() =>
            {
                return self.mark_selected(tx);
            }
            ('o', false) if has_item => self.send(RecallCommand::OpenUrl),
            ('e', false) if has_item => {
                if !self.focus_open
                    && let Some(index) = self.recall.selected
                {
                    self.enter_focus(index, tx);
                }
                self.lightbox = None;
                self.menu = None;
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
        Key::Down => ui.move_along(Direction::Down, tx),
        Key::Up => ui.move_along(Direction::Up, tx),
        Key::Right => ui.move_along(Direction::Right, tx),
        Key::Left => ui.move_along(Direction::Left, tx),
        Key::Delete
            if !tx.text_focused() && ui.route == Route::Browse && ui.recall.selected.is_some() =>
        {
            ui.delete_selected(tx)
        }
        Key::Text(typed) if typed == "/" && !tx.text_focused() && ui.capture.is_none() => {
            ui.focus_search(tx);
            true
        }
        Key::Text(typed) if !(event.mods.cmd || event.mods.ctrl || event.mods.alt) => {
            ui.type_to_search(typed, tx)
        }
        _ => false,
    }
}
