use gpui::{
    AnyView, App, Context, Div, ElementId, ScrollHandle, SharedString, Stateful, Window, div,
    prelude::*, px, rgb,
};

use super::icons::{self, icon, mark};
use super::launcher::Launcher;
use super::theme;
use crate::recall::{ConnectionStatus, RecallState};
use crate::route::{Route, SettingsSection};

pub const WIDTH: f32 = 208.;
pub const COMPACT_WIDTH: f32 = 56.;
const KINDS: [(&str, &str); 6] = [
    ("article", "Articles"),
    ("screenshot", "Screenshots"),
    ("image", "Images"),
    ("snippet", "Snippets"),
    ("note", "Notes"),
    ("file", "Files"),
];
const FIRST_COLLECTION: usize = 2;

pub struct Rail<'a> {
    pub state: &'a RecallState,
    pub route: Route,
    pub kind: Option<&'a str>,
    pub is_compact: bool,
    pub scroll: &'a ScrollHandle,
}

impl Rail<'_> {
    pub fn render(&self, cx: &Context<Launcher>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .w(px(if self.is_compact {
                COMPACT_WIDTH
            } else {
                WIDTH
            }))
            .border_r_1()
            .border_color(rgb(theme::BORDER))
            .bg(rgb(theme::BACKGROUND))
            .child(self.render_header(cx))
            .child(
                div()
                    .id("rail-sections")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.))
                    .p_2()
                    .overflow_y_scroll()
                    .track_scroll(self.scroll)
                    .child(self.render_all(cx))
                    .when(!self.state.collections.is_empty(), |sections| {
                        sections
                            .child(self.section("Collections"))
                            .children(self.render_collections(cx))
                    })
                    .child(self.section("Kinds"))
                    .children(self.render_kinds(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(2.))
                    .p_2()
                    .border_t_1()
                    .border_color(rgb(theme::BORDER))
                    .children(self.render_destinations(cx)),
            )
    }

    fn render_header(&self, cx: &Context<Launcher>) -> Stateful<Div> {
        let profile = self.state.profile.clone();
        let header = div()
            .id("active-profile")
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(48.))
            .px_4()
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .cursor_pointer()
            .hover(|header| header.bg(rgb(theme::HOVERED)))
            .on_click(cx.listener(|launcher, _, _, cx| {
                launcher.navigate(Route::Settings(SettingsSection::Profiles), cx);
            }))
            .child(mark(24.));
        let dot = div()
            .flex_none()
            .size(px(6.))
            .rounded_full()
            .bg(rgb(connection_color(&self.state.connection)));
        if self.is_compact {
            return header
                .relative()
                .child(dot.absolute().right(px(10.)).bottom(px(10.)))
                .tooltip(tooltip(profile));
        }
        header.child(div().flex_1().child("Mimir")).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .max_w(px(92.))
                .px_2()
                .py(px(2.))
                .rounded(px(theme::RADIUS))
                .bg(rgb(theme::RAISED))
                .text_size(px(11.))
                .text_color(rgb(theme::TEXT_MUTED))
                .child(dot)
                .child(div().min_w_0().truncate().child(profile)),
        )
    }

    fn render_all(&self, cx: &Context<Launcher>) -> Stateful<Div> {
        let is_active = self.route == Route::Browse
            && self.state.active_collection.is_none()
            && self.kind.is_none();
        self.item("all", Symbol::Icon(icons::ALL), "All", is_active)
            .on_click(cx.listener(|launcher, _, _, cx| launcher.show_all(cx)))
    }

    fn render_collections(&self, cx: &Context<Launcher>) -> impl Iterator<Item = Stateful<Div>> {
        self.state.collections.iter().map(|collection| {
            let is_active = self.route == Route::Browse
                && self.state.active_collection.as_ref() == Some(&collection.id);
            let initial = collection.name.chars().next().unwrap_or('?');
            let symbol = if self.is_compact {
                Symbol::Initial(initial.to_uppercase().to_string())
            } else {
                Symbol::Icon(icons::COLLECTION)
            };
            let id = collection.id.clone();
            self.item(
                SharedString::from(collection.id.clone()),
                symbol,
                collection.name.clone(),
                is_active,
            )
            .on_click(cx.listener(move |launcher, _, _, cx| {
                launcher.show_collection(id.clone(), cx);
            }))
        })
    }

    fn render_kinds(&self, cx: &Context<Launcher>) -> impl Iterator<Item = Stateful<Div>> {
        KINDS.into_iter().map(|(kind, label)| {
            let is_active = self.route == Route::Browse && self.kind == Some(kind);
            self.item(kind, Symbol::Icon(icons::for_kind(kind)), label, is_active)
                .on_click(cx.listener(move |launcher, _, _, cx| launcher.toggle_kind(kind, cx)))
        })
    }

    fn render_destinations(&self, cx: &Context<Launcher>) -> [Stateful<Div>; 3] {
        let settings = match self.route {
            Route::Settings(section) => Route::Settings(section),
            _ => Route::Settings(SettingsSection::Classifier),
        };
        [
            ("Garden", icons::GARDEN, Route::Garden),
            ("Trash", icons::TRASH, Route::Trash),
            ("Settings", icons::SETTINGS, settings),
        ]
        .map(|(label, path, route)| {
            self.item(label, Symbol::Icon(path), label, self.route == route)
                .on_click(cx.listener(move |launcher, _, _, cx| launcher.navigate(route, cx)))
        })
    }

    fn section(&self, label: &'static str) -> Div {
        if self.is_compact {
            return div().flex_none().h(px(1.)).my_2().bg(rgb(theme::BORDER));
        }
        div()
            .flex_none()
            .px_2()
            .pt_4()
            .pb_1()
            .text_size(px(11.))
            .text_color(rgb(theme::TEXT_FAINT))
            .child(label)
    }

    fn item(
        &self,
        id: impl Into<ElementId>,
        symbol: Symbol,
        label: impl Into<SharedString>,
        is_active: bool,
    ) -> Stateful<Div> {
        let label = label.into();
        let (color, hovered) = if is_active {
            (theme::TEXT, theme::SELECTED)
        } else {
            (theme::TEXT_MUTED, theme::HOVERED)
        };
        let item = div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(30.))
            .px_2()
            .rounded(px(theme::RADIUS))
            .cursor_pointer()
            .text_color(rgb(color))
            .when(is_active, |item| item.bg(rgb(theme::SELECTED)))
            .hover(move |item| item.bg(rgb(hovered)))
            .child(match symbol {
                Symbol::Icon(path) => icon(path, 16., color).into_any_element(),
                Symbol::Initial(initial) => initial.into_any_element(),
            });
        if self.is_compact {
            item.justify_center().tooltip(tooltip(label))
        } else {
            item.child(div().flex_1().min_w_0().truncate().child(label))
        }
    }
}

enum Symbol {
    Icon(&'static str),
    Initial(String),
}

pub fn active_index(state: &RecallState) -> usize {
    state
        .collections
        .iter()
        .position(|collection| state.active_collection.as_ref() == Some(&collection.id))
        .map_or(0, |index| index + FIRST_COLLECTION)
}

const fn connection_color(status: &ConnectionStatus) -> u32 {
    match status {
        ConnectionStatus::Connected => theme::TEAL,
        ConnectionStatus::Connecting | ConnectionStatus::Reconnecting => theme::WARNING,
        ConnectionStatus::Error(_) => theme::DANGER,
    }
}

struct Tooltip(SharedString);

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(theme::RADIUS))
            .border_1()
            .border_color(rgb(theme::BORDER))
            .bg(rgb(theme::RAISED))
            .text_size(px(12.))
            .text_color(rgb(theme::TEXT))
            .child(self.0.clone())
    }
}

pub fn tooltip(
    label: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();
    move |_, cx| cx.new(|_| Tooltip(label.clone())).into()
}
