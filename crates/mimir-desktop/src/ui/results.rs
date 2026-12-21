use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Context, Div, FontWeight, Hsla, Image, ObjectFit, ScrollHandle, SharedString, Stateful,
    StyledImage, div, img, point, prelude::*, px, rgb,
};
use mimir_protocol::{ItemStatus, ItemSummary};

use super::form::button;
use super::icons::{self, icon};
use super::launcher::Launcher;
use super::masonry::{self, CardKind};
use super::scrollbar;
use super::theme;
use crate::recall::{ConnectionStatus, RecallState};
use mimir_cli::presentation::{self, Tag};

const CARD_RADIUS: f32 = 8.;
const GLYPH_SIZE: f32 = 14.;
const MAX_TAGS: usize = 3;
const RENDER_MARGIN: f32 = 480.;
const LOAD_AHEAD: f32 = 720.;
const FALLBACK_VIEWPORT: f32 = 720.;

#[derive(Default)]
pub struct Wall {
    source: Option<Arc<Vec<ItemSummary>>>,
    col_width: f32,
    columns: Vec<Vec<usize>>,
    tops: Vec<f32>,
    heights: Vec<f32>,
    content_height: f32,
    shown: Vec<bool>,
}

impl Wall {
    pub fn measure(&mut self, items: &Arc<Vec<ItemSummary>>, scroll: &ScrollHandle) -> bool {
        let viewport = scroll.bounds();
        let col_width = masonry::column_width(viewport.size.width.as_f32());
        let is_current = self
            .source
            .as_ref()
            .is_some_and(|source| Arc::ptr_eq(source, items))
            && (self.col_width - col_width).abs() < 0.5;
        if !is_current {
            self.pack(items, col_width);
        }
        let view_height = match viewport.size.height.as_f32() {
            height if height > 0. => height,
            _ => FALLBACK_VIEWPORT,
        };
        let scroll_top = -scroll.offset().y.as_f32();
        let (low, high) = (
            scroll_top - RENDER_MARGIN,
            scroll_top + view_height + RENDER_MARGIN,
        );
        self.shown = self
            .tops
            .iter()
            .zip(&self.heights)
            .map(|(top, height)| {
                let top = masonry::PADDING + top;
                top + height >= low && top <= high
            })
            .collect();
        self.content_height + masonry::PADDING * 2. - (scroll_top + view_height) < LOAD_AHEAD
    }

    fn pack(&mut self, items: &Arc<Vec<ItemSummary>>, col_width: f32) {
        self.columns = masonry::pack_columns(items, masonry::COLUMNS, col_width, masonry::GAP);
        self.heights = items
            .iter()
            .map(|item| masonry::estimate_height(item, col_width))
            .collect();
        self.tops = vec![0.; items.len()];
        self.content_height = 0.;
        for column in &self.columns {
            let mut y = 0.;
            for &index in column {
                if let (Some(top), Some(height)) =
                    (self.tops.get_mut(index), self.heights.get(index))
                {
                    *top = y;
                    y += height + masonry::GAP;
                }
            }
            self.content_height = self.content_height.max(y - masonry::GAP);
        }
        self.col_width = col_width;
        self.source = Some(Arc::clone(items));
    }

    pub fn shown_images<'a>(
        &'a self,
        state: &'a RecallState,
    ) -> impl Iterator<Item = &'a Arc<Image>> {
        state
            .items
            .iter()
            .zip(&self.shown)
            .filter(|(_, is_shown)| **is_shown)
            .filter_map(|(item, _)| state.thumbnail(item))
    }

    pub fn neighbor(&self, current: usize, direction: masonry::Direction) -> Option<usize> {
        masonry::neighbor(&self.columns, &self.tops, &self.heights, current, direction)
    }

    fn is_shown(&self, index: usize) -> bool {
        self.shown.get(index).copied().unwrap_or(true)
    }
}

pub struct Canvas<'a> {
    pub state: &'a RecallState,
    pub wall: &'a Wall,
    pub scroll: &'a ScrollHandle,
    pub reveal: &'a Rc<Cell<bool>>,
    pub mono: &'a SharedString,
}

impl Canvas<'_> {
    pub fn render(&self, cx: &Context<Launcher>) -> Div {
        let state = self.state;
        let pane = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(problem(state).map(|error| {
                div()
                    .px_4()
                    .pt_3()
                    .child(banner(theme::DANGER, error.to_string().into()))
            }));
        if state.items.is_empty() {
            return pane.child(centered(empty_message(state)));
        }
        let is_packed = self
            .wall
            .source
            .as_ref()
            .is_some_and(|source| Arc::ptr_eq(source, &state.items));
        let columns = if is_packed {
            self.wall.columns.clone()
        } else {
            masonry::pack_columns(
                &state.items,
                masonry::COLUMNS,
                masonry::column_width(self.scroll.bounds().size.width.as_f32()),
                masonry::GAP,
            )
        };
        let col_width = if is_packed {
            self.wall.col_width
        } else {
            masonry::column_width(self.scroll.bounds().size.width.as_f32())
        };
        let wall = div().flex().items_start().gap(px(masonry::GAP)).children(
            columns
                .into_iter()
                .map(|column| self.render_column(&column, col_width, cx)),
        );
        let viewport = div()
            .id("results")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(self.scroll)
            .p(px(masonry::PADDING))
            .child(wall)
            .children(state.next_cursor.is_some().then(|| {
                div().flex().justify_center().pt_4().pb_2().child(
                    button("load-more", "Load more", theme::TEXT_MUTED)
                        .px_3()
                        .on_click(cx.listener(|launcher, _, _, _| launcher.load_more())),
                )
            }));
        pane.child(scrollbar::overlay(
            viewport,
            scrollbar::vertical("results-scrollbar", self.scroll),
        ))
    }

    fn render_column(&self, column: &[usize], col_width: f32, cx: &Context<Launcher>) -> Div {
        let state = self.state;
        let selected_slot = state
            .selected
            .and_then(|selected| column.iter().position(|index| *index == selected));
        let cards = column.iter().filter_map(|&index| {
            let item = state.items.get(index)?;
            let card = Card {
                item,
                kind: CardKind::of(item),
                thumbnail: self
                    .wall
                    .is_shown(index)
                    .then(|| state.thumbnail(item))
                    .flatten(),
                is_selected: state.selected == Some(index),
                col_width,
                mono: self.mono,
            };
            let id = item.id.clone();
            Some(
                card.render(index)
                    .on_click(cx.listener(move |launcher, _, _, cx| {
                        launcher.open_card(id.clone(), cx);
                    })),
            )
        });
        let column_div = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(masonry::GAP))
            .children(cards);
        match selected_slot {
            Some(slot) => {
                let (reveal, scroll) = (Rc::clone(self.reveal), self.scroll.clone());
                column_div.on_children_prepainted(move |bounds, window, _| {
                    if !reveal.get() {
                        return;
                    }
                    reveal.set(false);
                    let Some(card) = bounds.get(slot) else {
                        return;
                    };
                    let viewport = scroll.bounds();
                    let inset = px(masonry::PADDING);
                    let above = card.top() - (viewport.top() + inset);
                    let below = card.bottom() - (viewport.bottom() - inset);
                    let shift = if above < px(0.) {
                        -above
                    } else if below > px(0.) {
                        -below.min(above)
                    } else {
                        return;
                    };
                    let offset = scroll.offset();
                    let floor = -scroll.max_offset().y;
                    let target = point(offset.x, (offset.y + shift).clamp(floor, px(0.)));
                    let scroll = scroll.clone();
                    window.on_next_frame(move |window, _| {
                        scroll.set_offset(target);
                        window.refresh();
                    });
                })
            }
            None => column_div,
        }
    }
}

struct Card<'a> {
    item: &'a ItemSummary,
    kind: CardKind,
    thumbnail: Option<&'a Arc<Image>>,
    is_selected: bool,
    col_width: f32,
    mono: &'a SharedString,
}

impl Card<'_> {
    fn render(&self, index: usize) -> Stateful<Div> {
        let shell = div()
            .id(index)
            .group("card")
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .rounded(px(CARD_RADIUS))
            .overflow_hidden()
            .cursor_pointer();
        let shell = match self.kind {
            CardKind::Image => shell.child(self.render_image(true)),
            CardKind::Cover => shell
                .child(self.render_image(false))
                .child(self.render_cover_footer()),
            CardKind::Note => shell.child(self.render_note()),
            CardKind::Snippet => shell.child(self.render_snippet()),
            CardKind::Link => shell.child(self.render_link()),
            CardKind::File => shell.child(self.render_file()),
        };
        shell.child(self.render_ring())
    }

    fn render_ring(&self) -> Div {
        let ring = div().absolute().inset_0().rounded(px(CARD_RADIUS));
        if self.is_selected {
            ring.border_2().border_color(rgb(theme::BRONZE)).child(
                div()
                    .size_full()
                    .rounded(px(CARD_RADIUS - 2.))
                    .border_2()
                    .border_color(rgb(theme::BACKGROUND)),
            )
        } else {
            ring.border_1()
                .border_color(gpui::transparent_black())
                .group_hover("card", |ring| {
                    ring.border_color(Hsla::from(rgb(theme::TEXT_FAINT)).opacity(0.45))
                })
        }
    }

    fn render_image(&self, is_full_bleed: bool) -> Div {
        let height =
            masonry::card_image_height(self.item, self.kind, self.col_width).unwrap_or_default();
        let radius = px(CARD_RADIUS);
        let frame = div()
            .flex_none()
            .w_full()
            .h(px(height))
            .bg(rgb(theme::SURFACE));
        let frame = if is_full_bleed {
            frame.rounded(radius)
        } else {
            frame.rounded_t(radius)
        };
        frame.children(self.thumbnail.map(|image| {
            let picture = img(Arc::clone(image))
                .size_full()
                .object_fit(ObjectFit::Cover)
                .with_fallback(|| div().into_any_element());
            if is_full_bleed {
                picture.rounded(radius)
            } else {
                picture.rounded_t(radius)
            }
        }))
    }

    fn render_cover_footer(&self) -> Div {
        let tags = presentation::tags(self.item);
        let origin =
            presentation::domain(self.item).unwrap_or_else(|| self.item.resolved_kind.clone());
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px_3()
            .py(px(10.))
            .rounded_b(px(CARD_RADIUS))
            .bg(rgb(theme::RAISED))
            .child(title_text(&presentation::title(self.item)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(meta_text(origin).flex_1().min_w_0().truncate())
                    .children(status_pill(self.item.status)),
            )
            .children(tag_row(&tags))
    }

    fn render_note(&self) -> Div {
        let title = masonry::note_title(self.item);
        let body = div()
            .text_size(px(13.))
            .line_clamp(masonry::BODY_LINES)
            .text_ellipsis()
            .child(masonry::note_body(self.item));
        let body = match title {
            Some(_) => body.line_height(px(19.)).text_color(rgb(theme::TEXT_MUTED)),
            None => body.line_height(px(20.)).text_color(rgb(theme::TEXT)),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p_3()
            .rounded(px(CARD_RADIUS))
            .bg(rgb(theme::RAISED))
            .children(title.map(title_text))
            .child(body)
            .children(self.render_footer())
    }

    fn render_snippet(&self) -> Div {
        let body = masonry::note_body(self.item);
        let title = masonry::snippet_title(self.item, &body);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p_3()
            .rounded(px(CARD_RADIUS))
            .border_1()
            .border_color(rgb(theme::BORDER))
            .bg(rgb(theme::SURFACE))
            .children(title.as_deref().map(title_text))
            .child(
                div()
                    .font_family(self.mono.clone())
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(rgb(theme::TEXT))
                    .line_clamp(masonry::BODY_LINES)
                    .text_ellipsis()
                    .child(body),
            )
            .children(self.render_footer())
    }

    fn render_link(&self) -> Div {
        let tags = presentation::tags(self.item);
        let origin = presentation::domain(self.item).unwrap_or_else(|| "link".to_string());
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .p_3()
            .rounded(px(CARD_RADIUS))
            .bg(rgb(theme::RAISED))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(18.))
                            .child(self.glyph()),
                    )
                    .child(
                        title_text(&presentation::title(self.item))
                            .flex_1()
                            .min_w_0(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(18.))
                    .child(meta_text(origin).flex_1().min_w_0().truncate())
                    .children(status_pill(self.item.status)),
            )
            .children(masonry::link_summary(self.item).map(|summary| {
                div()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .line_clamp(masonry::SUMMARY_LINES)
                    .text_ellipsis()
                    .child(summary)
            }))
            .children(tag_row(&tags))
    }

    fn render_file(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .p_3()
            .rounded(px(CARD_RADIUS))
            .bg(rgb(theme::RAISED))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(18.))
                    .child(self.glyph())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT))
                            .child(presentation::headline(&presentation::title(self.item))),
                    ),
            )
            .children(self.render_footer())
    }

    fn render_footer(&self) -> Option<Div> {
        let status = status_pill(self.item.status);
        let tags = presentation::tags(self.item);
        if status.is_none() && tags.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(18.))
                .overflow_hidden()
                .children(status)
                .children(tags.into_iter().take(MAX_TAGS).map(tag_pill)),
        )
    }

    fn glyph(&self) -> gpui::Svg {
        icon(
            icons::for_kind(&self.item.resolved_kind),
            GLYPH_SIZE,
            theme::TEXT_MUTED,
        )
    }
}

fn title_text(text: &str) -> Div {
    div()
        .text_size(px(13.))
        .line_height(px(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::TEXT))
        .line_clamp(masonry::TITLE_LINES)
        .text_ellipsis()
        .child(presentation::headline(text))
}

fn meta_text(text: String) -> Div {
    div()
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(rgb(theme::TEXT_FAINT))
        .font_features(theme::tabular_numbers())
        .child(text)
}

fn tag_row(tags: &[Tag<'_>]) -> Option<Div> {
    (!tags.is_empty()).then(|| {
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(18.))
            .overflow_hidden()
            .children(tags.iter().take(MAX_TAGS).copied().map(tag_pill))
    })
}

fn problem(state: &RecallState) -> Option<&str> {
    let startup_error = match &state.connection {
        ConnectionStatus::Error(message) if state.results_query.is_none() => Some(message),
        _ => None,
    };
    startup_error
        .or(state.search_error.as_ref())
        .map(String::as_str)
}

fn empty_message(state: &RecallState) -> &'static str {
    match state.results_query.as_deref().map(str::trim) {
        None if problem(state).is_some() => "",
        None => "Loading your vault...",
        Some("") if state.results_kind.is_some() || state.results_tag.is_some() => {
            "No matching items"
        }
        Some("") if state.results_collection.is_some() => "This collection is empty",
        Some("") => "Your vault is empty",
        Some(_) => "No matching items",
    }
}

pub fn centered(message: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .p_6()
        .text_color(rgb(theme::TEXT_FAINT))
        .child(message.into())
}

pub fn status_pill(status: ItemStatus) -> Option<Div> {
    let color = if status == ItemStatus::Failed {
        theme::DANGER
    } else {
        theme::WARNING
    };
    presentation::status_label(status).map(|label| pill(color, label))
}

pub fn tag_pill(tag: Tag<'_>) -> Div {
    pill(tag_color(tag), tag.name.to_string())
        .max_w(px(96.))
        .truncate()
}

pub const fn tag_color(tag: Tag<'_>) -> u32 {
    if tag.is_auto {
        theme::TEAL
    } else {
        theme::BRONZE
    }
}

pub fn pill(color: u32, label: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(theme::RADIUS))
        .bg(Hsla::from(rgb(color)).opacity(0.14))
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(rgb(color))
        .child(label.into())
}

pub fn banner(color: u32, message: SharedString) -> Div {
    let color = Hsla::from(rgb(color));
    div()
        .px_3()
        .py_2()
        .rounded(px(theme::RADIUS))
        .border_1()
        .border_color(color.opacity(0.35))
        .bg(color.opacity(0.1))
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(color)
        .child(message)
}
