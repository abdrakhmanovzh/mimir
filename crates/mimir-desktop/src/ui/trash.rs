use mimir_cli::presentation::{self, single_line};
use mimir_protocol::ItemSummary;
use rune::{El, SurfaceFit, col, row, spacer, text};

use super::icons::{self, kind_name};
use super::state::{Looks, Ui};
use super::theme::{
    self, COMPACT_HEIGHT, GUTTER, PAGE_WIDTH, SECTION_GAP, THUMB_INSET, THUMB_RADIUS, THUMB_SIZE,
};
use super::widgets::{
    Emphasis, banner, button, empty, glyph, link, scroller, shelf, spinner, surfaced,
};
use crate::recall::{Loadable, RecallCommand};

fn thumbnail(ui: &Ui, l: &Looks, item: &ItemSummary) -> El {
    let t = &l.theme;
    let square = row()
        .size(THUMB_SIZE, THUMB_SIZE)
        .center()
        .radius(THUMB_RADIUS)
        .fill(t.sunken)
        .clip_rounded(THUMB_RADIUS);
    match ui.images.thumbnail(item) {
        Some(image) if image.error().is_none() => {
            square.pixels_fit(image.pixels(), SurfaceFit::Fill)
        }
        _ => square.child(glyph(icons::kind(&item.resolved_kind), 16.0, t.faint)),
    }
}

fn item_row(ui: &Ui, l: &Looks, item: &ItemSummary) -> El {
    let t = &l.theme;
    let is_doomed = ui.recall.trash.pending_purge.as_deref() == Some(item.id.as_str());
    let (restored, purged) = (item.id.clone(), item.id.clone());
    let source = presentation::domain(item).unwrap_or_else(|| kind_name(&item.resolved_kind));
    let mut line = surfaced(row(), &t.card)
        .key(format!("trash-{}", item.id))
        .w_full()
        .padding(THUMB_INSET)
        .pr(18.0)
        .gap(14.0)
        .center_y()
        .child(thumbnail(ui, l, item))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(single_line(&presentation::title(item)))
                        .font(theme::title(14.5))
                        .color(t.ink)
                        .truncate(),
                )
                .child(text(source).font(theme::meta()).color(t.faint).truncate()),
        );
    if is_doomed {
        line = line
            .child(
                text("Delete forever?")
                    .font(theme::ui(12.5, 500.0))
                    .color(t.soft)
                    .pr(4.0),
            )
            .child(
                button(
                    l,
                    &format!("purge-cancel-{}", item.id),
                    "Cancel",
                    Emphasis::Ghost,
                )
                .h(COMPACT_HEIGHT)
                .on_press(|ui: &mut Ui| ui.send(RecallCommand::CancelDelete)),
            )
            .child(
                button(
                    l,
                    &format!("purge-confirm-{}", item.id),
                    "Delete forever",
                    Emphasis::Danger,
                )
                .h(COMPACT_HEIGHT)
                .on_press(move |ui: &mut Ui| ui.send(RecallCommand::Purge(purged.clone()))),
            );
    } else {
        line = line
            .child(
                link(l, &format!("restore-{}", item.id), "Restore")
                    .on_press(move |ui: &mut Ui| ui.send(RecallCommand::Restore(restored.clone()))),
            )
            .child(
                link(l, &format!("purge-{}", item.id), "Delete")
                    .on_press(move |ui: &mut Ui| ui.send(RecallCommand::Purge(purged.clone()))),
            );
    }
    line
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks) -> El {
    let t = &l.theme;
    let trash = &ui.recall.trash;
    let count = trash.items.ready().map_or(0, |items| items.len());
    let noun = if count == 1 { "item" } else { "items" };
    let mut heading = row().w_full().gap(10.0).center_y().child(
        col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(6.0)
            .child(
                row()
                    .gap(12.0)
                    .items_baseline()
                    .child(text("Trash").font(theme::display(28.0)).color(t.ink))
                    .child(
                        text(format!("{count} {noun}"))
                            .font(theme::ui(14.0, 400.0))
                            .color(t.faint),
                    ),
            )
            .child(
                text("Restore anything you still need. Emptying the trash deletes for good.")
                    .font(theme::note(14.5))
                    .color(t.soft)
                    .wrap(),
            ),
    );
    if count > 0 {
        heading = if trash.pending_empty {
            heading
                .child(
                    button(l, "empty-cancel", "Cancel", Emphasis::Ghost)
                        .on_press(|ui: &mut Ui| ui.send(RecallCommand::CancelDelete)),
                )
                .child(
                    button(
                        l,
                        "empty-confirm",
                        &format!("Delete all {count} forever"),
                        Emphasis::Danger,
                    )
                    .on_press(|ui: &mut Ui| ui.send(RecallCommand::EmptyTrash)),
                )
        } else {
            heading.child(
                button(l, "empty-trash", "Empty trash", Emphasis::Quiet)
                    .on_press(|ui: &mut Ui| ui.send(RecallCommand::EmptyTrash)),
            )
        };
    }
    let mut page = col().w_full().max_w(PAGE_WIDTH).gap(24.0).child(heading);
    match &trash.items {
        Loadable::Empty | Loadable::Loading => {
            page = page.child(row().w_full().py(30.0).center().child(spinner(l, 16.0)));
        }
        Loadable::Failed(problem) => page = page.child(banner(l, t.danger, problem)),
        Loadable::Ready(items) if items.is_empty() => {
            page = page.child(empty(
                l,
                &icons::TRASH,
                "Trash is empty",
                "Deleted items wait here until you empty the trash.",
            ));
        }
        Loadable::Ready(items) => {
            page = page.child(shelf(items.iter().map(|item| item_row(ui, l, item))));
        }
    }
    col().w_full().grow(1.0).min_h(0.0).child(scroller(
        l,
        "trash-scroll",
        col()
            .w_full()
            .px(GUTTER)
            .pt(SECTION_GAP)
            .pb(72.0)
            .items_center()
            .child(page)
            .child(spacer()),
    ))
}
