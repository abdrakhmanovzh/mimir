use std::ops::Range;
use std::sync::Arc;

use chrono::Utc;
use gpui::{
    Div, FontWeight, SharedString, UniformListScrollHandle, div, prelude::*, px, rgb, uniform_list,
};
use mimir_protocol::{ItemStatus, ItemSummary};

use super::theme;
use crate::presentation;
use crate::recall::{ConnectionStatus, RecallCommand, RecallHandle, RecallState};

const PANE_WIDTH: f32 = 360.;
const ROW_HEIGHT: f32 = 62.;
const MAX_ROW_TAGS: usize = 3;
const PREFETCH_ROWS: usize = 5;

pub fn render(
    state: &RecallState,
    recall: &RecallHandle,
    scroll: &UniformListScrollHandle,
) -> impl IntoElement + use<> {
    let pane = div()
        .flex()
        .flex_col()
        .h_full()
        .children(problem(state).map(|error| {
            div()
                .m_2()
                .mb_0()
                .child(banner(theme::DANGER, error.to_string().into()))
        }));

    if state.items.is_empty() {
        return pane.flex_1().min_w_0().child(empty_message(state));
    }

    let items = Arc::clone(&state.items);
    let selected = state.selected;
    let has_more = state.next_cursor.is_some();
    let recall = recall.clone();
    let rows = uniform_list(
        "results",
        items.len(),
        move |visible: Range<usize>, _, _| {
            if has_more && visible.end + PREFETCH_ROWS >= items.len() {
                recall.send(RecallCommand::LoadMore);
            }
            let now = Utc::now().timestamp_millis();
            visible
                .filter_map(|index| items.get(index).map(|item| (index, item)))
                .map(|(index, item)| {
                    let recall = recall.clone();
                    let id = item.id.clone();
                    row(item, selected == Some(index), now)
                        .id(index)
                        .on_click(move |_, _, _| recall.send(RecallCommand::Select(id.clone())))
                })
                .collect::<Vec<_>>()
        },
    );
    pane.flex_none()
        .w(px(PANE_WIDTH))
        .border_r_1()
        .border_color(rgb(theme::BORDER))
        .child(rows.track_scroll(scroll).flex_1().py_1())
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

fn empty_message(state: &RecallState) -> Div {
    let message = match state.results_query.as_deref().map(str::trim) {
        None if problem(state).is_some() => "",
        None => "Loading your vault...",
        Some("") if state.results_collection.is_some() => "This collection is empty",
        Some("") => "Your vault is empty",
        Some(_) => "No matching items",
    };
    centered(message)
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
    let tags = presentation::tags(item);
    let origin =
        presentation::domain(item).map_or_else(String::new, |domain| format!("{domain} · "));
    let hovered = if is_selected {
        theme::SELECTED
    } else {
        theme::HOVERED
    };

    div().h(px(ROW_HEIGHT)).w_full().px_2().py(px(2.)).child(
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(5.))
            .px_3()
            .rounded(px(8.))
            .cursor_pointer()
            .when(is_selected, |row| row.bg(rgb(theme::SELECTED)))
            .hover(move |row| row.bg(rgb(hovered)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(kind_badge(&item.resolved_kind))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(presentation::title(item)),
                    )
                    .children(status_pill(item.status)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(11.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme::TEXT_FAINT))
                            .child(format!(
                                "{origin}{}",
                                presentation::age(item.created_at, now)
                            )),
                    )
                    .children(tags.iter().take(MAX_ROW_TAGS).map(|tag| tag_pill(tag)))
                    .when(tags.len() > MAX_ROW_TAGS, |line| {
                        line.child(
                            div()
                                .flex_none()
                                .text_color(rgb(theme::TEXT_FAINT))
                                .child(format!("+{}", tags.len() - MAX_ROW_TAGS)),
                        )
                    }),
            ),
    )
}

pub fn kind_badge(kind: &str) -> Div {
    pill(theme::kind_color(kind), kind.to_string())
}

pub fn status_pill(status: ItemStatus) -> Option<Div> {
    let color = if status == ItemStatus::Failed {
        theme::DANGER
    } else {
        theme::WARNING
    };
    presentation::status_label(status).map(|label| pill(color, label))
}

pub fn tag_pill(tag: &str) -> Div {
    div()
        .flex_none()
        .max_w(px(90.))
        .truncate()
        .px(px(6.))
        .rounded(px(4.))
        .bg(rgb(theme::BORDER))
        .text_size(px(11.))
        .text_color(rgb(theme::TEXT_MUTED))
        .child(format!("#{tag}"))
}

pub fn pill(color: u32, label: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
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
        .rounded(px(8.))
        .border_1()
        .border_color(color.opacity(0.35))
        .bg(color.opacity(0.1))
        .text_size(px(12.))
        .text_color(color)
        .child(message)
}
