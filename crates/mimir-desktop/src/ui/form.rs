use gpui::{
    App, Context, Div, ElementId, Entity, FocusHandle, Focusable, FontWeight, ScrollHandle,
    SharedString, Stateful, Window, div, prelude::*, px, rgb,
};

use super::launcher::Launcher;
use super::scrollbar;
use super::text_input::TextInput;
use super::theme;

pub const CHOICE_KEY_CONTEXT: &str = "Choice";
const PAGE_WIDTH: f32 = 680.;
const CHOICE_INSET: f32 = 3.;
const CHOICE_HEIGHT: f32 = theme::CONTROL_HEIGHT - 2. * CHOICE_INSET;

pub fn field(
    label: impl Into<SharedString>,
    input: &Entity<TextInput>,
    window: &Window,
    cx: &App,
) -> Div {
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
                .child(label.into()),
        )
        .child(
            div()
                .px_3()
                .py(px(1.))
                .rounded(px(theme::CONTROL_RADIUS))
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

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    color: u32,
) -> Stateful<Div> {
    pressable(id, color).child(label.into())
}

pub fn steady_button(
    id: impl Into<ElementId>,
    label: &'static str,
    labels: &[&'static str],
    color: u32,
) -> Stateful<Div> {
    let reserved = labels
        .iter()
        .map(|label| div().h_0().overflow_hidden().invisible().child(*label));
    pressable(id, color).child(
        div()
            .flex()
            .flex_col()
            .items_center()
            .children(reserved)
            .child(label),
    )
}

fn pressable(id: impl Into<ElementId>, color: u32) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(theme::BUTTON_HEIGHT))
        .px_3()
        .rounded(px(theme::RADIUS))
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(rgb(color))
        .bg(rgb(theme::SURFACE))
        .hover(|button| button.bg(rgb(theme::SELECTED)))
        .active(|button| button.bg(rgb(theme::PRESSED)))
}

pub fn heading(title: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .truncate()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title.into())
}

pub fn page(panel: Div, scroll: &ScrollHandle) -> Div {
    scrollbar::overlay(
        div()
            .id("page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .child(
                div().flex().flex_col().items_center().p_5().child(
                    panel
                        .flex()
                        .flex_col()
                        .gap_4()
                        .w_full()
                        .max_w(px(PAGE_WIDTH)),
                ),
            ),
        scrollbar::vertical("page-scrollbar", scroll),
    )
}

pub fn frame(content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .items_center()
        .p_5()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .max_w(px(PAGE_WIDTH))
                .child(content),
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
    label: impl Into<SharedString>,
    options: [(C, &'static str); N],
    selected: C,
    focus: &FocusHandle,
    on_choose: Choose<C>,
    window: &Window,
    cx: &Context<Launcher>,
) -> Stateful<Div> {
    let label = label.into();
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
        .h(px(CHOICE_HEIGHT))
        .rounded(px(theme::CONTROL_RADIUS - CHOICE_INSET))
        .when(is_selected, |pill| pill.bg(rgb(theme::RAISED)))
        .on_click(cx.listener(move |launcher, _, window, cx| {
            on_choose(launcher, choice, window, cx);
        }))
    });
    div()
        .id(label.clone())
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
                .p(px(CHOICE_INSET - 1.))
                .rounded(px(theme::CONTROL_RADIUS))
                .border_1()
                .border_color(rgb(border))
                .children(pills),
        )
}
