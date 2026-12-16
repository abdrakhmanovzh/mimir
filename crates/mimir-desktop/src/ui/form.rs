use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, SharedString, Stateful, Window,
    div, prelude::*, px, rgb,
};

use super::launcher::Launcher;
use super::text_input::TextInput;
use super::theme;

pub const CHOICE_KEY_CONTEXT: &str = "Choice";
const PANEL_WIDTH: f32 = 560.;
const WIDE_PANEL_WIDTH: f32 = 700.;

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

pub fn focus_neighbor(targets: &[FocusHandle], steps: usize, window: &mut Window, cx: &mut App) {
    let focused = targets
        .iter()
        .position(|target| target.is_focused(window))
        .unwrap_or_default();
    if let Some(next) = targets.get((focused + steps) % targets.len().max(1)) {
        window.focus(next, cx);
    }
}

pub fn button(id: &'static str, label: impl Into<SharedString>, color: u32) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px_3()
        .py(px(4.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(rgb(color))
        .bg(rgb(theme::SURFACE))
        .hover(|button| button.bg(rgb(theme::SELECTED)))
        .child(label.into())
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
    sized_overlay(panel, PANEL_WIDTH)
}

pub fn wide_overlay(panel: Div) -> Div {
    sized_overlay(panel, WIDE_PANEL_WIDTH)
}

fn sized_overlay(panel: Div, width: f32) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p_5()
        .occlude()
        .bg(gpui::black().opacity(0.5))
        .child(
            panel
                .id("overlay-panel")
                .flex()
                .flex_col()
                .gap_3()
                .w(px(width))
                .max_h_full()
                .overflow_y_scroll()
                .p_5()
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(theme::BORDER))
                .bg(rgb(theme::BACKGROUND)),
        )
}

pub fn neighbor<T: Copy + PartialEq>(options: &[(T, &str)], current: T, is_forward: bool) -> T {
    let position = options
        .iter()
        .position(|(option, _)| *option == current)
        .unwrap_or_default();
    let steps = if is_forward { 1 } else { options.len() - 1 };
    options
        .get((position + steps) % options.len())
        .map_or(current, |(option, _)| *option)
}

pub type Choose<C> = fn(&mut Launcher, C, &mut Window, &mut Context<Launcher>);

pub fn choices<C: Copy + PartialEq + 'static, const N: usize>(
    label: &'static str,
    options: [(C, &'static str); N],
    selected: C,
    focus: &FocusHandle,
    on_choose: Choose<C>,
    window: &Window,
    cx: &Context<Launcher>,
) -> Stateful<Div> {
    let border = if focus.is_focused(window) {
        theme::ACCENT
    } else {
        theme::BORDER
    };
    let pills = options.into_iter().map(|(choice, label)| {
        let is_selected = choice == selected;
        button(
            label,
            label,
            if is_selected {
                theme::TEXT
            } else {
                theme::TEXT_MUTED
            },
        )
        .when(is_selected, |pill| pill.bg(rgb(theme::BORDER)))
        .on_click(cx.listener(move |launcher, _, window, cx| {
            on_choose(launcher, choice, window, cx);
        }))
    });
    div()
        .id(label)
        .key_context(CHOICE_KEY_CONTEXT)
        .track_focus(focus)
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .child(
            div()
                .w(px(76.))
                .flex_none()
                .text_size(px(11.))
                .text_color(rgb(theme::TEXT_FAINT))
                .child(label),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .p(px(2.))
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(border))
                .children(pills),
        )
}
