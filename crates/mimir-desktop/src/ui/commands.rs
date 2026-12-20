use std::ops::Range;
use std::sync::Arc;

use gpui::{
    Context, Div, FontWeight, UniformListScrollHandle, div, prelude::*, px, rgb, uniform_list,
};

use super::launcher::Launcher;
use super::results::{centered, pill};
use super::scrollbar;
use super::theme;
use crate::palette::{PaletteEntry, PaletteState};

const ROW_HEIGHT: f32 = 40.;

pub fn render(
    palette: &PaletteState,
    scroll: &UniformListScrollHandle,
    cx: &Context<Launcher>,
) -> Div {
    let pane = div().flex().flex_col().flex_1().min_w_0().h_full();
    if palette.entries.is_empty() {
        return pane.child(centered(if palette.is_loading {
            "Loading commands..."
        } else {
            "No matching commands"
        }));
    }

    let entries = Arc::clone(&palette.entries);
    let selected = palette.selected;
    let launcher = cx.weak_entity();
    let rows = uniform_list(
        "commands",
        entries.len(),
        move |visible: Range<usize>, _, _| {
            visible
                .filter_map(|index| entries.get(index).map(|entry| (index, entry)))
                .map(|(index, entry)| {
                    let launcher = launcher.clone();
                    let id = entry.id.clone();
                    row(entry, selected == index)
                        .id(index)
                        .on_click(move |_, _, cx| {
                            let clicked = launcher.update(cx, |launcher, cx| {
                                launcher.click_command(id.clone(), cx);
                            });
                            if clicked.is_err() {
                                tracing::debug!("launcher closed before the command was clicked");
                            }
                        })
                })
                .collect::<Vec<_>>()
        },
    );
    pane.child(scrollbar::overlay(
        rows.track_scroll(scroll).flex_1().py_2(),
        scrollbar::for_list("commands-scrollbar", scroll),
    ))
}

fn row(entry: &PaletteEntry, is_selected: bool) -> Div {
    let hovered = if is_selected {
        theme::SELECTED
    } else {
        theme::HOVERED
    };
    div().h(px(ROW_HEIGHT)).w_full().px_3().child(
        div()
            .size_full()
            .flex()
            .items_center()
            .gap_3()
            .px_2()
            .rounded(px(theme::RADIUS))
            .cursor_pointer()
            .when(is_selected, |row| row.bg(rgb(theme::SELECTED)))
            .hover(move |row| row.bg(rgb(hovered)))
            .child(
                div()
                    .flex_none()
                    .max_w(px(440.))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(entry.title.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(rgb(theme::TEXT_FAINT))
                    .children(entry.subtitle.clone()),
            )
            .children(
                entry
                    .plugin_id
                    .clone()
                    .map(|plugin| pill(theme::TEXT_MUTED, plugin)),
            ),
    )
}
