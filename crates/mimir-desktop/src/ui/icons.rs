use std::borrow::Cow;

use gpui::{AssetSource, Div, SharedString, Svg, div, prelude::*, px, rgb, svg};

use super::theme;

const MARK: &str = "icons/mimir-mark.svg";
const MARK_DIAMOND: &str = "icons/mimir-mark-diamond.svg";
pub const ALL: &str = "icons/all.svg";
pub const CLOSE: &str = "icons/close.svg";
pub const COLLECTION: &str = "icons/collection.svg";
pub const GARDEN: &str = "icons/garden.svg";
pub const INSPECTOR: &str = "icons/inspector.svg";
pub const PLUS: &str = "icons/plus.svg";
pub const RAIL: &str = "icons/rail.svg";
pub const SEARCH: &str = "icons/search.svg";
pub const SETTINGS: &str = "icons/settings.svg";
pub const TRASH: &str = "icons/trash.svg";
const ARTICLE: &str = "icons/kind-article.svg";
const BOOKMARK: &str = "icons/kind-bookmark.svg";
const FILE: &str = "icons/kind-file.svg";
const IMAGE: &str = "icons/kind-image.svg";
const NOTE: &str = "icons/kind-note.svg";
const REFERENCE: &str = "icons/kind-reference.svg";
const SCREENSHOT: &str = "icons/kind-screenshot.svg";
const SNIPPET: &str = "icons/kind-snippet.svg";
const UNKNOWN: &str = "icons/kind-unknown.svg";

macro_rules! strokes {
    ($path:literal) => {
        strokes!($path, "")
    };
    ($path:literal, $solid:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">"#,
            r#"<path fill="none" stroke="black" stroke-width="2" d=""#,
            $path,
            r#""/><path fill="black" d=""#,
            $solid,
            r#""/></svg>"#
        )
        .as_bytes()
    };
}

const ICONS: [(&str, &[u8]); 21] = [
    (
        MARK,
        strokes!(
            "M5 3V21M19 3V21M5 3L19 12M19 3L5 12",
            "M12 13.5L14.25 16.5L12 19.5L9.75 16.5Z"
        ),
    ),
    (
        MARK_DIAMOND,
        strokes!("", "M12 13.5L14.25 16.5L12 19.5L9.75 16.5Z"),
    ),
    (ALL, strokes!("M4 6H20M4 12H20M4 18H20")),
    (CLOSE, strokes!("M6 6L18 18M18 6L6 18")),
    (
        COLLECTION,
        strokes!("M12 4L20 9L12 14L4 9ZM4 14L12 19L20 14"),
    ),
    (GARDEN, strokes!("M12 21V3M12 13L5 5M12 13L19 5")),
    (INSPECTOR, strokes!("M4 5H20V19H4ZM15 5V19")),
    (PLUS, strokes!("M12 5V19M5 12H19")),
    (RAIL, strokes!("M4 5H20V19H4ZM9 5V19")),
    (SEARCH, strokes!("M10 3L17 10L10 17L3 10ZM13.5 13.5L21 21")),
    (
        SETTINGS,
        strokes!("M12 3L20 7.5V16.5L12 21L4 16.5V7.5ZM12 9L15 12L12 15L9 12Z"),
    ),
    (TRASH, strokes!("M4 7H20M9 7V4H15V7M6 7L7 20H17L18 7")),
    (ARTICLE, strokes!("M8 3V21M8 3L17 9M8 10L17 16")),
    (BOOKMARK, strokes!("M7 3V20L12 14L17 20V3")),
    (FILE, strokes!("M12 3L18 9L6 21M12 3L6 9L18 21")),
    (
        IMAGE,
        strokes!("M12 3L20 12L12 21L4 12ZM12 9L14.5 12L12 15L9.5 12Z"),
    ),
    (NOTE, strokes!("M8 21V3L17 12")),
    (REFERENCE, strokes!("M7 21V3L16 8L7 13L16 21")),
    (SCREENSHOT, strokes!("M5 4V20M19 4V20M5 4L19 20M19 4L5 20")),
    (SNIPPET, strokes!("M9 5L3 12L9 19M15 5L21 12L15 19")),
    (UNKNOWN, strokes!("M12 3V21M7 9L17 15")),
];

pub struct MimirAssets;

impl AssetSource for MimirAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, svg)| Cow::Borrowed(*svg)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let names = ICONS.iter().map(|(name, _)| *name);
        Ok(names
            .filter(|name| name.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

pub fn for_kind(kind: &str) -> &'static str {
    match kind {
        "article" => ARTICLE,
        "screenshot" => SCREENSHOT,
        "image" => IMAGE,
        "snippet" | "code" => SNIPPET,
        "note" | "text" => NOTE,
        "bookmark" | "link" => BOOKMARK,
        "file" | "pdf" | "document" => FILE,
        "reference" => REFERENCE,
        _ => UNKNOWN,
    }
}

pub fn icon(path: &'static str, size: f32, color: u32) -> Svg {
    svg()
        .path(path)
        .flex_none()
        .size(px(size))
        .text_color(rgb(color))
}

pub fn mark(size: f32) -> Div {
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(icon(MARK, size, theme::TEXT))
        .child(icon(MARK_DIAMOND, size, theme::BRONZE).absolute().inset_0())
}
