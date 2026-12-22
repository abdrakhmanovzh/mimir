use chrono::{Datelike, Local, TimeZone};
use mimir_cli::presentation::{self, byte_size, single_line};
use mimir_plugin_rt::{PluginPreview, PreviewBlock, PreviewTone};
use mimir_protocol::{BlobSummary, ItemDetail, ItemSummary};
use rune::{Color, El, SurfaceFit, Tx, col, el, row, spacer, text};

use super::actions::{NOTE, TAG, TITLE};
use super::icons::{self, kind_name};
use super::state::{Looks, Ui};
use super::theme::{
    self, CARD_RADIUS, CHIP_BUTTON, COMPACT_HEIGHT, CONTROL_HEIGHT, CONTROL_RADIUS, MENU_INSET,
    RING_WIDTH, SEGMENT_INSET, SEGMENT_RADIUS, SHEET_BAR, SHEET_INSET, SHEET_RADIUS, STAGE_INSET,
};
use super::widgets::{
    Emphasis, banner, button, chip, dot, glyph, icon_button, input, panel, pixels, pressable,
    prose_input, rule, scroller, shelf, spinner, status, surfaced,
};
use crate::files::{attached, file_name};
use crate::recall::{Loadable, RecallCommand};

const SHEET_MARGIN: f32 = 40.0;
const READING_WIDTH: f32 = 600.0;
const PICTURE_SHEET: f32 = 1240.0;
const TEXT_SHEET: f32 = 820.0;
const CODE_PAD: f32 = 16.0;
const TITLE_ALONE: f32 = 30.0;
const TITLE_BESIDE: f32 = 23.0;

fn light_ink() -> Color {
    Color::srgb(0x00f1_ece6)
}

fn saved_on(created_at: i64) -> String {
    let Some(moment) = Local.timestamp_millis_opt(created_at).single() else {
        return String::new();
    };
    let pattern = if moment.year() == Local::now().year() {
        "Saved %-d %B at %H:%M"
    } else {
        "Saved %-d %B %Y at %H:%M"
    };
    moment.format(pattern).to_string()
}

fn header(ui: &Ui, l: &Looks, item: &ItemSummary) -> El {
    let t = &l.theme;
    let kind = item.resolved_kind.as_str();
    let mut meta = row()
        .gap(10.0)
        .center_y()
        .shrink()
        .min_w(0.0)
        .child(glyph(icons::kind(kind), 14.0, t.soft))
        .child(
            text(kind_name(kind))
                .font(theme::ui(13.0, 550.0))
                .color(t.ink),
        )
        .child(
            text(saved_on(item.created_at))
                .font(theme::ui(13.0, 400.0))
                .color(t.faint)
                .truncate()
                .shrink()
                .pl(4.0),
        );
    if let Some(label) = presentation::status_label(item.status) {
        let color = if label == "failed" {
            t.danger
        } else {
            t.warning
        };
        meta = meta.child(status(l, label, color).pl(6.0));
    }
    let mut bar = row()
        .w_full()
        .h(SHEET_BAR)
        .pl(SHEET_RADIUS)
        .pr(SHEET_INSET)
        .gap(2.0)
        .center_y()
        .child(meta)
        .child(spacer());
    if ui.is_saving() {
        bar = bar.child(spinner(l, 12.0)).child(
            text("Saving")
                .font(theme::ui(12.0, 450.0))
                .color(t.faint)
                .pr(10.0),
        );
    }
    if ui.recall.pending_delete.as_deref() == Some(item.id.as_str()) {
        bar = bar
            .child(
                text("Move this to Trash?")
                    .font(theme::ui(12.5, 500.0))
                    .color(t.soft)
                    .pr(8.0),
            )
            .child(
                button(l, "delete-cancel", "Cancel", Emphasis::Ghost)
                    .on_press(|ui: &mut Ui| ui.send(RecallCommand::CancelDelete)),
            )
            .child(
                button(l, "delete-confirm", "Move to Trash", Emphasis::Danger)
                    .on_press(|ui: &mut Ui| ui.send(RecallCommand::Delete)),
            );
    } else {
        if presentation::present(item.source_url.as_deref()).is_some() {
            bar = bar.child(
                icon_button(l, "item-open", &icons::OPEN, "Open the source (Ctrl+O)")
                    .on_press(|ui: &mut Ui| ui.send(RecallCommand::OpenUrl)),
            );
        }
        bar = bar
            .child(
                icon_button(l, "item-copy", &icons::COPY, "Copy (Ctrl+C)")
                    .on_press(|ui: &mut Ui| ui.send(RecallCommand::Copy)),
            )
            .child(
                icon_button(l, "item-reprocess", &icons::REFRESH, "Reprocess (Ctrl+R)")
                    .on_press(|ui: &mut Ui| ui.send(RecallCommand::Reprocess)),
            )
            .child(
                icon_button(l, "item-delete", &icons::TRASH, "Move to Trash (Ctrl+D)")
                    .on_press(|ui: &mut Ui| ui.send(RecallCommand::Delete)),
            );
    }
    bar.child(
        icon_button(l, "sheet-close", &icons::CLOSE, "Close (Esc)")
            .ml(14.0)
            .on_press(|ui: &mut Ui| ui.close_sheet()),
    )
}

fn stage(ui: &Ui, l: &Looks) -> El {
    let t = &l.theme;
    let base = col()
        .key("stage")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .padding(28.0)
        .center()
        .radius(CARD_RADIUS)
        .fill(t.stage);
    match &ui.recall.preview {
        Loadable::Empty | Loadable::Loading => base.child(spinner(l, 18.0)),
        Loadable::Failed(problem) => base.child(
            text(single_line(problem))
                .font(theme::ui(12.5, 400.0))
                .color(t.faint)
                .wrap()
                .max_w(360.0),
        ),
        Loadable::Ready(_) => match ui.images.preview() {
            Some(image) if image.error().is_none() => base.child(
                pressable(el(), "Enlarge the picture")
                    .key("preview")
                    .w_full()
                    .h_full()
                    .cursor(rune::Cursor::ZoomIn)
                    .pixels_fit(image.pixels(), SurfaceFit::Fit)
                    .help("Click to enlarge")
                    .on_press(|ui: &mut Ui| ui.lightbox = Some(false)),
            ),
            Some(image) => base.child(
                text(
                    image
                        .error()
                        .map_or_else(|| "Image failed to decode".to_string(), ToString::to_string),
                )
                .font(theme::ui(12.5, 400.0))
                .color(t.faint)
                .wrap()
                .max_w(360.0),
            ),
            None => base.child(spinner(l, 18.0)),
        },
    }
}

fn tag_chip(l: &Looks, name: &str, is_auto: bool) -> El {
    let t = &l.theme;
    let removed = name.to_string();
    let mut tag = row()
        .key(format!("tag-{name}"))
        .h(COMPACT_HEIGHT)
        .pl(10.0)
        .pr(SEGMENT_INSET)
        .center_y()
        .radius(CONTROL_RADIUS);
    tag = if is_auto {
        tag.border(1.0, t.line_strong)
    } else {
        tag.fill(t.selected)
    };
    tag = tag.child(
        text(name.to_string())
            .font(theme::ui(13.0, if is_auto { 450.0 } else { 500.0 }))
            .color(if is_auto { t.soft } else { t.ink })
            .pr(4.0),
    );
    let small =
        |key: String, name: String, source: &'static rune::Icon, wash: Color, lit: Color| {
            pressable(row(), &name)
                .key(key)
                .size(CHIP_BUTTON, CHIP_BUTTON)
                .center()
                .radius(SEGMENT_RADIUS)
                .hover_fill(wash)
                .hover_group()
                .help(name)
                .child(glyph(source, 11.0, t.faint).group_color(lit))
        };
    if is_auto {
        let accepted = name.to_string();
        tag = tag.child(
            small(
                format!("tag-accept-{name}"),
                "Keep this suggested tag".to_string(),
                &icons::CHECK,
                t.tint(),
                t.accent,
            )
            .on_press(move |ui: &mut Ui| ui.accept_tag(&accepted)),
        );
    }
    tag.child(
        small(
            format!("tag-remove-{name}"),
            format!("Remove {name}"),
            &icons::CLOSE,
            t.hover,
            t.ink,
        )
        .on_press(move |ui: &mut Ui| ui.remove_tag(&removed)),
    )
}

fn tags(ui: &Ui, l: &Looks, item: &ItemSummary) -> El {
    let t = &l.theme;
    let mut line = row().w_full().gap(6.0).flex_wrap().center_y();
    for tag in presentation::tags(item) {
        line = line.child(tag_chip(l, tag.name, tag.is_auto));
    }
    line.child(
        row()
            .h(COMPACT_HEIGHT)
            .w(124.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(CONTROL_RADIUS)
            .hover_fill(t.hover)
            .focus_border(t.ring())
            .border(1.0, Color::TRANSPARENT)
            .child(glyph(&icons::PLUS, 12.0, t.faint))
            .child(
                input(l, TAG, &ui.reading.tag, "Add tag")
                    .font(theme::ui(13.0, 400.0))
                    .on_edit(|ui: &mut Ui| &mut ui.reading.tag)
                    .on_submit(|ui: &mut Ui, _| ui.add_typed_tags())
                    .on_focus_change(|ui: &mut Ui, is_focused, _| {
                        if !is_focused {
                            ui.add_typed_tags();
                        }
                    }),
            ),
    )
}

fn file_row(l: &Looks, blob: &BlobSummary) -> El {
    let t = &l.theme;
    let (opened, saved) = (blob.clone(), blob.clone());
    let size = usize::try_from(blob.byte_size).unwrap_or(usize::MAX);
    surfaced(row(), &t.card)
        .key(format!("file-{}", blob.id))
        .w_full()
        .padding(MENU_INSET)
        .gap(4.0)
        .center_y()
        .child(
            row()
                .size(CONTROL_HEIGHT, CONTROL_HEIGHT)
                .center()
                .child(glyph(&icons::FILE, 17.0, t.soft)),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text(file_name(blob))
                        .font(theme::ui(13.5, 550.0))
                        .color(t.ink)
                        .truncate(),
                )
                .child(
                    row()
                        .gap(14.0)
                        .child(text(byte_size(size)).font(theme::meta()).color(t.soft))
                        .child(
                            text(blob.mime_type.clone())
                                .font(theme::meta())
                                .color(t.faint)
                                .truncate()
                                .shrink(),
                        ),
                ),
        )
        .child(
            icon_button(l, &format!("file-open-{}", blob.id), &icons::OPEN, "Open")
                .on_press(move |ui: &mut Ui| ui.open_blob(&opened)),
        )
        .child(
            icon_button(
                l,
                &format!("file-save-{}", blob.id),
                &icons::SAVE,
                "Save a copy",
            )
            .on_press(move |_: &mut Ui, tx: &mut Tx| Ui::save_blob(&saved, tx)),
        )
}

fn plugin_block(l: &Looks, block: &PreviewBlock) -> El {
    let t = &l.theme;
    match block {
        PreviewBlock::Heading { text: heading } => text(heading.clone())
            .font(theme::title(15.0))
            .color(t.ink)
            .wrap(),
        PreviewBlock::Text { text: body } => text(body.clone())
            .font(theme::ui(13.5, 400.0).lh(21.0))
            .color(t.soft)
            .wrap(),
        PreviewBlock::Code {
            language,
            text: code,
        } => {
            let slab = t.code;
            let mut block = surfaced(col(), &slab)
                .w_full()
                .padding(CODE_PAD)
                .gap(8.0)
                .radius(CONTROL_RADIUS);
            if let Some(language) = language {
                block = block.child(text(language.clone()).font(theme::meta()).color(slab.soft));
            }
            block.child(
                text(code.clone())
                    .font(theme::mono(12.0))
                    .color(slab.ink)
                    .wrap(),
            )
        }
        PreviewBlock::KeyValue { pairs } => {
            let mut table = col().w_full().px(4.0).pb(4.0).gap(7.0);
            for pair in pairs {
                table = table.child(
                    row()
                        .w_full()
                        .gap(14.0)
                        .child(
                            text(pair.key.clone())
                                .font(theme::ui(13.0, 400.0))
                                .color(t.faint)
                                .w(104.0)
                                .truncate(),
                        )
                        .child(
                            text(pair.value.clone())
                                .font(theme::ui(13.0, 400.0))
                                .color(t.ink)
                                .wrap()
                                .grow(1.0)
                                .shrink(),
                        ),
                );
            }
            table
        }
        PreviewBlock::Divider | PreviewBlock::Badge { .. } => rule(l),
    }
}

fn plugin_blocks(l: &Looks, preview: &PluginPreview) -> El {
    let t = &l.theme;
    let mut panel = panel(l, []).gap(12.0).child(
        row()
            .w_full()
            .px(4.0)
            .gap(8.0)
            .center_y()
            .child(glyph(&icons::PLUG, 13.0, t.soft))
            .child(
                text(
                    preview
                        .preview
                        .title
                        .clone()
                        .unwrap_or_else(|| preview.plugin_id.clone()),
                )
                .font(theme::ui(13.5, 600.0))
                .color(t.ink),
            )
            .child(spacer())
            .child(
                text(format!("from {}", preview.plugin_id))
                    .font(theme::meta())
                    .color(t.faint),
            ),
    );
    let mut badges: Vec<El> = Vec::new();
    let flush = |panel: El, badges: &mut Vec<El>| {
        if badges.is_empty() {
            panel
        } else {
            panel.child(
                row()
                    .w_full()
                    .gap(6.0)
                    .flex_wrap()
                    .center_y()
                    .children(badges.drain(..)),
            )
        }
    };
    for block in &preview.preview.blocks {
        if let PreviewBlock::Badge { label, tone } = block {
            let shown = match tone.unwrap_or(PreviewTone::Neutral) {
                PreviewTone::Neutral | PreviewTone::Accent => chip(l, label),
                PreviewTone::Success => chip(l, label).child(dot(5.0, t.success).ml(6.0)),
                PreviewTone::Warning => chip(l, label).child(dot(5.0, t.warning).ml(6.0)),
                PreviewTone::Danger => chip(l, label).child(dot(5.0, t.danger).ml(6.0)),
            };
            badges.push(shown);
            continue;
        }
        panel = flush(panel, &mut badges);
        panel = panel.child(plugin_block(l, block));
    }
    flush(panel, &mut badges)
}

fn title_field(ui: &Ui, l: &Looks, item: &ItemSummary, size: f32) -> El {
    let commit = |ui: &mut Ui, is_focused: bool, _: &mut Tx| {
        if !is_focused {
            ui.commit_edits();
        }
    };
    prose_input(
        l,
        TITLE,
        &ui.reading.title,
        &single_line(&presentation::title(item)),
        l.theme.ink,
    )
    .font(theme::display(size))
    .on_edit(|ui: &mut Ui| &mut ui.reading.title)
    .on_focus_change(commit)
}

fn note_field(ui: &Ui, l: &Looks) -> El {
    let t = &l.theme;
    let paper = t.note;
    let commit = |ui: &mut Ui, is_focused: bool, _: &mut Tx| {
        if !is_focused {
            ui.commit_edits();
        }
    };
    row()
        .w_full()
        .min_h(76.0)
        .px(14.0)
        .py(12.0)
        .items_start()
        .radius(CONTROL_RADIUS)
        .fill(paper.fill)
        .border(1.0, paper.edge)
        .focus_border(t.ring())
        .child(
            prose_input(l, NOTE, &ui.reading.note, "Add a note", paper.soft)
                .font(theme::note(14.5))
                .color(paper.ink)
                .caret(paper.ink, paper.ink.alpha(0.2))
                .return_inserts_newline(true)
                .on_edit(|ui: &mut Ui| &mut ui.reading.note)
                .on_focus_change(commit),
        )
}

fn source(l: &Looks, item: &ItemSummary) -> Option<El> {
    let t = &l.theme;
    let url = presentation::present(item.source_url.as_deref())?;
    Some(
        pressable(row(), "Open the source")
            .key("source-link")
            .gap(8.0)
            .center_y()
            .max_w_frac(1.0)
            .hover_group()
            .child(glyph(&icons::LINK, 13.0, t.faint).group_color(t.ink))
            .child(
                text(single_line(url))
                    .font(theme::ui(13.0, 400.0))
                    .color(t.soft)
                    .group_color(t.ink)
                    .truncate()
                    .shrink(),
            )
            .on_press(|ui: &mut Ui| ui.send(RecallCommand::OpenUrl)),
    )
}

fn summary(l: &Looks, words: &str, size: f32) -> El {
    text(words.to_string())
        .font(theme::note(size))
        .color(l.theme.soft)
        .wrap()
}

fn detail_body(ui: &Ui, l: &Looks, detail: &ItemDetail) -> Vec<El> {
    let t = &l.theme;
    let mut parts = Vec::new();
    for problem in presentation::enrichment_errors(detail) {
        parts.push(banner(l, t.warning, &problem));
    }
    if let Some(body) = presentation::body(detail) {
        let is_code = matches!(detail.summary.resolved_kind.as_str(), "snippet" | "code");
        parts.push(if is_code {
            surfaced(row(), &t.code).w_full().padding(CODE_PAD).child(
                text(body)
                    .font(theme::mono(12.5))
                    .color(t.code.ink)
                    .wrap()
                    .grow(1.0)
                    .shrink(),
            )
        } else {
            text(body).font(theme::prose()).color(t.ink).wrap()
        });
    }
    let files = attached(detail);
    if !files.is_empty() {
        parts.push(shelf(files.into_iter().map(|blob| file_row(l, blob))));
    }
    if let Some(preview) = &ui.recall.custom_preview {
        parts.push(plugin_blocks(l, preview));
    }
    parts
}

fn details(ui: &Ui, l: &Looks, selected: &ItemSummary, item: &ItemSummary, title: f32) -> El {
    let t = &l.theme;
    let is_current = ui.reading.item_id() == Some(selected.id.as_str());
    let mut page = col().w_full().gap(24.0);
    let mut heading = col().w_full().gap(10.0);
    heading = if is_current {
        heading.child(row().w_full().child(title_field(ui, l, item, title)))
    } else {
        heading.child(
            text(single_line(&presentation::title(item)))
                .font(theme::display(title))
                .color(t.ink)
                .wrap(),
        )
    };
    page = page.child(heading.children(source(l, item)));
    if let Some(words) = presentation::summary(item) {
        page = page.child(summary(
            l,
            words,
            if title > TITLE_BESIDE { 17.0 } else { 15.0 },
        ));
    }
    if is_current {
        page = page.child(tags(ui, l, item)).child(note_field(ui, l));
    }
    match &ui.recall.detail {
        Loadable::Ready(detail) if detail.summary.id == selected.id => {
            page = page.children(detail_body(ui, l, detail));
        }
        Loadable::Failed(problem) => page = page.child(banner(l, t.danger, problem)),
        _ => {
            page = page.child(row().w_full().py(20.0).center().child(spinner(l, 16.0)));
        }
    }
    page
}

#[must_use]
pub fn sheet(ui: &Ui, l: &Looks, size: (f32, f32)) -> Option<El> {
    let t = &l.theme;
    let selected = ui.recall.selected_item()?;
    let is_current = ui.reading.item_id() == Some(selected.id.as_str());
    let item = ui
        .reading
        .item
        .as_ref()
        .filter(|_| is_current)
        .unwrap_or(selected);
    let (width, height) = size;
    let has_picture = item.preview_blob_id.is_some();
    let room = (width - 2.0 * SHEET_MARGIN).max(320.0);
    let sheet_width = room.min(if has_picture {
        PICTURE_SHEET
    } else {
        TEXT_SHEET
    });
    let sheet_height = (height - 2.0 * SHEET_MARGIN + 8.0).max(320.0);
    let body = if has_picture && sheet_width >= 760.0 {
        let panel = (sheet_width * 0.36).clamp(340.0, 430.0);
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .pl(STAGE_INSET)
            .pb(STAGE_INSET)
            .child(stage(ui, l))
            .child(col().w(panel).h_full().min_h(0.0).child(scroller(
                l,
                "sheet-scroll",
                col().w_full().px(28.0).pt(16.0).pb(40.0).child(details(
                    ui,
                    l,
                    selected,
                    item,
                    TITLE_BESIDE,
                )),
            )))
    } else {
        let mut column = col().w_full().max_w(READING_WIDTH);
        if has_picture {
            column = column.child(stage(ui, l).w_full().h(320.0).mb(28.0));
        }
        col().w_full().grow(1.0).min_h(0.0).child(scroller(
            l,
            "sheet-scroll",
            col()
                .w_full()
                .px(48.0)
                .pt(28.0)
                .pb(64.0)
                .items_center()
                .child(column.child(details(ui, l, selected, item, TITLE_ALONE))),
        ))
    };
    let panel = col()
        .key("sheet")
        .w(sheet_width)
        .h(sheet_height)
        .radius(SHEET_RADIUS)
        .fill(t.raised)
        .border(1.0, t.line_strong)
        .shadow(32.0, 90.0, t.shadow)
        .clip_rounded(SHEET_RADIUS)
        .modal_tx(true, |ui: &mut Ui, _| ui.close_sheet())
        .child(header(ui, l, item))
        .child(body);
    Some(
        col()
            .key("sheet-scrim")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .size(width, height)
            .center()
            .fill(t.scrim)
            .child(panel),
    )
}

fn dark_button(key: &str, name: &str) -> El {
    pressable(row(), name)
        .key(key)
        .h(CONTROL_HEIGHT)
        .px(14.0)
        .center()
        .radius(CONTROL_RADIUS)
        .fill(light_ink().alpha(0.09))
        .hover_fill(light_ink().alpha(0.16))
        .focus_ring(RING_WIDTH, 1.0, light_ink())
        .child(
            text(name)
                .font(theme::ui(13.0, 550.0))
                .color(light_ink().alpha(0.88)),
        )
}

#[must_use]
pub fn lightbox(ui: &Ui, _l: &Looks, is_zoomed: bool, size: (f32, f32)) -> Option<El> {
    let image = ui.images.preview()?;
    let stage = if let (true, Some([wide, tall])) = (is_zoomed, image.size()) {
        el().key("lightbox-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll_xy()
            .child(
                el().size(pixels(wide), pixels(tall))
                    .pixels_fit(image.pixels(), SurfaceFit::Fit),
            )
    } else {
        el().w_full()
            .grow(1.0)
            .min_h(0.0)
            .pixels_fit(image.pixels(), SurfaceFit::Fit)
    };
    let title = ui
        .recall
        .selected_item()
        .map_or_default(|item| single_line(&presentation::title(item)));
    let bar = row()
        .w_full()
        .h(SHEET_BAR)
        .pl(SHEET_RADIUS)
        .pr(SHEET_INSET)
        .gap(8.0)
        .center_y()
        .child(
            text(title)
                .font(theme::title(14.5))
                .color(light_ink())
                .truncate()
                .grow(1.0)
                .shrink(),
        )
        .children(image.size().map(|[wide, tall]| {
            text(format!("{wide} × {tall}"))
                .font(theme::ui(12.5, 400.0))
                .color(light_ink().alpha(0.55))
                .pr(6.0)
        }))
        .child(
            dark_button(
                "lightbox-zoom",
                if is_zoomed { "Fit" } else { "Actual size" },
            )
            .on_press(|ui: &mut Ui| {
                ui.lightbox = ui.lightbox.map(|is_zoomed| !is_zoomed);
            }),
        )
        .child(dark_button("lightbox-close", "Close").on_press(|ui: &mut Ui| ui.lightbox = None));
    Some(
        col()
            .key("lightbox")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .size(size.0, size.1)
            .fill(Color::srgb(0x0011_0f0e).alpha(0.98))
            .modal_tx(false, |ui: &mut Ui, _| ui.lightbox = None)
            .child(bar)
            .child(
                pressable(col(), "Toggle the zoom")
                    .key("lightbox-stage")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .px(32.0)
                    .pb(32.0)
                    .child(stage)
                    .on_press(|ui: &mut Ui| {
                        ui.lightbox = ui.lightbox.map(|is_zoomed| !is_zoomed);
                    }),
            ),
    )
}
