use gpui::{Context, Div, Entity, FontWeight, Stateful, div, prelude::*, px, rgb};

use super::icons::{self, icon};
use super::launcher::Launcher;
use super::rail::tooltip;
use super::results::Zoom;
use super::text_input::TextInput;
use super::theme;
use crate::route::{Route, SettingsSection};

const ZOOM_LABEL_WIDTH: f32 = 44.;
const ZOOM_STEP_WIDTH: f32 = 28.;
const TAB_HEIGHT: f32 = 28.;

pub struct TopBar<'a> {
    pub route: Route,
    pub title: &'static str,
    pub search: Option<&'a Entity<TextInput>>,
    pub zoom: Zoom,
    pub can_capture: bool,
}

impl TopBar<'_> {
    pub fn render(&self, cx: &Context<Launcher>) -> Div {
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(theme::BAR_HEIGHT))
            .px_3()
            .border_b_1()
            .border_color(rgb(theme::BORDER));
        let bar = match (self.search, self.route) {
            (Some(search), _) => bar
                .child(search_box(search))
                .child(zoom_pill(self.zoom, cx)),
            (None, Route::Settings(active)) => bar
                .children(SettingsSection::ALL.map(|section| tab(section, section == active, cx)))
                .child(div().flex_1()),
            (None, _) => bar.child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.title),
            ),
        };
        bar.children(self.can_capture.then(|| {
            icon_button("capture", icons::PLUS)
                .tooltip(tooltip("Capture clipboard"))
                .on_click(cx.listener(|launcher, _, _, _| launcher.request_capture()))
        }))
    }
}

fn control() -> Div {
    div()
        .flex()
        .items_center()
        .h(px(theme::CONTROL_HEIGHT))
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE))
}

fn search_box(search: &Entity<TextInput>) -> Div {
    control()
        .flex_1()
        .min_w_0()
        .gap_2()
        .px_2()
        .child(icon(icons::SEARCH, 14., theme::TEXT_FAINT))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(14.))
                .line_height(px(20.))
                .child(search.clone()),
        )
}

fn zoom_pill(zoom: Zoom, cx: &Context<Launcher>) -> Div {
    let step = |id: &'static str, label: &'static str, target: Option<Zoom>| {
        let color = if target.is_some() {
            theme::TEXT_MUTED
        } else {
            theme::BORDER
        };
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .h_full()
            .w(px(ZOOM_STEP_WIDTH))
            .text_color(rgb(color))
            .when_some(target, |segment, target| {
                segment
                    .cursor_pointer()
                    .hover(|segment| segment.bg(rgb(theme::RAISED)).text_color(rgb(theme::TEXT)))
                    .active(|segment| segment.bg(rgb(theme::PRESSED)))
                    .on_click(cx.listener(move |launcher, _, _, cx| launcher.set_zoom(target, cx)))
            })
            .child(label)
    };
    control()
        .flex_none()
        .overflow_hidden()
        .text_size(px(12.))
        .child(step("zoom-out", "−", zoom.smaller()))
        .child(
            div()
                .id("zoom-reset")
                .flex()
                .items_center()
                .justify_center()
                .h_full()
                .w(px(ZOOM_LABEL_WIDTH))
                .border_l_1()
                .border_r_1()
                .border_color(rgb(theme::BORDER))
                .cursor_pointer()
                .text_color(rgb(theme::TEXT))
                .font_features(theme::tabular_numbers())
                .hover(|segment| segment.bg(rgb(theme::RAISED)))
                .active(|segment| segment.bg(rgb(theme::PRESSED)))
                .on_click(cx.listener(|launcher, _, _, cx| launcher.set_zoom(Zoom::Default, cx)))
                .child(zoom.label()),
        )
        .child(step("zoom-in", "+", zoom.larger()))
}

fn tab(section: SettingsSection, is_active: bool, cx: &Context<Launcher>) -> Stateful<Div> {
    let color = if is_active {
        theme::TEXT
    } else {
        theme::TEXT_MUTED
    };
    div()
        .id(section.label())
        .flex()
        .flex_none()
        .items_center()
        .h(px(TAB_HEIGHT))
        .px_3()
        .rounded(px(theme::RADIUS))
        .cursor_pointer()
        .text_color(rgb(color))
        .when(is_active, |tab| tab.bg(rgb(theme::SELECTED)))
        .hover(|tab| tab.bg(rgb(theme::RAISED)).text_color(rgb(theme::TEXT)))
        .active(|tab| tab.bg(rgb(theme::PRESSED)))
        .on_click(cx.listener(move |launcher, _, _, cx| {
            launcher.navigate(Route::Settings(section), cx);
        }))
        .child(section.label())
}

fn icon_button(id: &'static str, path: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::CONTROL_HEIGHT))
        .rounded(px(theme::CONTROL_RADIUS))
        .cursor_pointer()
        .hover(|button| button.bg(rgb(theme::RAISED)))
        .active(|button| button.bg(rgb(theme::PRESSED)))
        .child(icon(path, 16., theme::TEXT_FAINT))
}
