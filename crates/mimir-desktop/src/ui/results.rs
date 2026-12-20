use std::ops::Range;
use std::sync::Arc;

use gpui::{
    Context, Div, FontWeight, Hsla, Image, ObjectFit, SharedString, Stateful, StyledImage,
    UniformListScrollHandle, div, img, prelude::*, px, rgb, uniform_list,
};
use mimir_protocol::{ItemStatus, ItemSummary};

use super::icons::{self, icon};
use super::launcher::Launcher;
use super::theme;
use crate::presentation::{self, Tag};
use crate::recall::{ConnectionStatus, RecallState};

const GAP: f32 = 8.;
const CAPTION_OPACITY: f32 = 0.68;
const PREFETCH_ROWS: usize = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Zoom {
    Compact,
    #[default]
    Default,
    Large,
}

impl Zoom {
    pub const fn columns(self) -> usize {
        match self {
            Self::Compact => 4,
            Self::Default => 3,
            Self::Large => 2,
        }
    }

    const fn card_height(self) -> f32 {
        match self {
            Self::Compact => 136.,
            Self::Default => 176.,
            Self::Large => 220.,
        }
    }

    const fn excerpt_lines(self) -> usize {
        match self {
            Self::Compact => 5,
            Self::Default => 7,
            Self::Large => 10,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Compact => "0.75×",
            Self::Default => "1×",
            Self::Large => "1.5×",
        }
    }

    pub const fn smaller(self) -> Option<Self> {
        match self {
            Self::Compact => None,
            Self::Default => Some(Self::Compact),
            Self::Large => Some(Self::Default),
        }
    }

    pub const fn larger(self) -> Option<Self> {
        match self {
            Self::Compact => Some(Self::Default),
            Self::Default => Some(Self::Large),
            Self::Large => None,
        }
    }
}

pub fn render(
    state: &RecallState,
    zoom: Zoom,
    scroll: &UniformListScrollHandle,
    cx: &Context<Launcher>,
) -> Div {
    let pane = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .children(problem(state).map(|error| {
            div()
                .p_3()
                .pb_0()
                .child(banner(theme::DANGER, error.to_string().into()))
        }));
    if state.items.is_empty() {
        return pane.child(centered(empty_message(state)));
    }

    let items = Arc::clone(&state.items);
    let thumbnails = Arc::clone(&state.thumbnails);
    let selected = state.selected;
    let has_more = state.next_cursor.is_some();
    let columns = zoom.columns();
    let rows = uniform_list(
        "results",
        items.len().div_ceil(columns),
        cx.processor(move |launcher, visible: Range<usize>, window, cx| {
            if has_more && (visible.end + PREFETCH_ROWS) * columns >= items.len() {
                launcher.load_more();
            }
            visible
                .map(|row| {
                    let start = row * columns;
                    let cards = (start..start + columns).map(|index| {
                        let Some(item) = items.get(index) else {
                            return div().flex_1().min_w_0().into_any_element();
                        };
                        let thumbnail = item
                            .preview_blob_id
                            .as_ref()
                            .and_then(|blob_id| thumbnails.get(blob_id));
                        if let Some(image) = thumbnail {
                            launcher.keep_image(image, window, cx);
                        }
                        let card = Card {
                            item,
                            thumbnail,
                            is_selected: selected == Some(index),
                            zoom,
                        };
                        let id = item.id.clone();
                        card.render(index)
                            .on_click(cx.listener(move |launcher, _, _, cx| {
                                launcher.open_item(id.clone(), cx);
                            }))
                            .into_any_element()
                    });
                    div()
                        .flex()
                        .gap(px(GAP))
                        .w_full()
                        .h(px(zoom.card_height() + GAP))
                        .pb(px(GAP))
                        .children(cards)
                })
                .collect::<Vec<_>>()
        }),
    );
    pane.child(
        rows.track_scroll(scroll)
            .flex_1()
            .px_3()
            .pt_2()
            .pb(px(16. - GAP)),
    )
}

struct Card<'a> {
    item: &'a ItemSummary,
    thumbnail: Option<&'a Arc<Image>>,
    is_selected: bool,
    zoom: Zoom,
}

impl Card<'_> {
    fn render(&self, index: usize) -> Stateful<Div> {
        let frame = div()
            .id(index)
            .flex_1()
            .min_w_0()
            .h(px(self.zoom.card_height()))
            .rounded(px(theme::CARD_RADIUS))
            .border_1()
            .overflow_hidden()
            .cursor_pointer();
        match self.thumbnail {
            Some(image) => self.render_image(frame, image),
            None => self.render_text(frame),
        }
    }

    fn render_image(&self, frame: Stateful<Div>, image: &Arc<Image>) -> Stateful<Div> {
        let title = presentation::meaningful_title(self.item);
        let frame = if self.is_selected {
            frame.border_color(rgb(theme::BRONZE))
        } else {
            frame
                .border_color(rgb(theme::SURFACE))
                .hover(|card| card.border_color(rgb(theme::TEXT_FAINT)))
        };
        frame
            .relative()
            .bg(rgb(theme::SURFACE))
            .child(
                img(Arc::clone(image))
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .with_fallback(|| div().into_any_element()),
            )
            .children(title.map(|title| {
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .px_2()
                    .py(px(5.))
                    .bg(gpui::black().opacity(CAPTION_OPACITY))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(rgb(theme::TEXT))
                    .when(self.is_selected, |caption| {
                        caption.font_weight(FontWeight::MEDIUM)
                    })
                    .truncate()
                    .child(presentation::headline(&title))
            }))
            .when(self.is_selected, |card| {
                card.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(theme::CARD_RADIUS - 1.))
                        .border_2()
                        .border_color(rgb(theme::BRONZE)),
                )
            })
    }

    fn render_text(&self, frame: Stateful<Div>) -> Stateful<Div> {
        let (fill, border) = if self.is_selected {
            (theme::ACTIVE, theme::BRONZE)
        } else {
            (theme::RAISED, theme::RAISED)
        };
        frame
            .flex()
            .flex_col()
            .gap(px(6.))
            .p_3()
            .border_color(rgb(border))
            .bg(rgb(fill))
            .when(!self.is_selected, |card| {
                card.hover(|card| card.border_color(rgb(theme::TEXT_FAINT)))
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(
                        icons::for_kind(&self.item.resolved_kind),
                        13.,
                        theme::TEXT_MUTED,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT))
                            .child(presentation::headline(&presentation::title(self.item))),
                    ),
            )
            .child(
                div()
                    .min_h_0()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .line_clamp(self.zoom.excerpt_lines())
                    .text_ellipsis()
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(presentation::excerpt(self.item)),
            )
    }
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
    pill(tag_color(tag), format!("#{}", tag.name))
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
