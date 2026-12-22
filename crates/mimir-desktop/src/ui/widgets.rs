use rune::{Color, Cursor, El, Icon, ScrollSpec, TextEdit, col, el, icon, row, text, text_input};
use rune_kit::Loader;

use super::icons;
use super::state::Looks;
use super::theme::{
    self, CARD_RADIUS, COMPACT_HEIGHT, CONTROL_HEIGHT, CONTROL_RADIUS, FIELD_HEIGHT, KEY_HEIGHT,
    KEY_RADIUS, Material, RING_WIDTH, SEGMENT_HEIGHT, SEGMENT_INSET, SEGMENT_RADIUS, SHEET_INSET,
    SHEET_RADIUS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Emphasis {
    Primary,
    Quiet,
    Ghost,
    Danger,
}

#[must_use]
pub fn span(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX))
}

#[must_use]
pub fn pixels(length: u32) -> f32 {
    f32::from(u16::try_from(length).unwrap_or(u16::MAX))
}

#[must_use]
pub fn glyph(source: &'static Icon, size: f32, color: Color) -> El {
    icon(source, size).color(color)
}

#[must_use]
pub fn dot(size: f32, color: Color) -> El {
    el().size(size, size).radius(size / 2.0).fill(color)
}

#[must_use]
pub fn mark(ink: Color, gem: Color, size: f32) -> El {
    el().size(size, size)
        .child(icon(&icons::MARK, size).color(ink))
        .child(
            icon(&icons::MARK_GEM, size)
                .color(gem)
                .pin(Some(0.0), Some(0.0), None, None),
        )
}

#[must_use]
pub fn pressable(element: El, name: &str) -> El {
    element
        .role("button")
        .label(name)
        .focusable(true)
        .cursor(Cursor::Pointer)
}

#[must_use]
pub fn button(l: &Looks, key: &str, name: &str, emphasis: Emphasis) -> El {
    let t = &l.theme;
    let (fill, ink, edge, hover) = match emphasis {
        Emphasis::Primary => (t.ink, t.bg, t.ink, t.ink.mix(t.bg, 0.16)),
        Emphasis::Quiet => (t.card.fill, t.ink, t.line_strong, t.card.hover),
        Emphasis::Ghost => (Color::TRANSPARENT, t.soft, Color::TRANSPARENT, t.hover),
        Emphasis::Danger => (
            t.danger.alpha(0.1),
            t.danger,
            t.danger.alpha(0.4),
            t.danger.alpha(0.18),
        ),
    };
    pressable(row(), name)
        .key(key)
        .h(CONTROL_HEIGHT)
        .px(16.0)
        .gap(8.0)
        .center()
        .radius(CONTROL_RADIUS)
        .fill(fill)
        .border(1.0, edge)
        .hover_fill(hover)
        .focus_ring(RING_WIDTH, 1.0, t.ring())
        .child(text(name).font(theme::ui(13.0, 600.0)).color(ink))
}

#[must_use]
pub fn icon_button(l: &Looks, key: &str, source: &'static Icon, name: &str) -> El {
    let t = &l.theme;
    pressable(row(), name)
        .key(key)
        .size(CONTROL_HEIGHT, CONTROL_HEIGHT)
        .center()
        .radius(CONTROL_RADIUS)
        .hover_fill(t.hover)
        .focus_ring(RING_WIDTH, 1.0, t.ring())
        .help(name)
        .child(glyph(source, 16.0, t.soft).group_color(t.ink))
        .hover_group()
}

#[must_use]
pub fn link(l: &Looks, key: &str, name: &str) -> El {
    let t = &l.theme;
    pressable(row(), name)
        .key(key)
        .h(COMPACT_HEIGHT)
        .px(10.0)
        .center()
        .radius(CONTROL_RADIUS)
        .hover_fill(t.hover)
        .focus_ring(RING_WIDTH, 1.0, t.ring())
        .hover_group()
        .child(
            text(name)
                .font(theme::ui(13.0, 550.0))
                .color(t.soft)
                .group_color(t.ink),
        )
}

#[must_use]
pub fn chip(l: &Looks, name: &str) -> El {
    let t = &l.theme;
    row()
        .h(COMPACT_HEIGHT)
        .px(10.0)
        .center()
        .radius(CONTROL_RADIUS)
        .fill(t.hover)
        .child(text(name).font(theme::ui(12.0, 500.0)).color(t.soft))
}

#[must_use]
pub fn status(l: &Looks, name: &str, color: Color) -> El {
    row()
        .gap(7.0)
        .center_y()
        .child(dot(6.0, color))
        .child(text(name).font(theme::ui(12.5, 500.0)).color(l.theme.soft))
}

#[must_use]
pub fn banner(l: &Looks, color: Color, message: &str) -> El {
    let t = &l.theme;
    row()
        .w_full()
        .px(14.0)
        .py(10.0)
        .gap(10.0)
        .items_start()
        .radius(CONTROL_RADIUS)
        .fill(color.alpha(0.12))
        .child(dot(6.0, color).mt(7.0))
        .child(
            text(message)
                .font(theme::ui(13.0, 450.0).lh(20.0))
                .color(t.ink)
                .wrap()
                .grow(1.0)
                .shrink(),
        )
}

#[must_use]
pub fn input(l: &Looks, key: &str, edit: &TextEdit, hint: &str) -> El {
    let t = &l.theme;
    text_input(edit, theme::ui(14.0, 400.0))
        .key(key)
        .color(t.ink)
        .caret(t.accent, t.accent.alpha(0.28))
        .placeholder(hint, t.faint)
        .single_line()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
}

#[must_use]
pub fn prose_input(l: &Looks, key: &str, edit: &TextEdit, hint: &str, hint_color: Color) -> El {
    let t = &l.theme;
    text_input(edit, theme::ui(14.0, 400.0))
        .key(key)
        .color(t.ink)
        .caret(t.accent, t.accent.alpha(0.28))
        .placeholder(hint, hint_color)
        .wrap()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
}

#[must_use]
pub fn surfaced(element: El, material: &Material) -> El {
    element
        .radius(CARD_RADIUS)
        .fill(material.fill)
        .border(1.0, material.edge)
}

#[must_use]
pub fn shelf(rows: impl IntoIterator<Item = El>) -> El {
    col().w_full().gap(8.0).children(rows)
}

#[must_use]
pub fn panel(l: &Looks, content: impl IntoIterator<Item = El>) -> El {
    let card = &l.theme.card;
    col()
        .w_full()
        .padding(SHEET_INSET)
        .gap(16.0)
        .radius(SHEET_RADIUS)
        .fill(card.fill)
        .border(1.0, card.edge)
        .children(content)
}

#[must_use]
pub fn toggle_row(l: &Looks, switch: El, name: &str, detail: &str) -> El {
    setting_row(l, switch, name, detail).px(4.0).py(4.0)
}

#[must_use]
pub fn setting_row(l: &Looks, control: El, name: &str, detail: &str) -> El {
    let t = &l.theme;
    row()
        .w_full()
        .gap(24.0)
        .py(16.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(text(name).font(theme::ui(14.0, 600.0)).color(t.ink))
                .child(
                    text(detail)
                        .font(theme::ui(13.0, 400.0).lh(19.0))
                        .color(t.soft)
                        .wrap(),
                ),
        )
        .child(control)
}

#[must_use]
pub fn boxed(l: &Looks, field: El) -> El {
    let t = &l.theme;
    row()
        .w_full()
        .min_h(FIELD_HEIGHT)
        .px(12.0)
        .py(8.0)
        .center_y()
        .radius(CONTROL_RADIUS)
        .fill(t.field)
        .border(1.0, t.line_strong)
        .hover_border(t.ink.alpha(0.32))
        .focus_border(t.ring())
        .child(field)
}

#[must_use]
pub fn labeled(l: &Looks, name: &str, hint: Option<&str>, control: El) -> El {
    let mut heading = row()
        .px(4.0)
        .gap(8.0)
        .items_baseline()
        .child(text(name).font(theme::ui(13.0, 550.0)).color(l.theme.ink));
    if let Some(hint) = hint {
        heading = heading.child(
            text(hint)
                .font(theme::ui(12.5, 400.0))
                .color(l.theme.faint)
                .truncate()
                .shrink(),
        );
    }
    col().w_full().gap(8.0).child(heading).child(control)
}

#[must_use]
pub fn segments(l: &Looks, options: impl IntoIterator<Item = El>) -> El {
    row()
        .self_start()
        .padding(SEGMENT_INSET)
        .gap(2.0)
        .radius(CONTROL_RADIUS)
        .fill(l.theme.sunken)
        .flex_wrap()
        .children(options)
}

#[must_use]
pub fn segment(l: &Looks, key: &str, name: &str, is_active: bool) -> El {
    let t = &l.theme;
    let mut option = pressable(row(), name)
        .key(key)
        .h(SEGMENT_HEIGHT)
        .px(12.0)
        .center()
        .radius(SEGMENT_RADIUS)
        .focus_ring(RING_WIDTH, 1.0, t.ring())
        .child(
            text(name)
                .font(theme::ui(13.0, if is_active { 550.0 } else { 450.0 }))
                .color(if is_active { t.ink } else { t.soft }),
        );
    if is_active {
        option = option.fill(t.lifted()).border(1.0, t.line_strong);
    } else {
        option = option.hover_fill(t.hover);
    }
    option
}

#[must_use]
pub fn tab(l: &Looks, key: &str, name: &str, count: Option<u64>, is_active: bool) -> El {
    let t = &l.theme;
    let mut tab = pressable(row(), name)
        .key(key)
        .h(COMPACT_HEIGHT + 2.0)
        .px(12.0)
        .gap(7.0)
        .center_y()
        .radius(CONTROL_RADIUS)
        .hover_group()
        .focus_ring(RING_WIDTH, -RING_WIDTH, t.ring())
        .child(
            text(name)
                .font(theme::ui(13.5, if is_active { 600.0 } else { 450.0 }))
                .color(if is_active { t.ink } else { t.soft })
                .group_color(t.ink),
        );
    if let Some(count) = count {
        tab = tab.child(
            text(count.to_string())
                .font(theme::meta())
                .color(if is_active { t.soft } else { t.faint }),
        );
    }
    if is_active {
        tab.fill(t.selected)
    } else {
        tab.hover_fill(t.hover)
    }
}

#[must_use]
pub fn spinner(l: &Looks, size: f32) -> El {
    Loader::new()
        .essential(true)
        .size(size)
        .color(l.theme.soft)
        .build(&l.kit)
}

#[must_use]
#[track_caller]
pub fn scroller(l: &Looks, key: &str, content: El) -> El {
    l.kit.scroll_bar(
        content
            .key(key)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .grow(1.0)
            .shrink()
            .min_h(0.0),
    )
}

#[must_use]
pub fn rule(l: &Looks) -> El {
    el().w_full().h(1.0).fill(l.theme.line)
}

#[must_use]
pub fn empty(l: &Looks, source: &'static Icon, headline: &str, detail: &str) -> El {
    empty_with(l, glyph(source, 28.0, l.theme.faint), headline, detail)
}

#[must_use]
pub fn empty_with(l: &Looks, emblem: El, headline: &str, detail: &str) -> El {
    let t = &l.theme;
    col()
        .w_full()
        .grow(1.0)
        .center()
        .gap(12.0)
        .padding(48.0)
        .child(emblem.mb(4.0))
        .child(text(headline).font(theme::display(20.0)).color(t.ink))
        .child(
            text(detail)
                .font(theme::ui(14.0, 400.0).lh(21.0))
                .color(t.faint)
                .align(rune::Align::Center)
                .wrap()
                .max_w(380.0),
        )
}

#[must_use]
pub fn keycap(l: &Looks, name: &str) -> El {
    let t = &l.theme;
    row()
        .h(KEY_HEIGHT)
        .px(7.0)
        .center()
        .radius(KEY_RADIUS)
        .fill(t.hover)
        .child(text(name).font(theme::ui(11.5, 500.0)).color(t.faint))
}

pub type Lens = fn(&mut super::state::Ui) -> Option<&mut TextEdit>;

#[must_use]
pub fn text_field(l: &Looks, key: &str, edit: &TextEdit, hint: &str, lens: Lens) -> El {
    boxed(
        l,
        input(l, key, edit, hint)
            .on_edit_opt(lens)
            .on_input_change(|ui: &mut super::state::Ui, _| ui.settings.touch()),
    )
}
