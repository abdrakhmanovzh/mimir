use gpui::{Context, Div, Entity, FontWeight, Stateful, div, prelude::*, px, rgb};

use super::icons::{self, icon};
use super::launcher::Launcher;
use super::text_input::TextInput;
use super::theme;
use crate::route::{Route, SettingsSection};

const TAB_HEIGHT: f32 = 28.;

pub struct TopBar<'a> {
    pub route: Route,
    pub title: &'static str,
    pub search: Option<&'a Entity<TextInput>>,
}

impl TopBar<'_> {
    pub fn render(&self, cx: &Context<Launcher>) -> Div {
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .pt_4()
            .pb_2();
        match (self.search, self.route) {
            (Some(search), _) => bar.child(search_box(search)),
            (None, Route::Settings(active)) => bar
                .children(SettingsSection::ALL.map(|section| tab(section, section == active, cx)))
                .child(div().flex_1()),
            (None, _) => bar.child(
                div()
                    .flex_1()
                    .h(px(theme::CONTROL_HEIGHT))
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.title),
            ),
        }
    }
}

fn search_box(search: &Entity<TextInput>) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .h(px(theme::CONTROL_HEIGHT))
        .px_2()
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE))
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
