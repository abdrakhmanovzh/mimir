use std::ops::Range;

use super::theme::GUTTER;
use super::widgets::span;

pub const GAP: f32 = 16.0;
pub const SIDE: f32 = GUTTER;
pub const TOP: f32 = 8.0;
const BOTTOM: f32 = 40.0;
const IDEAL_WIDTH: f32 = 325.0;
const MOST_COLUMNS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub column: usize,
    pub top: f32,
    pub bottom: f32,
}

impl Slot {
    fn distance_to(self, y: f32) -> f32 {
        (self.top - y).max(y - self.bottom).max(0.0)
    }
}

#[must_use]
pub fn columns(width: f32) -> (usize, f32) {
    let count = (1..=MOST_COLUMNS)
        .rev()
        .find(|&count| (span(count) - 0.5) * IDEAL_WIDTH <= width)
        .unwrap_or(1);
    let room = width - 2.0 * SIDE - GAP * (span(count) - 1.0);
    (count, room / span(count))
}

#[must_use]
pub fn place(heights: &[f32], kept: &[Option<usize>], count: usize) -> Vec<Slot> {
    let mut filled = vec![0.0_f32; count];
    for (height, column) in heights.iter().zip(kept) {
        if let Some(column) = column {
            filled[*column] += height + GAP;
        }
    }
    let mut bottoms = vec![TOP; count];
    heights
        .iter()
        .zip(kept)
        .map(|(&height, &column)| {
            let column = column.unwrap_or_else(|| {
                let shortest = (0..count)
                    .min_by(|&left, &right| filled[left].total_cmp(&filled[right]))
                    .unwrap_or(0);
                filled[shortest] += height + GAP;
                shortest
            });
            let top = bottoms[column];
            bottoms[column] = top + height + GAP;
            Slot {
                column,
                top,
                bottom: top + height,
            }
        })
        .collect()
}

#[must_use]
pub fn height(slots: &[Slot]) -> f32 {
    slots.iter().map(|slot| slot.bottom).fold(0.0, f32::max) + BOTTOM
}

#[must_use]
pub fn window(offset: f32, viewport: f32) -> Range<f32> {
    let step = (viewport / 2.0).max(1.0);
    let from = (offset / step).floor() * step;
    from - step..from + viewport + 2.0 * step
}

#[must_use]
pub fn within(slots: &[Slot], window: &Range<f32>) -> Vec<usize> {
    (0..slots.len())
        .filter(|&index| slots[index].bottom >= window.start && slots[index].top <= window.end)
        .collect()
}

#[must_use]
pub fn reveal(slot: Slot, offset: f32, viewport: f32) -> f32 {
    let latest = slot.top - TOP;
    let earliest = slot.bottom + GAP - viewport;
    offset.max(earliest).min(latest).max(0.0)
}

#[must_use]
pub fn navigate(
    slots: &[Slot],
    current: usize,
    direction: Direction,
    band: &mut Option<f32>,
) -> usize {
    let Some(&from) = slots.get(current) else {
        return 0;
    };
    let mut same = (0..slots.len()).filter(|&index| slots[index].column == from.column);
    match direction {
        Direction::Up => {
            *band = None;
            same.take_while(|&index| index < current).last()
        }
        Direction::Down => {
            *band = None;
            same.find(|&index| index > current)
        }
        Direction::Left | Direction::Right => {
            let y = *band.get_or_insert(f32::midpoint(from.top, from.bottom));
            let target = if direction == Direction::Right {
                Some(from.column + 1)
            } else {
                from.column.checked_sub(1)
            };
            (0..slots.len())
                .filter(|&index| Some(slots[index].column) == target)
                .min_by(|&left, &right| {
                    slots[left]
                        .distance_to(y)
                        .total_cmp(&slots[right].distance_to(y))
                })
        }
    }
    .unwrap_or(current)
}

#[cfg(test)]
mod tests {
    use super::{Direction, GAP, columns, navigate, place, reveal, window, within};
    use crate::ui::widgets::span;

    fn heights(count: usize) -> Vec<f32> {
        (0..count)
            .map(|index| 80.0 + span(index * 137 % 11) * 37.0)
            .collect()
    }

    #[test]
    fn columns_fill_the_width_and_stay_comfortable() {
        for (width, expected) in [(860.0, 3), (1280.0, 4), (1440.0, 4), (1920.0, 6)] {
            let (count, column) = columns(width);
            assert_eq!(count, expected, "{width}");
            assert!((260.0..360.0).contains(&column), "{width}: {column}");
        }
    }

    #[test]
    fn placed_items_keep_their_column_through_paging_edits_and_new_saves() {
        let all = heights(120);
        let first = place(&all[..50], &[None; 50], 4);
        let kept: Vec<_> = (0..120)
            .map(|index| first.get(index).map(|slot| slot.column))
            .collect();
        let paged = place(&all, &kept, 4);
        assert_eq!(paged[..50], first);
        assert_eq!(paged, place(&all, &[None; 120], 4));

        let shortest = (0..4)
            .min_by(|&left, &right| {
                let bottom = |column| {
                    paged
                        .iter()
                        .filter(|slot| slot.column == column)
                        .map(|slot| slot.bottom)
                        .fold(0.0, f32::max)
                };
                bottom(left).total_cmp(&bottom(right))
            })
            .unwrap();
        let grown: Vec<f32> = std::iter::once(200.0).chain(all.iter().copied()).collect();
        let kept: Vec<_> = std::iter::once(None)
            .chain(paged.iter().map(|slot| Some(slot.column)))
            .collect();
        let added = place(&grown, &kept, 4);
        assert_eq!(added[0].column, shortest);
        for (before, after) in paged.iter().zip(&added[1..]) {
            let moved = if after.column == shortest {
                200.0 + GAP
            } else {
                0.0
            };
            assert_eq!(after.column, before.column);
            assert!((after.top - before.top - moved).abs() < 0.01);
        }
    }

    #[test]
    fn arrows_visit_every_neighbor_and_scrolling_shows_it() {
        let slots = place(&heights(90), &[None; 90], 4);
        for current in 0..slots.len() {
            let down = navigate(&slots, current, Direction::Down, &mut None);
            if down != current {
                assert_eq!(navigate(&slots, down, Direction::Up, &mut None), current);
                assert!((slots[down].top - slots[current].bottom - GAP).abs() < 0.01);
            }
            for (there, back, last) in [
                (Direction::Right, Direction::Left, 3),
                (Direction::Left, Direction::Right, 0),
            ] {
                let mut band = None;
                let beside = navigate(&slots, current, there, &mut band);
                assert_eq!(beside == current, slots[current].column == last);
                if beside != current {
                    assert_eq!(navigate(&slots, beside, back, &mut band), current);
                }
            }
            for offset in [0.0, 900.0, 5000.0] {
                let offset = reveal(slots[current], offset, 640.0);
                assert!(slots[current].top >= offset && slots[current].bottom <= offset + 640.0);
                assert!(within(&slots, &window(offset, 640.0)).contains(&current));
            }
        }
        assert_eq!(navigate(&[], 3, Direction::Down, &mut None), 0);
    }
}
