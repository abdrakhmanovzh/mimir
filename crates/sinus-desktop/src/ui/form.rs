use gpui::{
    App, Div, Entity, Focusable, FontWeight, SharedString, Window, div, prelude::*, px, rgb,
};

use super::text_input::TextInput;
use super::theme;

const PANEL_WIDTH: f32 = 560.;

pub fn field(label: &'static str, input: &Entity<TextInput>, window: &Window, cx: &App) -> Div {
    let is_focused = input.focus_handle(cx).is_focused(window);
    let border = if is_focused {
        theme::ACCENT
    } else {
        theme::BORDER
    };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .child(
            div()
                .text_size(px(11.))
                .text_color(rgb(theme::TEXT_FAINT))
                .child(label),
        )
        .child(
            div()
                .px_3()
                .py_1()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(border))
                .bg(rgb(theme::SURFACE))
                .line_height(px(20.))
                .child(input.clone()),
        )
}

pub fn focus_neighbor(
    inputs: &[&Entity<TextInput>],
    steps: usize,
    window: &mut Window,
    cx: &mut App,
) {
    let focused = inputs
        .iter()
        .position(|input| input.focus_handle(cx).is_focused(window))
        .unwrap_or_default();
    if let Some(next) = inputs.get((focused + steps) % inputs.len().max(1)) {
        window.focus(&next.focus_handle(cx), cx);
    }
}

pub fn heading(title: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .truncate()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title.into())
}

pub fn overlay(panel: Div) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .bg(gpui::black().opacity(0.5))
        .child(
            panel
                .flex()
                .flex_col()
                .gap_3()
                .w(px(PANEL_WIDTH))
                .p_5()
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(theme::BORDER))
                .bg(rgb(theme::BACKGROUND)),
        )
}
