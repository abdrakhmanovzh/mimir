use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, ScrollHandle,
    SharedString, Stateful, Window, div, point, prelude::*, px, rgb,
};
use mimir_protocol::{BlobSummary, ItemDetail, ItemSummary, SearchFilter, UpdateItemRequest};

use super::canvas::{Layout, close_button};
use super::form::button;
use super::launcher::Launcher;
use super::preview::{body, contained, image, label_text, plugin_blocks, text_section};
use super::results::{banner, pill, status_pill, tag_color};
use super::text_input::TextInput;
use super::theme;
use crate::edit::{Details, add_tags, preview_tags, remove_tag};
use crate::files::{attached, file_name};
use crate::presentation::{self, Tag, headline, present};
use crate::recall::{Loadable, RecallCommand, RecallState};

pub const WIDTH: f32 = 380.;
const TITLE_ROWS: u8 = 4;
const NOTE_ROWS: u8 = 2;
const MAX_NOTE_ROWS: u8 = 24;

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
            note: cx.new(|cx| TextInput::multiline("", "", NOTE_ROWS, cx).growing(MAX_NOTE_ROWS)),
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
        layout: Layout,
        window: &Window,
        cx: &Context<Launcher>,
    ) -> Option<Div> {
        let item = self.item.as_deref()?;
        let detail = state.selected_detail();
        let custom = state.custom_preview.as_deref();
        let content = div()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .child(self.render_header(item, layout, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(render_facts(item, cx))
                    .child(self.render_tags(item, window, cx)),
            )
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
                    .child(label_text("Note"))
                    .child(
                        div()
                            .px_2()
                            .rounded(px(theme::RADIUS))
                            .bg(rgb(theme::SURFACE))
                            .line_height(px(20.))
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

        let pane = div()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .bg(rgb(theme::BACKGROUND))
            .child(
                div()
                    .id("inspector")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(content),
            )
            .child(render_actions(state.pending_delete.is_some(), cx));
        Some(match layout {
            Layout::Narrow => pane.w_full(),
            Layout::Wide | Layout::Medium => pane
                .w(px(WIDTH))
                .border_l_1()
                .border_color(rgb(theme::BORDER)),
        })
    }

    fn render_header(&self, item: &ItemSummary, layout: Layout, cx: &Context<Launcher>) -> Div {
        let is_narrow = layout == Layout::Narrow;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(is_narrow.then(|| {
                div().flex().pb_2().child(
                    button("close-inspector", "← Back", theme::TEXT_MUTED).on_click(
                        cx.listener(|launcher, _, window, cx| launcher.close_inspector(window, cx)),
                    ),
                )
            }))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(16.))
                            .line_height(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.title.clone()),
                    )
                    .children((!is_narrow).then(|| {
                        close_button("close-inspector")
                            .mt(px(6.))
                            .on_click(cx.listener(|launcher, _, window, cx| {
                                launcher.close_inspector(window, cx);
                            }))
                    })),
            )
            .children(item.source_url.clone().map(|url| {
                div()
                    .id("source-url")
                    .truncate()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(rgb(theme::BRONZE))
                    .hover(Styled::underline)
                    .on_click(cx.listener(|launcher, _, _, _| {
                        launcher.send(RecallCommand::OpenUrl);
                    }))
                    .child(url)
            }))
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
                    .w(px(110.))
                    .px_2()
                    .rounded(px(theme::RADIUS))
                    .bg(rgb(theme::SURFACE))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .child(self.tag.clone())
                    .into_any_element()
            } else {
                button("add-tag", "+", theme::TEXT_MUTED)
                    .px_2()
                    .py(px(1.))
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
                .occlude()
                .cursor_pointer()
                .bg(gpui::black().opacity(0.9))
                .on_click(cx.listener(|launcher, _, _, cx| launcher.toggle_lightbox(cx)))
                .child(contained(image)),
        )
    }
}

fn render_facts(item: &ItemSummary, cx: &Context<Launcher>) -> Div {
    let fact = |id: &'static str, label: String, filter: SearchFilter| {
        pill(theme::TEXT_MUTED, label)
            .id(id)
            .cursor_pointer()
            .hover(|fact| fact.text_color(rgb(theme::TEXT)))
            .on_click(cx.listener(move |launcher, _, _, cx| launcher.filter_by(&filter, cx)))
    };
    let kind = item.resolved_kind.clone();
    div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .child(fact("kind", kind.clone(), SearchFilter::Kind(kind)))
        .children(item.resolved_category.clone().map(|category| {
            let filter = SearchFilter::Category(category.clone());
            fact("category", category, filter)
        }))
        .children(status_pill(item.status))
}

fn tag_chip(index: usize, tag: Tag<'_>, cx: &Context<Launcher>) -> Stateful<Div> {
    let color = tag_color(tag);
    let name = tag.name.to_string();
    let filter = SearchFilter::Tag(name.clone());
    let action = |id: &'static str, label: &'static str| {
        div()
            .id(id)
            .px(px(3.))
            .rounded(px(theme::RADIUS))
            .cursor_pointer()
            .text_color(rgb(theme::TEXT_MUTED))
            .hover(|action| action.text_color(rgb(theme::TEXT)).bg(rgb(theme::BORDER)))
            .child(label)
    };
    let accepted = tag.is_auto.then(|| name.clone());
    pill(color, "")
        .id(index)
        .flex()
        .items_center()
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
    let delete = if is_deleting { "Confirm" } else { "Delete" };
    let action = |id: &'static str, label: &'static str, color: u32, command: RecallCommand| {
        button(id, label, color)
            .on_click(cx.listener(move |launcher, _, _, _| launcher.send(command.clone())))
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_4()
        .py_2()
        .border_t_1()
        .border_color(rgb(theme::BORDER))
        .child(action("copy", "Copy", theme::TEXT, RecallCommand::Copy))
        .child(action(
            "reprocess",
            "Reprocess",
            theme::TEXT_MUTED,
            RecallCommand::Reprocess,
        ))
        .child(div().flex_1())
        .child(action(
            "delete",
            delete,
            theme::DANGER,
            RecallCommand::Delete,
        ))
}
