use rune::Icon;

macro_rules! glyph {
    ($ident:ident, $name:literal, $path:literal) => {
        pub static $ident: Icon = Icon {
            name: $name,
            view: 24.0,
            body: concat!(
                r#"<path d=""#,
                $path,
                r#"" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="square" stroke-linejoin="miter" stroke-miterlimit="4"/>"#
            ),
        };
    };
}

pub static MARK: Icon = Icon {
    name: "mimir-mark",
    view: 24.0,
    body: r#"<path d="M5 20V4L19 12.5M19 20V4L5 12.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="butt" stroke-linejoin="miter" stroke-miterlimit="4"/>"#,
};

pub static MARK_GEM: Icon = Icon {
    name: "mimir-mark-gem",
    view: 24.0,
    body: r#"<path d="M12 13.5L14.4 16.6L12 19.7L9.6 16.6Z" fill="currentColor"/>"#,
};

glyph!(
    SUN,
    "mimir-sun",
    "M10.3 8.3H13.7L15.7 10.3V13.7L13.7 15.7H10.3L8.3 13.7V10.3ZM12 3V5M12 19V21M3 12H5M19 12H21M5.6 5.6L6.7 6.7M17.3 17.3L18.4 18.4M5.6 18.4L6.7 17.3M17.3 6.7L18.4 5.6"
);
glyph!(
    MOON,
    "mimir-moon",
    "M19.5 14.5A7.5 7.5 0 0 1 9.5 4.5A7.5 7.5 0 1 0 19.5 14.5Z"
);
glyph!(
    HALF,
    "mimir-half",
    "M9 4H15L20 9V15L15 20H9L4 15V9ZM12 4V20M12 8H18M12 12H19.2M12 16H18"
);
glyph!(CHEVRON, "mimir-chevron", "M7.5 10L12 14.5L16.5 10");
glyph!(
    SEARCH,
    "mimir-search",
    "M8 4H13L17 8V13L13 17H8L4 13V8ZM15.5 15.5L20 20"
);
glyph!(
    SETTINGS,
    "mimir-settings",
    "M12 3L19.8 7.5V16.5L12 21L4.2 16.5V7.5ZM12 8.8L15.2 12L12 15.2L8.8 12Z"
);
glyph!(
    TRASH,
    "mimir-trash",
    "M4.5 7H19.5M9.5 7V4H14.5V7M6.5 7L7.5 20H16.5L17.5 7M10.2 11V16M13.8 11V16"
);
glyph!(PLUS, "mimir-plus", "M12 5.5V18.5M5.5 12H18.5");
glyph!(CLOSE, "mimir-close", "M6.5 6.5L17.5 17.5M17.5 6.5L6.5 17.5");
glyph!(CHECK, "mimir-check", "M5.5 12.5L10 17L18.5 7.5");
glyph!(BACK, "mimir-back", "M14.5 5.5L8 12L14.5 18.5");
glyph!(
    OPEN,
    "mimir-open",
    "M13.5 5H19V10.5M19 5L11 13M9.5 6H5V19H18V14.5"
);
glyph!(COPY, "mimir-copy", "M9 9H19V20H9ZM5 15V4H15");
glyph!(
    REFRESH,
    "mimir-refresh",
    "M19.5 12V15L15 19.5H9L4.5 15V9L9 4.5H15L18 7.5M18.5 3.5V7.5H14.5"
);
glyph!(
    SAVE,
    "mimir-save",
    "M12 4V15M7.5 10.5L12 15L16.5 10.5M5 19.5H19"
);
glyph!(
    CAMERA,
    "mimir-camera",
    "M4 8V4H8M16 4H20V8M20 16V20H16M8 20H4V16M12 8.8L15.2 12L12 15.2L8.8 12Z"
);
glyph!(COMMAND, "mimir-command", "M6 7L11 12L6 17M13 17H19");
glyph!(
    PLUG,
    "mimir-plug",
    "M9 3V8M15 3V8M6 8H18V12L14 17H10L6 12ZM12 17V21"
);
glyph!(
    LINK,
    "mimir-link",
    "M10 14L14 10M11 7.5L13.5 5L19 10.5L16.5 13M13 16.5L10.5 19L5 13.5L7.5 11"
);
glyph!(
    ARTICLE,
    "mimir-article",
    "M6 3H15L19 7V21H6ZM9 9H15M9 13H16M9 17H13"
);
glyph!(BOOKMARK, "mimir-bookmark", "M7 3H17V21L12 16L7 21Z");
glyph!(FILE, "mimir-file", "M6 3H14L18 7V21H6ZM14 3V7H18");
glyph!(
    IMAGE,
    "mimir-image",
    "M4 5H20V19H4ZM4 16L9 11L13 15L16 12L20 16M15.5 8.5H15.6"
);
glyph!(
    NOTE,
    "mimir-note",
    "M5 4H19V14L13 20H5ZM19 14H13V20M8.5 9H15.5M8.5 13H11"
);
glyph!(
    REFERENCE,
    "mimir-reference",
    "M3.5 5.5L12 7L20.5 5.5V18.5L12 20L3.5 18.5ZM12 7V20"
);
glyph!(
    SNIPPET,
    "mimir-snippet",
    "M9 6L3.5 12L9 18M15 6L20.5 12L15 18"
);
glyph!(
    UNKNOWN,
    "mimir-unknown",
    "M12 3L20 12L12 21L4 12ZM12 9V13M12 16H12.1"
);

#[must_use]
pub fn kind(kind: &str) -> &'static Icon {
    match kind {
        "article" => &ARTICLE,
        "bookmark" | "link" => &BOOKMARK,
        "file" | "document" => &FILE,
        "image" => &IMAGE,
        "note" => &NOTE,
        "reference" => &REFERENCE,
        "screenshot" => &CAMERA,
        "snippet" | "code" => &SNIPPET,
        _ => &UNKNOWN,
    }
}

#[must_use]
pub fn kind_name(kind: &str) -> String {
    match kind {
        "reference" => "Reference".to_string(),
        "" | "unknown" => "Item".to_string(),
        other => {
            let mut label = kind_label(other);
            if label.ends_with('s') && other != "s" {
                label.pop();
            }
            label
        }
    }
}

#[must_use]
pub fn kind_label(kind: &str) -> String {
    match kind {
        "article" => "Articles".to_string(),
        "bookmark" => "Bookmarks".to_string(),
        "file" => "Files".to_string(),
        "image" => "Images".to_string(),
        "note" => "Notes".to_string(),
        "reference" => "Reference".to_string(),
        "screenshot" => "Screenshots".to_string(),
        "snippet" => "Snippets".to_string(),
        "" | "unknown" => "Other".to_string(),
        other => {
            let mut letters = other.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
    }
}
