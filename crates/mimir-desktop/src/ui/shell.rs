use std::path::PathBuf;

use mimir_cli::presentation::{self, single_line, truncate_chars};
use rune::{ChromeInsets, Color, Cx, El, HelpLook, LiveRegion, SurfaceFit, Tx, col, el, row, text};

use super::icons::{self, kind_label};
use super::state::{Looks, Menu, Ui};
use super::theme::{self, CARD_RADIUS, CONTROL_RADIUS, RING_WIDTH, TOP_BAR};
use super::widgets::{dot, glyph, pixels, pressable};
use super::{browse, capture, menus, reading, settings, trash};
use crate::recall::{ConnectionStatus, RecallCommand};
use crate::route::Route;
use crate::services::WindowCommand;

const MAX_TITLE_CHARS: usize = 48;
const TOOL: f32 = 40.0;
const TOOL_INSET: f32 = 9.0;
const TOOL_GAP: f32 = 4.0;
const BRANCH_WIDTH: f32 = 160.0;
const TOAST_GAP: f32 = 28.0;
const SEARCH_WIDTH: f32 = 520.0;

pub(super) fn filter(command: RecallCommand) -> impl Fn(&mut Ui, &mut Tx) + 'static {
    move |ui: &mut Ui, tx: &mut Tx| {
        tx.instant();
        ui.send(command.clone());
    }
}

pub(super) fn connection(ui: &Ui, l: &Looks) -> (Color, String) {
    let t = &l.theme;
    let profile = if ui.recall.profile.is_empty() {
        "No profile"
    } else {
        &ui.recall.profile
    };
    match &ui.recall.connection {
        ConnectionStatus::Connected => (t.success, format!("Connected to {profile}")),
        ConnectionStatus::Connecting => (t.warning, format!("Connecting to {profile}…")),
        ConnectionStatus::Reconnecting => (t.warning, format!("Reconnecting to {profile}…")),
        ConnectionStatus::Error(problem) => (t.danger, single_line(problem)),
    }
}

pub(super) fn tool(l: &Looks, key: &str, sign: El, name: &str) -> El {
    let t = &l.theme;
    pressable(row(), name)
        .key(key)
        .size(TOOL, TOOL)
        .center()
        .radius(CONTROL_RADIUS)
        .hover_fill(t.hover)
        .press_fill(t.selected)
        .focus_ring(RING_WIDTH, -RING_WIDTH, t.ring())
        .help(name)
        .child(sign)
}

pub(super) fn menu_toggle(menu: Menu) -> impl Fn(&mut Ui, &mut Tx) + 'static {
    move |ui: &mut Ui, _: &mut Tx| {
        ui.menu = if ui.menu == Some(menu) {
            None
        } else {
            Some(menu)
        };
    }
}

fn active_filters(ui: &Ui) -> Vec<String> {
    let state = &ui.recall;
    let collection = state.active_collection.as_ref().map(|id| {
        state
            .collections
            .iter()
            .find(|collection| &collection.id == id)
            .map_or_else(|| id.clone(), |found| found.name.clone())
    });
    [
        state.active_kind.as_deref().map(kind_label),
        state.active_tag.clone(),
        collection,
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn active_dot(l: &Looks) -> El {
    dot(5.0, l.theme.accent).absolute((TOOL - 5.0) / 2.0, TOOL - 6.0)
}

fn filter_tool(ui: &Ui, l: &Looks) -> El {
    let t = &l.theme;
    let names = active_filters(ui).join(", ");
    let (name, color) = if names.is_empty() {
        ("Filter".to_string(), t.ink)
    } else {
        (format!("Filtered by {names}"), t.accent)
    };
    tool(l, "filters", glyph(&icons::SLIDERS, 20.0, color), &name)
        .children((!names.is_empty()).then(|| active_dot(l)))
        .on_press(menu_toggle(Menu::Filters))
}

pub(super) fn branch(ui: &Ui, l: &Looks) -> Option<El> {
    let image = ui.images.branch(l.theme.is_dark())?;
    let [wide, tall] = image.size()?.map(pixels);
    Some(
        el().key("branch")
            .a11y_hidden()
            .size(BRANCH_WIDTH, (BRANCH_WIDTH * tall / wide).round())
            .pixels_fit(image.pixels(), SurfaceFit::Fit),
    )
}

pub(super) fn bar<const LEFT: usize, const RIGHT: usize>(
    key: &str,
    insets: ChromeInsets,
    left: [El; LEFT],
    center: Option<El>,
    right: [El; RIGHT],
) -> El {
    let group = |from: Option<f32>, to: Option<f32>| {
        row()
            .pin(from, Some(0.0), to, None)
            .h(TOP_BAR)
            .gap(TOOL_GAP)
            .center_y()
    };
    row()
        .key(key)
        .w_full()
        .h(TOP_BAR)
        .center()
        .window_drag()
        .children(center)
        .child(group(Some(insets.leading + TOOL_INSET), None).children(left))
        .child(group(None, Some(insets.trailing + TOOL_INSET)).children(right))
}

fn top_bar(ui: &Ui, l: &Looks, insets: ChromeInsets, width: f32) -> El {
    let ink = l.theme.ink;
    let search = tool(
        l,
        "search-open",
        glyph(&icons::SEARCH, 18.0, ink),
        "Search (/ or Ctrl+K)",
    )
    .on_press(|ui: &mut Ui, tx: &mut Tx| {
        if ui.shows_search() {
            ui.close_search(tx);
        } else {
            ui.focus_search(tx);
        }
    });
    let beside = if ui.route == Route::Browse {
        filter_tool(ui, l)
    } else {
        tool(
            l,
            "back",
            glyph(&icons::ARROW_LEFT, 19.0, ink),
            "Back (Esc)",
        )
        .on_press(|ui: &mut Ui, tx: &mut Tx| ui.navigate(Route::Browse, tx))
    };
    let save = tool(
        l,
        "capture-clipboard",
        glyph(&icons::PLUS, 18.0, ink),
        "Save the clipboard (Ctrl+Shift+N)",
    )
    .on_press(|ui: &mut Ui| ui.request(WindowCommand::Capture));
    let has_update = ui.updates.available.is_some();
    let more = tool(
        l,
        "app-menu",
        glyph(&icons::MORE, 18.0, ink),
        if has_update {
            "More (update available)"
        } else {
            "More"
        },
    )
    .children(has_update.then(|| active_dot(l)))
    .on_press(menu_toggle(Menu::App));
    let center = if ui.shows_search() {
        let room =
            width - 2.0 * (insets.leading.max(insets.trailing) + TOOL_INSET + 2.0 * TOOL + 24.0);
        Some(browse::search_bar(ui, l, room.min(SEARCH_WIDTH)))
    } else {
        branch(ui, l)
    };
    bar("top-bar", insets, [search, beside], center, [save, more])
}

fn toast_message(ui: &Ui, l: &Looks) -> Option<(Color, String)> {
    let t = &l.theme;
    if let Some(profile) = &ui.switching_to {
        return Some((t.faint, format!("Switching to {profile}…")));
    }
    if ui.recall.pending_delete.is_some()
        && !ui.focus_open
        && let Some(item) = ui.recall.selected_item()
    {
        let mut title = single_line(&presentation::title(item));
        truncate_chars(&mut title, MAX_TITLE_CHARS);
        return Some((
            t.danger,
            format!("Press Ctrl+D again to move “{title}” to Trash"),
        ));
    }
    if let Some((_, toast)) = &ui.toast {
        return Some((t.tone(toast.tone), single_line(&toast.message)));
    }
    if let Some(update) = ui
        .updates
        .available
        .as_ref()
        .filter(|_| ui.updates.is_installing)
    {
        return Some((t.faint, format!("Updating to v{}…", update.latest_version)));
    }
    match &ui.recall.connection {
        ConnectionStatus::Error(problem) if ui.recall.results_query.is_some() => {
            Some((t.danger, single_line(problem)))
        }
        _ => None,
    }
}

fn toast(l: &Looks, (color, message): (Color, String), below: f32) -> El {
    let t = &l.theme;
    row()
        .key("toast")
        .live_region(LiveRegion::Polite)
        .pin(Some(0.0), None, Some(0.0), Some(TOAST_GAP + below))
        .justify_center()
        .child(
            row()
                .max_w(560.0)
                .pl(16.0)
                .pr(20.0)
                .py(12.0)
                .gap(12.0)
                .center_y()
                .radius(CARD_RADIUS)
                .fill(t.raised)
                .shadow(16.0, 40.0, t.shadow)
                .child(dot(6.0, color))
                .child(
                    text(message)
                        .font(theme::ui(13.5, 500.0).lh(20.0))
                        .color(t.ink)
                        .wrap_anywhere()
                        .max_lines(3)
                        .shrink(),
                ),
        )
}

fn drop_veil(l: &Looks) -> El {
    let t = &l.theme;
    col()
        .key("drop-veil")
        .pin(Some(12.0), Some(12.0), Some(12.0), Some(12.0))
        .center()
        .gap(12.0)
        .radius(CARD_RADIUS)
        .fill(t.bg.alpha(0.94))
        .border(RING_WIDTH, t.ring())
        .child(glyph(&icons::SAVE, 30.0, t.soft).mb(6.0))
        .child(text("Drop to save").font(theme::display(28.0)).color(t.ink))
        .child(
            text("Files and images go straight into your library.")
                .font(theme::ui(14.0, 400.0))
                .color(t.faint),
        )
}

#[must_use]
pub fn view(ui: &Ui, cx: &mut Cx<Ui>) -> El {
    cx.reduced_motion(true);
    let l = ui.looks(cx.system_dark());
    let t = &l.theme;
    cx.caption_color(t.ink);
    let insets = cx.chrome_insets();
    cx.help_look(
        HelpLook::system(true)
            .fill(t.raised)
            .ink(t.ink)
            .ring(1.0, t.line_strong)
            .radius(CONTROL_RADIUS)
            .padding(10.0, 6.0)
            .font(theme::ui(12.5, 450.0)),
    );
    let (width, height) = cx.window_size();
    ui.window.set((width, height));
    let focus = (ui.route == Route::Browse && ui.focus_open)
        .then(|| reading::view(ui, l, (width, height), insets))
        .flatten();
    let is_focused = focus.is_some();
    cx.titlebar_height(TOP_BAR);
    let page = col().w_full().grow(1.0).min_h(0.0);
    let page = if let Some(focus) = focus {
        page.child(focus)
    } else {
        page.child(top_bar(ui, l, insets, width))
            .child(match ui.route {
                Route::Browse => browse::view(ui, l, width, height - TOP_BAR),
                Route::Trash => trash::view(ui, l),
                Route::Settings(section) => settings::view(ui, l, section),
            })
    };
    let mut root = col()
        .key("mimir")
        .size(width, height)
        .fill(t.bg)
        .child(page)
        .on_drop_files(|ui: &mut Ui, paths: &[PathBuf], _: &mut Tx| ui.capture_files(paths))
        .on_drop_hover_within(|ui: &mut Ui, is_over, _: &mut Tx| ui.is_dropping = is_over);
    if ui.route == Route::Browse && !is_focused && ui.shows_commands() {
        root = root.child(browse::commands(ui, l));
    }
    root = root.children(menus::open(ui, l, is_focused));
    if let Some(is_zoomed) = ui.lightbox
        && let Some(lightbox) = reading::lightbox(ui, is_zoomed, (width, height))
    {
        root = root.child(lightbox);
    }
    if let Some(message) = toast_message(ui, l) {
        let below = match ui.route {
            Route::Settings(section) => settings::footer_height(ui, section),
            Route::Browse | Route::Trash => 0.0,
        };
        root = root.child(toast(l, message, below));
    }
    if let Some(form) = &ui.capture {
        root = root.child(
            col()
                .key("capture-scrim")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .size(width, height)
                .center()
                .fill(t.scrim)
                .child(capture::view(ui, l, form)),
        );
    }
    if ui.is_dropping {
        root = root.child(drop_veil(l));
    }
    root
}
