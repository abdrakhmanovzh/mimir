use std::path::PathBuf;

use mimir_cli::presentation::byte_size;
use mimir_client_sdk::UploadFile;
use rune::{Cursor, El, Image, SurfaceFit, TextEdit, TextStyle, Tx, col, el, row, text};

use super::icons;
use super::state::{Looks, Ui};
use super::theme::{self, CARD_RADIUS, MENU_RADIUS};
use super::widgets::{
    Emphasis, Word, actions, button, fitted_scroller, glyph, input, pixels, problem_word,
    prose_area, prose_input,
};
use crate::capture::{CaptureDraft, CaptureSeed};
use crate::recall::Tone;

const TEXT: &str = "capture-text";
const NOTE: &str = "capture-note";
pub const TAGS: &str = "capture-tags";
const WIDTH: f32 = 640.0;
const INSET: f32 = 20.0;
const FOOTER_PAD: f32 = 12.0;
const TEXT_HEIGHT: f32 = 148.0;
const LABEL_WIDTH: f32 = 72.0;
const LINE_FONT: TextStyle = theme::ui(14.0, 400.0).lh(20.0);
const LINE_PAD: f32 = 13.0;
const LINE_HEIGHT: f32 = 46.0;
const NOTE_HEIGHT: f32 = 126.0;

pub struct CaptureForm {
    pub draft: CaptureDraft,
    pub text: TextEdit,
    pub note: TextEdit,
    pub tags: TextEdit,
    original: [String; 3],
    pub is_saving: bool,
    pub problem: Option<String>,
    is_leaving: bool,
}

impl CaptureForm {
    #[must_use]
    pub fn new(seed: CaptureSeed) -> Self {
        let text = match &seed.draft {
            CaptureDraft::Text(text) => text.clone(),
            CaptureDraft::Files { .. } => String::new(),
        };
        let original = [text.clone(), seed.note.clone(), seed.tags.clone()];
        Self {
            draft: seed.draft,
            text: TextEdit::new(text),
            note: TextEdit::new(seed.note),
            tags: TextEdit::new(seed.tags),
            original,
            is_saving: false,
            problem: None,
            is_leaving: false,
        }
    }

    fn is_edited(&self) -> bool {
        [&self.text, &self.note, &self.tags]
            .iter()
            .zip(&self.original)
            .any(|(edit, original)| edit.text != *original)
    }

    const fn starts_in_text(&self) -> bool {
        matches!(self.draft, CaptureDraft::Text(_)) && self.original[0].is_empty()
    }
}

impl Ui {
    pub fn begin_capture(&mut self, seed: CaptureSeed, tx: &mut Tx) {
        if let Some(open) = &mut self.capture
            && (open.is_saving || open.is_edited())
        {
            open.problem = Some("Save or discard this before saving something else".to_string());
            return;
        }
        let form = CaptureForm::new(seed);
        let preview = match &form.draft {
            CaptureDraft::Files { preview, .. } => preview.as_ref(),
            CaptureDraft::Text(_) => None,
        };
        self.images.set_draft(preview);
        let first = if form.starts_in_text() { TEXT } else { NOTE };
        self.lightbox = None;
        self.menu = None;
        self.capture = Some(form);
        tx.focus_when_shown(first, false);
    }

    pub fn capture_files(&mut self, paths: &[PathBuf]) {
        self.is_dropping = false;
        let Some(live) = self.live.clone() else {
            return;
        };
        let paths = paths.to_vec();
        let read = live
            .runtime
            .spawn_blocking(move || CaptureDraft::from_paths(&paths));
        live.then(read, |ui, read, tx| match read {
            Ok(Ok(draft)) => ui.begin_capture(draft.into(), tx),
            Ok(Err(err)) => ui.notify(Tone::Error, err.to_string()),
            Err(err) => ui.notify(Tone::Error, format!("The files were not read: {err}")),
        });
    }

    pub fn close_capture(&mut self) {
        self.capture = None;
        self.images.set_draft(None);
    }

    pub fn leave_capture(&mut self) {
        match &mut self.capture {
            Some(form) if form.is_edited() && !form.is_saving && !form.is_leaving => {
                form.is_leaving = true;
            }
            _ => self.close_capture(),
        }
    }

    pub fn save_capture(&mut self) {
        let Some(form) = &mut self.capture else {
            return;
        };
        if form.is_saving {
            return;
        }
        let draft = match &form.draft {
            CaptureDraft::Text(_) => CaptureDraft::Text(form.text.text.clone()),
            files @ CaptureDraft::Files { .. } => files.clone(),
        };
        let Some(capture) = draft.into_capture(&form.note.text, &form.tags.text) else {
            form.problem = Some("There is nothing to save yet".to_string());
            return;
        };
        let Some(live) = self.live.clone() else {
            return;
        };
        form.is_saving = true;
        form.is_leaving = false;
        form.problem = None;
        live.then(live.recall.capture(capture), |ui, saved, _| match saved {
            Ok(()) => {
                if ui.capture.as_ref().is_some_and(|form| form.is_saving) {
                    ui.close_capture();
                }
                ui.notify(Tone::Success, "Saved");
            }
            Err(err) => {
                let problem = format!("Capture was not saved: {err}");
                match ui.capture.as_mut().filter(|form| form.is_saving) {
                    Some(form) => {
                        form.is_saving = false;
                        form.problem = Some(problem);
                    }
                    None => ui.notify(Tone::Error, problem),
                }
            }
        });
    }
}

fn edit_of(ui: &mut Ui, pick: fn(&mut CaptureForm) -> &mut TextEdit) -> Option<&mut TextEdit> {
    ui.capture.as_mut().map(pick)
}

fn clear_problem(ui: &mut Ui, _: &mut Tx) {
    if let Some(form) = &mut ui.capture {
        form.problem = None;
        form.is_leaving = false;
    }
}

fn picture(ui: &Ui, image: &Image) -> El {
    let room = (WIDTH - 2.0 * INSET, (ui.window.get().1 * 0.34).max(150.0));
    let (wide, tall) = image
        .size()
        .filter(|[wide, tall]| *wide > 0 && *tall > 0)
        .map_or(room, |[wide, tall]| (pixels(wide), pixels(tall)));
    let scale = (room.0 / wide).min(room.1 / tall).min(1.0);
    row().w_full().justify_center().child(
        el().size((wide * scale).round(), (tall * scale).round())
            .shrink_by(0.0)
            .clip_rounded(CARD_RADIUS)
            .child(
                el().w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), SurfaceFit::Fill),
            ),
    )
}

fn file_row(l: &Looks, file: &UploadFile) -> El {
    let t = &l.theme;
    let name = file.filename.clone().unwrap_or_else(|| "untitled".into());
    row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(glyph(&icons::FILE, 16.0, t.soft))
        .child(
            text(name)
                .font(theme::ui(13.5, 500.0))
                .color(t.ink)
                .truncate()
                .grow(1.0)
                .shrink(),
        )
        .child(
            text(file.mime_type.clone())
                .font(theme::meta())
                .color(t.faint)
                .truncate()
                .shrink_by(2.0),
        )
        .child(
            text(byte_size(file.bytes.len()))
                .font(theme::meta())
                .color(t.soft),
        )
}

fn subject(ui: &Ui, l: &Looks, form: &CaptureForm) -> El {
    match &form.draft {
        CaptureDraft::Text(_) => {
            let field = prose_input(
                l,
                TEXT,
                &form.text,
                "Paste a link, or write a thought down",
                l.theme.faint,
            )
            .label("Text or link")
            .font(theme::note(15.0))
            .px(INSET)
            .py(INSET - 4.0)
            .return_inserts_newline(true)
            .on_edit_opt(|ui: &mut Ui| edit_of(ui, |form| &mut form.text))
            .on_input_change(clear_problem);
            let field = if form.starts_in_text() {
                field.autofocus()
            } else {
                field
            };
            let most = (ui.window.get().1 * 0.5).clamp(TEXT_HEIGHT, 420.0);
            prose_area(l, "capture-text-scroll", (TEXT_HEIGHT, most), INSET, field)
        }
        CaptureDraft::Files { files, .. } => fitted_scroller(
            l,
            "capture-scroll",
            col()
                .w_full()
                .padding(INSET)
                .gap(14.0)
                .children(ui.images.draft().map(|image| picture(ui, image)))
                .children(files.iter().map(|file| file_row(l, file))),
        ),
    }
}

fn line(l: &Looks, name: &str, key: &'static str, field: El) -> El {
    let t = &l.theme;
    row()
        .w_full()
        .shrink_by(0.0)
        .items_start()
        .border_sides([1.0, 0.0, 0.0, 0.0], t.line)
        .child(
            col()
                .w(LABEL_WIDTH)
                .h(LINE_HEIGHT)
                .shrink_by(0.0)
                .pl(INSET)
                .pt(LINE_PAD)
                .cursor(Cursor::Text)
                .child(text(name.to_string()).font(LINE_FONT).color(t.soft))
                .on_press(move |_: &mut Ui, tx: &mut Tx| tx.focus(key, false)),
        )
        .child(field)
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks, form: &CaptureForm) -> El {
    let t = &l.theme;
    let note = prose_input(l, NOTE, &form.note, "Why it matters", t.faint)
        .label("Note")
        .font(LINE_FONT)
        .py(LINE_PAD)
        .pr(INSET)
        .return_inserts_newline(true)
        .on_edit_opt(|ui: &mut Ui| edit_of(ui, |form| &mut form.note))
        .on_input_change(clear_problem);
    let note = if form.starts_in_text() {
        note
    } else {
        note.autofocus()
    };
    let note = prose_area(
        l,
        "capture-note-scroll",
        (LINE_HEIGHT, NOTE_HEIGHT),
        LINE_PAD,
        note,
    );
    let tags = input(l, TAGS, &form.tags, "design, reading, travel")
        .label("Tags, separated by commas")
        .font(LINE_FONT)
        .py(LINE_PAD)
        .pr(INSET)
        .on_edit_opt(|ui: &mut Ui| edit_of(ui, |form| &mut form.tags))
        .on_input_change(clear_problem)
        .on_submit(|ui: &mut Ui, _| ui.save_capture());
    let word = if form.is_leaving {
        Word::Said(t.warning, "Press Esc again to discard this")
    } else {
        match problem_word(l, form.is_saving, form.problem.as_ref()) {
            Word::Silent => Word::Hint("Ctrl Enter", "to save"),
            word => word,
        }
    };
    let footer = actions(
        l,
        word,
        [
            button(l, "capture-cancel", "Cancel", Emphasis::Ghost)
                .on_press(|ui: &mut Ui| ui.close_capture()),
            button(l, "capture-save", "Save", Emphasis::Primary)
                .default_button()
                .on_press(|ui: &mut Ui| ui.save_capture()),
        ],
    );
    col()
        .key("capture")
        .w(WIDTH)
        .max_w_frac(0.92)
        .max_h_frac(0.92)
        .radius(MENU_RADIUS)
        .fill(t.surface)
        .shadow(32.0, 90.0, t.shadow)
        .modal_tx(!form.is_edited(), |ui: &mut Ui, _| ui.leave_capture())
        .child(subject(ui, l, form))
        .child(line(
            l,
            "Note",
            NOTE,
            col().grow(1.0).shrink().min_w(0.0).child(note),
        ))
        .child(line(l, "Tags", TAGS, tags))
        .child(
            row()
                .w_full()
                .shrink_by(0.0)
                .pl(INSET)
                .pr(FOOTER_PAD)
                .py(FOOTER_PAD)
                .border_sides([1.0, 0.0, 0.0, 0.0], t.line)
                .child(footer),
        )
}
