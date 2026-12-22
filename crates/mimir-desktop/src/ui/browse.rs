use mimir_cli::presentation::{self, single_line};
use mimir_protocol::ItemSummary;
use rune::{Align, ClipboardContent, Color, El, Side, SurfaceFit, col, el, row, text};

use super::actions::{SEARCH, card_key};
use super::icons::{self, kind_name};
use super::state::{Looks, Ui};
use super::theme::{
    self, CARD_RADIUS, CONTROL_HEIGHT, CONTROL_RADIUS, GUTTER, KEY_HEIGHT, KEY_INSET, KEY_RADIUS,
    MENU_INSET, MENU_RADIUS, Material, RING_WIDTH, SECTION_GAP,
};
use super::widgets::{
    Emphasis, banner, button, empty, empty_with, glyph, input, keycap, mark, pixels, pressable,
    scroller, span, spinner, surfaced,
};
use crate::palette::PaletteEntry;
use crate::recall::{ConnectionStatus, RecallCommand};
use crate::services::WindowCommand;

const COLUMN_WIDTH: f32 = 248.0;
const WALL_GAP: f32 = 16.0;
const MAX_COLUMNS: usize = 6;
const MAX_CARD_TAGS: usize = 3;
const CARD_PAD: f32 = 18.0;
const TITLE_LINE: f32 = 22.0;
const BODY_LINE: f32 = 20.0;
const NOTE_LINE: f32 = 23.0;
const CODE_LINE: f32 = 19.0;
const META_LINE: f32 = 17.0;
const NOTE_LINES: f32 = 9.0;
const CODE_LINES: usize = 9;
const SEARCH_MAX: f32 = 560.0;

fn on_picture() -> Color {
    Color::srgb(0x00f7_f3ee)
}

#[must_use]
pub fn is_compact(window: f32) -> bool {
    window < 1080.0
}

#[must_use]
pub fn side_width(window: f32) -> f32 {
    if is_compact(window) { 216.0 } else { 284.0 }
}

#[must_use]
pub fn search_width(window: f32) -> f32 {
    let room = window - 2.0 * side_width(window) - 32.0 - 2.0 * GUTTER;
    room.clamp(220.0, SEARCH_MAX)
}

#[must_use]
pub fn search_bar(ui: &Ui, l: &Looks, width: f32) -> El {
    let t = &l.theme;
    let field = input(l, SEARCH, &ui.search, "Search")
        .font(theme::ui(14.0, 400.0))
        .on_edit(|ui: &mut Ui| &mut ui.search)
        .on_input_change(|ui: &mut Ui, _| ui.search_edited())
        .on_input_paste(|ui: &mut Ui, content: &ClipboardContent, _| {
            let is_image = content.image().is_some();
            if is_image {
                ui.request(WindowCommand::Capture);
            }
            is_image
        });
    let mut status = row().gap(8.0).center_y();
    if ui.recall.searching {
        status = status.child(spinner(l, 13.0));
    } else if ui.search.text.is_empty() {
        status = status.child(keycap(l, "Ctrl K"));
    } else {
        status = status.child(
            pressable(row(), "Clear the search")
                .key("search-clear")
                .size(KEY_HEIGHT, KEY_HEIGHT)
                .center()
                .radius(KEY_RADIUS)
                .hover_fill(t.hover)
                .child(glyph(&icons::CLOSE, 12.0, t.soft))
                .on_press(|ui: &mut Ui| ui.set_search("")),
        );
    }
    row()
        .key("search-box")
        .w(width)
        .h(CONTROL_HEIGHT)
        .pl(11.0)
        .pr(KEY_INSET)
        .gap(9.0)
        .center_y()
        .radius(CONTROL_RADIUS)
        .fill(t.card.fill)
        .border(1.0, t.card.edge)
        .hover_border(t.line_strong)
        .focus_border(t.ring())
        .child(glyph(
            if ui.shows_commands() {
                &icons::COMMAND
            } else {
                &icons::SEARCH
            },
            15.0,
            t.faint,
        ))
        .child(field)
        .child(status)
}

fn picture_height(item: &ItemSummary, width: f32) -> f32 {
    let ratio = match (item.preview_width, item.preview_height) {
        (Some(wide), Some(tall)) if wide > 0 && tall > 0 => pixels(tall) / pixels(wide),
        _ => 0.66,
    };
    (width * ratio.clamp(0.45, 1.45)).round()
}

fn lines(chars: usize, per_line: f32, limit: f32) -> f32 {
    (span(chars) / per_line).ceil().clamp(1.0, limit)
}

fn is_code(item: &ItemSummary) -> bool {
    matches!(item.resolved_kind.as_str(), "snippet" | "code")
}

fn is_note(item: &ItemSummary) -> bool {
    item.source_url.is_none() && matches!(item.resolved_kind.as_str(), "note" | "quote")
}

fn note_text(item: &ItemSummary) -> Option<(Option<String>, String)> {
    let raw = presentation::present(item.raw_text.as_deref())?;
    let title = single_line(&presentation::title(item));
    let opens_with_title = single_line(raw)
        .to_lowercase()
        .starts_with(&title.to_lowercase());
    let mut shown = raw.trim().to_string();
    presentation::truncate_chars(&mut shown, 420);
    Some(((!opens_with_title).then_some(title), shown))
}

fn code_lines(item: &ItemSummary) -> Option<String> {
    let raw = presentation::present(item.raw_text.as_deref())?;
    let lines: Vec<&str> = raw.lines().take(CODE_LINES).collect();
    Some(lines.join("\n"))
}

fn card_body(item: &ItemSummary) -> Option<String> {
    let raw = presentation::present(item.raw_text.as_deref());
    let shown = presentation::summary(item).or_else(|| {
        let title = single_line(&presentation::title(item));
        raw.filter(|raw| !single_line(raw).eq_ignore_ascii_case(&title))
    })?;
    let mut shown = shown.trim().to_string();
    presentation::truncate_chars(&mut shown, 240);
    Some(shown)
}

fn tag_names(item: &ItemSummary) -> Vec<String> {
    presentation::tags(item)
        .into_iter()
        .take(MAX_CARD_TAGS)
        .map(|tag| tag.name.to_string())
        .collect()
}

fn tag_row(names: Vec<String>, color: Color) -> Option<El> {
    if names.is_empty() {
        return None;
    }
    Some(
        row().gap(12.0).flex_wrap().children(
            names
                .into_iter()
                .map(|name| text(name).font(theme::meta()).color(color)),
        ),
    )
}

fn status_word(l: &Looks, item: &ItemSummary, quiet: Color) -> Option<El> {
    let status = presentation::status_label(item.status)?;
    let color = if status == "failed" {
        l.theme.danger
    } else {
        quiet
    };
    Some(text(status).font(theme::meta()).color(color))
}

fn foot_height(item: &ItemSummary) -> f32 {
    if tag_names(item).is_empty() {
        0.0
    } else {
        META_LINE + 12.0
    }
}

fn estimated_height(item: &ItemSummary, width: f32) -> f32 {
    if item.preview_blob_id.is_some() {
        return picture_height(item, width);
    }
    let inner = width - 2.0 * CARD_PAD;
    let title_lines = |per_char: f32, limit: f32| {
        lines(
            presentation::title(item).chars().count(),
            inner / per_char,
            limit,
        ) * TITLE_LINE
    };
    let mut height = 2.0 * CARD_PAD + foot_height(item);
    if is_note(item)
        && let Some((title, body)) = note_text(item)
    {
        if title.is_some() {
            height += title_lines(8.4, 3.0) + 6.0;
        }
        let breaks = span(body.matches('\n').count());
        return height
            + (lines(body.chars().count(), inner / 7.5, NOTE_LINES) + breaks * 0.5)
                .min(NOTE_LINES)
                * NOTE_LINE;
    }
    if is_code(item) {
        height += title_lines(7.6, 2.0);
        if let Some(code) = code_lines(item) {
            height += span(code.lines().count()) * CODE_LINE + 12.0;
        }
        return height;
    }
    height += META_LINE + 8.0 + title_lines(8.6, 3.0);
    if let Some(body) = card_body(item) {
        height += lines(body.chars().count(), inner / 6.9, 3.0) * BODY_LINE + 6.0;
    }
    height
}

fn picture_card(ui: &Ui, l: &Looks, item: &ItemSummary, width: f32) -> El {
    let t = &l.theme;
    let height = picture_height(item, width);
    let picture = el().w_full().h(height).fill(t.stage);
    let picture = match ui.images.thumbnail(item) {
        Some(image) if image.error().is_none() => {
            picture.pixels_fit(image.pixels(), SurfaceFit::Fill)
        }
        _ => picture
            .center()
            .child(glyph(icons::kind(&item.resolved_kind), 22.0, t.faint)),
    };
    let caption = col()
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .px(CARD_PAD)
        .pt(44.0)
        .pb(14.0)
        .gap(1.0)
        .gradient(
            Color::srgb(0).alpha(0.0),
            Color::srgb(0x000d_0b0a).alpha(0.78),
        )
        .group_opacity(0.0, 1.0)
        .child(
            text(single_line(&presentation::title(item)))
                .font(theme::title(14.0))
                .color(on_picture())
                .truncate(),
        )
        .child(
            text(presentation::domain(item).unwrap_or_else(|| kind_name(&item.resolved_kind)))
                .font(theme::meta())
                .color(on_picture().alpha(0.72))
                .truncate(),
        );
    el().w_full().h(height).child(picture).child(caption)
}

fn text_card() -> El {
    col().w_full().padding(CARD_PAD).gap(6.0)
}

fn foot(l: &Looks, item: &ItemSummary, material: &Material, shows_status: bool) -> Option<El> {
    let tags = tag_row(tag_names(item), material.soft);
    let status = status_word(l, item, material.soft).filter(|_| shows_status);
    if tags.is_none() && status.is_none() {
        return None;
    }
    Some(
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .pt(6.0)
            .children(tags.map(|tags| tags.grow(1.0).shrink().min_w(0.0)))
            .children(status),
    )
}

fn card_title(words: String, material: &Material, limit: usize) -> El {
    text(words)
        .font(theme::title(15.5).lh(TITLE_LINE))
        .color(material.ink)
        .wrap()
        .max_lines(limit)
}

fn note_card(l: &Looks, item: &ItemSummary, title: Option<String>, body: String) -> El {
    let note = &l.theme.note;
    text_card()
        .children(title.map(|title| card_title(title, note, 3)))
        .child(
            text(body)
                .font(theme::note(14.5).lh(NOTE_LINE))
                .color(note.ink)
                .wrap()
                .max_lines(9),
        )
        .children(foot(l, item, note, true))
}

fn code_card(l: &Looks, item: &ItemSummary) -> El {
    let code = &l.theme.code;
    let mut face = text_card().child(
        card_title(single_line(&presentation::title(item)), code, 2)
            .font(theme::ui(13.5, 600.0).lh(TITLE_LINE)),
    );
    if let Some(source) = code_lines(item) {
        let mut listing = col().w_full().pt(4.0);
        for line in source.lines() {
            let display = if line.is_empty() { " " } else { line };
            listing = listing.child(
                text(display.to_string())
                    .font(theme::mono(11.5).lh(CODE_LINE))
                    .color(code.soft)
                    .truncate(),
            );
        }
        face = face.child(listing);
    }
    face.children(foot(l, item, code, true))
}

fn entry_card(l: &Looks, item: &ItemSummary) -> El {
    let t = &l.theme;
    let card = &t.card;
    let kind = item.resolved_kind.as_str();
    let source = presentation::domain(item).unwrap_or_else(|| kind_name(kind));
    let meta = row()
        .w_full()
        .gap(7.0)
        .center_y()
        .pb(2.0)
        .child(glyph(icons::kind(kind), 13.0, t.faint))
        .child(
            text(source)
                .font(theme::meta())
                .color(t.faint)
                .truncate()
                .grow(1.0)
                .shrink(),
        )
        .children(status_word(l, item, t.faint));
    let body = card_body(item).map(|body| {
        text(body)
            .font(theme::ui(13.5, 400.0).lh(BODY_LINE))
            .color(card.soft)
            .wrap()
            .max_lines(3)
    });
    text_card()
        .child(meta)
        .child(card_title(single_line(&presentation::title(item)), card, 3))
        .children(body)
        .children(foot(l, item, card, false))
}

fn card(ui: &Ui, l: &Looks, item: &ItemSummary, width: f32, is_selected: bool) -> El {
    let t = &l.theme;
    let item_id = item.id.clone();
    let (material, face) = if item.preview_blob_id.is_some() {
        (&t.card, picture_card(ui, l, item, width))
    } else if is_note(item)
        && let Some((title, body)) = note_text(item)
    {
        (&t.note, note_card(l, item, title, body))
    } else if is_code(item) {
        (&t.code, code_card(l, item))
    } else {
        (&t.card, entry_card(l, item))
    };
    let edge = if is_selected { t.bg } else { material.edge };
    let lit = if is_selected { t.bg } else { t.line_strong };
    let surface = surfaced(col().w_full(), material)
        .clip_rounded(CARD_RADIUS)
        .border(1.0, edge)
        .group_fill(material.hover)
        .group_border(lit)
        .focus_border(t.bg)
        .child(face);
    let framed = pressable(col().w_full(), &presentation::title(item))
        .key(card_key(&item.id))
        .radius(CARD_RADIUS)
        .hover_group()
        .focus_ring(RING_WIDTH, 0.0, t.ring())
        .child(surface)
        .on_press(move |ui: &mut Ui| ui.open_item(&item_id));
    if is_selected {
        framed.outline(RING_WIDTH, 0.0, t.ring())
    } else {
        framed
    }
}

fn results_line(ui: &Ui, l: &Looks) -> Option<El> {
    let t = &l.theme;
    let state = &ui.recall;
    let query = state.query.trim();
    if query.is_empty() {
        return None;
    }
    let count = state.items.len();
    let more = if state.next_cursor.is_some() { "+" } else { "" };
    let noun = if count == 1 { "result" } else { "results" };
    Some(
        row()
            .w_full()
            .gap(12.0)
            .items_baseline()
            .pb(20.0)
            .child(
                text(format!("“{}”", single_line(query)))
                    .font(theme::display(20.0))
                    .color(t.ink)
                    .truncate()
                    .shrink(),
            )
            .child(
                text(format!("{count}{more} {noun}"))
                    .font(theme::ui(13.0, 400.0))
                    .color(t.faint),
            ),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    index: usize,
    top: f32,
    bottom: f32,
}

impl Slot {
    const fn center_y(self) -> f32 {
        f32::midpoint(self.top, self.bottom)
    }

    fn distance_to(self, y: f32) -> f32 {
        if y < self.top {
            self.top - y
        } else if y > self.bottom {
            y - self.bottom
        } else {
            0.0
        }
    }
}

struct WallLayout {
    column_width: f32,
    columns: Vec<Vec<Slot>>,
}

fn layout_wall(items: &[ItemSummary], width: f32) -> WallLayout {
    let usable = (width - 2.0 * GUTTER).max(COLUMN_WIDTH);
    let count = (1..=MAX_COLUMNS)
        .rev()
        .find(|count| span(*count) * (COLUMN_WIDTH + WALL_GAP) - WALL_GAP <= usable)
        .unwrap_or(1);
    let column_width = (usable - WALL_GAP * (span(count) - 1.0)) / span(count);
    let mut heights = vec![0.0_f32; count];
    let mut columns: Vec<Vec<Slot>> = (0..count).map(|_| Vec::new()).collect();
    for (index, item) in items.iter().enumerate() {
        let shortest = heights
            .iter()
            .enumerate()
            .min_by(|left, right| left.1.total_cmp(right.1))
            .map_or(0, |(position, _)| position);
        let top = heights[shortest];
        let bottom = top + estimated_height(item, column_width);
        heights[shortest] = bottom + WALL_GAP;
        columns[shortest].push(Slot { index, top, bottom });
    }
    WallLayout {
        column_width,
        columns,
    }
}

#[must_use]
pub fn navigate_wall(
    items: &[ItemSummary],
    width: f32,
    current: Option<usize>,
    direction: Direction,
    anchor_y: &mut Option<f32>,
) -> Option<usize> {
    if items.is_empty() {
        *anchor_y = None;
        return None;
    }
    let layout = layout_wall(items, width);
    let Some(current) = current else {
        *anchor_y = None;
        return Some(0);
    };
    let Some((column, row, slot)) = layout.columns.iter().enumerate().find_map(|(col, slots)| {
        slots
            .iter()
            .enumerate()
            .find(|(_, slot)| slot.index == current)
            .map(|(row, slot)| (col, row, *slot))
    }) else {
        *anchor_y = None;
        return Some(0);
    };
    match direction {
        Direction::Down => {
            *anchor_y = None;
            let next = layout.columns[column]
                .get(row + 1)
                .map_or(current, |s| s.index);
            Some(next)
        }
        Direction::Up => {
            *anchor_y = None;
            let next = row
                .checked_sub(1)
                .and_then(|prev| layout.columns[column].get(prev))
                .map_or(current, |s| s.index);
            Some(next)
        }
        Direction::Left | Direction::Right => {
            let target_column = if direction == Direction::Right {
                column
                    .checked_add(1)
                    .filter(|&col| col < layout.columns.len())
            } else {
                column.checked_sub(1)
            };
            let Some(candidates) = target_column
                .and_then(|col| layout.columns.get(col))
                .filter(|col| !col.is_empty())
            else {
                return Some(current);
            };
            let target_y = *anchor_y.get_or_insert_with(|| slot.center_y());
            let best = candidates
                .iter()
                .min_by(|left, right| {
                    left.distance_to(target_y)
                        .total_cmp(&right.distance_to(target_y))
                        .then_with(|| {
                            (left.center_y() - target_y)
                                .abs()
                                .total_cmp(&(right.center_y() - target_y).abs())
                        })
                })
                .map_or(current, |s| s.index);
            Some(best)
        }
    }
}

fn wall(ui: &Ui, l: &Looks, width: f32) -> El {
    let state = &ui.recall;
    let layout = layout_wall(&state.items, width);
    let mut grid = row().w_full().gap(WALL_GAP).items_start();
    for column in layout.columns {
        let cards = column.into_iter().map(|slot| {
            let item = &state.items[slot.index];
            let is_selected = state.selected == Some(slot.index);
            card(ui, l, item, layout.column_width, is_selected)
        });
        grid = grid.child(col().w(layout.column_width).gap(WALL_GAP).children(cards));
    }
    let mut page = col()
        .w_full()
        .px(GUTTER)
        .pt(SECTION_GAP)
        .pb(56.0)
        .children(results_line(ui, l))
        .child(grid);
    if state.next_cursor.is_some() {
        page = page.child(
            row().w_full().pt(32.0).center().child(
                button(l, "load-more", "Show more", Emphasis::Quiet)
                    .on_press(|ui: &mut Ui| ui.send(RecallCommand::LoadMore)),
            ),
        );
    }
    scroller(
        l,
        "wall",
        page.on_at_bottom(|ui: &mut Ui, is_at_bottom| {
            if is_at_bottom && ui.recall.next_cursor.is_some() && !ui.recall.searching {
                ui.send(RecallCommand::LoadMore);
            }
        }),
    )
}

fn command_row(l: &Looks, entry: &PaletteEntry, is_selected: bool) -> El {
    let t = &l.theme;
    let id = entry.id.clone();
    let mut words = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(10.0)
        .items_baseline()
        .child(
            text(entry.title.clone())
                .font(theme::ui(13.5, 500.0))
                .color(t.ink)
                .truncate()
                .shrink(),
        );
    if let Some(subtitle) = &entry.subtitle {
        words = words.child(
            text(subtitle.clone())
                .font(theme::ui(12.5, 400.0))
                .color(t.faint)
                .truncate()
                .shrink_by(2.0),
        );
    }
    let mut line = pressable(row(), &entry.title)
        .key(format!("command-{}", entry.id))
        .w_full()
        .h(CONTROL_HEIGHT)
        .pl(11.0)
        .pr(KEY_INSET)
        .gap(11.0)
        .center_y()
        .radius(CONTROL_RADIUS)
        .hover_fill(t.hover)
        .child(glyph(
            if entry.plugin_id.is_some() {
                &icons::PLUG
            } else {
                &icons::COMMAND
            },
            15.0,
            if is_selected { t.ink } else { t.faint },
        ))
        .child(words)
        .on_press(move |ui: &mut Ui| ui.click_command(id.clone()));
    if let Some(plugin) = &entry.plugin_id {
        line = line.child(
            text(plugin.clone())
                .font(theme::meta())
                .color(t.faint)
                .truncate()
                .max_w(140.0)
                .pr(6.0),
        );
    }
    if is_selected {
        line = line.fill(t.selected).child(keycap(l, "Enter"));
    }
    line
}

#[must_use]
pub fn commands(ui: &Ui, l: &Looks, width: f32) -> El {
    let t = &l.theme;
    let palette = &ui.palette;
    let mut list = col().w_full().gap(1.0);
    if palette.entries.is_empty() {
        list = list.child(
            row().w_full().h(44.0).center().child(
                text(if palette.is_loading {
                    "Loading commands…"
                } else {
                    "No matching commands"
                })
                .font(theme::ui(13.0, 400.0))
                .color(t.faint),
            ),
        );
    }
    for (index, entry) in palette.entries.iter().enumerate() {
        list = list.child(command_row(l, entry, index == palette.selected));
    }
    let rows = palette.entries.len().max(1);
    let height = (span(rows) * (CONTROL_HEIGHT + 1.0) - 1.0 + 2.0 * MENU_INSET).clamp(54.0, 400.0);
    col()
        .key("commands")
        .anchored("search-box", Side::Bottom, Align::Start, 8.0)
        .w(width)
        .h(height)
        .padding(MENU_INSET)
        .radius(MENU_RADIUS)
        .fill(t.raised)
        .border(1.0, t.line_strong)
        .shadow(16.0, 40.0, t.shadow)
        .child(scroller(l, "commands-scroll", list))
}

fn body(ui: &Ui, l: &Looks, width: f32) -> El {
    let t = &l.theme;
    let state = &ui.recall;
    if let Some(problem) = &state.search_error {
        return col()
            .w_full()
            .grow(1.0)
            .px(GUTTER)
            .pt(24.0)
            .child(banner(l, t.danger, problem));
    }
    if !state.items.is_empty() {
        return wall(ui, l, width);
    }
    if state.searching || state.results_query.is_none() {
        let waits = matches!(
            state.connection,
            ConnectionStatus::Connecting | ConnectionStatus::Reconnecting
        );
        return col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(12.0)
            .child(spinner(l, 18.0))
            .child(
                text(if waits { "Connecting…" } else { "Loading…" })
                    .font(theme::ui(13.0, 450.0))
                    .color(t.faint),
            );
    }
    if state.query.trim().is_empty() && !state.has_rail_filter() {
        return empty_with(
            l,
            mark(t.faint, t.accent.alpha(0.7), 32.0),
            "Nothing saved yet",
            "Capture the clipboard or a screenshot, or drop files anywhere in this window.",
        );
    }
    empty(
        l,
        &icons::SEARCH,
        "No matches",
        "Try fewer words, or press Esc to clear the search and filters.",
    )
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks, width: f32) -> El {
    col()
        .key("browse")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(body(ui, l, width))
}

#[cfg(test)]
mod tests {
    use mimir_protocol::{ItemStatus, ItemSummary, Visibility};

    use super::{Direction, layout_wall, navigate_wall};

    fn photo(id: &str, width: u32, height: u32) -> ItemSummary {
        ItemSummary {
            id: id.to_string(),
            owner_id: "local".to_string(),
            source_url: None,
            raw_text: None,
            user_note: None,
            user_title: Some(id.to_string()),
            user_category: None,
            user_tags: Vec::new(),
            removed_tags: Vec::new(),
            visibility: Visibility::Private,
            status: ItemStatus::Ready,
            resolved_kind: "image".to_string(),
            resolved_title: Some(id.to_string()),
            resolved_summary: None,
            resolved_category: None,
            resolved_tags: Vec::new(),
            preview_blob_id: Some(format!("blob-{id}")),
            preview_width: Some(width),
            preview_height: Some(height),
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn masonry_arrows_follow_visual_columns_and_preserve_horizontal_band() {
        let items = vec![
            photo("c0-r0", 100, 60),
            photo("c1-tall", 100, 145),
            photo("c2-r0", 100, 60),
            photo("c0-r1", 100, 60),
            photo("c2-r1", 100, 60),
            photo("c0-r2", 100, 60),
            photo("c2-r2", 100, 60),
            photo("c1-r1", 100, 60),
        ];
        let width = 860.0;
        let layout = layout_wall(&items, width);
        assert_eq!(layout.columns.len(), 3);
        let col0: Vec<usize> = layout.columns[0].iter().map(|s| s.index).collect();
        let col1: Vec<usize> = layout.columns[1].iter().map(|s| s.index).collect();
        let col2: Vec<usize> = layout.columns[2].iter().map(|s| s.index).collect();
        assert_eq!(col0, vec![0, 3, 5]);
        assert_eq!(col1, vec![1, 7]);
        assert_eq!(col2, vec![2, 4, 6]);

        let mut anchor = None;
        assert_eq!(
            navigate_wall(&items, width, None, Direction::Down, &mut anchor),
            Some(0)
        );
        assert_eq!(
            navigate_wall(&items, width, Some(0), Direction::Up, &mut anchor),
            Some(0)
        );
        assert_eq!(
            navigate_wall(&items, width, Some(0), Direction::Left, &mut anchor),
            Some(0)
        );
        assert_eq!(
            navigate_wall(&items, width, Some(0), Direction::Down, &mut anchor),
            Some(3)
        );
        assert_eq!(
            navigate_wall(&items, width, Some(3), Direction::Down, &mut anchor),
            Some(5)
        );
        assert_eq!(
            navigate_wall(&items, width, Some(5), Direction::Down, &mut anchor),
            Some(5)
        );
        assert_eq!(
            navigate_wall(&items, width, Some(5), Direction::Up, &mut anchor),
            Some(3)
        );

        let mid = navigate_wall(&items, width, Some(0), Direction::Right, &mut anchor);
        assert_eq!(mid, Some(1));
        assert!(anchor.is_some());
        let across = navigate_wall(&items, width, mid, Direction::Right, &mut anchor);
        assert_eq!(across, Some(2));
        assert_eq!(
            navigate_wall(&items, width, across, Direction::Right, &mut anchor),
            Some(2)
        );

        let down = navigate_wall(&items, width, across, Direction::Down, &mut anchor);
        assert_eq!(down, Some(4));
        assert!(anchor.is_none());
    }
}
