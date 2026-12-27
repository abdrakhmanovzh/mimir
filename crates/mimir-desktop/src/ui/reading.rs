use chrono::{Local, TimeZone};
use mimir_cli::presentation::{self, byte_size, single_line};
use mimir_protocol::{ItemDetail, ItemSummary};
use rune::{ChromeInsets, Color, El, Icon, Image, Span, SurfaceFit, Tx, col, el, rich, row, text};

use super::actions::{NOTE, TITLE};
use super::content::{self, Citation};
use super::icons::{self, kind_name};
use super::masonry::TOP;
use super::state::{Looks, Menu, Ui};
use super::theme::{self, CARD_RADIUS, GUTTER, RING_WIDTH, TOP_BAR};
use super::widgets::{
    Emphasis, banner, button, glyph, pixels, pressable, prose_input, scroller, spinner, status,
};
use super::{highlight, shell};
use crate::files::{attached, file_name, preview_blob_id};
use crate::recall::{Loadable, RecallCommand};

mod blocks;
mod lightbox;

pub use lightbox::{image as lightbox_image, lightbox};

const READING_INSET: f32 = 56.0;
const RAIL_GAP: f32 = 32.0;
const SPLIT_FROM: f32 = 820.0;
const NOTE_WIDTH: f32 = 700.0;
const CODE_WIDTH: f32 = 860.0;
const CODE_PAD: f32 = 20.0;
const CODE_SIZE: f32 = 13.0;
const TITLE_ALONE: f32 = 24.0;
const TITLE_BESIDE: f32 = 19.0;
const LONGEST_NOTE_TITLE: usize = 90;
const SMALL_PICTURE: f32 = 400.0;
const MOST_ENLARGED: f32 = 2.0;

fn header(ui: &Ui, l: &Looks, item: &ItemSummary, insets: ChromeInsets) -> El {
    let ink = l.theme.ink;
    let current = ui.recall.selected.unwrap_or(0);
    let is_last = current + 1 >= ui.recall.items.len() && ui.recall.next_cursor.is_none();
    let step = |key: &str, source: &'static Icon, name: &str, is_end: bool, forward: bool| {
        let color = if is_end { l.theme.line_strong } else { ink };
        shell::tool(l, key, glyph(source, 18.0, color), name).on_press(
            move |ui: &mut Ui, tx: &mut Tx| {
                ui.step_focus(forward, tx);
            },
        )
    };
    let left = [
        shell::tool(
            l,
            "focus-back",
            glyph(&icons::ARROW_LEFT, 19.0, ink),
            "Back (Esc)",
        )
        .on_press(|ui: &mut Ui, tx: &mut Tx| ui.close_focus(tx)),
        step(
            "focus-previous",
            &icons::BACK,
            "Previous (←)",
            current == 0,
            false,
        ),
        step("focus-next", &icons::FORWARD, "Next (→)", is_last, true),
    ];
    let branch = shell::branch(ui, l);
    if ui.recall.pending_delete.as_deref() == Some(item.id.as_str()) {
        let right = [
            button(l, "delete-cancel", "Cancel", Emphasis::Ghost)
                .on_press(|ui: &mut Ui| ui.send(RecallCommand::CancelDelete)),
            button(l, "delete-confirm", "Move to Trash", Emphasis::Danger)
                .on_press(|ui: &mut Ui| ui.send(RecallCommand::Delete)),
        ];
        return shell::bar("focus-header", insets, left, branch, right);
    }
    let copy = shell::tool(
        l,
        "item-copy",
        glyph(&icons::COPY, 18.0, ink),
        "Copy (Ctrl+C)",
    )
    .on_press(|ui: &mut Ui| ui.send(RecallCommand::Copy));
    let more = shell::tool(l, "item-menu", glyph(&icons::MORE, 18.0, ink), "More")
        .on_press(shell::menu_toggle(Menu::Item));
    let open = if presentation::present(item.source_url.as_deref()).is_some() {
        let name = format!("Open {} (Enter)", Citation::new(item).source);
        shell::tool(l, "item-open", glyph(&icons::OPEN, 18.0, ink), &name)
            .on_press(|ui: &mut Ui| ui.send(RecallCommand::OpenUrl))
    } else if content::is_picture(item) {
        shell::tool(
            l,
            "item-enlarge",
            glyph(&icons::EXPAND, 17.0, ink),
            "Enlarge (Enter)",
        )
        .on_press(|ui: &mut Ui| ui.open_lightbox())
    } else {
        return shell::bar("focus-header", insets, left, branch, [copy, more]);
    };
    shell::bar("focus-header", insets, left, branch, [open, copy, more])
}

fn enlargeable(element: El, image: &Image) -> El {
    pressable(element, "Enlarge the picture")
        .key("preview")
        .cursor(rune::Cursor::ZoomIn)
        .pixels_fit(image.pixels(), SurfaceFit::Fit)
        .help("Click to enlarge")
        .on_press(|ui: &mut Ui| ui.open_lightbox())
}

fn stage(ui: &Ui, l: &Looks, item: &ItemSummary) -> El {
    let t = &l.theme;
    let base = col()
        .key("stage")
        .label(single_line(&presentation::title(item)))
        .center()
        .shrink_by(0.0)
        .clip_rounded(CARD_RADIUS);
    let problem = |message: &str| {
        text(single_line(message))
            .font(theme::ui(12.5, 400.0))
            .color(t.faint)
            .wrap_anywhere()
            .max_w(360.0)
    };
    let is_loaded = ui.recall.selected_detail().is_some();
    if is_loaded && let Loadable::Failed(message) = &ui.recall.preview {
        return base.child(problem(message));
    }
    let full = ui
        .images
        .preview()
        .filter(|_| is_loaded && ui.recall.preview.ready().is_some());
    let small = ui
        .images
        .thumbnail(item)
        .filter(|image| image.error().is_none());
    let base = match &small {
        Some(image) => base.pixels_fit(image.pixels(), SurfaceFit::Fit),
        None => base,
    };
    match full {
        Some(image) => base.child(match image.error() {
            Some(error) => problem(&error.to_string()),
            None => enlargeable(el().w_full().h_full(), image),
        }),
        None if small.is_none() => base.child(spinner(l, 18.0)),
        None => base,
    }
}

fn hero_thumbnail(ui: &Ui, l: &Looks, item: &ItemSummary, width: f32) -> Option<El> {
    item.preview_blob_id.as_ref()?;
    let is_loaded = ui.recall.selected_detail().is_some();
    let image = ui
        .images
        .preview()
        .filter(|_| is_loaded)
        .cloned()
        .or_else(|| ui.images.thumbnail(item))
        .filter(|image| image.error().is_none())?;
    let width = content::preview_size(item).map_or(width, |(wide, _)| width.min(wide));
    let ratio = image
        .size()
        .filter(|[_, tall]| *tall > 0)
        .map_or(1.6, |[wide, tall]| pixels(wide) / pixels(tall));
    let frame = el()
        .size(width, (width / ratio).clamp(80.0, width))
        .radius(CARD_RADIUS)
        .clip_rounded(CARD_RADIUS)
        .fill(l.theme.stage);
    Some(enlargeable(frame, &image))
}

fn commit_on_blur(ui: &mut Ui, is_focused: bool, _: &mut Tx) {
    if !is_focused {
        ui.commit_edits();
    }
}

struct Page<'a> {
    ui: &'a Ui,
    l: &'a Looks,
    item: &'a ItemSummary,
    detail: Option<&'a ItemDetail>,
    is_current: bool,
}

impl Page<'_> {
    fn item_title(&self) -> String {
        let citation = Citation::new(self.item);
        citation.title.unwrap_or(citation.source)
    }

    fn is_untitled(&self) -> bool {
        content::is_picture(self.item) && content::is_file_name(&self.item_title())
    }

    fn title(&self, size: f32) -> El {
        let title = self.item_title();
        if self.is_untitled() {
            return self.titled("Add a title", size, self.l.theme.faint);
        }
        self.titled(&title, size, self.l.theme.ink)
    }

    fn titled(&self, shown: &str, size: f32, color: Color) -> El {
        if !self.is_current {
            return text(shown.to_string())
                .font(theme::display(size))
                .color(color)
                .wrap_anywhere();
        }
        row().w_full().child(
            prose_input(self.l, TITLE, &self.ui.reading.title, shown, color)
                .label("Title")
                .font(theme::display(size))
                .on_edit(|ui: &mut Ui| &mut ui.reading.title)
                .on_focus_change(commit_on_blur),
        )
    }

    fn source(&self) -> Option<El> {
        let t = &self.l.theme;
        let url = presentation::present(self.item.source_url.as_deref())?;
        let address = url.split(['?', '#']).next().unwrap_or(url);
        let address = address
            .split_once("://")
            .map_or(address, |(_, address)| address);
        let address = address
            .strip_prefix("www.")
            .unwrap_or(address)
            .trim_end_matches('/');
        Some(
            pressable(row(), &format!("Open {address}"))
                .key("source-link")
                .h(24.0)
                .my(-2.0)
                .max_w_frac(1.0)
                .self_start()
                .hover_group()
                .focus_ring(RING_WIDTH, 2.0, t.ring())
                .child(
                    text(single_line(address))
                        .font(theme::ui(13.5, 400.0))
                        .color(t.faint)
                        .group_color(t.ink)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
                .child(glyph(&icons::ARROW_OUT, 11.0, t.faint).group_color(t.ink))
                .gap(5.0)
                .center_y()
                .on_press(|ui: &mut Ui| ui.send(RecallCommand::OpenUrl)),
        )
    }

    fn summary(&self, size: f32) -> Option<El> {
        presentation::summary(self.item).map(|words| {
            text(words.to_string())
                .font(theme::note(size))
                .color(self.l.theme.soft)
                .wrap_anywhere()
        })
    }

    fn lead(&self) -> Option<El> {
        let words = presentation::summary(self.item)?;
        let (size, line) = match words.chars().count() {
            0..=420 => (16.0, 26.0),
            _ => (15.0, 24.0),
        };
        Some(
            text(words.to_string())
                .font(theme::note(size).lh(line))
                .color(self.l.theme.ink)
                .wrap_anywhere(),
        )
    }

    fn body(&self) -> Option<String> {
        if let Some(detail) = self.detail {
            return presentation::body(detail);
        }
        let mut body = presentation::present(self.item.raw_text.as_deref())?.to_string();
        presentation::clamp_text(&mut body);
        Some(body)
    }

    fn prose(&self) -> Option<El> {
        let color = self.l.theme.ink;
        self.body()
            .map(|body| text(body).font(theme::prose()).color(color).wrap_anywhere())
    }

    fn problems(&self) -> Vec<El> {
        let t = &self.l.theme;
        let mut shown: Vec<El> = self
            .detail
            .map_or_default(presentation::enrichment_errors)
            .iter()
            .map(|problem| banner(self.l, t.warning, problem))
            .collect();
        if let Loadable::Failed(problem) = &self.ui.recall.detail {
            shown.push(banner(self.l, t.danger, problem));
        }
        shown
    }

    fn tags(&self) -> Option<El> {
        self.is_current
            .then(|| blocks::tags(self.ui, self.l, self.item))
    }

    fn note(&self) -> Option<El> {
        let reading = &self.ui.reading;
        (self.is_current && (reading.is_adding_note || !reading.note.text.is_empty())).then(|| {
            row()
                .key("my-note")
                .w_full()
                .pl(16.0)
                .py(2.0)
                .border_sides([0.0, 0.0, 0.0, 2.0], self.l.theme.line_strong)
                .child(
                    prose_input(
                        self.l,
                        NOTE,
                        &reading.note,
                        "Add a note",
                        self.l.theme.faint,
                    )
                    .label("My note")
                    .font(theme::note(14.0))
                    .return_inserts_newline(true)
                    .on_edit(|ui: &mut Ui| &mut ui.reading.note)
                    .on_focus_change(|ui: &mut Ui, is_focused, _| {
                        if !is_focused {
                            ui.reading.is_adding_note = false;
                            ui.commit_edits();
                        }
                    }),
                )
        })
    }

    fn files(&self) -> Option<El> {
        let files = attached(self.detail?);
        let title = self.item_title();
        (!files.is_empty()).then(|| {
            col().w_full().gap(8.0).children(
                files
                    .into_iter()
                    .map(|blob| blocks::file_row(self.l, blob, file_name(blob) == title)),
            )
        })
    }

    fn details(&self) -> El {
        let t = &self.l.theme;
        let mut facts = vec![kind_name(&self.item.resolved_kind)];
        if let Some(saved) = Local.timestamp_millis_opt(self.item.created_at).single() {
            facts.push(saved.format("%-d %b %Y, %H:%M").to_string());
        }
        if content::has_picture_page(self.item) {
            facts.extend(picture_facts(self.ui));
        }
        if self.ui.is_saving() {
            facts.push("Saving…".to_string());
        }
        text(facts.join("  ·  "))
            .key("details")
            .font(theme::ui(12.5, 400.0))
            .color(t.faint)
            .wrap_anywhere()
    }

    fn progress(&self) -> Option<El> {
        let t = &self.l.theme;
        let label = presentation::status_label(self.item.status)?;
        self.problems().is_empty().then(|| {
            let color = if label == "failed" {
                t.danger
            } else {
                t.warning
            };
            status(self.l, label, color)
        })
    }

    fn plugins(&self) -> Option<El> {
        self.detail?;
        let preview = self.ui.recall.custom_preview.as_ref()?;
        Some(blocks::plugin_blocks(self.l, preview))
    }

    fn code_heading(&self, body: Option<&str>) -> El {
        let title = self.item_title();
        let is_repeated = body
            .and_then(|body| body.lines().find(|line| !line.trim().is_empty()))
            .is_some_and(|line| single_line(line) == title);
        if is_repeated {
            return self.titled("Add a title", TITLE_BESIDE, self.l.theme.faint);
        }
        self.heading(TITLE_ALONE)
    }

    fn code(&self, body: String) -> El {
        let t = &self.l.theme;
        let mut start = 0;
        let mut spans = Vec::new();
        for line in body.split_inclusive('\n') {
            spans.extend(
                highlight::tokens(line.trim_end())
                    .into_iter()
                    .map(|(range, token)| {
                        Span::new(start + range.start, start + range.end)
                            .color(token.color(&t.syntax))
                    }),
            );
            start += line.len();
        }
        row()
            .key("focus-code")
            .w_full()
            .padding(CODE_PAD)
            .radius(CARD_RADIUS)
            .fill(t.surface)
            .child(
                rich(body, spans)
                    .font(theme::mono(CODE_SIZE))
                    .color(t.ink)
                    .wrap_anywhere()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
    }

    fn note_heading(&self) -> (El, Option<String>) {
        let ink = self.l.theme.ink;
        let title = single_line(&presentation::title(self.item));
        let body = self.body();
        let rest = body.as_deref().and_then(|body| {
            let (first, rest) = body.split_once('\n').unwrap_or((body, ""));
            (single_line(first) == title).then(|| rest.trim_start_matches('\n').to_string())
        });
        let is_untitled = presentation::present(self.item.user_title.as_deref()).is_none();
        match rest {
            Some(_) if is_untitled && title.chars().count() > LONGEST_NOTE_TITLE => (
                self.titled("Add a title", TITLE_BESIDE, self.l.theme.faint),
                body,
            ),
            Some(rest) => (
                self.titled(&title, TITLE_ALONE, ink),
                (!rest.trim().is_empty()).then_some(rest),
            ),
            None => (self.titled(&title, TITLE_ALONE, ink), body),
        }
    }

    fn heading(&self, size: f32) -> El {
        col()
            .w_full()
            .gap(6.0)
            .child(self.title(size))
            .children(self.source())
            .children(self.progress().map(|line| line.mt(4.0)))
    }

    fn picture_rail(&self) -> El {
        col()
            .w_full()
            .gap(18.0)
            .child(self.heading(TITLE_BESIDE))
            .children(self.problems())
            .children(self.summary(14.0))
            .children(self.tags())
            .children(self.note())
            .children(self.prose())
            .children(self.files())
            .children(self.plugins())
            .child(self.details())
    }

    fn note_page(&self) -> El {
        let (title, body) = self.note_heading();
        let ink = self.l.theme.ink;
        page(NOTE_WIDTH)
            .child(title)
            .children(self.problems())
            .children(body.map(|body| {
                text(body)
                    .font(theme::note(16.0).lh(26.0))
                    .color(ink)
                    .wrap_anywhere()
            }))
            .children(self.summary(15.0))
            .children(self.tags())
            .children(self.note())
            .children(self.files())
            .children(self.plugins())
            .child(self.details())
    }

    fn code_page(&self) -> El {
        let body = self.body();
        page(CODE_WIDTH)
            .child(self.code_heading(body.as_deref()))
            .children(self.problems())
            .children(body.map(|body| self.code(body)))
            .children(self.summary(15.0))
            .children(self.tags())
            .children(self.note())
            .children(self.files())
            .children(self.plugins())
            .child(self.details())
    }

    fn link_page(&self, width: f32) -> El {
        let hero = NOTE_WIDTH.min(width - 2.0 * READING_INSET);
        page(NOTE_WIDTH)
            .children(hero_thumbnail(self.ui, self.l, self.item, hero))
            .child(self.heading(TITLE_ALONE))
            .children(self.problems())
            .children(self.lead())
            .children(self.tags())
            .children(self.note())
            .children(self.prose())
            .children(self.files())
            .children(self.plugins())
            .child(self.details())
    }

    fn file_page(&self) -> El {
        page(NOTE_WIDTH)
            .child(self.heading(TITLE_ALONE))
            .children(self.problems())
            .children(self.files())
            .children(hero_thumbnail(self.ui, self.l, self.item, 320.0))
            .children(self.summary(15.0))
            .children(self.prose())
            .children(self.tags())
            .children(self.note())
            .children(self.plugins())
            .child(self.details())
    }

    fn view(&self, width: f32, height: f32) -> El {
        if content::has_picture_page(self.item) {
            return self.picture_view(width, height);
        }
        let shown = if content::is_note(self.item) {
            self.note_page()
        } else if content::is_code(self.item) {
            self.code_page()
        } else if presentation::present(self.item.source_url.as_deref()).is_some() {
            self.link_page(width)
        } else {
            self.file_page()
        };
        scroller(
            self.l,
            "focus-scroll",
            col()
                .w_full()
                .px(READING_INSET)
                .pt((height * 0.07).max(24.0))
                .pb(48.0)
                .items_center()
                .child(shown),
        )
    }

    fn picture_view(&self, width: f32, height: f32) -> El {
        let stage = stage(self.ui, self.l, self.item);
        let size = content::preview_size(self.item).or_else(|| {
            let [wide, tall] = self.ui.images.thumbnail(self.item)?.size()?;
            (wide > 0 && tall > 0).then(|| (pixels(wide), pixels(tall)))
        });
        let ratio = size.map_or(1.6, |(wide, tall)| wide / tall);
        let most = size
            .filter(|(wide, tall)| wide.max(*tall) < SMALL_PICTURE)
            .map_or(f32::INFINITY, |(wide, _)| wide * MOST_ENLARGED);
        let fitted = |room: f32, tall: f32| {
            let wide = room.min(tall * ratio).min(most).max(1.0);
            (wide.round(), (wide / ratio).round())
        };
        if width < SPLIT_FROM {
            let (wide, tall) = fitted(width - 2.0 * GUTTER, height * 0.55);
            return scroller(
                self.l,
                "focus-scroll",
                col()
                    .w_full()
                    .px(GUTTER)
                    .pt(TOP)
                    .pb(36.0)
                    .gap(22.0)
                    .child(
                        row()
                            .w_full()
                            .justify_center()
                            .child(stage.size(wide, tall)),
                    )
                    .child(self.picture_rail()),
            );
        }
        let room = height - TOP_BAR;
        let rail = (width * 0.28).clamp(300.0, 400.0);
        let (wide, tall) = fitted(width - rail - GUTTER - RAIL_GAP, room - TOP - GUTTER);
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(
                col()
                    .size(width - rail - RAIL_GAP, room)
                    .pl(GUTTER)
                    .pt(TOP)
                    .items_center()
                    .child(stage.size(wide, tall)),
            )
            .child(
                col().w(rail + RAIL_GAP).h_full().min_h(0.0).child(scroller(
                    self.l,
                    "focus-scroll",
                    col()
                        .w_full()
                        .pl(RAIL_GAP)
                        .pr(GUTTER)
                        .pt(TOP)
                        .pb(28.0)
                        .child(self.picture_rail()),
                )),
            )
    }
}

fn page(width: f32) -> El {
    col().w_full().max_w(width).gap(20.0)
}

fn picture_facts(ui: &Ui) -> Vec<String> {
    let Some(blob) = ui.recall.selected_detail().and_then(|detail| {
        let shown = preview_blob_id(detail)?;
        detail.blobs.iter().find(|blob| blob.id == shown)
    }) else {
        return Vec::new();
    };
    let size = blob
        .width
        .zip(blob.height)
        .or_else(|| ui.images.preview()?.size().map(|[wide, tall]| (wide, tall)));
    let bytes = usize::try_from(blob.byte_size).unwrap_or(usize::MAX);
    size.map(|(wide, tall)| format!("{wide} × {tall}"))
        .into_iter()
        .chain(
            blob.mime_type
                .split_once('/')
                .map(|(_, format)| format.to_uppercase()),
        )
        .chain([byte_size(bytes)])
        .collect()
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks, size: (f32, f32), insets: ChromeInsets) -> Option<El> {
    let selected = ui.recall.selected_item()?;
    let is_current = ui.reading.item_id() == Some(selected.id.as_str());
    let item = ui
        .reading
        .item
        .as_ref()
        .filter(|_| is_current)
        .unwrap_or(selected);
    let page = Page {
        ui,
        l,
        item,
        detail: ui.recall.selected_detail().map(AsRef::as_ref),
        is_current,
    };
    Some(
        col()
            .key("focus-view")
            .size(size.0, size.1)
            .child(header(ui, l, item, insets))
            .child(page.view(size.0, size.1)),
    )
}
