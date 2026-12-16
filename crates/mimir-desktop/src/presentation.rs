use chrono::{DateTime, Local};
use mimir_protocol::{EnrichmentRecord, ItemDetail, ItemStatus, ItemSummary};
use url::Url;

use crate::capture::{CLIPBOARD_IMAGE_FILENAME, SCREENSHOT_FILENAME};

const MAX_BODY_CHARS: usize = 20_000;
const MAX_HEADLINE_CHARS: usize = 300;
const TRACEBACK_MARKER: &str = "stack traceback:";
const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

pub fn title(item: &ItemSummary) -> String {
    let resolved = present(item.resolved_title.as_deref());
    present(item.user_title.as_deref())
        .or_else(|| {
            resolved
                .filter(|title| is_capture_filename(title))
                .and_then(|_| first_line(item.user_note.as_deref()))
        })
        .or(resolved)
        .or_else(|| present(item.source_url.as_deref()))
        .or_else(|| first_line(item.raw_text.as_deref()))
        .unwrap_or(&item.id)
        .to_string()
}

fn is_capture_filename(title: &str) -> bool {
    [SCREENSHOT_FILENAME, CLIPBOARD_IMAGE_FILENAME]
        .iter()
        .any(|filename| title.eq_ignore_ascii_case(filename))
}

fn first_line(text: Option<&str>) -> Option<&str> {
    present(text)?.lines().next()
}

pub fn domain(item: &ItemSummary) -> Option<String> {
    let url = Url::parse(item.source_url.as_deref()?).ok()?;
    let host = url.host_str()?;
    Some(host.strip_prefix("www.").unwrap_or(host).to_string())
}

pub const fn status_label(status: ItemStatus) -> Option<&'static str> {
    match status {
        ItemStatus::Pending => Some("queued"),
        ItemStatus::Processing => Some("processing"),
        ItemStatus::Failed => Some("failed"),
        ItemStatus::Ready => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag<'a> {
    pub name: &'a str,
    pub is_auto: bool,
}

pub fn tags(item: &ItemSummary) -> Vec<Tag<'_>> {
    let chosen = item.user_tags.iter().map(|name| Tag {
        name,
        is_auto: false,
    });
    let auto = item
        .resolved_tags
        .iter()
        .filter(|name| !item.user_tags.contains(name))
        .map(|name| Tag {
            name,
            is_auto: true,
        });
    chosen.chain(auto).collect()
}

pub fn age(created_at: i64, now: i64) -> String {
    match now.saturating_sub(created_at) {
        elapsed if elapsed < MINUTE_MS => "just now".to_string(),
        elapsed if elapsed < HOUR_MS => format!("{}m ago", elapsed / MINUTE_MS),
        elapsed if elapsed < DAY_MS => format!("{}h ago", elapsed / HOUR_MS),
        elapsed if elapsed < 7 * DAY_MS => format!("{}d ago", elapsed / DAY_MS),
        _ => DateTime::from_timestamp_millis(created_at).map_or_else(String::new, |date| {
            date.with_timezone(&Local).format("%b %-d, %Y").to_string()
        }),
    }
}

pub fn body(detail: &ItemDetail) -> Option<String> {
    let raw = present(detail.summary.raw_text.as_deref());
    let extracted = extracted_text(detail).filter(|text| raw != Some(*text));
    let mut body = match (raw, extracted) {
        (Some(raw), Some(extracted)) => format!("{raw}\n\n{extracted}"),
        (text, None) | (None, text) => text?.to_string(),
    };
    clamp_text(&mut body);
    Some(body)
}

pub fn clamp_text(text: &mut String) {
    truncate_chars(text, MAX_BODY_CHARS);
}

pub fn headline(text: &str) -> String {
    let mut line = single_line(text);
    truncate_chars(&mut line, MAX_HEADLINE_CHARS);
    line
}

pub fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn truncate_chars(text: &mut String, limit: usize) {
    if let Some((end, _)) = text.char_indices().nth(limit) {
        text.replace_range(end.., "…");
    }
}

pub fn extracted_text(detail: &ItemDetail) -> Option<&str> {
    detail
        .enrichments
        .iter()
        .filter(|record| record.error.is_none())
        .find_map(|record| present(record.extracted_text.as_deref()))
}

pub fn byte_size(bytes: usize) -> String {
    const KIB: usize = 1024;
    const MIB: usize = KIB * KIB;
    match bytes {
        MIB.. => format!("{}.{} MiB", bytes / MIB, bytes % MIB * 10 / MIB),
        KIB.. => format!("{} KiB", bytes / KIB),
        _ => format!("{bytes} B"),
    }
}

pub fn enrichment_errors(detail: &ItemDetail) -> Vec<String> {
    let mut errors: Vec<String> = detail
        .enrichments
        .iter()
        .filter_map(
            |EnrichmentRecord {
                 plugin_id, error, ..
             }| {
                let message = error.as_deref()?.split(TRACEBACK_MARKER).next();
                present(message).map(|message| format!("{plugin_id}: {message}"))
            },
        )
        .collect();
    if errors.is_empty() && detail.summary.status == ItemStatus::Failed {
        errors.push("Enrichment failed".to_string());
    }
    errors
}

pub fn present(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(user_title: &str, resolved_title: &str, note: &str) -> ItemSummary {
        serde_json::from_value(serde_json::json!({
            "id": "item",
            "owner_id": "local",
            "user_title": user_title,
            "user_note": note,
            "user_tags": [],
            "visibility": "private",
            "status": "ready",
            "resolved_kind": "screenshot",
            "resolved_title": resolved_title,
            "resolved_tags": [],
            "created_at": 0,
            "updated_at": 0,
        }))
        .unwrap()
    }

    #[test]
    fn title_prefers_the_user_and_replaces_generic_capture_filenames() {
        let cases = [
            (("Mine", "screenshot.png", "note"), "Mine"),
            (
                (" ", "screenshot.png", " bug in bloom\nline two"),
                "bug in bloom",
            ),
            (("", "Clipboard.PNG", "note"), "note"),
            (("", "screenshot.png", "  "), "screenshot.png"),
            (("", "diagram.png", "note"), "diagram.png"),
            (("", "", "note"), "item"),
        ];
        for ((user_title, resolved_title, note), expected) in cases {
            let item = item(user_title, resolved_title, note);
            assert_eq!(title(&item), expected, "{item:?}");
        }
    }
}
