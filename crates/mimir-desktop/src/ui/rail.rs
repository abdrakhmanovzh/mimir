use gpui::{
    AnyElement, AnyView, App, Context, Div, ElementId, FontWeight, Hsla, ScrollHandle,
    SharedString, Stateful, Window, div, prelude::*, px, rgb,
};
use mimir_protocol::SearchFilter;

use super::icons::{self, icon};
use super::launcher::Launcher;
use super::scrollbar;
use super::theme;
use crate::recall::RecallState;
use crate::route::{Route, SettingsSection};
use mimir_cli::filters::{has_any_topic, has_topic};

pub const WIDTH: f32 = 200.;
const ROW_HEIGHT: f32 = 30.;
const ROW_RADIUS: f32 = 6.;
const LEAD_SIZE: f32 = 14.;
const DOT_SIZE: f32 = 8.;
const MAX_TAGS: usize = 16;

pub struct Rail<'a> {
    pub state: &'a RecallState,
    pub route: Route,
    pub query: &'a str,
    pub scroll: &'a ScrollHandle,
}

#[derive(Clone, Copy)]
enum Lead {
    Dot(u32),
    Glyph(&'static str),
}

impl Rail<'_> {
    pub fn render(&self, cx: &Context<Launcher>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .w(px(WIDTH))
            .border_r_1()
            .border_color(Hsla::from(rgb(theme::BORDER)).opacity(0.7))
            .bg(rgb(theme::BACKGROUND))
            .child(scrollbar::overlay(
                div()
                    .id("rail-topics")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.))
                    .px_3()
                    .pt_4()
                    .pb_2()
                    .overflow_y_scroll()
                    .track_scroll(self.scroll)
                    .child(self.render_all(cx))
                    .children(self.render_types(cx))
                    .children(self.render_tags(cx))
                    .children(self.render_collections(cx)),
                scrollbar::vertical("rail-scrollbar", self.scroll),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(2.))
                    .px_3()
                    .pt_2()
                    .pb_3()
                    .children(self.render_destinations(cx)),
            )
    }

    fn is_browsing(&self) -> bool {
        self.route == Route::Browse
    }

    fn render_all(&self, cx: &Context<Launcher>) -> Stateful<Div> {
        let is_active =
            self.is_browsing() && !self.state.has_rail_filter() && !has_any_topic(self.query);
        let total = Some(self.state.facets.total).filter(|total| *total > 0);
        row("all", Lead::Dot(theme::TEXT), "All", total, is_active)
            .on_click(cx.listener(|launcher, _, _, cx| launcher.show_all(cx)))
    }

    fn render_types(&self, cx: &Context<Launcher>) -> Vec<AnyElement> {
        section(
            "Types",
            self.state.facets.kinds.iter().map(|kind| {
                let id = SharedString::from(format!("kind-{}", kind.name));
                let lead = Lead::Glyph(icons::for_kind(&kind.name));
                let label = kind_label(&kind.name);
                let is_active = self.is_browsing()
                    && (self.state.active_kind.as_deref() == Some(kind.name.as_str())
                        || has_topic(self.query, &SearchFilter::Kind(kind.name.clone())));
                let name = kind.name.clone();
                row(id, lead, label, Some(kind.count), is_active)
                    .on_click(cx.listener(move |launcher, _, _, cx| {
                        launcher.show_kind(name.clone(), cx);
                    }))
                    .into_any_element()
            }),
        )
    }

    fn render_tags(&self, cx: &Context<Launcher>) -> Vec<AnyElement> {
        let mut tags: Vec<(String, Option<u64>)> = self
            .state
            .facets
            .tags
            .iter()
            .take(MAX_TAGS)
            .map(|tag| (tag.name.clone(), Some(tag.count)))
            .collect();
        if let Some(active) = &self.state.active_tag
            && !tags
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(active))
        {
            let count = self
                .state
                .facets
                .tags
                .iter()
                .find(|tag| tag.name.eq_ignore_ascii_case(active))
                .map(|tag| tag.count);
            tags.push((active.clone(), count));
        }
        section(
            "Tags",
            tags.into_iter().map(|(name, count)| {
                let id = SharedString::from(format!("tag-{name}"));
                let lead = Lead::Dot(theme::topic_color(&name));
                let is_active = self.is_browsing()
                    && (self
                        .state
                        .active_tag
                        .as_deref()
                        .is_some_and(|active| active.eq_ignore_ascii_case(&name))
                        || has_topic(self.query, &SearchFilter::Tag(name.clone())));
                row(id, lead, name.clone(), count, is_active)
                    .on_click(cx.listener(move |launcher, _, _, cx| {
                        launcher.show_tag(name.clone(), cx);
                    }))
                    .into_any_element()
            }),
        )
    }

    fn render_collections(&self, cx: &Context<Launcher>) -> Vec<AnyElement> {
        section(
            "Collections",
            self.state.collections.iter().map(|collection| {
                let is_active = self.is_browsing()
                    && self.state.active_collection.as_ref() == Some(&collection.id);
                let id = collection.id.clone();
                let lead = Lead::Dot(theme::topic_color(&collection.name));
                row(
                    SharedString::from(format!("collection-{}", collection.id)),
                    lead,
                    collection.name.clone(),
                    None,
                    is_active,
                )
                .on_click(cx.listener(move |launcher, _, _, cx| {
                    launcher.show_collection(id.clone(), cx);
                }))
                .into_any_element()
            }),
        )
    }

    fn render_destinations(&self, cx: &Context<Launcher>) -> [Stateful<Div>; 2] {
        let settings = match self.route {
            Route::Settings(section) => Route::Settings(section),
            _ => Route::Settings(SettingsSection::Classifier),
        };
        let trashed = Some(self.state.facets.trash).filter(|count| *count > 0);
        [
            ("Trash", icons::TRASH, Route::Trash, trashed),
            ("Settings", icons::SETTINGS, settings, None),
        ]
        .map(|(label, path, route, count)| {
            row(label, Lead::Glyph(path), label, count, self.route == route)
                .on_click(cx.listener(move |launcher, _, _, cx| launcher.navigate(route, cx)))
        })
    }
}

fn kind_label(kind: &str) -> SharedString {
    match kind {
        "article" => SharedString::from("Articles"),
        "bookmark" => SharedString::from("Bookmarks"),
        "file" => SharedString::from("Files"),
        "image" => SharedString::from("Images"),
        "note" => SharedString::from("Notes"),
        "reference" => SharedString::from("Reference"),
        "screenshot" => SharedString::from("Screenshots"),
        "snippet" => SharedString::from("Snippets"),
        "unknown" => SharedString::from("Other"),
        other => SharedString::from(other.to_string()),
    }
}

fn section(
    label: &'static str,
    rows: impl ExactSizeIterator<Item = AnyElement>,
) -> Vec<AnyElement> {
    if rows.len() == 0 {
        return Vec::new();
    }
    let heading = div()
        .flex_none()
        .mt_4()
        .px_2()
        .pb_1()
        .text_size(px(11.))
        .text_color(rgb(theme::TEXT_FAINT))
        .child(label)
        .into_any_element();
    std::iter::once(heading).chain(rows).collect()
}

fn row(
    id: impl Into<ElementId>,
    lead: Lead,
    label: impl Into<SharedString>,
    count: Option<u64>,
    is_active: bool,
) -> Stateful<Div> {
    let (ink, faint) = if is_active {
        (theme::TEXT, theme::TEXT_MUTED)
    } else {
        (theme::TEXT_MUTED, theme::TEXT_FAINT)
    };
    let lead = match lead {
        Lead::Dot(color) => div()
            .size(px(DOT_SIZE))
            .rounded(px(2.))
            .bg(rgb(color))
            .into_any_element(),
        Lead::Glyph(path) => icon(path, LEAD_SIZE, ink).into_any_element(),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(px(ROW_HEIGHT))
        .px_2()
        .rounded(px(ROW_RADIUS))
        .cursor_pointer()
        .text_color(rgb(ink))
        .map(|row| {
            if is_active {
                row.bg(rgb(theme::ACTIVE))
            } else {
                row.hover(|row| row.bg(rgb(theme::RAISED)).text_color(rgb(theme::TEXT)))
                    .active(|row| row.bg(rgb(theme::PRESSED)))
            }
        })
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(LEAD_SIZE))
                .child(lead),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(is_active, |label| label.font_weight(FontWeight::MEDIUM))
                .child(label.into()),
        )
        .children(count.map(|count| {
            div()
                .flex_none()
                .text_size(px(12.))
                .font_features(theme::tabular_numbers())
                .text_color(rgb(faint))
                .child(count.to_string())
        }))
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
