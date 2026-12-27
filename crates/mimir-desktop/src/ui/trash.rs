use mimir_cli::garden::counted;
use mimir_cli::presentation::{self, single_line};
use mimir_protocol::ItemSummary;
use rune::{El, SurfaceFit, col, row, spacer, text};

use super::icons::{self, kind_name};
use super::state::{Looks, Ui};
use super::theme::{
    self, COMPACT_HEIGHT, PAGE_START, PAGE_WIDTH, THUMB_INSET, THUMB_RADIUS, THUMB_SIZE, TOP_BAR,
};
use super::widgets::{
    Emphasis, LINK_INSET, banner, button, glyph, link, listed, message, scroller, shelf, spinner,
};
use crate::recall::{Loadable, RecallCommand};

fn thumbnail(ui: &Ui, l: &Looks, item: &ItemSummary) -> El {
    let t = &l.theme;
    let square = row()
        .size(THUMB_SIZE, THUMB_SIZE)
        .center()
        .radius(THUMB_RADIUS)
        .fill(t.stage)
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
    let mut controls = row().gap(4.0).center_y();
    let line = listed(l, row())
        .key(format!("trash-{}", item.id))
        .py(THUMB_INSET)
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
        controls = controls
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
        controls = controls
            .child(
                link(l, &format!("restore-{}", item.id), "Restore")
                    .on_press(move |ui: &mut Ui| ui.send(RecallCommand::Restore(restored.clone()))),
            )
            .child(
                link(l, &format!("purge-{}", item.id), "Delete")
                    .mr(-LINK_INSET)
                    .on_press(move |ui: &mut Ui| ui.send(RecallCommand::Purge(purged.clone()))),
            );
    }
    line.child(controls)
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks) -> El {
    let t = &l.theme;
    let trash = &ui.recall.trash;
    let count = trash.items.ready().map(|items| items.len());
    if count == Some(0) {
        return col().w_full().grow(1.0).center().pb(TOP_BAR).child(message(
            l,
            "Trash is empty",
            Some("Deleted items wait here until you empty the trash."),
        ));
    }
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
                    .child(text("Trash").font(theme::display(22.0)).color(t.ink))
                    .children(count.map(|count| {
                        text(counted(count, "item"))
                            .font(theme::ui(14.0, 400.0))
                            .color(t.faint)
                    })),
            )
            .child(
                text("Restore anything you still need. Emptying the trash deletes for good.")
                    .font(theme::note(14.0))
                    .color(t.soft)
                    .wrap_anywhere(),
            ),
    );
    if let Some(count) = count {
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
        Loadable::Ready(items) => {
            page = page.child(shelf(items.iter().map(|item| item_row(ui, l, item))));
        }
    }
    col().w_full().grow(1.0).min_h(0.0).child(scroller(
        l,
        "trash-scroll",
        col()
            .w_full()
            .items_center()
            .pl(PAGE_START)
            .pr(PAGE_START)
            .pt(PAGE_START - 8.0)
            .pb(72.0)
            .child(page)
            .child(spacer()),
    ))
}
