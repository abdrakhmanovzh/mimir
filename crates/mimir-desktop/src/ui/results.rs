use std::ops::Range;
use std::sync::Arc;

use chrono::Utc;
use gpui::{
    Context, Div, SharedString, UniformListScrollHandle, div, prelude::*, px, rgb, uniform_list,
};
use mimir_protocol::{ItemStatus, ItemSummary};

use super::canvas::Density;
use super::icons::{self, icon};
use super::launcher::Launcher;
use super::theme;
use crate::presentation::{self, Tag};
use crate::recall::{ConnectionStatus, RecallState};

const ROW_HEIGHT: f32 = 40.;
const PREFETCH_ROWS: usize = 5;

pub fn render(
    state: &RecallState,
    density: Density,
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
                    row(item, selected == Some(index), density, now, None)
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

pub fn row(
    item: &ItemSummary,
    is_selected: bool,
    density: Density,
    now: i64,
    actions: Option<Div>,
) -> Div {
    let age = presentation::age(item.created_at, now);
    let origin = presentation::domain(item)
        .filter(|_| density.shows_domain)
        .map_or_else(|| age.clone(), |domain| format!("{domain} · {age}"));
    let hovered = if is_selected {
        theme::SELECTED
    } else {
        theme::HOVERED
    };
    let tags = presentation::tags(item);

    div().h(px(ROW_HEIGHT)).w_full().px_2().child(
        div()
            .size_full()
            .flex()
            .items_center()
            .gap_3()
            .px_2()
            .rounded(px(theme::RADIUS))
            .when(is_selected, |row| row.bg(rgb(theme::SELECTED)))
            .hover(move |row| row.bg(rgb(hovered)))
            .child(icon(
                icons::for_kind(&item.resolved_kind),
                16.,
                theme::TEXT_MUTED,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(presentation::headline(&presentation::title(item))),
            )
            .children(tags.into_iter().take(density.max_tags).map(tag_pill))
            .children(status_pill(item.status))
            .child(
                div()
                    .flex_none()
                    .max_w(px(200.))
                    .truncate()
                    .text_size(px(11.))
                    .text_color(rgb(theme::TEXT_FAINT))
                    .child(origin),
            )
            .children(actions),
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

fn tag_pill(tag: Tag<'_>) -> Div {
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
