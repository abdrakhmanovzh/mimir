use chrono::Utc;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, Hsla, ScrollHandle,
    SharedString, Stateful, Window, div, point, prelude::*, px, rgb,
};
use mimir_protocol::{BlobSummary, ItemDetail, ItemSummary, SearchFilter, UpdateItemRequest};

use super::form::{button, steady_button};
use super::launcher::Launcher;
use super::preview::{body, contained, image, label_text, plugin_blocks, text_section};
use super::rail::tooltip;
use super::results::{banner, pill, status_pill, tag_color};
use super::text_input::TextInput;
use super::theme;
use crate::edit::{Details, add_tags, preview_tags, remove_tag};
use crate::files::{attached, file_name};
use crate::presentation::{self, Tag, headline, present};
use crate::recall::{Loadable, RecallCommand, RecallState};

const GUTTER: f32 = 24.;
const TITLE_ROWS: u8 = 4;
const NOTE_ROWS: u8 = 1;
const MAX_NOTE_ROWS: u8 = 24;
const META_LINE_HEIGHT: f32 = 18.;
const TAG_HEIGHT: f32 = 24.;
const TAG_INPUT_WIDTH: f32 = 110.;

pub type ItemUpdate = (String, UpdateItemRequest);

pub struct Inspector {
    pub title: Entity<TextInput>,
    pub note: Entity<TextInput>,
    pub tag: Entity<TextInput>,
    pub is_enlarged: bool,
    item: Option<Box<ItemSummary>>,
    saved: Details,
    scroll: ScrollHandle,
}

impl Inspector {
    pub fn new(cx: &mut App) -> Self {
        Self {
            title: cx.new(|cx| TextInput::single_line("", "", cx).growing(TITLE_ROWS)),
            note: cx.new(|cx| {
                TextInput::multiline("Add a note...", "", NOTE_ROWS, cx).growing(MAX_NOTE_ROWS)
            }),
            tag: cx.new(|cx| TextInput::single_line("tag", "", cx)),
            is_enlarged: false,
            item: None,
            saved: Details::default(),
            scroll: ScrollHandle::new(),
        }
    }

    pub fn item_id(&self) -> Option<&str> {
        self.item.as_ref().map(|item| item.id.as_str())
    }

    pub fn focus_targets(&self, cx: &App) -> [FocusHandle; 3] {
        [&self.title, &self.tag, &self.note].map(|input| input.focus_handle(cx))
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus_targets(cx)
            .iter()
            .any(|focus| focus.is_focused(window))
    }

    pub fn show(&mut self, state: &RecallState, cx: &mut App) {
        let item = state
            .selected_detail()
            .map(|detail| &detail.summary)
            .or_else(|| state.selected_item());
        let is_same = item.map(|item| item.id.as_str()) == self.item_id();
        let current = item.map_or_default(Details::from);
        for (input, saved, current) in [
            (&self.title, &self.saved.title, &current.title),
            (&self.note, &self.saved.note, &current.note),
        ] {
            let text = input.read(cx).text();
            if text != current && (!is_same || text == saved) {
                input.update(cx, |input, cx| input.set_text(current, cx));
            }
        }
        if !is_same {
            self.is_enlarged = false;
            self.scroll.set_offset(point(px(0.), px(0.)));
            self.tag.update(cx, |tag, cx| tag.set_text("", cx));
        }
        self.saved = current;
        let custom = state.custom_preview.as_ref();
        let custom_title = custom.and_then(|custom| present(custom.preview.title.as_deref()));
        let shown_title = item.map(|item| {
            custom_title.map_or_else(|| headline(&presentation::title(item)), headline)
        });
        self.title.update(cx, |title, cx| {
            title.set_placeholder(shown_title.unwrap_or_default(), cx);
        });
        self.item = item.cloned().map(Box::new);
    }

    pub fn take_edits(&mut self, cx: &App) -> Option<ItemUpdate> {
        let edited = Details {
            title: self.title.read(cx).text().to_string(),
            note: self.note.read(cx).text().to_string(),
        };
        let request = self.saved.changes_to(&edited)?;
        let id = self.item_id()?.to_string();
        self.saved = edited;
        Some((id, request))
    }

    pub fn add_tags(&mut self, tags: &[String]) -> Option<ItemUpdate> {
        self.edit_tags(|item| add_tags(item, tags))
    }

    pub fn remove_tag(&mut self, tag: &str) -> Option<ItemUpdate> {
        self.edit_tags(|item| remove_tag(item, tag))
    }

    fn edit_tags(
        &mut self,
        change: impl FnOnce(&ItemSummary) -> Option<UpdateItemRequest>,
    ) -> Option<ItemUpdate> {
        let item = self.item.as_mut()?;
        let request = change(item)?;
        preview_tags(item, &request);
        Some((item.id.clone(), request))
    }

    pub fn keep_unsaved(&mut self, item_id: &str) {
        if let Some(item) = self.item.as_ref().filter(|item| item.id == item_id) {
            self.saved = Details::from(item.as_ref());
        }
    }

    pub fn render(
        &self,
        state: &RecallState,
        mono: &SharedString,
        window: &Window,
        cx: &Context<Launcher>,
    ) -> Div {
        let pane = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .border_l_1()
            .border_color(Hsla::from(rgb(theme::BORDER)).opacity(0.7))
            .bg(rgb(theme::BACKGROUND));
        let Some(item) = self.item.as_deref() else {
            return pane;
        };
        let detail = state.selected_detail();
        let custom = state.custom_preview.as_deref();
        let note_active =
            self.note.focus_handle(cx).is_focused(window) || !self.note.read(cx).is_empty();
        let content = column()
            .flex()
            .flex_col()
            .gap_4()
            .pt_4()
            .pb_4()
            .child(self.render_header(item, cx))
            .child(self.render_tags(item, window, cx))
            .children(match &state.detail {
                Loadable::Failed(error) => Some(banner(theme::DANGER, error.clone().into())),
                _ => None,
            })
            .children(
                detail
                    .into_iter()
                    .flat_map(|detail| presentation::enrichment_errors(detail))
                    .map(|error| banner(theme::DANGER, error.into())),
            )
            .children(render_image(state, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(note_active.then(|| label_text("Note")))
                    .child(
                        div()
                            .rounded(px(theme::CONTROL_RADIUS))
                            .line_height(px(20.))
                            .when(note_active, |field| field.px_2().bg(rgb(theme::SURFACE)))
                            .when(!note_active, |field| {
                                field.hover(|field| field.bg(rgb(theme::SURFACE)))
                            })
                            .child(self.note.clone()),
                    ),
            )
            .children(detail.and_then(|detail| render_files(detail, cx)));
        let content = match custom {
            Some(custom) => content.child(plugin_blocks(custom, mono)),
            None => content
                .children(text_section("Summary", item.resolved_summary.as_deref()))
                .children(detail.and_then(|detail| body(detail, mono))),
        };

        pane.child(
            div()
                .id("inspector")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(content),
        )
        .child(render_actions(state.pending_delete.is_some(), cx))
    }

    fn render_header(&self, item: &ItemSummary, cx: &Context<Launcher>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(render_meta(item, cx))
            .child(
                div()
                    .text_size(px(21.))
                    .line_height(px(27.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::TEXT))
                    .child(self.title.clone()),
            )
            .child(render_subtitle(item, cx))
    }

    fn render_tags(
        &self,
        item: &ItemSummary,
        window: &Window,
        cx: &Context<Launcher>,
    ) -> Stateful<Div> {
        let tags = presentation::tags(item);
        div()
            .id("tags")
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .children(
                tags.into_iter()
                    .enumerate()
                    .map(|(index, tag)| tag_chip(index, tag, cx)),
            )
            .child(if self.tag.focus_handle(cx).is_focused(window) {
                div()
                    .flex()
                    .items_center()
                    .w(px(TAG_INPUT_WIDTH))
                    .h(px(TAG_HEIGHT))
                    .px_2()
                    .rounded(px(theme::RADIUS))
                    .bg(rgb(theme::SURFACE))
                    .text_size(px(12.))
                    .line_height(px(TAG_HEIGHT - 8.))
                    .child(self.tag.clone())
                    .into_any_element()
            } else {
                button("add-tag", "+", theme::TEXT_MUTED)
                    .h(px(TAG_HEIGHT))
                    .w(px(TAG_HEIGHT))
                    .px_0()
                    .on_click(cx.listener(|launcher, _, window, cx| {
                        launcher.start_tag(window, cx);
                    }))
                    .into_any_element()
            })
    }

    pub fn render_lightbox(
        &self,
        state: &RecallState,
        cx: &Context<Launcher>,
    ) -> Option<Stateful<Div>> {
        let image = state.preview.ready().filter(|_| self.is_enlarged)?;
        Some(
            div()
                .id("lightbox")
                .absolute()
                .inset_0()
                .flex()
                .p_5()
                .rounded(px(theme::OVERLAY_INNER_RADIUS))
                .occlude()
                .cursor_pointer()
                .bg(gpui::black().opacity(0.9))
                .on_click(cx.listener(|launcher, _, _, cx| launcher.toggle_lightbox(cx)))
                .child(contained(image)),
        )
    }
}

fn column() -> Div {
    div().w_full().px(px(GUTTER))
}

fn render_meta(item: &ItemSummary, cx: &Context<Launcher>) -> Div {
    let (label, filter) = match item.resolved_category.clone() {
        Some(category) => (category.clone(), SearchFilter::Category(category)),
        None => (
            item.resolved_kind.clone(),
            SearchFilter::Kind(item.resolved_kind.clone()),
        ),
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(12.))
        .line_height(px(META_LINE_HEIGHT))
        .child(
            div()
                .id("topic")
                .flex()
                .flex_shrink_1()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .text_color(rgb(theme::TEXT_MUTED))
                .hover(|topic| topic.text_color(rgb(theme::TEXT)))
                .on_click(cx.listener(move |launcher, _, _, cx| launcher.filter_by(&filter, cx)))
                .child(
                    div()
                        .flex_none()
                        .size(px(8.))
                        .rounded(px(2.))
                        .bg(rgb(theme::topic_color(&label))),
                )
                .child(div().min_w_0().truncate().child(label)),
        )
        .child(div().flex_1())
        .children(item.source_url.clone().map(|url| {
            let site = presentation::domain(item).unwrap_or_else(|| "link".to_string());
            div()
                .id("source-url")
                .flex_shrink_1()
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .text_color(rgb(theme::BRONZE))
                .hover(Styled::underline)
                .tooltip(tooltip(url))
                .on_click(cx.listener(|launcher, _, _, _| {
                    launcher.send(RecallCommand::OpenUrl);
                }))
                .child(format!("Open {site} ↗"))
        }))
}

fn render_subtitle(item: &ItemSummary, cx: &Context<Launcher>) -> Div {
    let kind = item.resolved_kind.clone();
    let filter = SearchFilter::Kind(kind.clone());
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .line_height(px(META_LINE_HEIGHT))
        .text_color(rgb(theme::TEXT_FAINT))
        .child(presentation::timestamp(
            item.created_at,
            Utc::now().timestamp_millis(),
        ))
        .child("·")
        .child(
            div()
                .id("kind")
                .cursor_pointer()
                .hover(|kind| kind.text_color(rgb(theme::TEXT)))
                .on_click(cx.listener(move |launcher, _, _, cx| launcher.filter_by(&filter, cx)))
                .child(kind),
        )
        .children(status_pill(item.status))
}

fn tag_chip(index: usize, tag: Tag<'_>, cx: &Context<Launcher>) -> Stateful<Div> {
    let color = tag_color(tag);
    let name = tag.name.to_string();
    let filter = SearchFilter::Tag(name.clone());
    let action = |id: &'static str, label: &'static str| {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .size(px(TAG_HEIGHT - 8.))
            .rounded(px(theme::RADIUS - 2.))
            .cursor_pointer()
            .text_color(rgb(theme::TEXT_MUTED))
            .hover(|action| action.text_color(rgb(theme::TEXT)).bg(rgb(theme::BORDER)))
            .active(|action| action.bg(rgb(theme::RAISED)))
            .child(label)
    };
    let accepted = tag.is_auto.then(|| name.clone());
    pill(color, "")
        .id(index)
        .flex()
        .items_center()
        .h(px(TAG_HEIGHT))
        .gap(px(2.))
        .max_w_full()
        .child(
            div()
                .id("filter")
                .min_w_0()
                .truncate()
                .cursor_pointer()
                .on_click(cx.listener(move |launcher, _, _, cx| launcher.filter_by(&filter, cx)))
                .child(format!("#{name}")),
        )
        .children(accepted.map(|name| {
            action("accept", "+").on_click(cx.listener(move |launcher, _, _, cx| {
                launcher.add_tags(std::slice::from_ref(&name), cx);
            }))
        }))
        .child(
            action("remove", "×")
                .on_click(cx.listener(move |launcher, _, _, cx| launcher.remove_tag(&name, cx))),
        )
}

fn render_image(state: &RecallState, cx: &Context<Launcher>) -> Option<AnyElement> {
    let image = image(&state.preview)?;
    if state.preview.ready().is_none() {
        return Some(image.into_any_element());
    }
    let image = image
        .id("enlarge")
        .cursor_pointer()
        .on_click(cx.listener(|launcher, _, _, cx| launcher.toggle_lightbox(cx)));
    Some(image.into_any_element())
}

fn render_files(detail: &ItemDetail, cx: &Context<Launcher>) -> Option<Stateful<Div>> {
    let files = attached(detail);
    if files.is_empty() {
        return None;
    }
    Some(
        div()
            .id("files")
            .flex()
            .flex_col()
            .gap_1()
            .child(label_text("Files"))
            .children(
                files
                    .into_iter()
                    .enumerate()
                    .map(|(index, blob)| file_row(index, blob, cx)),
            ),
    )
}

fn file_row(index: usize, blob: &BlobSummary, cx: &Context<Launcher>) -> Stateful<Div> {
    let (opened, saved) = (blob.clone(), blob.clone());
    div()
        .id(index)
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().truncate().child(file_name(blob)))
        .child(
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(rgb(theme::TEXT_FAINT))
                .child(presentation::byte_size(
                    usize::try_from(blob.byte_size).unwrap_or(usize::MAX),
                )),
        )
        .child(
            button("open-file", "Open", theme::TEXT)
                .px_2()
                .on_click(cx.listener(move |launcher, _, _, cx| launcher.open_blob(&opened, cx))),
        )
        .child(
            button("save-file", "Save as", theme::TEXT_MUTED)
                .px_2()
                .on_click(cx.listener(move |launcher, _, _, cx| launcher.save_blob(&saved, cx))),
        )
}

fn render_actions(is_deleting: bool, cx: &Context<Launcher>) -> Div {
    let (delete, confirm) = ("Delete", "Confirm");
    let label = if is_deleting { confirm } else { delete };
    let on_click = |action: Stateful<Div>, command: RecallCommand| {
        action.on_click(cx.listener(move |launcher, _, _, _| launcher.send(command.clone())))
    };
    let actions = column()
        .flex()
        .items_center()
        .gap_2()
        .child(on_click(
            button("copy", "Copy", theme::TEXT),
            RecallCommand::Copy,
        ))
        .child(on_click(
            button("reprocess", "Reprocess", theme::TEXT_MUTED),
            RecallCommand::Reprocess,
        ))
        .child(div().flex_1())
        .child(on_click(
            steady_button("delete", label, &[delete, confirm], theme::DANGER),
            RecallCommand::Delete,
        ));
    div()
        .flex()
        .flex_none()
        .items_center()
        .pt_1()
        .pb_3()
        .child(actions)
}
