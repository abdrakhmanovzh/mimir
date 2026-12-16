use gpui::{Context, Focusable, Window};
use mimir_protocol::SearchFilter;

use super::{Launcher, Page};
use crate::filters::{active_kind, with_filter, without_kind};
use crate::palette::command_input;
use crate::recall::RecallCommand;
use crate::route::Route;
use crate::services::WindowCommand;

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

    pub fn request_capture(&self) {
        self.window_requests.send(WindowCommand::Capture);
    }

    pub fn open_item(&mut self, id: String, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::Select(id));
        self.panes.is_inspector_open = Some(true);
        cx.notify();
    }

    pub fn show_all(&mut self, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::SetCollection(None));
        self.set_search("", cx);
        self.navigate(Route::Browse, cx);
    }

    pub fn show_collection(&mut self, id: String, cx: &mut Context<Self>) {
        self.recall.send(RecallCommand::SetCollection(Some(id)));
        self.leave_commands(cx);
        self.navigate(Route::Browse, cx);
    }

    pub fn leave_collection(&self) {
        self.recall.send(RecallCommand::SetCollection(None));
    }

    pub fn toggle_kind(&mut self, kind: &str, cx: &mut Context<Self>) {
        self.leave_commands(cx);
        let search = self.search.read(cx).text().to_string();
        let is_active = matches!(self.page, Page::Browse)
            && active_kind(&search).is_some_and(|active| active == kind);
        let search = if is_active {
            without_kind(&search)
        } else {
            with_filter(&search, &SearchFilter::Kind(kind.to_string()))
        };
        self.set_search(&search, cx);
        self.navigate(Route::Browse, cx);
    }

    pub fn filter_by(&mut self, filter: &SearchFilter, cx: &mut Context<Self>) {
        self.leave_commands(cx);
        let search = with_filter(self.search.read(cx).text(), filter);
        self.set_search(&search, cx);
        if self.panes.is_narrow() {
            self.panes.is_inspector_open = Some(false);
        }
        cx.notify();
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
        self.panes.close_drawer();
        if self.panes.is_narrow() {
            self.panes.is_inspector_open = Some(false);
        }
        self.search
            .update(cx, |search, cx| search.select_all(window, cx));
        window.focus(&self.search.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn toggle_rail(&mut self, cx: &mut Context<Self>) {
        self.panes.is_rail_toggled = !self.panes.is_rail_toggled;
        cx.notify();
    }

    pub fn toggle_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shows_inspector(cx) {
            self.close_inspector(window, cx);
        } else {
            self.panes.is_inspector_open = Some(true);
            cx.notify();
        }
    }

    pub fn close_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panes.is_inspector_open = Some(false);
        if self.inspector.has_focus(window, cx) {
            window.focus(&self.focus, cx);
        }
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
        } else if self.shows_inspector(cx) {
            self.close_inspector(window, cx);
        } else if !self.search.read(cx).is_empty() {
            self.search
                .update(cx, |search, cx| search.clear(window, cx));
        }
    }
}
