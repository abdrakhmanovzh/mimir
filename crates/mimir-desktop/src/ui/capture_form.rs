use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, Entity, Image, ScrollHandle, Window, div, prelude::*, px, rgb,
};
use mimir_client_sdk::UploadFile;

use super::form::{button, field, frame, heading};
use super::launcher::Launcher;
use super::preview::thumbnail;
use super::results::pill;
use super::scrollbar;
use super::text_input::TextInput;
use super::theme;
use crate::capture::{CaptureDraft, CaptureSeed};
use mimir_cli::capture::{Capture, single_url};
use mimir_cli::presentation;

const CONTENT_ROWS: u8 = 8;
const THUMBNAIL_HEIGHT: f32 = 220.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Editing,
    Saving,
    Saved,
}

pub struct CaptureForm {
    draft: CaptureDraft,
    content: Option<Entity<TextInput>>,
    note: Entity<TextInput>,
    tags: Entity<TextInput>,
    files_scroll: ScrollHandle,
    pub phase: Phase,
    pub hides_window: bool,
}

impl CaptureForm {
    pub fn new(seed: CaptureSeed, hides_window: bool, cx: &mut App) -> Self {
        let CaptureSeed { draft, note, tags } = seed;
        let content = match &draft {
            CaptureDraft::Text(text) => Some(cx.new(|cx| {
                TextInput::multiline("Type or paste a link or a note", text, CONTENT_ROWS, cx)
            })),
            CaptureDraft::Files { .. } => None,
        };
        Self {
            draft,
            content,
            note: cx.new(|cx| TextInput::single_line("Optional note", &note, cx)),
            tags: cx.new(|cx| TextInput::single_line("Optional tags, e.g. rust gpui", &tags, cx)),
            files_scroll: ScrollHandle::new(),
            phase: Phase::Editing,
            hides_window,
        }
    }

    pub fn inputs(&self) -> Vec<&Entity<TextInput>> {
        self.content
            .iter()
            .chain([&self.note, &self.tags])
            .collect()
    }

    pub fn initial_input(&self, cx: &App) -> &Entity<TextInput> {
        self.content
            .as_ref()
            .filter(|content| content.read(cx).is_empty())
            .unwrap_or(&self.note)
    }

    pub const fn preview(&self) -> Option<&Arc<Image>> {
        match &self.draft {
            CaptureDraft::Files { preview, .. } => preview.as_ref(),
            CaptureDraft::Text(_) => None,
        }
    }

    pub fn capture(&self, cx: &App) -> Option<Capture> {
        let draft = self.content.as_ref().map_or_else(
            || self.draft.clone(),
            |content| CaptureDraft::Text(content.read(cx).text().to_string()),
        );
        draft.into_capture(self.note.read(cx).text(), self.tags.read(cx).text())
    }

    pub fn render(&self, window: &Window, cx: &Context<Launcher>) -> Div {
        let (color, label) = match (self.phase, &self.draft, &self.content) {
            (Phase::Saving, ..) => (theme::TEAL, "saving".to_string()),
            (Phase::Saved, ..) => (theme::SUCCESS, "saved".to_string()),
            (Phase::Editing, CaptureDraft::Files { files, .. }, _) => match files.len() {
                1 => (theme::TEXT_MUTED, "1 file".to_string()),
                count => (theme::TEXT_MUTED, format!("{count} files")),
            },
            (Phase::Editing, CaptureDraft::Text(_), content) => {
                let is_link = content
                    .as_ref()
                    .is_some_and(|content| single_url(content.read(cx).text()).is_some());
                let label = if is_link { "link" } else { "text" };
                (theme::TEXT_MUTED, label.to_string())
            }
        };

        let status = div().flex().flex_none().items_center().gap_2();
        frame(
            div()
                .flex()
                .flex_col()
                .size_full()
                .gap_3()
                .child(if self.hides_window {
                    status.child(heading("Capture")).child(pill(color, label))
                } else {
                    status.child(pill(color, label))
                })
                .child(self.render_payload(window, cx))
                .child(field("Note", &self.note, window, cx))
                .child(field("Tags", &self.tags, window, cx))
                .child(Self::render_buttons(cx)),
        )
    }

    fn render_buttons(cx: &Context<Launcher>) -> Div {
        div()
            .flex()
            .flex_none()
            .justify_end()
            .gap_2()
            .child(
                button("cancel-capture", "Cancel", theme::TEXT_MUTED)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.cancel_capture(cx))),
            )
            .child(
                button("save-capture", "Save", theme::ACCENT)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.save_capture(cx))),
            )
    }

    fn render_payload(&self, window: &Window, cx: &App) -> AnyElement {
        let payload = div().flex().flex_col().flex_1().min_h_0().gap_3();
        match (&self.content, &self.draft) {
            (Some(content), _) => payload
                .child(field("Content", content, window, cx))
                .into_any_element(),
            (None, CaptureDraft::Files { files, preview }) => payload
                .children(
                    preview
                        .as_ref()
                        .map(|image| thumbnail(image, THUMBNAIL_HEIGHT)),
                )
                .child(scrollbar::overlay(
                    div()
                        .id("capture-files")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .gap_1()
                        .overflow_y_scroll()
                        .track_scroll(&self.files_scroll)
                        .children(files.iter().map(file_row)),
                    scrollbar::vertical("capture-files-scrollbar", &self.files_scroll),
                ))
                .into_any_element(),
            (None, CaptureDraft::Text(_)) => payload.into_any_element(),
        }
    }
}

fn file_row(file: &UploadFile) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .px_3()
        .py_1()
        .rounded(px(theme::RADIUS))
        .bg(rgb(theme::SURFACE))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(file.filename.clone().unwrap_or_default()),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(rgb(theme::TEXT_FAINT))
                .child(format!(
                    "{} · {}",
                    file.mime_type,
                    presentation::byte_size(file.bytes.len())
                )),
        )
}
