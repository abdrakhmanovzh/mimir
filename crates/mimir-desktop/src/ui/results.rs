use std::ops::Range;
use std::sync::Arc;

use chrono::Utc;
use gpui::{
    AnyElement, Context, Div, FontWeight, Hsla, Image, ObjectFit, SharedString, Stateful,
    StyledImage, UniformListScrollHandle, div, img, prelude::*, px, rgb, uniform_list,
};
use mimir_protocol::{ItemStatus, ItemSummary};

use super::icons::{self, icon};
use super::launcher::Launcher;
use super::scrollbar;
use super::theme;
use crate::presentation::{self, Tag};
use crate::recall::{ConnectionStatus, RecallState};

pub const LIST_WIDTH: f32 = 360.;
const ROW_HEIGHT: f32 = 56.;
const LEAD_SIZE: f32 = 36.;
const LEAD_RADIUS: f32 = 4.;
const GLYPH_SIZE: f32 = 15.;
const ROW_TAG_WIDTH: f32 = 84.;
const MAX_TAGS: usize = 2;
const PREFETCH_ROWS: usize = 6;

pub fn render(
    state: &RecallState,
    scroll: &UniformListScrollHandle,
    cx: &Context<Launcher>,
) -> Div {
    let pane = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .children(problem(state).map(|error| {
            div()
                .p_3()
                .pb_0()
                .child(banner(theme::DANGER, error.to_string().into()))
        }));
    if state.items.is_empty() {
        return pane.child(centered(empty_message(state)));
    }

    let items = Arc::clone(&state.items);
    let thumbnails = Arc::clone(&state.thumbnails);
    let selected = state.selected;
    let has_more = state.next_cursor.is_some();
    let rows = uniform_list(
        "results",
        items.len(),
        cx.processor(move |launcher, visible: Range<usize>, window, cx| {
            if has_more && visible.end + PREFETCH_ROWS >= items.len() {
                launcher.load_more();
            }
            let now = Utc::now().timestamp_millis();
            visible
                .filter_map(|index| items.get(index).map(|item| (index, item)))
                .map(|(index, item)| {
                    let thumbnail = item
                        .preview_blob_id
                        .as_ref()
                        .and_then(|blob_id| thumbnails.get(blob_id));
                    if let Some(image) = thumbnail {
                        launcher.keep_image(image, window, cx);
                    }
                    let row = Row {
                        item,
                        thumbnail,
                        is_selected: selected == Some(index),
                        now,
                    };
                    let id = item.id.clone();
                    row.render(index)
                        .on_click(cx.listener(move |launcher, _, _, cx| {
                            launcher.open_item(id.clone(), cx);
                        }))
                })
                .collect::<Vec<_>>()
        }),
    );
    pane.child(scrollbar::overlay(
        rows.track_scroll(scroll).flex_1().px_3().pt_2().pb_3(),
        scrollbar::for_list("results-scrollbar", scroll),
    ))
}

struct Row<'a> {
    item: &'a ItemSummary,
    thumbnail: Option<&'a Arc<Image>>,
    is_selected: bool,
    now: i64,
}

impl Row<'_> {
    fn render(&self, index: usize) -> Stateful<Div> {
        div()
            .id(index)
            .flex()
            .items_center()
            .gap_3()
            .w_full()
            .h(px(ROW_HEIGHT))
            .px_2()
            .rounded(px(theme::CARD_RADIUS))
            .cursor_pointer()
            .map(|row| {
                if self.is_selected {
                    row.bg(rgb(theme::ACTIVE))
                } else {
                    row.hover(|row| row.bg(rgb(theme::RAISED)))
                }
            })
            .child(self.render_lead())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(self.render_heading())
                    .child(self.render_details()),
            )
    }

    fn render_lead(&self) -> AnyElement {
        match self.thumbnail {
            Some(image) => img(Arc::clone(image))
                .flex_none()
                .size(px(LEAD_SIZE))
                .rounded(px(LEAD_RADIUS))
                .object_fit(ObjectFit::Cover)
                .with_fallback(|| div().into_any_element())
                .into_any_element(),
            None => div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(LEAD_SIZE))
                .rounded(px(LEAD_RADIUS))
                .bg(rgb(theme::SURFACE))
                .child(icon(
                    icons::for_kind(&self.item.resolved_kind),
                    GLYPH_SIZE,
                    theme::TEXT_MUTED,
                ))
                .into_any_element(),
        }
    }

    fn render_heading(&self) -> Div {
        let age = presentation::age(self.item.created_at, self.now);
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(rgb(theme::TEXT))
                    .when(self.is_selected, |title| {
                        title.font_weight(FontWeight::MEDIUM)
                    })
                    .child(presentation::headline(&presentation::title(self.item))),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(rgb(theme::TEXT_FAINT))
                    .font_features(theme::tabular_numbers())
                    .child(age),
            )
    }

    fn render_details(&self) -> Div {
        let origin =
            presentation::domain(self.item).unwrap_or_else(|| presentation::excerpt(self.item));
        let tags = presentation::tags(self.item);
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(18.))
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(rgb(theme::TEXT_FAINT))
                    .child(origin),
            )
            .children(
                tags.into_iter()
                    .take(MAX_TAGS)
                    .map(|tag| tag_pill(tag).max_w(px(ROW_TAG_WIDTH))),
            )
            .children(status_pill(self.item.status))
    }
}

fn problem(state: &RecallState) -> Option<&str> {
    let startup_error = match &state.connection {
        ConnectionStatus::Error(message) if state.results_query.is_none() => Some(message),
        _ => None,
    };
    startup_error
        .or(state.search_error.as_ref())
        .map(String::as_str)
}

fn empty_message(state: &RecallState) -> &'static str {
    match state.results_query.as_deref().map(str::trim) {
        None if problem(state).is_some() => "",
        None => "Loading your vault...",
        Some("") if state.results_collection.is_some() => "This collection is empty",
        Some("") => "Your vault is empty",
        Some(_) => "No matching items",
    }
}

pub fn centered(message: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .p_6()
        .text_color(rgb(theme::TEXT_FAINT))
        .child(message.into())
}

pub fn status_pill(status: ItemStatus) -> Option<Div> {
    let color = if status == ItemStatus::Failed {
        theme::DANGER
    } else {
        theme::WARNING
    };
    presentation::status_label(status).map(|label| pill(color, label))
}

pub fn tag_pill(tag: Tag<'_>) -> Div {
    pill(tag_color(tag), tag.name.to_string())
        .max_w(px(96.))
        .truncate()
}

pub const fn tag_color(tag: Tag<'_>) -> u32 {
    if tag.is_auto {
        theme::TEAL
    } else {
        theme::BRONZE
    }
}

pub fn pill(color: u32, label: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(theme::RADIUS))
        .bg(Hsla::from(rgb(color)).opacity(0.14))
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(rgb(color))
        .child(label.into())
}

pub fn banner(color: u32, message: SharedString) -> Div {
    let color = Hsla::from(rgb(color));
    div()
        .px_3()
        .py_2()
        .rounded(px(theme::RADIUS))
        .border_1()
        .border_color(color.opacity(0.35))
        .bg(color.opacity(0.1))
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(color)
        .child(message)
}
