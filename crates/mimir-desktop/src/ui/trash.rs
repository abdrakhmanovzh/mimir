use std::sync::Arc;

use chrono::Utc;
use gpui::{Context, Div, SharedString, UniformListScrollHandle, div, prelude::*, uniform_list};
use mimir_protocol::ItemSummary;

use super::canvas::Density;
use super::form::button;
use super::launcher::Launcher;
use super::results::{banner, centered, row};
use super::theme;
use crate::recall::{Loadable, TrashState};

pub fn render(
    trash: &TrashState,
    density: Density,
    scroll: &UniformListScrollHandle,
    cx: &Context<Launcher>,
) -> Div {
    let pane = div().flex().flex_col().flex_1().min_w_0().h_full();
    let items = match &trash.items {
        Loadable::Empty | Loadable::Loading => return pane.child(centered("Loading...")),
        Loadable::Failed(error) => {
            return pane.child(
                div()
                    .p_2()
                    .child(banner(theme::DANGER, error.clone().into())),
            );
        }
        Loadable::Ready(items) if items.is_empty() => {
            return pane.child(centered("Trash is empty"));
        }
        Loadable::Ready(items) => Arc::clone(items),
    };
    let pending = trash.pending_purge.clone();
    let rows = uniform_list(
        "trash",
        items.len(),
        cx.processor(move |_, visible: std::ops::Range<usize>, _, cx| {
            let now = Utc::now().timestamp_millis();
            visible
                .filter_map(|index| items.get(index))
                .map(|item| {
                    let is_pending = pending.as_ref() == Some(&item.id);
                    row(
                        item,
                        is_pending,
                        density,
                        now,
                        Some(actions(item, is_pending, cx)),
                    )
                })
                .collect::<Vec<_>>()
        }),
    );
    pane.child(rows.track_scroll(scroll).flex_1().py_1())
}

fn actions(item: &ItemSummary, is_pending: bool, cx: &Context<Launcher>) -> Div {
    let (restored, purged) = (item.id.clone(), item.id.clone());
    let id = |action: &str| SharedString::from(format!("{action}-{}", item.id));
    let (label, color) = if is_pending {
        ("Confirm", theme::DANGER)
    } else {
        ("Delete forever", theme::TEXT_MUTED)
    };
    div()
        .flex()
        .flex_none()
        .gap_1()
        .child(button(id("restore"), "Restore", theme::TEXT).on_click(
            cx.listener(move |launcher, _, _, _| launcher.restore_item(restored.clone())),
        ))
        .child(
            button(id("purge"), label, color).on_click(
                cx.listener(move |launcher, _, _, _| launcher.purge_item(purged.clone())),
            ),
        )
}
