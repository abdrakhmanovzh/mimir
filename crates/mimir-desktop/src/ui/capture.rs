use std::path::PathBuf;

use mimir_cli::presentation::byte_size;
use rune::{El, SurfaceFit, TextEdit, Tx, col, el, row, spacer, text};

use super::icons;
use super::state::{Looks, Ui};
use super::theme::{self, CONTROL_RADIUS, SHEET_BAR, SHEET_INSET, SHEET_RADIUS};
use super::widgets::{
    Emphasis, banner, boxed, button, glyph, icon_button, input, keycap, labeled, prose_input,
    spinner,
};
use crate::capture::{CaptureDraft, CaptureSeed};
use crate::recall::Tone;

pub struct CaptureForm {
    pub draft: CaptureDraft,
    pub text: TextEdit,
    pub note: TextEdit,
    pub tags: TextEdit,
    pub is_saving: bool,
    pub problem: Option<String>,
}

impl CaptureForm {
    #[must_use]
    pub fn new(seed: CaptureSeed) -> Self {
        let text = match &seed.draft {
            CaptureDraft::Text(text) => text.clone(),
            CaptureDraft::Files { .. } => String::new(),
        };
        Self {
            draft: seed.draft,
            text: TextEdit::new(text),
            note: TextEdit::new(seed.note),
            tags: TextEdit::new(seed.tags),
            is_saving: false,
            problem: None,
        }
    }

    const fn is_text(&self) -> bool {
        matches!(self.draft, CaptureDraft::Text(_))
    }
}

impl Ui {
    pub fn begin_capture(&mut self, seed: CaptureSeed, tx: &mut Tx) {
        let form = CaptureForm::new(seed);
        let preview = match &form.draft {
            CaptureDraft::Files { preview, .. } => preview.as_ref(),
            CaptureDraft::Text(_) => None,
        };
        self.images.set_draft(preview);
        let first = if form.is_text() && form.text.text.is_empty() {
            "capture-text"
        } else {
            "capture-note"
        };
        self.lightbox = None;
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
        form.problem = None;
        live.then(live.recall.capture(capture), |ui, saved, _| match saved {
            Ok(()) => {
                ui.close_capture();
                ui.notify(Tone::Success, "Saved");
            }
            Err(err) => {
                let problem = format!("Capture was not saved: {err}");
                match &mut ui.capture {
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
    }
}

fn subject(ui: &Ui, l: &Looks, form: &CaptureForm) -> El {
    let t = &l.theme;
    match &form.draft {
        CaptureDraft::Text(_) => {
            let paper = t.note;
            let field = prose_input(
                l,
                "capture-text",
                &form.text,
                "Paste a link, or write a thought down",
                paper.soft,
            )
            .font(theme::note(15.0))
            .color(paper.ink)
            .caret(paper.ink, paper.ink.alpha(0.2))
            .return_inserts_newline(true)
            .on_edit_opt(|ui: &mut Ui| edit_of(ui, |form| &mut form.text))
            .on_input_change(clear_problem);
            row()
                .w_full()
                .min_h(148.0)
                .max_h(300.0)
                .px(14.0)
                .py(12.0)
                .items_start()
                .radius(CONTROL_RADIUS)
                .fill(paper.fill)
                .border(1.0, paper.edge)
                .focus_border(t.ring())
                .child(field)
        }
        CaptureDraft::Files { files, .. } => {
            let mut shelf = col().w_full().gap(12.0);
            if let Some(image) = ui.images.draft() {
                shelf = shelf.child(
                    el().w_full()
                        .h(250.0)
                        .radius(CONTROL_RADIUS)
                        .fill(t.stage)
                        .clip_rounded(CONTROL_RADIUS)
                        .padding(16.0)
                        .child(
                            el().w_full()
                                .h_full()
                                .pixels_fit(image.pixels(), SurfaceFit::Fit),
                        ),
                );
            }
            for file in files {
                let name = file.filename.clone().unwrap_or_else(|| "untitled".into());
                shelf = shelf.child(
                    row()
                        .w_full()
                        .px(4.0)
                        .gap(10.0)
                        .center_y()
                        .child(glyph(&icons::FILE, 16.0, t.soft))
                        .child(
                            text(name)
                                .font(theme::ui(13.5, 550.0))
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
                        ),
                );
            }
            shelf
        }
    }
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks, form: &CaptureForm) -> El {
    let t = &l.theme;
    let heading = row()
        .w_full()
        .h(SHEET_BAR)
        .pl(SHEET_RADIUS)
        .pr(SHEET_INSET)
        .center_y()
        .gap(10.0)
        .child(
            text("Save to your library")
                .font(theme::display(18.0))
                .color(t.ink),
        )
        .child(spacer())
        .child(
            icon_button(l, "capture-close", &icons::CLOSE, "Discard (Esc)")
                .on_press(|ui: &mut Ui| ui.close_capture()),
        );
    let paper = t.note;
    let note = row()
        .w_full()
        .min_h(68.0)
        .px(14.0)
        .py(12.0)
        .items_start()
        .radius(CONTROL_RADIUS)
        .fill(paper.fill)
        .border(1.0, paper.edge)
        .focus_border(t.ring())
        .child(
            prose_input(
                l,
                "capture-note",
                &form.note,
                "Why it matters, in a line or two",
                paper.soft,
            )
            .font(theme::note(14.5))
            .color(paper.ink)
            .caret(paper.ink, paper.ink.alpha(0.2))
            .return_inserts_newline(true)
            .on_edit_opt(|ui: &mut Ui| edit_of(ui, |form| &mut form.note))
            .on_input_change(clear_problem),
        );
    let tags = boxed(
        l,
        input(l, "capture-tags", &form.tags, "design, reading, travel")
            .on_edit_opt(|ui: &mut Ui| edit_of(ui, |form| &mut form.tags))
            .on_input_change(clear_problem)
            .on_submit(|ui: &mut Ui, _| ui.save_capture()),
    );
    let mut footer = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .pt(4.0)
        .pl(SHEET_RADIUS - SHEET_INSET);
    if form.is_saving {
        footer = footer
            .child(spinner(l, 13.0))
            .child(text("Saving…").font(theme::ui(13.0, 400.0)).color(t.soft));
    } else {
        footer = footer
            .child(keycap(l, "Ctrl Enter"))
            .child(text("to save").font(theme::ui(12.5, 400.0)).color(t.faint));
    }
    footer = footer
        .child(spacer())
        .child(
            button(l, "capture-cancel", "Cancel", Emphasis::Ghost)
                .on_press(|ui: &mut Ui| ui.close_capture()),
        )
        .child(
            button(l, "capture-save", "Save", Emphasis::Primary)
                .default_button()
                .on_press(|ui: &mut Ui| ui.save_capture()),
        );
    let card = col()
        .key("capture")
        .w(600.0)
        .max_w_frac(0.92)
        .max_h_frac(0.92)
        .radius(SHEET_RADIUS)
        .fill(t.raised)
        .border(1.0, t.line_strong)
        .shadow(32.0, 90.0, t.shadow)
        .modal_tx(true, |ui: &mut Ui, _| ui.close_capture())
        .child(heading);
    let mut body = col().w_full().px(SHEET_INSET).pb(SHEET_INSET).gap(16.0);
    if let Some(problem) = &form.problem {
        body = body.child(banner(l, t.danger, problem));
    }
    card.child(
        body.child(subject(ui, l, form))
            .child(labeled(l, "Note", Some("optional"), note))
            .child(labeled(l, "Tags", Some("comma separated"), tags))
            .child(footer),
    )
}
