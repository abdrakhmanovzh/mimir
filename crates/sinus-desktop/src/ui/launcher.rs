use gpui::{
    App, Context, Entity, FocusHandle, Focusable, KeyBinding, ScrollHandle, ScrollStrategy,
    SharedString, UniformListScrollHandle, Window, actions, div, point, prelude::*, px, rgb,
};

use super::preview::{self, RecentImages};
use super::results;
use super::search_input::{QueryEdited, SearchInput};
use super::theme::{self, Fonts};
use crate::recall::{ConnectionStatus, RecallCommand, RecallHandle, RecallState};
use crate::services::{WindowCommand, WindowRequests};

const KEY_CONTEXT: &str = "Launcher";
const KEY_HINTS: &str = "↑↓ Navigate · Esc Hide · Ctrl+Q Quit";

actions!(launcher, [Dismiss, Quit, SelectNext, SelectPrevious]);

pub fn key_bindings() -> [KeyBinding; 6] {
    let context = Some(KEY_CONTEXT);
    [
        KeyBinding::new("escape", Dismiss, context),
        KeyBinding::new("ctrl-q", Quit, context),
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("ctrl-n", SelectNext, context),
        KeyBinding::new("up", SelectPrevious, context),
        KeyBinding::new("ctrl-p", SelectPrevious, context),
    ]
}

pub struct Launcher {
    profile: SharedString,
    recall: RecallHandle,
    state: RecallState,
    window_requests: WindowRequests,
    search: Entity<SearchInput>,
    list_scroll: UniformListScrollHandle,
    preview_scroll: ScrollHandle,
    images: RecentImages,
    fonts: Fonts,
}

impl Launcher {
    pub fn new(
        profile: SharedString,
        recall: RecallHandle,
        window_requests: WindowRequests,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(SearchInput::new);
        cx.subscribe(&search, |this, _, QueryEdited(query), _| {
            this.recall.send(RecallCommand::SetQuery(query.clone()));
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

        Self {
            profile,
            state: recall.state(),
            recall,
            window_requests,
            search,
            list_scroll: UniformListScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            images: RecentImages::default(),
            fonts: Fonts::detect(cx),
        }
    }

    pub fn prepare(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            search.select_all(window, cx);
        });
        window.focus(&self.search.focus_handle(cx), cx);
    }

    fn apply(&mut self, state: RecallState, cx: &mut Context<Self>) {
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
        self.state = state;
        cx.notify();
    }

    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.read(cx).is_empty() {
            self.window_requests.send(WindowCommand::Hide);
        } else {
            self.search
                .update(cx, |search, cx| search.clear(window, cx));
        }
    }

    fn render_footer(&self) -> impl IntoElement {
        let (color, status) = match &self.state.connection {
            ConnectionStatus::Connecting => (theme::WARNING, "Connecting".into()),
            ConnectionStatus::Connected => (theme::SUCCESS, "Live".into()),
            ConnectionStatus::Reconnecting => (theme::WARNING, "Reconnecting".into()),
            ConnectionStatus::Error(message) => {
                (theme::DANGER, SharedString::from(single_line(message)))
            }
        };
        let more = if self.state.next_cursor.is_some() {
            "+"
        } else {
            ""
        };
        let count = match self.state.items.len() {
            1 => "1 item".to_string(),
            count => format!("{count}{more} items"),
        };

        div()
            .flex()
            .items_center()
            .gap_3()
            .h(px(34.))
            .px_4()
            .border_t_1()
            .border_color(rgb(theme::BORDER))
            .text_size(px(12.))
            .text_color(rgb(theme::TEXT_MUTED))
            .child(div().flex_none().size(px(7.)).rounded_full().bg(rgb(color)))
            .child(div().flex_none().child(self.profile.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme::TEXT_FAINT))
                    .child(status),
            )
            .child(div().flex_none().child(count))
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(theme::TEXT_FAINT))
                    .child(KEY_HINTS),
            )
    }
}

impl Focusable for Launcher {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(image) = self.state.preview.ready() {
            self.images.retain(image, window, cx);
        }

        div()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::dismiss))
            .on_action(cx.listener(|this, _: &Quit, _, _| {
                this.window_requests.send(WindowCommand::Quit);
            }))
            .on_action(cx.listener(|this, _: &SelectNext, _, _| {
                this.recall.send(RecallCommand::SelectNext);
            }))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, _| {
                this.recall.send(RecallCommand::SelectPrevious);
            }))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(theme::BORDER))
            .bg(rgb(theme::BACKGROUND))
            .font_family(self.fonts.sans.clone())
            .text_size(px(13.))
            .text_color(rgb(theme::TEXT))
            .child(
                div()
                    .flex_none()
                    .px_5()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(theme::BORDER))
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .child(self.search.clone()),
            )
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
            .child(self.render_footer())
    }
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
