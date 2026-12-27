use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use mimir_protocol::ItemSummary;
use rune::{El, PointerEvent, ScrollPos, Tx, col, el};

use super::cards::{self, Face};
use super::masonry::{self, Direction, GAP, SIDE, Slot};
use super::state::{Looks, Ui};
use super::theme::TOP_BAR;
use super::widgets::{scroller, span};
use crate::recall::{RecallCommand, RecallState};

const WALL: &str = "wall";
const ANCHOR_CHANGE: f32 = 0.5;

#[derive(Debug, Default, PartialEq, Eq)]
struct Results {
    session: u64,
    query: Option<String>,
    kind: Option<String>,
    tag: Option<String>,
    collection: Option<String>,
}

impl Results {
    fn of(state: &RecallState) -> Self {
        Self {
            session: state.session,
            query: state.results_query.clone(),
            kind: state.results_kind.clone(),
            tag: state.results_tag.clone(),
            collection: state.results_collection.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Wall {
    results: Results,
    items: Arc<Vec<ItemSummary>>,
    faces: Vec<Rc<Face>>,
    slots: Vec<Slot>,
    width: f32,
    column: f32,
    columns: usize,
}

impl Wall {
    fn arrange(&mut self, state: &RecallState, width: f32) {
        let results = Results::of(state);
        let is_same_width = (self.width - width).abs() < f32::EPSILON;
        if is_same_width && Arc::ptr_eq(&self.items, &state.items) && self.results == results {
            return;
        }
        let (columns, column) = masonry::columns(width);
        let keeps_columns = self.columns == columns && self.results == results;
        let wrap = cards::wrap_width(column);
        let keeps_faces = (cards::wrap_width(self.column) - wrap).abs() < f32::EPSILON;
        let known: HashMap<&str, usize> = self
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.id.as_str(), index))
            .collect();
        let before: Vec<Option<usize>> = state
            .items
            .iter()
            .map(|item| known.get(item.id.as_str()).copied())
            .collect();
        let faces: Vec<Rc<Face>> = state
            .items
            .iter()
            .zip(&before)
            .map(|(item, before)| {
                before
                    .filter(|&index| keeps_faces && self.items[index] == *item)
                    .map_or_else(
                        || Rc::new(Face::new(item, wrap)),
                        |index| Rc::clone(&self.faces[index]),
                    )
            })
            .collect();
        let heights: Vec<f32> = faces.iter().map(|face| face.height(column)).collect();
        let kept: Vec<Option<usize>> = before
            .iter()
            .map(|before| {
                before
                    .filter(|_| keeps_columns)
                    .map(|index| self.slots[index].column)
            })
            .collect();
        *self = Self {
            slots: masonry::place(&heights, &kept, columns),
            items: Arc::clone(&state.items),
            results,
            faces,
            width,
            column,
            columns,
        };
    }
}

#[derive(Debug, Default)]
struct Anchor {
    item_id: String,
    above: f32,
    width: f32,
}

#[derive(Debug, Default)]
pub struct Browsing {
    pub wall: Wall,
    pub offset: f32,
    pub is_marking: bool,
    pub is_searching: bool,
    band: Option<f32>,
    anchor: Anchor,
}

impl Browsing {
    fn drop_anchor(&mut self) {
        let first = self
            .wall
            .slots
            .iter()
            .position(|slot| slot.bottom > self.offset);
        if let Some(index) = first {
            self.anchor = Anchor {
                item_id: self.wall.items[index].id.clone(),
                above: self.offset - self.wall.slots[index].top,
                width: self.wall.width,
            };
        }
    }
}

impl Ui {
    fn wall_height(&self) -> f32 {
        self.window.get().1 - TOP_BAR
    }

    fn with_wall<T>(&mut self, read: impl FnOnce(&mut Browsing, f32) -> T) -> T {
        let height = self.wall_height();
        let browsing = self.browsing.get_mut();
        browsing.wall.arrange(&self.recall, self.window.get().0);
        read(browsing, height)
    }

    fn scroll_wall(&mut self, offset: f32, tx: &mut Tx) {
        self.with_wall(|browsing, _| {
            browsing.offset = offset;
            browsing.drop_anchor();
        });
        tx.scroll_to_instant(WALL, 0.0, offset);
    }

    pub fn rewind_wall(&mut self, tx: &mut Tx) {
        self.scroll_wall(0.0, tx);
    }

    pub fn reveal_selected(&mut self, tx: &mut Tx) {
        let selected = self.recall.selected;
        let offset = self.with_wall(|browsing, height| {
            let slot = *browsing.wall.slots.get(selected?)?;
            Some(masonry::reveal(slot, browsing.offset, height))
        });
        if let Some(offset) = offset {
            self.scroll_wall(offset, tx);
        }
    }

    pub fn mark_selected(&mut self, tx: &mut Tx) -> bool {
        let selected = self.recall.selected;
        let index = self.with_wall(|browsing, height| {
            browsing.is_marking = true;
            browsing.band = None;
            let is_shown = |slot: &Slot| {
                slot.top >= browsing.offset && slot.bottom <= browsing.offset + height
            };
            let slots = &browsing.wall.slots;
            selected
                .filter(|&index| slots.get(index).is_some_and(is_shown))
                .or_else(|| slots.iter().position(is_shown))
                .or(selected)
        });
        index.is_some_and(|index| {
            self.select_index(index, tx);
            true
        })
    }

    pub fn neighbor(&mut self, direction: Direction) -> Option<usize> {
        let current = self.recall.selected.unwrap_or(0);
        self.with_wall(|browsing, _| {
            let slots = &browsing.wall.slots;
            (!slots.is_empty())
                .then(|| masonry::navigate(slots, current, direction, &mut browsing.band))
        })
    }

    pub fn load_more(&self) {
        if self.recall.next_cursor.is_some() && !self.recall.searching {
            self.send(RecallCommand::LoadMore);
        }
    }

    fn wall_scrolled(&mut self, pos: &ScrollPos, tx: &mut Tx) {
        let offset = pos.offset[1];
        let (is_same_window, resized, end) = self.with_wall(|browsing, height| {
            let wall = &browsing.wall;
            let anchor = &browsing.anchor;
            let resized = ((wall.width - anchor.width).abs() > ANCHOR_CHANGE
                && browsing.offset > 0.0)
                .then(|| wall.items.iter().position(|item| item.id == anchor.item_id))
                .flatten()
                .map(|index| (wall.slots[index].top + anchor.above).max(0.0));
            let is_same_window =
                masonry::window(browsing.offset, height) == masonry::window(offset, height);
            let end = masonry::height(&wall.slots);
            if resized.is_none() {
                browsing.offset = offset;
                browsing.drop_anchor();
            }
            (is_same_window, resized, end)
        });
        if let Some(offset) = resized {
            self.scroll_wall(offset, tx);
            tx.instant();
        } else if is_same_window {
            tx.live_only();
        } else {
            tx.instant();
        }
        if offset + 3.0 * pos.viewport[1] > end {
            self.load_more();
        }
    }

    fn pointer_moved(&mut self, tx: &mut Tx) {
        let browsing = self.browsing.get_mut();
        if browsing.is_marking && self.recall.pending_delete.is_none() {
            browsing.is_marking = false;
            tx.instant();
        } else {
            tx.live_only();
        }
    }
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks, width: f32, height: f32) -> El {
    let mut browsing = ui.browsing.borrow_mut();
    browsing.wall.arrange(&ui.recall, width);
    let browsing = &*browsing;
    let wall = &browsing.wall;
    let window = masonry::window(browsing.offset, height);
    let cards = masonry::within(&wall.slots, &window)
        .into_iter()
        .map(|index| {
            let slot = wall.slots[index];
            let is_marked = browsing.is_marking && ui.recall.selected == Some(index);
            let size = (wall.column, slot.bottom - slot.top);
            let left = SIDE + span(slot.column) * (wall.column + GAP);
            cards::card(
                ui,
                l,
                &wall.items[index],
                &wall.faces[index],
                size,
                is_marked,
            )
            .absolute(left, slot.top)
        });
    let canvas = el()
        .w_full()
        .h(masonry::height(&wall.slots))
        .children(cards);
    let page = col()
        .on_mount(|ui: &mut Ui, tx: &mut Tx| {
            let offset = ui.browsing.get_mut().offset;
            tx.scroll_to_instant(WALL, 0.0, offset);
        })
        .on_scroll_offset_state(|ui: &mut Ui, pos: ScrollPos, tx: &mut Tx| {
            ui.wall_scrolled(&pos, tx);
        })
        .on_pointer_move_local(|ui: &mut Ui, _: PointerEvent, tx: &mut Tx| ui.pointer_moved(tx))
        .child(canvas);
    scroller(l, WALL, page)
}
