use std::ops::Range;
use std::sync::Arc;

use chrono::Utc;
use gpui::{
    Context, Div, FontWeight, SharedString, UniformListScrollHandle, div, prelude::*, px, rgb,
    uniform_list,
};
use mimir_protocol::{ItemStatus, ItemSummary};

use super::canvas::Layout;
use super::icons::{self, icon};
use super::launcher::Launcher;
use super::theme;
use crate::presentation::{self, Tag};
use crate::recall::{ConnectionStatus, RecallState};

const WIDE_WIDTH: f32 = 320.;
const MEDIUM_WIDTH: f32 = 280.;
const ROW_HEIGHT: f32 = 58.;
const GLYPH_SIZE: f32 = 16.;
const GLYPH_GAP: f32 = 8.;
const MAX_ROW_TAGS: usize = 2;
const PREFETCH_ROWS: usize = 5;

pub fn render(
    state: &RecallState,
    layout: Layout,
    scroll: &UniformListScrollHandle,
    cx: &Context<Launcher>,
) -> Div {
    let pane = div().flex().flex_col().h_full();
    let pane = match layout {
        Layout::Wide => docked(pane, WIDE_WIDTH),
        Layout::Medium => docked(pane, MEDIUM_WIDTH),
        Layout::Narrow => pane.flex_1().min_w_0(),
    };
    let pane = pane.children(problem(state).map(|error| {
        div()
            .p_2()
            .pb_0()
            .child(banner(theme::DANGER, error.to_string().into()))
    }));
    if state.items.is_empty() {
        return pane.child(centered(empty_message(state)));
    }

    let items = Arc::clone(&state.items);
    let selected = state.selected;
    let has_more = state.next_cursor.is_some();
    let rows = uniform_list(
        "results",
        items.len(),
        cx.processor(move |launcher, visible: Range<usize>, _, cx| {
            if has_more && visible.end + PREFETCH_ROWS >= items.len() {
                launcher.load_more();
            }
            let now = Utc::now().timestamp_millis();
            visible
                .filter_map(|index| items.get(index).map(|item| (index, item)))
                .map(|(index, item)| {
                    let id = item.id.clone();
                    row(item, selected == Some(index), now)
                        .id(index)
                        .cursor_pointer()
                        .on_click(cx.listener(move |launcher, _, _, cx| {
                            launcher.open_item(id.clone(), cx);
                        }))
                })
                .collect::<Vec<_>>()
        }),
    );
    pane.child(rows.track_scroll(scroll).flex_1().py_1())
}

fn docked(pane: Div, width: f32) -> Div {
    pane.flex_none()
        .w(px(width))
        .border_r_1()
        .border_color(rgb(theme::BORDER))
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

fn row(item: &ItemSummary, is_selected: bool, now: i64) -> Div {
    let hovered = if is_selected {
        theme::SELECTED
    } else {
        theme::HOVERED
    };
    let heading = div()
        .flex()
        .items_center()
        .gap(px(GLYPH_GAP))
        .line_height(px(20.))
        .child(icon(
            icons::for_kind(&item.resolved_kind),
            GLYPH_SIZE,
            theme::TEXT_MUTED,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(is_selected, |title| title.font_weight(FontWeight::MEDIUM))
                .child(presentation::headline(&presentation::title(item))),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(rgb(theme::TEXT_FAINT))
                .child(presentation::age(item.created_at, now)),
        );

    div().h(px(ROW_HEIGHT)).w_full().px_2().py(px(1.)).child(
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(2.))
            .px_2()
            .rounded(px(theme::RADIUS))
            .overflow_hidden()
            .when(is_selected, |row| row.bg(rgb(theme::SELECTED)))
            .hover(move |row| row.bg(rgb(hovered)))
            .child(heading)
            .children(row_details(item)),
    )
}

fn row_details(item: &ItemSummary) -> Option<Div> {
    let domain = presentation::domain(item);
    let status = status_pill(item.status);
    let mut tags = presentation::tags(item);
    tags.truncate(MAX_ROW_TAGS - usize::from(status.is_some()));
    if domain.is_none() && status.is_none() && tags.is_empty() {
        return None;
    }
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(GLYPH_SIZE + GLYPH_GAP))
            .line_height(px(16.))
            .children(domain.map(|domain| {
                div()
                    .flex_shrink_1()
                    .min_w_0()
                    .max_w(px(140.))
                    .truncate()
                    .text_size(px(11.))
                    .text_color(rgb(theme::TEXT_FAINT))
                    .child(domain)
            }))
            .children(
                tags.into_iter()
                    .map(|tag| tag_pill(tag).flex_shrink_1().min_w_0()),
            )
            .children(status),
    )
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
    pill(tag_color(tag), format!("#{}", tag.name))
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
        .bg(gpui::Hsla::from(rgb(color)).opacity(0.14))
        .text_size(px(11.))
        .text_color(rgb(color))
        .child(label.into())
}

pub fn banner(color: u32, message: SharedString) -> Div {
    let color = gpui::Hsla::from(rgb(color));
    div()
        .px_3()
        .py_2()
        .rounded(px(theme::RADIUS))
        .border_1()
        .border_color(color.opacity(0.35))
        .bg(color.opacity(0.1))
        .text_size(px(12.))
        .text_color(color)
        .child(message)
}
