use gpui::{App, Div, Entity, Window, div, prelude::*};
use sinus_protocol::{ItemSummary, UpdateItemRequest};

use super::form::{field, heading, overlay};
use super::text_input::TextInput;
use crate::capture::{edit_request, format_tags};
use crate::presentation;

const NOTE_ROWS: u8 = 4;

pub struct EditForm {
    item: Box<ItemSummary>,
    note: Entity<TextInput>,
    tags: Entity<TextInput>,
    pub is_saving: bool,
}

impl EditForm {
    pub fn new(item: ItemSummary, cx: &mut App) -> Self {
        let note = item.user_note.as_deref().unwrap_or_default();
        let tags = format_tags(&item.user_tags);
        Self {
            note: cx.new(|cx| TextInput::multiline("Add a note", note, NOTE_ROWS, cx)),
            tags: cx.new(|cx| TextInput::single_line("Add tags, e.g. rust gpui", &tags, cx)),
            item: Box::new(item),
            is_saving: false,
        }
    }

    pub fn inputs(&self) -> Vec<&Entity<TextInput>> {
        vec![&self.note, &self.tags]
    }

    pub const fn initial_input(&self) -> &Entity<TextInput> {
        &self.note
    }

    pub fn item_id(&self) -> &str {
        &self.item.id
    }

    pub fn request(&self, cx: &App) -> Option<UpdateItemRequest> {
        edit_request(
            &self.item,
            self.note.read(cx).text(),
            self.tags.read(cx).text(),
        )
    }

    pub fn render(&self, window: &Window, cx: &App) -> Div {
        overlay(
            div()
                .child(heading(format!("Edit {}", presentation::title(&self.item))))
                .child(field("Note", &self.note, window, cx))
                .child(field("Tags", &self.tags, window, cx)),
        )
    }
}
