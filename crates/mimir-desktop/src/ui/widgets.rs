use rune::{
    Color, Cursor, El, Icon, LiveRegion, ScrollSpec, TextEdit, col, el, icon, row, text, text_input,
};
use rune_kit::Loader;

use super::state::Looks;
use super::theme::{
    self, CARD_RADIUS, COMPACT_HEIGHT, CONTROL_HEIGHT, CONTROL_RADIUS, FIELD_HEIGHT, KEY_HEIGHT,
    KEY_RADIUS, Material, RING_WIDTH, SEGMENT_HEIGHT, SEGMENT_INSET, SEGMENT_RADIUS,
};

const FIELD_PAD_X: f32 = 12.0;
const FIELD_PAD_Y: f32 = 8.0;
const ICON: f32 = 16.0;
pub const ICON_INSET: f32 = (CONTROL_HEIGHT - ICON) / 2.0;
pub const LINK_INSET: f32 = 10.0;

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
        Emphasis::Primary => (t.ink, t.bg, Color::TRANSPARENT, t.ink.mix(t.bg, 0.14)),
        Emphasis::Quiet => (t.raised, t.ink, Color::TRANSPARENT, t.selected),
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
        .child(glyph(source, ICON, t.soft).group_color(t.ink))
        .hover_group()
}

#[must_use]
pub fn link(l: &Looks, key: &str, name: &str) -> El {
    let t = &l.theme;
    pressable(row(), name)
        .key(key)
        .h(COMPACT_HEIGHT)
        .px(LINK_INSET)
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
                .wrap_anywhere()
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
        .wrap_anywhere()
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
pub fn listed(l: &Looks, element: El) -> El {
    element
        .w_full()
        .border_sides([0.0, 0.0, 1.0, 0.0], l.theme.line)
}

#[must_use]
pub fn shelf(rows: impl IntoIterator<Item = El>) -> El {
    let rows: Vec<El> = rows.into_iter().collect();
    let last = rows.len().saturating_sub(1);
    let rows = rows.into_iter().enumerate().map(|(index, row)| {
        let row = if index == 0 { row.pt(0.0) } else { row };
        if index == last {
            row.pb(0.0).border_sides([0.0; 4], Color::TRANSPARENT)
        } else {
            row
        }
    });
    col().w_full().children(rows)
}

#[must_use]
pub fn group(content: impl IntoIterator<Item = El>) -> El {
    col().w_full().gap(20.0).children(content)
}

#[derive(Debug, Clone, Copy)]
pub enum Word<'a> {
    Silent,
    Hint(&'a str, &'a str),
    Noted(&'a str),
    Busy(&'a str),
    Said(Color, &'a str),
}

#[must_use]
pub fn problem_word<'a>(l: &Looks, is_saving: bool, problem: Option<&'a String>) -> Word<'a> {
    match problem {
        _ if is_saving => Word::Busy("Saving…"),
        Some(problem) => Word::Said(l.theme.danger, problem),
        None => Word::Silent,
    }
}

#[must_use]
pub fn settings_word<'a>(
    l: &Looks,
    is_saving: bool,
    problem: Option<&'a String>,
    is_changed: bool,
) -> Word<'a> {
    match problem_word(l, is_saving, problem) {
        Word::Silent if is_changed => Word::Noted("Not saved yet"),
        word => word,
    }
}

#[must_use]
pub fn actions(l: &Looks, word: Word<'_>, buttons: impl IntoIterator<Item = El>) -> El {
    let line = |words: &str, color: Color| {
        text(words.to_string())
            .font(theme::ui(12.5, 450.0).lh(17.0))
            .color(color)
            .wrap_anywhere()
            .max_lines(2)
            .shrink()
            .min_w(0.0)
    };
    let side = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .live_region(LiveRegion::Polite);
    let said = match word {
        Word::Silent => side,
        Word::Hint(key, words) => side.child(keycap(l, key)).child(line(words, l.theme.faint)),
        Word::Noted(words) => side.child(line(words, l.theme.faint)),
        Word::Busy(words) => side
            .child(spinner(l, 14.0))
            .child(line(words, l.theme.soft)),
        Word::Said(color, words) => side
            .child(dot(6.0, color))
            .child(line(words, l.theme.ink).help_when_truncated(words)),
    };
    row()
        .w_full()
        .h(CONTROL_HEIGHT)
        .gap(8.0)
        .center_y()
        .child(said)
        .children(buttons)
}

#[must_use]
pub fn toggle_row(l: &Looks, switch: El, name: &str, detail: &str) -> El {
    let t = &l.theme;
    row()
        .w_full()
        .gap(24.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(text(name).font(theme::ui(14.0, 500.0)).color(t.ink))
                .child(
                    text(detail)
                        .font(theme::ui(13.0, 400.0).lh(19.0))
                        .color(t.soft)
                        .wrap_anywhere(),
                ),
        )
        .child(switch)
}

#[must_use]
pub fn boxed(l: &Looks, field: El) -> El {
    let t = &l.theme;
    row()
        .w_full()
        .min_h(FIELD_HEIGHT)
        .center_y()
        .radius(CONTROL_RADIUS)
        .fill(t.raised)
        .hover_fill(t.selected)
        .border(1.0, t.line)
        .focus_border(t.ring())
        .child(field.px(FIELD_PAD_X).py(FIELD_PAD_Y))
}

#[must_use]
#[track_caller]
pub fn prose_area(l: &Looks, key: &str, heights: (f32, f32), pad: f32, field: El) -> El {
    let (least, most) = heights;
    let page = col().w_full().child(
        row()
            .w_full()
            .child(field.min_h(least).reveal_caret_on_focus(true)),
    );
    col()
        .w_full()
        .min_h(least)
        .max_h(most)
        .child(fitted_scroller(l, key, page.scroll_margin(pad)))
}

#[must_use]
pub fn labeled(l: &Looks, name: &str, hint: Option<&str>, control: El) -> El {
    let mut heading = row()
        .gap(8.0)
        .items_baseline()
        .child(text(name).font(theme::ui(13.5, 500.0)).color(l.theme.ink));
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
pub fn segments(l: &Looks, name: &str, options: impl IntoIterator<Item = El>) -> El {
    row()
        .role("radiogroup")
        .label(name)
        .self_start()
        .max_w_frac(1.0)
        .padding(SEGMENT_INSET)
        .gap(2.0)
        .radius(CONTROL_RADIUS)
        .fill(l.theme.raised)
        .flex_wrap()
        .children(options)
}

#[must_use]
pub fn segment(l: &Looks, key: &str, name: &str, is_active: bool) -> El {
    let t = &l.theme;
    let mut option = pressable(row(), name)
        .role("radio")
        .checked(is_active)
        .key(key)
        .h(SEGMENT_HEIGHT)
        .max_w_frac(1.0)
        .px(10.0)
        .center()
        .radius(SEGMENT_RADIUS)
        .focus_ring(RING_WIDTH, 1.0, t.ring())
        .child(
            text(name)
                .font(theme::ui(13.0, 500.0))
                .color(if is_active { t.ink } else { t.soft })
                .truncate()
                .shrink(),
        );
    if is_active {
        option = option.fill(t.selected);
    } else {
        option = option.hover_fill(t.hover);
    }
    option
}

#[must_use]
pub fn tab(l: &Looks, key: &str, name: &str, count: Option<u64>, is_active: bool) -> El {
    let t = &l.theme;
    let mut tab = pressable(row(), name)
        .role("tab")
        .checked(is_active)
        .key(key)
        .h(COMPACT_HEIGHT + 2.0)
        .gap(7.0)
        .center_y()
        .hover_group()
        .focus_ring(RING_WIDTH, -RING_WIDTH, t.ring())
        .child(
            text(name)
                .font(theme::ui(13.5, 500.0))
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
        tab.border_sides([0.0, 0.0, 3.0, 0.0], t.accent)
    } else {
        tab.border_sides([0.0, 0.0, 3.0, 0.0], Color::TRANSPARENT)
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
    fitted_scroller(l, key, content.grow(1.0))
}

#[must_use]
#[track_caller]
pub fn fitted_scroller(l: &Looks, key: &str, content: El) -> El {
    l.kit.scroll_bar(
        content
            .key(key)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .shrink()
            .min_h(0.0),
    )
}

#[must_use]
pub fn rule(l: &Looks) -> El {
    el().w_full().h(1.0).fill(l.theme.line)
}

#[must_use]
pub fn message(l: &Looks, headline: &str, detail: Option<&str>) -> El {
    let t = &l.theme;
    col()
        .max_w(400.0)
        .gap(8.0)
        .items_center()
        .child(text(headline).font(theme::display(18.0)).color(t.ink))
        .children(detail.map(|detail| {
            text(detail)
                .font(theme::ui(14.0, 400.0).lh(21.0))
                .color(t.faint)
                .align(rune::Align::Center)
                .wrap_anywhere()
        }))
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
pub fn text_field(
    l: &Looks,
    (key, name): (&str, &str),
    edit: &TextEdit,
    hint: &str,
    lens: Lens,
) -> El {
    boxed(
        l,
        input(l, key, edit, hint)
            .label(name)
            .on_edit_opt(lens)
            .on_input_change(|ui: &mut super::state::Ui, _| ui.settings.touch()),
    )
}
