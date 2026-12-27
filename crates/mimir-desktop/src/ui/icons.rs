use rune::Icon;

macro_rules! glyph {
    ($ident:ident, $name:literal, $path:literal) => {
        pub static $ident: Icon = Icon {
            name: $name,
            view: 24.0,
            body: concat!(
                r#"<path d=""#,
                $path,
                r#"" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
            ),
        };
    };
}

pub static MARK: Icon = Icon {
    name: "mimir-mark",
    view: 24.0,
    body: r#"<path d="M3.1 21.4C6 18.6 9.2 15.2 11.6 11.6C12.8 9.8 13.9 8 14.8 6.2L15.9 6.8C15 8.7 13.9 10.6 12.6 12.4C10.1 16 7 19.6 4.3 22.4ZM15.20 7.00C13.86 4.37 14.74 2.38 17.72 1.34C18.94 4.25 18.06 6.24 15.20 7.00ZM13.40 9.80C14.50 6.77 16.84 5.82 20.08 7.10C18.64 10.27 16.30 11.22 13.40 9.80ZM12.90 10.20C9.75 9.69 8.45 7.61 9.19 4.26C12.52 5.07 13.82 7.15 12.90 10.20ZM9.60 14.80C11.46 12.11 14.03 11.75 16.93 13.77C14.70 16.51 12.13 16.87 9.60 14.80ZM9.20 15.20C6.02 15.47 4.26 13.77 4.16 10.34C7.59 10.31 9.36 12.01 9.20 15.20Z" fill="currentColor"/>"#,
};

pub static MORE: Icon = Icon {
    name: "mimir-more",
    view: 24.0,
    body: r#"<circle cx="4" cy="12" r="2.3" fill="currentColor"/><circle cx="12" cy="12" r="2.3" fill="currentColor"/><circle cx="20" cy="12" r="2.3" fill="currentColor"/>"#,
};

glyph!(
    SEARCH,
    "mimir-search",
    "M17.2 10.1A7.1 7.1 0 1 1 3 10.1A7.1 7.1 0 0 1 17.2 10.1ZM15.2 15.2L21 21"
);
glyph!(
    SLIDERS,
    "mimir-sliders",
    "M2 5H9.4M14.6 5H22M14.6 5A2.6 2.6 0 1 1 9.4 5A2.6 2.6 0 0 1 14.6 5ZM2 12H15.4M20.6 12H22M20.6 12A2.6 2.6 0 1 1 15.4 12A2.6 2.6 0 0 1 20.6 12ZM2 19H6.4M11.6 19H22M11.6 19A2.6 2.6 0 1 1 6.4 19A2.6 2.6 0 0 1 11.6 19Z"
);
glyph!(PLUS, "mimir-plus", "M12 3V21M3 12H21");
glyph!(CLOSE, "mimir-close", "M6.5 6.5L17.5 17.5M17.5 6.5L6.5 17.5");
glyph!(CHECK, "mimir-check", "M5.5 12.5L10 17L18.5 7.5");
glyph!(BACK, "mimir-back", "M14.5 5.5L8 12L14.5 18.5");
glyph!(FORWARD, "mimir-forward", "M9.5 5.5L16 12L9.5 18.5");
glyph!(
    ARROW_LEFT,
    "mimir-arrow-left",
    "M19.5 12H5M11 5.5L4.5 12L11 18.5"
);
glyph!(
    ARROW_OUT,
    "mimir-arrow-out",
    "M6.5 17.5L17 7M8.5 6.5H17.5V15.5"
);
glyph!(
    OPEN,
    "mimir-open",
    "M13.5 5H19V10.5M19 5L11 13M9.5 6H5V19H18V14.5"
);
glyph!(
    EXPAND,
    "mimir-expand",
    "M14 4.5H19.5V10M19.5 4.5L13.5 10.5M10 19.5H4.5V14M4.5 19.5L10.5 13.5"
);
glyph!(COPY, "mimir-copy", "M9 9H19V20H9ZM5 15V4H15");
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
        "bookmark" => "Websites".to_string(),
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
