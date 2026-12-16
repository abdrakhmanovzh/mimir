use gpui::{Div, ScrollHandle, SharedString, Stateful, div, prelude::*, px, rgb};

use super::theme;
use crate::recall::{RecallCommand, RecallHandle, RecallState};

pub fn render(
    state: &RecallState,
    recall: &RecallHandle,
    scroll: &ScrollHandle,
) -> Option<impl IntoElement + use<>> {
    if state.collections.is_empty() {
        return None;
    }
    let active = state.active_collection.as_ref();
    let all = tab(0, "All".into(), None, active.is_none(), recall);
    let collections = state.collections.iter().enumerate().map(|(index, entry)| {
        tab(
            index + 1,
            entry.name.clone().into(),
            Some(entry.id.clone()),
            active == Some(&entry.id),
            recall,
        )
    });

    Some(
        div()
            .id("collections")
            .flex()
            .flex_none()
            .gap_1()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .overflow_x_scroll()
            .track_scroll(scroll)
            .child(all)
            .children(collections),
    )
}

pub fn active_index(state: &RecallState) -> usize {
    state
        .collections
        .iter()
        .position(|collection| state.active_collection.as_ref() == Some(&collection.id))
        .map_or(0, |index| index + 1)
}

fn tab(
    index: usize,
    label: SharedString,
    collection: Option<String>,
    is_active: bool,
    recall: &RecallHandle,
) -> Stateful<Div> {
    let recall = recall.clone();
    let (background, text) = if is_active {
        (theme::SELECTED, theme::TEXT)
    } else {
        (theme::BACKGROUND, theme::TEXT_MUTED)
    };
    div()
        .id(index)
        .flex_none()
        .max_w(px(180.))
        .truncate()
        .px_3()
        .py(px(3.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(rgb(text))
        .bg(rgb(background))
        .when(!is_active, |tab| {
            tab.hover(|tab| tab.bg(rgb(theme::HOVERED)))
        })
        .on_click(move |_, _, _| recall.send(RecallCommand::SetCollection(collection.clone())))
        .child(label)
}
