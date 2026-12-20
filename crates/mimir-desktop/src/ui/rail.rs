use gpui::{
    AnyElement, AnyView, App, Context, Div, ElementId, FontWeight, ScrollHandle, SharedString,
    Stateful, Window, div, prelude::*, px, rgb,
};
use mimir_protocol::SearchFilter;

use super::icons::{self, icon, mark};
use super::launcher::Launcher;
use super::theme;
use crate::filters::{active_category, active_kind, active_tag, has_topic};
use crate::recall::RecallState;
use crate::route::{Route, SettingsSection};

pub const WIDTH: f32 = 204.;
const ROW_HEIGHT: f32 = 28.;
const ROW_RADIUS: f32 = 6.;
const ROW_INSET: f32 = 16.;
const LEAD_SIZE: f32 = 14.;
const DOT_SIZE: f32 = 8.;
const MARK_SIZE: f32 = 18.;
const MARK_OVERHANG: f32 = (MARK_SIZE - LEAD_SIZE) / 2.;
const MAX_TAGS: usize = 10;
const KINDS: [(&str, &str); 6] = [
    ("article", "Articles"),
    ("screenshot", "Screenshots"),
    ("image", "Images"),
    ("snippet", "Snippets"),
    ("note", "Notes"),
    ("file", "Files"),
];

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
            .border_color(rgb(theme::BORDER))
            .bg(rgb(theme::BACKGROUND))
            .child(self.render_header(cx))
            .child(
                div()
                    .id("rail-topics")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(1.))
                    .p_2()
                    .overflow_y_scroll()
                    .track_scroll(self.scroll)
                    .child(self.render_all(cx))
                    .children(self.render_categories(cx))
                    .children(self.render_tags(cx))
                    .children(self.render_collections(cx))
                    .children(self.render_kinds(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(1.))
                    .p_2()
                    .border_t_1()
                    .border_color(rgb(theme::BORDER))
                    .children(self.render_destinations(cx)),
            )
    }

    fn render_header(&self, cx: &Context<Launcher>) -> Stateful<Div> {
        div()
            .id("active-profile")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8. - MARK_OVERHANG))
            .h(px(theme::BAR_HEIGHT))
            .pl(px(ROW_INSET - MARK_OVERHANG))
            .pr(px(ROW_INSET))
            .rounded_tl(px(theme::OVERLAY_INNER_RADIUS))
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .cursor_pointer()
            .hover(|header| header.bg(rgb(theme::SURFACE)))
            .active(|header| header.bg(rgb(theme::RAISED)))
            .tooltip(tooltip(self.state.profile.clone()))
            .on_click(cx.listener(|launcher, _, _, cx| {
                launcher.navigate(Route::Settings(SettingsSection::Profiles), cx);
            }))
            .child(mark(MARK_SIZE))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Mimir"),
            )
    }

    fn is_browsing(&self) -> bool {
        self.route == Route::Browse
    }

    fn render_all(&self, cx: &Context<Launcher>) -> Stateful<Div> {
        let has_topic = active_kind(self.query).is_some()
            || active_category(self.query).is_some()
            || active_tag(self.query).is_some();
        let is_active = self.is_browsing() && self.state.active_collection.is_none() && !has_topic;
        let total = Some(self.state.facets.total).filter(|total| *total > 0);
        row("all", Lead::Dot(theme::TEXT), "All", total, is_active)
            .on_click(cx.listener(|launcher, _, _, cx| launcher.show_all(cx)))
    }

    fn topic_row(
        &self,
        id: impl Into<ElementId>,
        lead: Lead,
        label: impl Into<SharedString>,
        count: Option<u64>,
        topic: SearchFilter,
        cx: &Context<Launcher>,
    ) -> AnyElement {
        let is_active = self.is_browsing() && has_topic(self.query, &topic);
        row(id, lead, label, count, is_active)
            .on_click(cx.listener(move |launcher, _, _, cx| launcher.show_topic(&topic, cx)))
            .into_any_element()
    }

    fn render_categories(&self, cx: &Context<Launcher>) -> Vec<AnyElement> {
        let categories = &self.state.facets.categories;
        section(
            "Categories",
            categories.iter().map(|category| {
                let id = SharedString::from(format!("category-{}", category.name));
                let lead = Lead::Dot(theme::topic_color(&category.name));
                let topic = SearchFilter::Category(category.name.clone());
                self.topic_row(
                    id,
                    lead,
                    category.name.clone(),
                    Some(category.count),
                    topic,
                    cx,
                )
            }),
        )
    }

    fn render_tags(&self, cx: &Context<Launcher>) -> Vec<AnyElement> {
        let tags = self.state.facets.tags.iter().take(MAX_TAGS);
        section(
            "Tags",
            tags.map(|tag| {
                let id = SharedString::from(format!("tag-{}", tag.name));
                let lead = Lead::Dot(theme::topic_color(&tag.name));
                let topic = SearchFilter::Tag(tag.name.clone());
                let label = format!("#{}", tag.name);
                self.topic_row(id, lead, label, Some(tag.count), topic, cx)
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

    fn render_kinds(&self, cx: &Context<Launcher>) -> Vec<AnyElement> {
        let counted: Vec<(String, Option<u64>)> = self
            .state
            .facets
            .kinds
            .iter()
            .filter(|kind| kind.count > 0)
            .map(|kind| (kind.name.clone(), Some(kind.count)))
            .collect();
        let kinds = if counted.is_empty() {
            KINDS
                .iter()
                .map(|(kind, _)| ((*kind).to_string(), None))
                .collect()
        } else {
            counted
        };
        section(
            "Kinds",
            kinds.into_iter().map(|(kind, count)| {
                let id = SharedString::from(format!("kind-{kind}"));
                let lead = Lead::Glyph(icons::for_kind(&kind));
                let label = kind_label(&kind);
                let topic = SearchFilter::Kind(kind);
                self.topic_row(id, lead, label, count, topic, cx)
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

fn section(
    label: &'static str,
    rows: impl ExactSizeIterator<Item = AnyElement>,
) -> Vec<AnyElement> {
    if rows.len() == 0 {
        return Vec::new();
    }
    let heading = div()
        .flex_none()
        .mt_2()
        .px_2()
        .pt_3()
        .pb_1()
        .border_t_1()
        .border_color(rgb(theme::BORDER))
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
        (theme::BACKGROUND, theme::BACKGROUND)
    } else {
        (theme::TEXT_MUTED, theme::TEXT_FAINT)
    };
    let lead = match lead {
        Lead::Dot(color) => div()
            .size(px(DOT_SIZE))
            .rounded(px(2.))
            .bg(rgb(if is_active { theme::BACKGROUND } else { color }))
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
                row.bg(rgb(theme::TEXT))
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

fn kind_label(kind: &str) -> String {
    KINDS.iter().find(|(name, _)| *name == kind).map_or_else(
        || {
            let mut chars = kind.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        },
        |(_, label)| (*label).to_string(),
    )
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
