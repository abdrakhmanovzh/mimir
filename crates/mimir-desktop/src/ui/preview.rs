use std::collections::VecDeque;
use std::sync::Arc;

use gpui::{
    App, Div, FontWeight, Image, ObjectFit, SharedString, StyledImage, Window, div, img,
    prelude::*, px, rgb,
};
use mimir_plugin_rt::{PluginPreview, PreviewBlock, PreviewKeyValue, PreviewTone};
use mimir_protocol::ItemDetail;

use super::canvas::Layout;
use super::results::{centered, pill};
use super::theme;
use crate::presentation;
use crate::recall::Loadable;

const MAX_DECODED_IMAGES: usize = 8;
const IMAGE_HEIGHT: f32 = 420.;
const NARROW_IMAGE_HEIGHT: f32 = 260.;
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

pub fn plugin_blocks(custom: &PluginPreview, mono: &SharedString) -> Div {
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
        .rounded(px(theme::CARD_RADIUS))
        .bg(rgb(theme::SURFACE))
        .font_family(mono.clone())
        .text_size(px(12.))
        .text_color(rgb(theme::TEXT))
}

pub fn image(preview: &Loadable<Arc<Image>>, layout: Layout) -> Option<Div> {
    let height = match layout {
        Layout::Wide | Layout::Medium => IMAGE_HEIGHT,
        Layout::Narrow => NARROW_IMAGE_HEIGHT,
    };
    let message = match preview {
        Loadable::Empty => return None,
        Loadable::Ready(image) => return Some(thumbnail(image, height)),
        Loadable::Loading => "Loading image...".to_string(),
        Loadable::Failed(error) => format!("Image unavailable: {error}"),
    };
    Some(image_frame(height).child(centered(message)))
}

pub fn thumbnail(image: &Arc<Image>, height: f32) -> Div {
    image_frame(height).child(contained(image))
}

pub fn contained(image: &Arc<Image>) -> impl IntoElement + use<> {
    img(Arc::clone(image))
        .id("preview-image")
        .size_full()
        .object_fit(ObjectFit::Contain)
        .with_loading(|| centered("Loading image...").into_any_element())
        .with_fallback(|| centered("Image could not be decoded").into_any_element())
}

fn image_frame(height: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .w_full()
        .h(px(height))
        .rounded(px(theme::CARD_RADIUS))
        .overflow_hidden()
        .bg(rgb(theme::SURFACE))
}

pub fn label_text(label: &'static str) -> Div {
    div()
        .text_size(px(11.))
        .text_color(rgb(theme::TEXT_FAINT))
        .child(label)
}

pub fn text_section(label: &'static str, text: Option<&str>) -> Option<Div> {
    let text = text.map(str::trim).filter(|text| !text.is_empty())?;
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label_text(label))
            .child(div().line_height(px(20.)).child(text.to_string())),
    )
}

pub fn body(detail: &ItemDetail, mono: &SharedString) -> Option<Div> {
    let text = presentation::body(detail)?;
    let is_code = matches!(detail.summary.resolved_kind.as_str(), "snippet" | "code");
    let frame = if is_code {
        code_card(mono)
    } else {
        div()
            .line_height(px(20.))
            .text_color(rgb(theme::TEXT_MUTED))
    };
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label_text("Content"))
            .child(frame.child(text)),
    )
}
