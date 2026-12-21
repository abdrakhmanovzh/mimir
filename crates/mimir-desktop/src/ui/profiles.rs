use gpui::{
    App, Context, Div, FocusHandle, FontWeight, ScrollHandle, Stateful, div, prelude::*, px, rgb,
};

use super::form::{button, frame, steady_button};
use super::launcher::Launcher;
use super::results::pill;
use super::scrollbar;
use super::theme;
use mimir_cli::profile::ProfileSummary;

pub const PICKER_KEY_CONTEXT: &str = "ProfilePicker";

pub struct ProfilePicker {
    pub focus: FocusHandle,
    scroll: ScrollHandle,
    selected: usize,
    pub pending_delete: Option<String>,
}

impl ProfilePicker {
    pub fn new(selected: usize, cx: &App) -> Self {
        let mut picker = Self {
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            selected: 0,
            pending_delete: None,
        };
        picker.select(selected);
        picker
    }

    pub const fn selected(&self) -> usize {
        self.selected
    }

    pub fn select(&mut self, index: usize) {
        self.selected = index;
        self.pending_delete = None;
        self.scroll.scroll_to_item(index);
    }

    pub fn keep_selection(&mut self, previous: &[ProfileSummary], current: &[ProfileSummary]) {
        let position = |name: &str| current.iter().position(|profile| profile.name == name);
        self.selected = previous
            .get(self.selected)
            .and_then(|selected| position(&selected.name))
            .unwrap_or_else(|| self.selected.min(current.len().saturating_sub(1)));
        self.pending_delete
            .take_if(|pending| position(pending).is_none());
    }

    pub fn render(&self, profiles: &[ProfileSummary], active: &str, cx: &Context<Launcher>) -> Div {
        let rows = profiles.iter().enumerate().map(|(index, profile)| {
            let is_pending = self.pending_delete.as_ref() == Some(&profile.name);
            row(index, profile, profile.name == active, is_pending, cx).when(
                index == self.selected,
                |row| {
                    row.bg(rgb(theme::SELECTED))
                        .hover(|row| row.bg(rgb(theme::SELECTED)))
                },
            )
        });
        frame(
            div()
                .flex()
                .flex_col()
                .size_full()
                .gap_3()
                .key_context(PICKER_KEY_CONTEXT)
                .track_focus(&self.focus)
                .child(
                    div().flex().flex_none().justify_end().child(
                        button("new-profile", "+ New", theme::ACCENT)
                            .on_click(cx.listener(|launcher, _, _, cx| launcher.add_profile(cx))),
                    ),
                )
                .child(scrollbar::overlay(
                    div()
                        .id("profiles")
                        .flex()
                        .flex_col()
                        .gap_1()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .children(rows),
                    scrollbar::vertical("profiles-scrollbar", &self.scroll),
                )),
        )
    }
}

fn row(
    index: usize,
    profile: &ProfileSummary,
    is_active: bool,
    is_pending: bool,
    cx: &Context<Launcher>,
) -> Stateful<Div> {
    let switched = profile.name.clone();
    let edited = profile.name.clone();
    let deleted = profile.name.clone();
    div()
        .id(index)
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .rounded(px(theme::RADIUS))
        .cursor_pointer()
        .hover(|row| row.bg(rgb(theme::HOVERED)))
        .active(|row| row.bg(rgb(theme::PRESSED)))
        .on_click(cx.listener(move |launcher, _, _, cx| {
            launcher.switch_profile(switched.clone(), cx);
        }))
        .map(|row| {
            if is_pending {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(theme::DANGER))
                        .child(format!("Delete {}?", profile.name)),
                )
            } else {
                describe(row, profile, is_active)
            }
        })
        .child(
            div()
                .flex()
                .flex_none()
                .gap_1()
                .child(
                    button("edit", "Edit", theme::TEXT_MUTED).on_click(cx.listener(
                        move |launcher, _, _, cx| {
                            cx.stop_propagation();
                            launcher.edit_profile(&edited, cx);
                        },
                    )),
                )
                .child(
                    steady_button(
                        "delete",
                        if is_pending { "Confirm" } else { "Delete" },
                        &["Delete", "Confirm"],
                        theme::DANGER,
                    )
                    .on_click(cx.listener(move |launcher, _, _, cx| {
                        cx.stop_propagation();
                        launcher.delete_profile(deleted.clone(), cx);
                    })),
                ),
        )
}

fn describe(row: Stateful<Div>, profile: &ProfileSummary, is_active: bool) -> Stateful<Div> {
    row.child(
        div()
            .flex_none()
            .max_w(px(160.))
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
            .child(format!("{} · {}", profile.url, profile.auth)),
    )
    .children(is_active.then(|| pill(theme::SUCCESS, "active")))
}
