use rune::{Align, ClipboardContent, El, Side, Tx, col, row, text};

use super::actions::SEARCH;
use super::icons;
use super::state::{Looks, Ui};
use super::theme::{
    self, CONTROL_HEIGHT, CONTROL_RADIUS, FIELD_HEIGHT, KEY_HEIGHT, KEY_INSET, KEY_RADIUS,
    MENU_INSET, MENU_RADIUS, TOP_BAR,
};
use super::wall;
use super::widgets::{glyph, input, message, pressable, scroller, span};
use crate::palette::PaletteEntry;
use crate::recall::ConnectionStatus;
use crate::services::WindowCommand;

const COMMANDS_WIDTH: f32 = 520.0;

#[must_use]
pub fn search_bar(ui: &Ui, l: &Looks, width: f32) -> El {
    let t = &l.theme;
    let field = input(l, SEARCH, &ui.search, "Search, or type > for commands")
        .label("Search library")
        .font(theme::ui(14.0, 450.0))
        .on_edit(|ui: &mut Ui| &mut ui.search)
        .on_input_change(|ui: &mut Ui, _| ui.search_edited())
        .on_input_paste(|ui: &mut Ui, content: &ClipboardContent, _| {
            let is_image = content.image().is_some();
            if is_image {
                ui.request(WindowCommand::Capture);
            }
            is_image
        })
        .on_focus_change(|ui: &mut Ui, is_focused, tx: &mut Tx| {
            if !is_focused && ui.search.text.is_empty() {
                ui.browsing.get_mut().is_searching = false;
                tx.instant();
            }
        });
    let close = pressable(row(), "Close search (Esc)")
        .key("search-clear")
        .size(KEY_HEIGHT, KEY_HEIGHT)
        .center()
        .radius(KEY_RADIUS)
        .hover_fill(t.hover)
        .child(glyph(&icons::CLOSE, 14.0, t.soft))
        .on_press(|ui: &mut Ui, tx: &mut Tx| ui.close_search(tx));
    row()
        .key("search-box")
        .w(width)
        .h(FIELD_HEIGHT)
        .pl(14.0)
        .pr(KEY_INSET + 2.0)
        .gap(12.0)
        .center_y()
        .radius(CONTROL_RADIUS)
        .fill(t.surface)
        .child(field)
        .children(search_status(ui).map(|words| {
            text(words)
                .font(theme::ui(13.0, 450.0))
                .color(t.faint)
                .truncate()
        }))
        .child(close)
}

fn search_status(ui: &Ui) -> Option<String> {
    let state = &ui.recall;
    if ui.shows_commands() || state.search_error.is_some() {
        return None;
    }
    if ui.is_search_slow && !state.is_showing_current_results() {
        return Some("Searching…".to_string());
    }
    let is_search = |query: &str| !query.trim().is_empty();
    if !is_search(&state.query) || !state.results_query.as_deref().is_some_and(is_search) {
        return None;
    }
    let count = state.items.len();
    let more = if state.next_cursor.is_some() { "+" } else { "" };
    Some(match count {
        0 => "No results".to_string(),
        1 => "1 result".to_string(),
        _ => format!("{count}{more} results"),
    })
}

fn command_row(l: &Looks, entry: &PaletteEntry, is_selected: bool) -> El {
    let t = &l.theme;
    let aside_ink = if is_selected { t.soft } else { t.faint };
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
                .color(aside_ink)
                .truncate()
                .shrink_by(2.0),
        );
    }
    let mut line = pressable(row(), &entry.title)
        .role("option")
        .a11y_selected(is_selected)
        .key(format!("command-{}", entry.id))
        .w_full()
        .h(CONTROL_HEIGHT)
        .pl(11.0)
        .pr(KEY_INSET)
        .gap(11.0)
        .center_y()
        .radius(CONTROL_RADIUS)
        .hover_fill(t.hover)
        .child(words)
        .on_press(move |ui: &mut Ui| ui.click_command(id.clone()));
    if let Some(aside) = entry.shortcut.or(entry.plugin_id.as_deref()) {
        line = line.child(
            text(aside.to_string())
                .font(theme::meta())
                .color(aside_ink)
                .truncate()
                .max_w(140.0)
                .pr(6.0),
        );
    }
    if is_selected {
        line = line.fill(t.selected).a11y_focused();
    }
    line
}

#[must_use]
pub fn commands(ui: &Ui, l: &Looks) -> El {
    let t = &l.theme;
    let palette = &ui.palette;
    let mut list = col().role("listbox").label("Commands").w_full().gap(1.0);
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
        .anchored("search-box", Side::Bottom, Align::Center, 8.0)
        .w(COMMANDS_WIDTH)
        .h(height)
        .padding(MENU_INSET)
        .radius(MENU_RADIUS)
        .fill(t.raised)
        .shadow(16.0, 40.0, t.shadow)
        .child(scroller(l, "commands-scroll", list))
}

fn bare(ui: &Ui, l: &Looks) -> El {
    let state = &ui.recall;
    if let Some(problem) = &state.search_error {
        return message(l, "That did not work", Some(problem));
    }
    let Some(query) = &state.results_query else {
        return match &state.connection {
            ConnectionStatus::Error(problem) => message(l, "Not connected", Some(problem)),
            _ if !ui.is_search_slow => col(),
            ConnectionStatus::Connected => message(l, "Loading…", None),
            ConnectionStatus::Connecting | ConnectionStatus::Reconnecting => {
                message(l, "Connecting…", None)
            }
        };
    };
    let is_filtered = state.results_kind.is_some()
        || state.results_tag.is_some()
        || state.results_collection.is_some();
    if query.trim().is_empty() && !is_filtered {
        return message(
            l,
            "Nothing saved yet",
            Some("Save the clipboard or a screenshot, or drop files anywhere in this window."),
        );
    }
    message(
        l,
        "Nothing matches",
        Some("Try fewer words, or press Esc to clear the search and filters."),
    )
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks, width: f32, height: f32) -> El {
    let state = &ui.recall;
    if state.items.is_empty() || state.search_error.is_some() {
        return col()
            .key("browse")
            .size(width, height)
            .center()
            .pb(TOP_BAR)
            .child(bare(ui, l));
    }
    col()
        .key("browse")
        .size(width, height)
        .child(wall::view(ui, l, width, height))
}
