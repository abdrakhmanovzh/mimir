use rune::{Align, El, Side, Tx, col, row, text};

use super::icons::{self, kind_label};
use super::shell::{connection, filter};
use super::state::{Looks, Menu, Ui};
use super::theme::{
    self, COMPACT_HEIGHT, CONTROL_HEIGHT, CONTROL_RADIUS, MENU_INSET, MENU_RADIUS, RING_WIDTH,
};
use super::widgets::{LINK_INSET, dot, glyph, link, pressable, rule, scroller, span};
use crate::recall::RecallCommand;
use crate::route::{Route, SettingsSection};
use crate::services::WindowCommand;

const MENU_WIDTH: f32 = 264.0;
const VISIBLE_ROWS: usize = 9;
const FACET_WIDTH: f32 = 184.0;
const FACET_GAP: f32 = 10.0;
const FACET_PAD: f32 = 12.0;

fn line(l: &Looks, key: String, name: &str, is_active: bool) -> El {
    let t = &l.theme;
    let line = pressable(row(), name)
        .key(key)
        .w_full()
        .h(CONTROL_HEIGHT)
        .px(LINK_INSET)
        .gap(10.0)
        .center_y()
        .radius(CONTROL_RADIUS)
        .hover_fill(t.hover)
        .focus_ring(RING_WIDTH, -RING_WIDTH, t.ring())
        .child(
            text(name.to_string())
                .font(theme::ui(13.5, 500.0))
                .color(if is_active { t.ink } else { t.soft })
                .truncate()
                .grow(1.0)
                .shrink(),
        );
    if is_active {
        line.fill(t.selected)
            .child(glyph(&icons::CHECK, 14.0, t.accent))
    } else {
        line
    }
}

fn aside(l: &Looks, words: String) -> El {
    text(words)
        .font(theme::ui(12.0, 400.0))
        .color(l.theme.faint)
}

fn action(l: &Looks, key: &str, name: &str, hint: &str) -> El {
    line(l, key.to_string(), name, false).child(aside(l, hint.to_string()))
}

fn panel(l: &Looks, anchor: &str, align: Align, content: El) -> El {
    let t = &l.theme;
    col()
        .key("menu")
        .anchored(anchor, Side::Bottom, align, 6.0)
        .w(MENU_WIDTH)
        .padding(MENU_INSET)
        .radius(MENU_RADIUS)
        .fill(t.raised)
        .shadow(16.0, 40.0, t.shadow)
        .modal_tx(true, |ui: &mut Ui, _| ui.menu = None)
        .child(content)
}

fn facet(l: &Looks, name: &str, key: &str, rows: Vec<El>) -> Option<El> {
    if rows.is_empty() {
        return None;
    }
    let height = span(rows.len().min(VISIBLE_ROWS)) * CONTROL_HEIGHT;
    let list = col().w_full().children(rows);
    Some(
        col()
            .w(FACET_WIDTH)
            .child(
                text(name)
                    .font(theme::ui(12.5, 450.0))
                    .color(l.theme.faint)
                    .px(LINK_INSET)
                    .pt(6.0)
                    .pb(6.0),
            )
            .child(col().w_full().h(height).child(scroller(l, key, list))),
    )
}

fn filters(ui: &Ui, l: &Looks) -> El {
    let state = &ui.recall;
    let count = |value: u64| aside(l, value.to_string());
    let kinds = state.facets.kinds.iter().map(|kind| {
        let is_active = state.active_kind.as_ref() == Some(&kind.name);
        let next = (!is_active).then(|| kind.name.clone());
        let key = format!("kind-{}", kind.name);
        line(l, key, &kind_label(&kind.name), is_active)
            .checked(is_active)
            .children((!is_active).then(|| count(kind.count)))
            .on_press(filter(RecallCommand::SetKind(next)))
    });
    let tags = state.facets.tags.iter().map(|tag| {
        let is_active = state.active_tag.as_ref() == Some(&tag.name);
        let next = (!is_active).then(|| tag.name.clone());
        line(l, format!("tag-filter-{}", tag.name), &tag.name, is_active)
            .checked(is_active)
            .children((!is_active).then(|| count(tag.count)))
            .on_press(filter(RecallCommand::SetTag(next)))
    });
    let collections = state.collections.iter().map(|collection| {
        let is_active = state.active_collection.as_ref() == Some(&collection.id);
        let next = (!is_active).then(|| collection.id.clone());
        let key = format!("collection-filter-{}", collection.id);
        line(l, key, &collection.name, is_active)
            .checked(is_active)
            .on_press(filter(RecallCommand::SetCollection(next)))
    });
    let columns = [
        facet(l, "Type", "kinds-scroll", kinds.collect()),
        facet(l, "Tag", "tags-scroll", tags.collect()),
        facet(l, "Collection", "collections-scroll", collections.collect()),
    ];
    let shown = columns.iter().flatten().count();
    if shown == 0 {
        return panel(
            l,
            "filters",
            Align::Start,
            aside(l, "Nothing to filter yet".to_string()).padding(8.0),
        );
    }
    let width = span(shown) * (FACET_WIDTH + FACET_GAP) - FACET_GAP + 2.0 * FACET_PAD;
    panel(
        l,
        "filters",
        Align::Start,
        col()
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .w_full()
                    .gap(FACET_GAP)
                    .items_start()
                    .children(columns.into_iter().flatten()),
            )
            .child(if state.has_rail_filter() {
                link(l, "filters-clear", "Clear filters")
                    .self_start()
                    .on_press(filter(RecallCommand::ClearFilters))
            } else {
                row()
                    .h(COMPACT_HEIGHT)
                    .px(LINK_INSET)
                    .center_y()
                    .child(aside(l, "Nothing filtered".to_string()))
            }),
    )
    .w(width)
    .padding(FACET_PAD)
}

fn update(ui: &Ui, l: &Looks) -> Option<El> {
    let update = ui.updates.available.as_ref()?;
    Some(if ui.updates.is_installing {
        line(l, "update".to_string(), "Updating…", false).disabled(true)
    } else {
        let name = format!("Update to v{}", update.latest_version);
        line(l, "update".to_string(), &name, false)
            .child(dot(6.0, l.theme.accent))
            .on_press(|ui: &mut Ui| ui.install_update())
    })
}

fn app(ui: &Ui, l: &Looks) -> El {
    let (color, status) = connection(ui, l);
    let list = col()
        .w_full()
        .gap(1.0)
        .child(
            line(l, "profile-switch".to_string(), &status, false)
                .child(dot(6.0, color))
                .help("Manage profiles (Ctrl+Shift+P)")
                .on_press(|ui: &mut Ui, tx: &mut Tx| {
                    ui.navigate(Route::Settings(SettingsSection::Profiles), tx);
                }),
        )
        .children(update(ui, l))
        .child(rule(l).my(4.0))
        .child(
            action(l, "capture-screenshot", "Capture a region", "Ctrl+Shift+S").on_press(
                |ui: &mut Ui| {
                    ui.menu = None;
                    ui.request(WindowCommand::CaptureScreenshot);
                },
            ),
        )
        .child(rule(l).my(4.0))
        .child(
            line(l, "nav-trash".to_string(), "Trash", false)
                .on_press(|ui: &mut Ui, tx: &mut Tx| ui.navigate(Route::Trash, tx)),
        )
        .child(action(l, "nav-settings", "Settings", "Ctrl+,").on_press(
            |ui: &mut Ui, tx: &mut Tx| {
                ui.navigate(Route::Settings(SettingsSection::Classifier), tx);
            },
        ))
        .child(
            action(l, "appearance", "Appearance", ui.appearance.label())
                .on_press(|ui: &mut Ui| ui.appearance = ui.appearance.next()),
        );
    panel(l, "app-menu", Align::End, list)
}

fn item(ui: &Ui, l: &Looks) -> El {
    let command = |command: RecallCommand| {
        move |ui: &mut Ui| {
            ui.menu = None;
            ui.send(command.clone());
        }
    };
    let list = col()
        .w_full()
        .gap(1.0)
        .children(ui.reading.note.text.is_empty().then(|| {
            line(l, "item-note".to_string(), "Add a note", false)
                .on_press(|ui: &mut Ui, tx: &mut Tx| ui.add_note(tx))
        }))
        .child(
            action(l, "item-reprocess", "Reprocess", "Ctrl+R")
                .on_press(command(RecallCommand::Reprocess)),
        )
        .child(rule(l).my(4.0))
        .child(
            action(l, "item-delete", "Move to Trash", "Ctrl+D")
                .on_press(command(RecallCommand::Delete)),
        );
    panel(l, "item-menu", Align::End, list)
}

#[must_use]
pub fn open(ui: &Ui, l: &Looks, is_focused: bool) -> Option<El> {
    match ui.menu? {
        Menu::Item if is_focused => Some(item(ui, l)),
        Menu::App if !is_focused => Some(app(ui, l)),
        Menu::Filters if !is_focused && ui.route == Route::Browse => Some(filters(ui, l)),
        _ => None,
    }
}
