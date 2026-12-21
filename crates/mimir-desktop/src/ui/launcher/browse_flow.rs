use gpui::{Context, Focusable, Window};
use mimir_protocol::SearchFilter;

use super::{Launcher, Page};
use crate::palette::command_input;
use crate::recall::RecallCommand;
use crate::route::Route;
use mimir_cli::filters::{active_kind, with_filter, without_kind};

impl Launcher {
    pub fn send(&self, command: RecallCommand) {
        self.recall.send(command);
    }

    pub fn load_more(&self) {
        self.recall.send(RecallCommand::LoadMore);
    }

    pub fn restore_item(&self, id: String) {
        self.recall.send(RecallCommand::Restore(id));
    }

    pub fn purge_item(&self, id: String) {
        self.recall.send(RecallCommand::Purge(id));
    }

    pub fn empty_trash(&self) {
        self.recall.send(RecallCommand::EmptyTrash);
    }

    pub fn open_card(&mut self, id: String, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::Select(id));
        self.is_detail_open = true;
        cx.notify();
    }

    pub(super) fn open_detail(&mut self, cx: &mut Context<Self>) {
        self.is_detail_open = true;
        cx.notify();
    }

    pub fn close_detail(&mut self, cx: &mut Context<Self>) {
        self.commit_edits(cx);
        self.inspector.is_enlarged = false;
        self.is_detail_open = false;
        cx.notify();
    }

    pub fn show_all(&mut self, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::ClearFilters);
        self.set_search("", cx);
        self.navigate(Route::Browse, cx);
    }

    pub fn show_collection(&mut self, id: String, cx: &mut Context<Self>) {
        let is_active =
            matches!(self.page, Page::Browse) && self.state.active_collection.as_ref() == Some(&id);
        self.recall
            .send(RecallCommand::SetCollection((!is_active).then_some(id)));
        self.leave_commands(cx);
        self.navigate(Route::Browse, cx);
    }

    pub fn show_kind(&mut self, kind: String, cx: &mut Context<Self>) {
        self.leave_commands(cx);
        self.strip_typed_kind(cx);
        let is_active = matches!(self.page, Page::Browse)
            && self.state.active_kind.as_deref() == Some(kind.as_str());
        self.recall
            .send(RecallCommand::SetKind((!is_active).then_some(kind)));
        self.navigate(Route::Browse, cx);
    }

    pub fn show_tag(&mut self, tag: String, cx: &mut Context<Self>) {
        self.leave_commands(cx);
        let is_active = matches!(self.page, Page::Browse)
            && self
                .state
                .active_tag
                .as_deref()
                .is_some_and(|active| active.eq_ignore_ascii_case(&tag));
        self.recall
            .send(RecallCommand::SetTag((!is_active).then_some(tag)));
        self.navigate(Route::Browse, cx);
    }

    pub fn filter_by(&mut self, filter: &SearchFilter, cx: &mut Context<Self>) {
        self.leave_commands(cx);
        self.commit_edits(cx);
        self.is_detail_open = false;
        match filter {
            SearchFilter::Kind(kind) => {
                self.strip_typed_kind(cx);
                self.recall.send(RecallCommand::SetKind(Some(kind.clone())));
            }
            SearchFilter::Tag(tag) => {
                self.recall.send(RecallCommand::SetTag(Some(tag.clone())));
            }
            other => {
                let search = with_filter(self.search.read(cx).text(), other);
                self.set_search(&search, cx);
            }
        }
        cx.notify();
    }

    fn strip_typed_kind(&self, cx: &mut Context<Self>) {
        let search = self.search.read(cx).text().to_string();
        if active_kind(&search).is_some() {
            let cleaned = without_kind(&search);
            self.set_search(&cleaned, cx);
        }
    }

    fn leave_commands(&self, cx: &mut Context<Self>) {
        if command_input(self.search.read(cx).text()).is_some() {
            self.set_search("", cx);
        }
    }

    pub(super) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.page, Page::Capture(_)) {
            return;
        }
        if !matches!(self.page, Page::Browse) {
            self.navigate(Route::Browse, cx);
        }
        self.search
            .update(cx, |search, cx| search.select_all(window, cx));
        window.focus(&self.search.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn toggle_lightbox(&mut self, cx: &mut Context<Self>) {
        self.inspector.is_enlarged = !self.inspector.is_enlarged;
        cx.notify();
    }

    pub(super) fn peel_browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspector.is_enlarged {
            self.toggle_lightbox(cx);
        } else if self.state.pending_delete.is_some() {
            self.recall.send(RecallCommand::CancelDelete);
        } else if self.inspector.has_focus(window, cx) {
            self.leave_field(window, cx);
        } else if self.is_detail_open {
            self.close_detail(cx);
        } else if !self.search.read(cx).is_empty() {
            self.search
                .update(cx, |search, cx| search.clear(window, cx));
        } else {
            self.close_window();
        }
    }
}
