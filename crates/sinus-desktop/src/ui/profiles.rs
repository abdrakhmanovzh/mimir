use gpui::{Context, Div, FocusHandle, FontWeight, Stateful, div, prelude::*, px, rgb};

use super::form::{heading, overlay};
use super::launcher::Launcher;
use super::results::pill;
use super::theme;
use crate::profile::ProfileSummary;

pub struct ProfilePicker {
    pub focus: FocusHandle,
    pub selected: usize,
}

impl ProfilePicker {
    pub fn render(&self, profiles: &[ProfileSummary], active: &str, cx: &Context<Launcher>) -> Div {
        let rows = profiles.iter().enumerate().map(|(index, profile)| {
            let name = profile.name.clone();
            row(index, profile, profile.name == active)
                .when(index == self.selected, |row| row.bg(rgb(theme::SELECTED)))
                .on_click(cx.listener(move |launcher, _, _, cx| {
                    launcher.switch_profile(name.clone(), cx);
                }))
        });
        overlay(
            div()
                .track_focus(&self.focus)
                .child(heading("Switch profile"))
                .child(
                    div()
                        .id("profiles")
                        .flex()
                        .flex_col()
                        .gap_1()
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .children(rows),
                ),
        )
    }
}

fn row(index: usize, profile: &ProfileSummary, is_active: bool) -> Stateful<Div> {
    div()
        .id(index)
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|row| row.bg(rgb(theme::HOVERED)))
        .child(
            div()
                .flex_none()
                .max_w(px(200.))
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(profile.name.clone()),
        )
        .child(pill(theme::TEXT_MUTED, profile.mode))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(rgb(theme::TEXT_FAINT))
                .child(profile.url.clone()),
        )
        .children(is_active.then(|| pill(theme::SUCCESS, "active")))
}
