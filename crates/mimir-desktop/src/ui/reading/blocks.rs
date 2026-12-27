use mimir_cli::presentation::{self, byte_size};
use mimir_plugin_rt::{PluginPreview, PreviewBlock, PreviewTone};
use mimir_protocol::{BlobSummary, ItemSummary};
use rune::{Color, El, Tx, col, row, text};

use super::super::actions::TAG;
use super::super::state::{Looks, Ui};
use super::super::theme::{self, CARD_RADIUS, COMPACT_HEIGHT, CONTROL_RADIUS, RING_WIDTH};
use super::super::widgets::{glyph, icon_button, input, pressable, rule, surfaced};
use super::super::{content, icons};
use crate::files::file_name;

const CODE_PAD: f32 = 16.0;
const TAG_BUTTON: f32 = 24.0;

fn tag_label(l: &Looks, name: &str, is_auto: bool) -> El {
    let t = &l.theme;
    let removed = name.to_string();
    let word = text(format!("#{name}"))
        .font(theme::ui(14.0, 500.0))
        .truncate()
        .shrink()
        .min_w(0.0);
    let word = if is_auto {
        let accepted = name.to_string();
        pressable(row(), &format!("Keep the suggested tag {name}"))
            .key(format!("tag-accept-{name}"))
            .h_full()
            .shrink()
            .min_w(0.0)
            .center_y()
            .focus_ring(RING_WIDTH, 0.0, t.ring())
            .help("Suggested. Click to keep it")
            .child(word.color(t.faint).group_color(t.ink))
            .on_press(move |ui: &mut Ui| ui.accept_tag(&accepted))
    } else {
        word.color(t.soft)
    };
    row()
        .key(format!("tag-{name}"))
        .max_w_frac(1.0)
        .h(COMPACT_HEIGHT)
        .center_y()
        .hover_group()
        .child(word)
        .child(
            pressable(row(), &format!("Remove {name}"))
                .key(format!("tag-remove-{name}"))
                .size(TAG_BUTTON, TAG_BUTTON)
                .mx(-4.0)
                .center()
                .hover_fill(t.hover)
                .focus_ring(RING_WIDTH, 0.0, t.ring())
                .help(format!("Remove {name}"))
                .child(glyph(&icons::CLOSE, 11.0, t.soft).group_opacity(0.0, 1.0))
                .on_press(move |ui: &mut Ui| ui.remove_tag(&removed)),
        )
}

pub(super) fn tags(ui: &Ui, l: &Looks, item: &ItemSummary) -> El {
    let t = &l.theme;
    let mut line = row().w_full().gap(4.0).flex_wrap().center_y();
    for tag in presentation::tags(item) {
        line = line.child(tag_label(l, tag.name, tag.is_auto));
    }
    line.child(
        row()
            .h(COMPACT_HEIGHT)
            .w(124.0)
            .ml(-9.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(CONTROL_RADIUS)
            .focus_border(t.ring())
            .border(1.0, Color::TRANSPARENT)
            .child(glyph(&icons::PLUS, 12.0, t.faint))
            .child(
                input(l, TAG, &ui.reading.tag, "Add tag")
                    .label("Add tag")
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

pub(super) fn file_row(l: &Looks, blob: &BlobSummary, is_title: bool) -> El {
    let t = &l.theme;
    let name = file_name(blob);
    let shown = if is_title {
        content::file_type(&name)
    } else {
        name
    };
    let (opened, saved) = (blob.clone(), blob.clone());
    let size = usize::try_from(blob.byte_size).unwrap_or(usize::MAX);
    row()
        .key(format!("file-{}", blob.id))
        .w_full()
        .pl(16.0)
        .pr(8.0)
        .py(10.0)
        .gap(4.0)
        .center_y()
        .radius(CARD_RADIUS)
        .fill(t.surface)
        .child(glyph(&icons::FILE, 18.0, t.soft).mr(10.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text(shown)
                        .font(theme::ui(14.0, 500.0))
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
            .wrap_anywhere(),
        PreviewBlock::Text { text: body } => text(body.clone())
            .font(theme::ui(13.5, 400.0).lh(21.0))
            .color(t.soft)
            .wrap_anywhere(),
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
                    .wrap_anywhere(),
            )
        }
        PreviewBlock::KeyValue { pairs } => {
            let mut table = col().w_full().gap(7.0);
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
                                .wrap_anywhere()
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

fn badge(l: &Looks, label: &str, tone: PreviewTone) -> El {
    let t = &l.theme;
    let color = match tone {
        PreviewTone::Neutral | PreviewTone::Accent => t.soft,
        PreviewTone::Success => t.success,
        PreviewTone::Warning => t.warning,
        PreviewTone::Danger => t.danger,
    };
    text(label.to_string())
        .font(theme::ui(13.0, 500.0))
        .color(color)
}

pub(super) fn plugin_blocks(l: &Looks, preview: &PluginPreview) -> El {
    let t = &l.theme;
    let title = preview.preview.title.as_ref().unwrap_or(&preview.plugin_id);
    let mut section = col().w_full().gap(10.0).child(rule(l).mb(6.0)).child(
        row().child(
            text(title.clone())
                .font(theme::ui(13.5, 600.0))
                .color(t.ink)
                .help(format!("From {}", preview.plugin_id)),
        ),
    );
    let is_badge = |block: &PreviewBlock| matches!(block, PreviewBlock::Badge { .. });
    for blocks in preview
        .preview
        .blocks
        .chunk_by(|a, b| is_badge(a) && is_badge(b))
    {
        section = section.child(if is_badge(&blocks[0]) {
            row()
                .w_full()
                .gap(16.0)
                .flex_wrap()
                .children(blocks.iter().filter_map(|block| match block {
                    PreviewBlock::Badge { label, tone } => {
                        Some(badge(l, label, tone.unwrap_or(PreviewTone::Neutral)))
                    }
                    _ => None,
                }))
        } else {
            plugin_block(l, &blocks[0])
        });
    }
    section
}
