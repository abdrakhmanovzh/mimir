use mimir_protocol::ItemSummary;

use mimir_cli::presentation::{self, present};

pub const COLUMNS: usize = 3;
pub const GAP: f32 = 12.;
pub const PADDING: f32 = 16.;
pub const TITLE_LINES: usize = 2;
pub const BODY_LINES: usize = 9;
pub const SUMMARY_LINES: usize = 3;
pub const MAX_BODY_CHARS: usize = 1_200;
const DEFAULT_COLUMN_WIDTH: f32 = 314.;
const IMAGE_MIN_HEIGHT: f32 = 100.;
const IMAGE_MAX_RATIO: f32 = 1.6;
const COVER_MIN_HEIGHT: f32 = 110.;
const COVER_MAX_RATIO: f32 = 0.85;
const FALLBACK_RATIO: f32 = 0.75;
const CARD_INSET: f32 = 12.;
const SANS_CHAR_WIDTH: f32 = 6.6;
const MONO_CHAR_WIDTH: f32 = 7.3;
const TITLE_LINE: f32 = 18.;
const BODY_LINE: f32 = 20.;
const CODE_LINE: f32 = 18.;
const META_LINE: f32 = 16.;
const ROW_LINE: f32 = 18.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKind {
    Image,
    Cover,
    Note,
    Snippet,
    Link,
    File,
}

impl CardKind {
    pub fn of(item: &ItemSummary) -> Self {
        let kind = item.resolved_kind.as_str();
        match (item.preview_blob_id.is_some(), kind) {
            (true, "screenshot" | "image") if !has_caption(item) => Self::Image,
            (true, _) => Self::Cover,
            (false, "snippet" | "code") => Self::Snippet,
            (false, "file" | "pdf" | "document") => Self::File,
            (false, "note" | "text") => Self::Note,
            (false, _) if item.source_url.is_some() => Self::Link,
            (false, _) => Self::Note,
        }
    }

    pub const fn image_bounds(self) -> Option<(f32, f32)> {
        match self {
            Self::Image => Some((IMAGE_MIN_HEIGHT, IMAGE_MAX_RATIO)),
            Self::Cover => Some((COVER_MIN_HEIGHT, COVER_MAX_RATIO)),
            Self::Note | Self::Snippet | Self::Link | Self::File => None,
        }
    }
}

fn has_caption(item: &ItemSummary) -> bool {
    present(item.user_title.as_deref()).is_some()
        || present(item.user_note.as_deref()).is_some()
        || present(item.resolved_title.as_deref())
            .is_some_and(|title| !presentation::is_capture_filename(title))
}

pub fn column_width(viewport_width: f32) -> f32 {
    let columns = count(COLUMNS);
    let available = viewport_width - PADDING * 2. - GAP * (columns - 1.);
    if available > columns {
        available / columns
    } else {
        DEFAULT_COLUMN_WIDTH
    }
}

pub fn image_height(
    col_width: f32,
    width: Option<u32>,
    height: Option<u32>,
    min_h: f32,
    max_ratio: f32,
) -> f32 {
    let ratio = match (width, height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => {
            dimension(height) / dimension(width)
        }
        _ => FALLBACK_RATIO,
    };
    (col_width * ratio.min(max_ratio)).max(min_h)
}

pub fn card_image_height(item: &ItemSummary, kind: CardKind, col_width: f32) -> Option<f32> {
    let (min_h, max_ratio) = kind.image_bounds()?;
    Some(image_height(
        col_width,
        item.preview_width,
        item.preview_height,
        min_h,
        max_ratio,
    ))
}

pub fn note_title(item: &ItemSummary) -> Option<&str> {
    present(item.user_title.as_deref())
}

pub fn note_body(item: &ItemSummary) -> String {
    let mut body = [
        item.raw_text.as_deref(),
        item.user_note.as_deref(),
        item.resolved_summary.as_deref(),
    ]
    .into_iter()
    .find_map(present)
    .map_or_else(|| presentation::title(item), |text| text.trim().to_string());
    presentation::truncate_chars(&mut body, MAX_BODY_CHARS);
    body
}

pub fn snippet_title(item: &ItemSummary, body: &str) -> Option<String> {
    let first = body.lines().next().map(str::trim);
    present(item.user_title.as_deref())
        .or_else(|| present(item.resolved_title.as_deref()))
        .filter(|title| first != Some(title.trim()))
        .map(presentation::headline)
}

pub fn link_summary(item: &ItemSummary) -> Option<String> {
    let title = presentation::single_line(&presentation::title(item));
    present(item.resolved_summary.as_deref())
        .map(presentation::single_line)
        .filter(|summary| *summary != title)
}

pub fn estimate_height(item: &ItemSummary, col_width: f32) -> f32 {
    let kind = CardKind::of(item);
    let text_width = col_width - CARD_INSET * 2.;
    let has_tags = !item.resolved_tags.is_empty() || !item.user_tags.is_empty();
    let has_footer = has_tags || presentation::status_label(item.status).is_some();
    let tag_row = if has_tags { 4. + ROW_LINE } else { 0. };
    let title_lines = |text: &str| wrapped_lines(text, text_width, SANS_CHAR_WIDTH, TITLE_LINES);
    match kind {
        CardKind::Image => card_image_height(item, kind, col_width).unwrap_or_default(),
        CardKind::Cover => {
            let image = card_image_height(item, kind, col_width).unwrap_or_default();
            let title = title_lines(&presentation::title(item)) * TITLE_LINE;
            image + 20. + title + 4. + META_LINE + tag_row
        }
        CardKind::Note => {
            let title = note_title(item).map_or(0., |title| title_lines(title) * TITLE_LINE + 6.);
            let body = wrapped_lines(&note_body(item), text_width, SANS_CHAR_WIDTH, BODY_LINES);
            let footer = if has_footer { 6. + ROW_LINE } else { 0. };
            CARD_INSET * 2. + title + body * BODY_LINE + footer
        }
        CardKind::Snippet => {
            let body = note_body(item);
            let title = snippet_title(item, &body)
                .map_or(0., |title| title_lines(&title) * TITLE_LINE + 6.);
            let code = wrapped_lines(&body, text_width, MONO_CHAR_WIDTH, BODY_LINES);
            let footer = if has_footer { 6. + ROW_LINE } else { 0. };
            CARD_INSET * 2. + 2. + title + code * CODE_LINE + footer
        }
        CardKind::Link => {
            let title = title_lines(&presentation::title(item)) * TITLE_LINE;
            let summary = link_summary(item).map_or(0., |summary| {
                5. + wrapped_lines(&summary, text_width, SANS_CHAR_WIDTH, SUMMARY_LINES)
                    * TITLE_LINE
            });
            let tags = if has_tags { 5. + ROW_LINE } else { 0. };
            CARD_INSET * 2. + title + 5. + ROW_LINE + summary + tags
        }
        CardKind::File => {
            let footer = if has_footer { 5. + ROW_LINE } else { 0. };
            CARD_INSET * 2. + TITLE_LINE + footer
        }
    }
}

pub fn pack_columns(
    items: &[ItemSummary],
    columns: usize,
    col_width: f32,
    gap: f32,
) -> Vec<Vec<usize>> {
    let columns = columns.max(1);
    let mut placed = vec![Vec::new(); columns];
    let mut heights = vec![0_f32; columns];
    for (index, item) in items.iter().enumerate() {
        let shortest = heights
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map_or(0, |(column, _)| column);
        let gap_before = if placed[shortest].is_empty() { 0. } else { gap };
        heights[shortest] += gap_before + estimate_height(item, col_width);
        placed[shortest].push(index);
    }
    placed
}

pub fn neighbor(
    columns: &[Vec<usize>],
    tops: &[f32],
    heights: &[f32],
    current: usize,
    direction: Direction,
) -> Option<usize> {
    let (col, slot) = columns.iter().enumerate().find_map(|(col, indices)| {
        indices
            .iter()
            .position(|&index| index == current)
            .map(|slot| (col, slot))
    })?;
    match direction {
        Direction::Up => slot
            .checked_sub(1)
            .and_then(|next| columns[col].get(next).copied()),
        Direction::Down => columns[col].get(slot + 1).copied(),
        Direction::Left => {
            let target = col.checked_sub(1)?;
            closest_vertical(
                &columns[target],
                tops,
                heights,
                center(tops, heights, current),
            )
        }
        Direction::Right => {
            let target = columns.get(col + 1)?;
            closest_vertical(target, tops, heights, center(tops, heights, current))
        }
    }
}

fn center(tops: &[f32], heights: &[f32], index: usize) -> f32 {
    tops.get(index).copied().unwrap_or(0.) + heights.get(index).copied().unwrap_or(0.) * 0.5
}

fn closest_vertical(column: &[usize], tops: &[f32], heights: &[f32], y: f32) -> Option<usize> {
    column.iter().copied().min_by(|&a, &b| {
        (center(tops, heights, a) - y)
            .abs()
            .total_cmp(&(center(tops, heights, b) - y).abs())
    })
}

fn wrapped_lines(text: &str, width: f32, char_width: f32, max_lines: usize) -> f32 {
    let per_line = (width / char_width).max(1.);
    let lines: f32 = text
        .lines()
        .map(|line| (count(line.chars().count()) / per_line).ceil().max(1.))
        .sum();
    lines.clamp(1., count(max_lines))
}

fn count(value: usize) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

fn dimension(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

#[cfg(test)]
mod tests {
    use mimir_protocol::{ItemStatus, ItemSummary, Visibility};

    use super::{COLUMNS, Direction, GAP, image_height, neighbor, pack_columns};

    fn item(kind: &str, preview: Option<(u32, u32)>, has_blob: bool) -> ItemSummary {
        ItemSummary {
            id: kind.to_string(),
            owner_id: "local".to_string(),
            source_url: None,
            raw_text: None,
            user_note: None,
            user_title: None,
            user_category: None,
            user_tags: Vec::new(),
            removed_tags: Vec::new(),
            visibility: Visibility::Private,
            status: ItemStatus::Ready,
            resolved_kind: kind.to_string(),
            resolved_title: Some("screenshot.png".to_string()),
            resolved_summary: None,
            resolved_category: None,
            resolved_tags: Vec::new(),
            preview_blob_id: has_blob.then(|| "blob".to_string()),
            preview_width: preview.map(|(width, _)| width),
            preview_height: preview.map(|(_, height)| height),
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn image_height_respects_aspect_clamp_and_fallback() {
        let cases = [
            (Some(400), Some(200), 100., 1.6, 150.),
            (Some(100), Some(1000), 100., 1.6, 480.),
            (Some(1000), Some(100), 100., 1.6, 100.),
            (None, None, 100., 1.6, 225.),
            (Some(0), Some(50), 100., 1.6, 225.),
            (Some(300), Some(600), 110., 0.85, 255.),
        ];
        for (width, height, min_h, max_ratio, expected) in cases {
            let actual = image_height(300., width, height, min_h, max_ratio);
            assert!(
                (actual - expected).abs() < 0.01,
                "{width:?}x{height:?} gave {actual}, expected {expected}"
            );
        }
    }

    #[test]
    fn pack_columns_places_each_item_in_the_shortest_column() {
        let tall = item("screenshot", Some((100, 160)), true);
        let short = item("screenshot", Some((300, 100)), true);
        let missing = item("image", None, true);
        let items = [
            tall.clone(),
            short.clone(),
            short.clone(),
            short.clone(),
            missing,
            short,
            tall,
        ];

        let columns = pack_columns(&items, COLUMNS, 300., GAP);

        assert_eq!(columns, vec![vec![0], vec![1, 3, 5, 6], vec![2, 4]]);
    }

    #[test]
    fn neighbor_moves_within_column_and_across_to_closest_card() {
        let columns = vec![vec![0, 3], vec![1, 4, 5], vec![2]];
        let tops = [0., 0., 0., 212., 112., 224.];
        let heights = [200., 100., 300., 100., 100., 100.];
        let cases = [
            (0, Direction::Up, None),
            (0, Direction::Down, Some(3)),
            (0, Direction::Left, None),
            (0, Direction::Right, Some(1)),
            (3, Direction::Up, Some(0)),
            (3, Direction::Down, None),
            (3, Direction::Right, Some(5)),
            (4, Direction::Left, Some(0)),
            (4, Direction::Right, Some(2)),
            (4, Direction::Down, Some(5)),
            (2, Direction::Right, None),
            (2, Direction::Left, Some(4)),
        ];
        for (current, direction, expected) in cases {
            assert_eq!(
                neighbor(&columns, &tops, &heights, current, direction),
                expected,
                "{current} {direction:?}"
            );
        }
    }
}
