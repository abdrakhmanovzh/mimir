use gpui::{Context, Div, Entity, FontWeight, Stateful, Window, div, prelude::*, px, rgb};

use super::form::button;
use super::icons::{self, icon};
use super::launcher::Launcher;
use super::rail;
use super::text_input::TextInput;
use super::{inspector, theme};
use crate::recall::RecallState;
use crate::route::{Route, SettingsSection};

const WIDE: f32 = 1280.;
const MEDIUM: f32 = 720.;
const TOP_BAR_HEIGHT: f32 = 48.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Wide,
    Medium,
    Narrow,
}

impl Layout {
    pub fn of(window: &Window) -> Self {
        match f32::from(window.viewport_size().width) {
            width if width >= WIDE => Self::Wide,
            width if width >= MEDIUM => Self::Medium,
            _ => Self::Narrow,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Panes {
    pub layout: Layout,
    pub is_rail_toggled: bool,
    pub is_inspector_open: Option<bool>,
}

impl Panes {
    pub const fn new(layout: Layout) -> Self {
        Self {
            layout,
            is_rail_toggled: false,
            is_inspector_open: None,
        }
    }

    pub const fn is_narrow(self) -> bool {
        matches!(self.layout, Layout::Narrow)
    }

    pub const fn has_compact_rail(self) -> bool {
        matches!(self.layout, Layout::Wide) == self.is_rail_toggled
    }

    pub const fn is_drawer_open(self) -> bool {
        self.is_narrow() && self.is_rail_toggled
    }

    pub fn resize(&mut self, layout: Layout) {
        if self.layout != layout {
            self.layout = layout;
            self.is_rail_toggled = false;
        }
    }

    pub const fn close_drawer(&mut self) {
        self.is_rail_toggled &= !self.is_narrow();
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Density {
    pub max_tags: usize,
    pub shows_domain: bool,
}

impl Density {
    pub fn of(window: &Window, panes: Panes, has_inspector: bool) -> Self {
        let rail = match panes.layout {
            Layout::Narrow => 0.,
            _ if panes.has_compact_rail() => rail::COMPACT_WIDTH,
            _ => rail::WIDTH,
        };
        let docked = if has_inspector && panes.layout == Layout::Wide {
            inspector::WIDTH
        } else {
            0.
        };
        let width = f32::from(window.viewport_size().width) - rail - docked;
        Self {
            max_tags: match width {
                width if width >= 640. => 3,
                width if width >= 440. => 1,
                _ => 0,
            },
            shows_domain: width >= 520.,
        }
    }
}

pub struct TopBar<'a> {
    pub state: &'a RecallState,
    pub route: Route,
    pub title: &'static str,
    pub search: Option<&'a Entity<TextInput>>,
    pub layout: Layout,
    pub can_capture: bool,
    pub is_inspector_open: Option<bool>,
}

impl TopBar<'_> {
    pub fn render(&self, cx: &Context<Launcher>) -> Div {
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(TOP_BAR_HEIGHT))
            .px_3()
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .bg(rgb(theme::SURFACE))
            .child(
                icon_button("toggle-rail", icons::RAIL, false)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.toggle_rail(cx))),
            );
        let bar = match (self.search, self.route) {
            (Some(search), _) => bar
                .children(self.render_scope(cx))
                .child(icon(icons::SEARCH, 14., theme::TEXT_FAINT))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(14.))
                        .line_height(px(22.))
                        .child(search.clone()),
                ),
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
        let color = if self.search.is_some() {
            theme::BRONZE
        } else {
            theme::TEXT_MUTED
        };
        let capture = if self.layout == Layout::Narrow {
            icon_button("capture", icons::PLUS, false)
        } else {
            button("capture", "+ Capture", color)
        };
        bar.children(
            self.can_capture.then(|| {
                capture.on_click(cx.listener(|launcher, _, _, _| launcher.request_capture()))
            }),
        )
        .children(self.is_inspector_open.map(|is_open| {
            icon_button("toggle-inspector", icons::INSPECTOR, is_open).on_click(
                cx.listener(|launcher, _, window, cx| launcher.toggle_inspector(window, cx)),
            )
        }))
    }

    fn render_scope(&self, cx: &Context<Launcher>) -> Option<Div> {
        let active = self.state.active_collection.as_ref()?;
        let mut collections = self.state.collections.iter();
        let collection = collections.find(|collection| collection.id == *active)?;
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .max_w(px(180.))
                .pl_2()
                .pr_1()
                .py(px(2.))
                .rounded(px(theme::RADIUS))
                .bg(rgb(theme::RAISED))
                .text_size(px(12.))
                .child(div().min_w_0().truncate().child(collection.name.clone()))
                .child(
                    close_button("clear-scope")
                        .on_click(cx.listener(|launcher, _, _, _| launcher.leave_collection())),
                ),
        )
    }
}

fn tab(section: SettingsSection, is_active: bool, cx: &Context<Launcher>) -> Stateful<Div> {
    let color = if is_active {
        theme::TEXT
    } else {
        theme::TEXT_MUTED
    };
    div()
        .id(section.label())
        .px_2()
        .py_1()
        .rounded(px(theme::RADIUS))
        .cursor_pointer()
        .text_color(rgb(color))
        .when(is_active, |tab| tab.bg(rgb(theme::SELECTED)))
        .hover(|tab| tab.bg(rgb(theme::RAISED)))
        .on_click(cx.listener(move |launcher, _, _, cx| {
            launcher.navigate(Route::Settings(section), cx);
        }))
        .child(section.label())
}

fn icon_button(id: &'static str, path: &'static str, is_active: bool) -> Stateful<Div> {
    let color = if is_active {
        theme::TEXT
    } else {
        theme::TEXT_FAINT
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(theme::RADIUS))
        .cursor_pointer()
        .hover(|button| button.bg(rgb(theme::RAISED)))
        .child(icon(path, 16., color))
}

pub fn close_button(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .rounded(px(theme::RADIUS))
        .cursor_pointer()
        .hover(|button| button.bg(rgb(theme::BORDER)))
        .child(icon(icons::CLOSE, 12., theme::TEXT_MUTED))
}
