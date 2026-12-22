use std::path::PathBuf;
use std::sync::atomic::Ordering;

use mimir_cli::presentation::{self, single_line, truncate_chars};
use rune::{Align, ChromeInsets, Color, Cx, El, HelpLook, Icon, Side, Tx, col, row, text};

use super::icons::{self, kind_label};
use super::state::{Looks, Menu, Ui};
use super::theme::{
    self, BAR_HEIGHT, CARD_RADIUS, CHIP_BUTTON, COMPACT_HEIGHT, CONTROL_HEIGHT, CONTROL_RADIUS,
    GUTTER, MENU_INSET, MENU_RADIUS, RING_WIDTH, SEGMENT_INSET, SEGMENT_RADIUS, STRIP_HEIGHT,
};
use super::widgets::{dot, glyph, mark, pressable, scroller, tab};
use super::{browse, capture, reading, settings, trash};
use crate::recall::{ConnectionStatus, RecallCommand};
use crate::route::{Route, SettingsSection};
use crate::services::WindowCommand;

const MAX_TITLE_CHARS: usize = 48;
const COUNTS_FROM: f32 = 1180.0;
const MENU_WIDTH: f32 = 264.0;

fn filter(command: RecallCommand) -> impl Fn(&mut Ui, &mut Tx) + 'static {
    move |ui: &mut Ui, tx: &mut Tx| {
        ui.menu = None;
        if ui.route != Route::Browse {
            ui.navigate(Route::Browse, tx);
        }
        ui.send(command.clone());
    }
}

fn connection(ui: &Ui, l: &Looks) -> (Color, String) {
    let t = &l.theme;
    let profile = if ui.recall.profile.is_empty() {
        "No profile".to_string()
    } else {
        ui.recall.profile.clone()
    };
    match &ui.recall.connection {
        ConnectionStatus::Connected => (t.success, format!("Connected to {profile}")),
        ConnectionStatus::Connecting => (t.warning, format!("Connecting to {profile}…")),
        ConnectionStatus::Reconnecting => (t.warning, format!("Reconnecting to {profile}…")),
        ConnectionStatus::Error(problem) => (t.danger, single_line(problem)),
    }
}

fn brand(ui: &Ui, l: &Looks) -> El {
    let t = &l.theme;
    let is_connected = matches!(ui.recall.connection, ConnectionStatus::Connected);
    let shows_profile = ui.profiles.len() > 1 || !is_connected;
    let mut header = row().gap(6.0).center_y().min_w(0.0).child(
        pressable(row(), "Library")
            .key("brand")
            .h(CONTROL_HEIGHT)
            .pl(4.0)
            .pr(10.0)
            .gap(8.0)
            .center_y()
            .radius(CONTROL_RADIUS)
            .hover_fill(t.hover)
            .focus_ring(RING_WIDTH, 1.0, t.ring())
            .child(mark(t.ink, t.accent, 22.0))
            .child(text("Mímir").font(theme::wordmark(17.0)).color(t.ink))
            .on_press(|ui: &mut Ui, tx: &mut Tx| {
                if ui.route == Route::Browse {
                    ui.menu = None;
                    if !ui.search.text.is_empty() {
                        ui.set_search("");
                    }
                    if ui.recall.has_rail_filter() {
                        ui.send(RecallCommand::ClearFilters);
                    }
                } else {
                    ui.navigate(Route::Browse, tx);
                }
            }),
    );
    if shows_profile {
        let (tone, status) = connection(ui, l);
        let profile = if ui.recall.profile.is_empty() {
            "offline".to_string()
        } else {
            ui.recall.profile.clone()
        };
        header = header.child(
            pressable(row(), "Switch profile")
                .key("profile-switch")
                .h(COMPACT_HEIGHT)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .shrink()
                .min_w(0.0)
                .radius(CONTROL_RADIUS)
                .hover_fill(t.hover)
                .focus_ring(RING_WIDTH, 1.0, t.ring())
                .help(format!("{status}. Click to manage profiles."))
                .child(dot(6.0, tone))
                .child(
                    text(profile)
                        .font(theme::ui(13.0, 500.0))
                        .color(t.soft)
                        .truncate()
                        .shrink(),
                )
                .on_press(|ui: &mut Ui, tx: &mut Tx| {
                    ui.navigate(Route::Settings(SettingsSection::Profiles), tx);
                }),
        );
    }
    header
}

fn nav_button(l: &Looks, key: &str, source: &'static Icon, name: &str, is_active: bool) -> El {
    let t = &l.theme;
    let button = pressable(row(), name)
        .key(key)
        .size(CONTROL_HEIGHT, CONTROL_HEIGHT)
        .center()
        .radius(CONTROL_RADIUS)
        .focus_ring(RING_WIDTH, 1.0, t.ring())
        .help(name)
        .hover_group()
        .child(glyph(source, 16.0, if is_active { t.ink } else { t.soft }).group_color(t.ink));
    if is_active {
        button.fill(t.selected)
    } else {
        button.hover_fill(t.hover)
    }
}

fn appearance_icon(ui: &Ui) -> &'static Icon {
    match ui.appearance {
        super::theme::Appearance::System => &icons::HALF,
        super::theme::Appearance::Dark => &icons::MOON,
        super::theme::Appearance::Light => &icons::SUN,
    }
}

fn actions(ui: &Ui, l: &Looks, is_compact: bool) -> El {
    let t = &l.theme;
    let mut capture = pressable(row(), "Capture")
        .key("capture-clipboard")
        .h(CONTROL_HEIGHT)
        .ml(6.0)
        .gap(7.0)
        .center()
        .radius(CONTROL_RADIUS)
        .fill(t.card.fill)
        .border(1.0, t.card.edge)
        .hover_fill(t.card.hover)
        .hover_border(t.line_strong)
        .focus_ring(RING_WIDTH, 1.0, t.ring())
        .help("Capture the clipboard (Ctrl+Shift+N)")
        .hover_group()
        .child(glyph(&icons::PLUS, 14.0, t.soft).group_color(t.ink))
        .on_press(|ui: &mut Ui| ui.request(WindowCommand::Capture));
    capture = if is_compact {
        capture.w(CONTROL_HEIGHT)
    } else {
        capture.pl(10.0).pr(13.0).child(
            text("Capture")
                .font(theme::ui(13.0, 500.0))
                .color(t.soft)
                .group_color(t.ink),
        )
    };
    row()
        .gap(6.0)
        .center_y()
        .child(
            nav_button(
                l,
                "capture-screenshot",
                &icons::CAMERA,
                "Capture a screen region (Ctrl+Shift+S)",
                false,
            )
            .on_press(|ui: &mut Ui| ui.request(WindowCommand::CaptureScreenshot)),
        )
        .child(
            nav_button(
                l,
                "nav-trash",
                &icons::TRASH,
                "Trash",
                ui.route == Route::Trash,
            )
            .on_press(|ui: &mut Ui, tx: &mut Tx| ui.navigate(Route::Trash, tx)),
        )
        .child(
            nav_button(
                l,
                "nav-settings",
                &icons::SETTINGS,
                "Settings (Ctrl+,)",
                matches!(ui.route, Route::Settings(_)),
            )
            .on_press(|ui: &mut Ui, tx: &mut Tx| {
                ui.navigate(Route::Settings(SettingsSection::Classifier), tx);
            }),
        )
        .child(
            nav_button(
                l,
                "appearance",
                appearance_icon(ui),
                ui.appearance.label(),
                false,
            )
            .on_press(|ui: &mut Ui| ui.appearance = ui.appearance.next()),
        )
        .child(capture)
}

fn top_bar(ui: &Ui, l: &Looks, width: f32, insets: ChromeInsets) -> El {
    let inner = (width - insets.leading - insets.trailing).max(400.0);
    let side = browse::side_width(inner);
    let left_pad = if insets.leading > 0.0 {
        insets.leading + 8.0
    } else {
        GUTTER - 4.0
    };
    let right_pad = if insets.trailing > 0.0 {
        insets.trailing + 12.0
    } else {
        GUTTER
    };
    row()
        .key("top-bar")
        .w_full()
        .h(BAR_HEIGHT)
        .pl(left_pad)
        .pr(right_pad)
        .gap(16.0)
        .center_y()
        .window_drag()
        .child(brand(ui, l).w(side))
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .justify_center()
                .child(browse::search_bar(ui, l, browse::search_width(inner))),
        )
        .child(
            row()
                .w(side)
                .justify_end()
                .child(actions(ui, l, browse::is_compact(inner))),
        )
}

fn menu_button(ui: &Ui, l: &Looks, menu: Menu) -> El {
    let t = &l.theme;
    let state = &ui.recall;
    let (key, name, active, clear) = match menu {
        Menu::Tags => (
            "menu-tags",
            "Tags",
            state.active_tag.clone(),
            RecallCommand::SetTag(None),
        ),
        Menu::Collections => (
            "menu-collections",
            "Collections",
            state.active_collection.as_ref().map(|id| {
                state
                    .collections
                    .iter()
                    .find(|collection| &collection.id == id)
                    .map_or_else(|| id.clone(), |found| found.name.clone())
            }),
            RecallCommand::SetCollection(None),
        ),
    };
    let is_open = ui.menu == Some(menu);
    let opener = pressable(row(), name)
        .key(key)
        .h(COMPACT_HEIGHT)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(CONTROL_RADIUS)
        .focus_ring(RING_WIDTH, 1.0, t.ring())
        .hover_group()
        .on_press(move |ui: &mut Ui| {
            ui.menu = if ui.menu == Some(menu) {
                None
            } else {
                Some(menu)
            };
        });
    let Some(active) = active else {
        let opener = opener
            .fill(t.card.fill)
            .border(1.0, if is_open { t.line_strong } else { t.card.edge })
            .hover_fill(t.card.hover)
            .hover_border(t.line_strong)
            .child(
                text(name)
                    .font(theme::ui(13.0, 500.0))
                    .color(if is_open { t.ink } else { t.soft })
                    .group_color(t.ink),
            )
            .child(glyph(&icons::CHEVRON, 12.0, t.faint).group_color(t.soft));
        return if is_open {
            opener.fill(t.selected)
        } else {
            opener
        };
    };
    row()
        .key(format!("{key}-active"))
        .h(COMPACT_HEIGHT)
        .center_y()
        .radius(CONTROL_RADIUS)
        .fill(t.tint())
        .child(
            opener.pr(4.0).child(
                text(if menu == Menu::Tags {
                    format!("#{active}")
                } else {
                    active
                })
                .font(theme::ui(13.5, 550.0))
                .color(t.ink)
                .truncate()
                .max_w(180.0),
            ),
        )
        .child(
            pressable(row(), &format!("Clear the {name} filter"))
                .key(format!("{key}-clear"))
                .size(CHIP_BUTTON, CHIP_BUTTON)
                .mr(SEGMENT_INSET)
                .center()
                .radius(SEGMENT_RADIUS)
                .hover_fill(t.hover)
                .child(glyph(&icons::CLOSE, 12.0, t.soft))
                .on_press(move |ui: &mut Ui| ui.send(clear.clone())),
        )
}

fn strip(ui: &Ui, l: &Looks, width: f32) -> El {
    let state = &ui.recall;
    let shows_counts = width >= COUNTS_FROM;
    let count = |value: u64| shows_counts.then_some(value);
    let mut kinds = row()
        .key("kinds")
        .h_full()
        .gap(4.0)
        .center_y()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .scroll_x()
        .child(
            tab(
                l,
                "kind-all",
                "All",
                count(state.facets.total),
                state.active_kind.is_none(),
            )
            .on_press(filter(RecallCommand::SetKind(None))),
        );
    for kind in &state.facets.kinds {
        let is_active = state.active_kind.as_ref() == Some(&kind.name);
        let next = (!is_active).then(|| kind.name.clone());
        kinds = kinds.child(
            tab(
                l,
                &format!("kind-{}", kind.name),
                &kind_label(&kind.name),
                count(kind.count),
                is_active,
            )
            .on_press(filter(RecallCommand::SetKind(next))),
        );
    }
    let mut menus = row().gap(6.0).center_y().pl(16.0);
    if !state.facets.tags.is_empty() {
        menus = menus.child(menu_button(ui, l, Menu::Tags));
    }
    if !state.collections.is_empty() {
        menus = menus.child(menu_button(ui, l, Menu::Collections));
    }
    row()
        .key("strip")
        .w_full()
        .h(STRIP_HEIGHT)
        .px(GUTTER)
        .center_y()
        .child(kinds)
        .child(menus)
}

fn menu_row(l: &Looks, key: String, name: &str, count: Option<u64>, is_active: bool) -> El {
    let t = &l.theme;
    let mut line = pressable(row(), name)
        .key(key)
        .w_full()
        .h(CONTROL_HEIGHT)
        .px(11.0)
        .gap(10.0)
        .center_y()
        .radius(CONTROL_RADIUS)
        .hover_fill(t.hover)
        .focus_ring(RING_WIDTH, -RING_WIDTH, t.ring())
        .child(
            text(name.to_string())
                .font(theme::ui(13.5, if is_active { 550.0 } else { 450.0 }))
                .color(if is_active { t.ink } else { t.soft })
                .truncate()
                .grow(1.0)
                .shrink(),
        );
    if is_active {
        line = line
            .fill(t.selected)
            .child(glyph(&icons::CHECK, 14.0, t.accent));
    } else if let Some(count) = count {
        line = line.child(
            text(count.to_string())
                .font(theme::ui(12.0, 400.0))
                .color(t.faint),
        );
    }
    line
}

fn menu_panel(ui: &Ui, l: &Looks, menu: Menu) -> El {
    let t = &l.theme;
    let state = &ui.recall;
    let mut list = col().w_full().gap(1.0);
    let anchor = match menu {
        Menu::Tags => {
            for tag in &state.facets.tags {
                let is_active = state.active_tag.as_ref() == Some(&tag.name);
                let next = (!is_active).then(|| tag.name.clone());
                list = list.child(
                    menu_row(
                        l,
                        format!("tag-filter-{}", tag.name),
                        &tag.name,
                        Some(tag.count),
                        is_active,
                    )
                    .on_press(filter(RecallCommand::SetTag(next))),
                );
            }
            if state.active_tag.is_some() {
                "menu-tags-active"
            } else {
                "menu-tags"
            }
        }
        Menu::Collections => {
            for collection in state.collections.iter() {
                let is_active = state.active_collection.as_ref() == Some(&collection.id);
                let next = (!is_active).then(|| collection.id.clone());
                list = list.child(
                    menu_row(
                        l,
                        format!("collection-filter-{}", collection.id),
                        &collection.name,
                        None,
                        is_active,
                    )
                    .on_press(filter(RecallCommand::SetCollection(next))),
                );
            }
            if state.active_collection.is_some() {
                "menu-collections-active"
            } else {
                "menu-collections"
            }
        }
    };
    let rows = match menu {
        Menu::Tags => state.facets.tags.len(),
        Menu::Collections => state.collections.len(),
    };
    let visible_rows = super::widgets::span(rows.min(10));
    let height = visible_rows * (CONTROL_HEIGHT + 1.0) - 1.0 + 2.0 * MENU_INSET;
    col()
        .key("filter-menu")
        .anchored(anchor, Side::Bottom, Align::End, 6.0)
        .w(MENU_WIDTH)
        .h(height)
        .padding(MENU_INSET)
        .radius(MENU_RADIUS)
        .fill(t.raised)
        .border(1.0, t.line_strong)
        .shadow(16.0, 40.0, t.shadow)
        .modal_tx(true, |ui: &mut Ui, _| ui.menu = None)
        .child(scroller(l, "filter-menu-scroll", list))
}

fn toast_message(ui: &Ui, l: &Looks) -> Option<(Color, String)> {
    let t = &l.theme;
    if let Some(profile) = &ui.switching_to {
        return Some((t.faint, format!("Switching to {profile}…")));
    }
    if ui.recall.pending_delete.is_some()
        && !ui.sheet_open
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
    match &ui.recall.connection {
        ConnectionStatus::Error(problem) if ui.recall.results_query.is_some() => {
            Some((t.danger, single_line(problem)))
        }
        _ => None,
    }
}

fn toast(l: &Looks, (color, message): (Color, String)) -> El {
    let t = &l.theme;
    row()
        .key("toast")
        .pin(Some(0.0), None, Some(0.0), Some(28.0))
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
                .border(1.0, t.line_strong)
                .shadow(16.0, 40.0, t.shadow)
                .child(dot(6.0, color))
                .child(
                    text(message)
                        .font(theme::ui(13.5, 500.0).lh(20.0))
                        .color(t.ink)
                        .wrap()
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
    cx.titlebar_height(BAR_HEIGHT);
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
    ui.window_width.store(width.to_bits(), Ordering::Relaxed);
    let bar_width = (width - insets.leading - insets.trailing).max(400.0);
    let mut page = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(top_bar(ui, l, width, insets));
    page = match ui.route {
        Route::Browse => page
            .child(strip(ui, l, width))
            .child(browse::view(ui, l, width)),
        Route::Trash => page.child(trash::view(ui, l)),
        Route::Settings(section) => page.child(settings::view(ui, l, section)),
    };
    let mut root = col()
        .key("mimir")
        .size(width, height)
        .fill(t.bg)
        .child(page)
        .on_drop_files(|ui: &mut Ui, paths: &[PathBuf], _: &mut Tx| ui.capture_files(paths))
        .on_drop_hover_within(|ui: &mut Ui, is_over, _: &mut Tx| ui.is_dropping = is_over);
    if ui.route == Route::Browse && ui.shows_commands() {
        root = root.child(browse::commands(ui, l, browse::search_width(bar_width)));
    }
    if let Some(menu) = ui.menu
        && ui.route == Route::Browse
    {
        root = root.child(menu_panel(ui, l, menu));
    }
    if ui.route == Route::Browse
        && ui.sheet_open
        && let Some(sheet) = reading::sheet(ui, l, (width, height))
    {
        root = root.child(sheet);
    }
    if let Some(is_zoomed) = ui.lightbox
        && let Some(lightbox) = reading::lightbox(ui, l, is_zoomed, (width, height))
    {
        root = root.child(lightbox);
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
    if let Some(message) = toast_message(ui, l) {
        root = root.child(toast(l, message));
    }
    if ui.is_dropping {
        root = root.child(drop_veil(l));
    }
    root
}
