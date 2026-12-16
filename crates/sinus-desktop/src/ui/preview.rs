use std::collections::VecDeque;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Div, FontWeight, Image, ObjectFit, ScrollHandle, SharedString, StyledImage,
    Window, div, img, prelude::*, px, rgb,
};
use sinus_plugin_rt::{PluginPreview, PreviewBlock, PreviewKeyValue, PreviewTone};
use sinus_protocol::{ItemDetail, ItemSummary};

use super::results::{banner, centered, kind_badge, pill, status_pill, tag_pill};
use super::theme;
use crate::presentation;
use crate::recall::{Loadable, RecallState};

const MAX_DECODED_IMAGES: usize = 8;
const IMAGE_HEIGHT: f32 = 260.;
const KEY_COLUMN_WIDTH: f32 = 140.;

#[derive(Default)]
pub struct RecentImages(VecDeque<Arc<Image>>);

impl RecentImages {
    pub fn retain(&mut self, image: &Arc<Image>, window: &mut Window, cx: &mut App) {
        if self.0.back().is_some_and(|latest| latest.id == image.id) {
            return;
        }
        self.0.retain(|kept| kept.id != image.id);
        self.0.push_back(Arc::clone(image));
        self.shrink_to(MAX_DECODED_IMAGES, window, cx);
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut App) {
        self.shrink_to(0, window, cx);
    }

    fn shrink_to(&mut self, limit: usize, window: &mut Window, cx: &mut App) {
        while self.0.len() > limit
            && let Some(oldest) = self.0.pop_front()
        {
            if let Some(decoded) = Arc::clone(&oldest).get_render_image(window, cx) {
                cx.drop_image(decoded, Some(window));
            }
            oldest.remove_asset(cx);
        }
    }
}

pub fn render(
    state: &RecallState,
    mono: &SharedString,
    scroll: &ScrollHandle,
) -> Option<impl IntoElement + use<>> {
    let item = state.selected_item()?;
    let detail = match &state.detail {
        Loadable::Ready(detail) => Some(detail.as_ref()),
        Loadable::Empty | Loadable::Loading | Loadable::Failed(_) => None,
    };
    let item = detail.map_or(item, |detail| &detail.summary);
    let custom = state.custom_preview.as_deref();
    let title = custom
        .and_then(|custom| presentation::present(custom.preview.title.as_deref()))
        .map_or_else(|| presentation::title(item), presentation::headline);

    let content = div()
        .flex()
        .flex_col()
        .gap_4()
        .p_5()
        .child(header(item, title))
        .children(match &state.detail {
            Loadable::Failed(error) => Some(banner(theme::DANGER, error.clone().into())),
            _ => None,
        })
        .children(
            detail
                .into_iter()
                .flat_map(presentation::enrichment_errors)
                .map(|error| banner(theme::DANGER, error.into())),
        );
    let content = match custom {
        Some(custom) => content.child(plugin_blocks(custom, mono)),
        None => content
            .children(image(&state.preview))
            .children(text_section("Summary", item.resolved_summary.as_deref()))
            .children(text_section("Note", item.user_note.as_deref()))
            .children(detail.and_then(|detail| body(detail, mono))),
    };

    Some(
        div()
            .id("preview")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .child(content),
    )
}

fn plugin_blocks(custom: &PluginPreview, mono: &SharedString) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .child(pill(theme::TEXT_FAINT, custom.plugin_id.clone())),
        )
        .children(
            custom
                .preview
                .blocks
                .iter()
                .map(|block| plugin_block(block, mono)),
        )
}

fn plugin_block(block: &PreviewBlock, mono: &SharedString) -> Div {
    match block {
        PreviewBlock::Heading { text } => div()
            .text_size(px(15.))
            .line_height(px(22.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(text.clone()),
        PreviewBlock::Text { text } => div()
            .line_height(px(20.))
            .text_color(rgb(theme::TEXT_MUTED))
            .child(text.clone()),
        PreviewBlock::Code { language, text } => code_card(mono)
            .children(presentation::present(language.as_deref()).map(|language| {
                div()
                    .pb_1()
                    .text_size(px(11.))
                    .text_color(rgb(theme::TEXT_FAINT))
                    .child(presentation::headline(language))
            }))
            .child(text.clone()),
        PreviewBlock::KeyValue { pairs } => div()
            .flex()
            .flex_col()
            .gap_1()
            .children(pairs.iter().map(key_value_row)),
        PreviewBlock::Badge { label, tone } => div().flex().child(
            pill(tone_color(*tone), label.clone())
                .max_w_full()
                .truncate(),
        ),
        PreviewBlock::Divider => div().h(px(1.)).w_full().bg(rgb(theme::BORDER)),
    }
}

fn key_value_row(pair: &PreviewKeyValue) -> Div {
    div()
        .flex()
        .gap_3()
        .line_height(px(20.))
        .child(
            div()
                .flex_none()
                .w(px(KEY_COLUMN_WIDTH))
                .truncate()
                .text_color(rgb(theme::TEXT_FAINT))
                .child(pair.key.clone()),
        )
        .child(div().flex_1().min_w_0().child(pair.value.clone()))
}

fn tone_color(tone: Option<PreviewTone>) -> u32 {
    match tone.unwrap_or(PreviewTone::Neutral) {
        PreviewTone::Neutral => theme::TEXT_MUTED,
        PreviewTone::Accent => theme::ACCENT,
        PreviewTone::Success => theme::SUCCESS,
        PreviewTone::Warning => theme::WARNING,
        PreviewTone::Danger => theme::DANGER,
    }
}

fn code_card(mono: &SharedString) -> Div {
    div()
        .line_height(px(20.))
        .p_3()
        .rounded(px(8.))
        .bg(rgb(theme::SURFACE))
        .font_family(mono.clone())
        .text_size(px(12.))
        .text_color(rgb(theme::TEXT))
}

fn header(item: &ItemSummary, title: String) -> Div {
    let tags = presentation::tags(item);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_size(px(18.))
                .line_height(px(24.))
                .font_weight(FontWeight::SEMIBOLD)
                .line_clamp(3)
                .child(title),
        )
        .children(item.source_url.clone().map(|url| {
            div()
                .truncate()
                .text_size(px(12.))
                .text_color(rgb(theme::ACCENT))
                .child(url)
        }))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .child(kind_badge(&item.resolved_kind))
                .children(
                    item.resolved_category
                        .clone()
                        .map(|category| pill(theme::TEXT_MUTED, category)),
                )
                .children(status_pill(item.status))
                .children(tags.into_iter().map(tag_pill)),
        )
}

fn image(preview: &Loadable<Arc<Image>>) -> Option<AnyElement> {
    let message = match preview {
        Loadable::Empty => return None,
        Loadable::Ready(image) => return Some(thumbnail(image, IMAGE_HEIGHT).into_any_element()),
        Loadable::Loading => "Loading image...".to_string(),
        Loadable::Failed(error) => format!("Image unavailable: {error}"),
    };
    Some(
        image_frame(IMAGE_HEIGHT)
            .child(centered(message))
            .into_any_element(),
    )
}

pub fn thumbnail(image: &Arc<Image>, height: f32) -> Div {
    image_frame(height).child(
        img(Arc::clone(image))
            .id("preview-image")
            .size_full()
            .object_fit(ObjectFit::Contain)
            .with_loading(|| centered("Loading image...").into_any_element())
            .with_fallback(|| centered("Image could not be decoded").into_any_element()),
    )
}

fn image_frame(height: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .w_full()
        .h(px(height))
        .rounded(px(8.))
        .overflow_hidden()
        .bg(rgb(theme::SURFACE))
}

fn text_section(label: &'static str, text: Option<&str>) -> Option<Div> {
    let text = text.map(str::trim).filter(|text| !text.is_empty())?;
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(theme::TEXT_FAINT))
                    .child(label),
            )
            .child(div().line_height(px(20.)).child(text.to_string())),
    )
}

fn body(detail: &ItemDetail, mono: &SharedString) -> Option<Div> {
    let text = presentation::body(detail)?;
    let is_code = matches!(detail.summary.resolved_kind.as_str(), "snippet" | "code");
    let frame = if is_code {
        code_card(mono)
    } else {
        div()
            .line_height(px(20.))
            .text_color(rgb(theme::TEXT_MUTED))
    };
    Some(frame.child(text))
}
