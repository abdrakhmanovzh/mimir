use chrono::{DateTime, Datelike, Local, TimeZone};
use mimir_protocol::{EnrichmentRecord, ItemDetail, ItemStatus, ItemSummary};
use url::Url;

use crate::capture::{CLIPBOARD_IMAGE_FILENAME, SCREENSHOT_FILENAME};

const MAX_BODY_CHARS: usize = 20_000;
const MAX_HEADLINE_CHARS: usize = 300;
const TRACEBACK_MARKER: &str = "stack traceback:";
const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

#[must_use]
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

#[must_use]
pub fn is_capture_filename(title: &str) -> bool {
    [SCREENSHOT_FILENAME, CLIPBOARD_IMAGE_FILENAME]
        .iter()
        .any(|filename| title.eq_ignore_ascii_case(filename))
}

fn first_line(text: Option<&str>) -> Option<&str> {
    present(text)?.lines().next()
}

#[must_use]
pub fn domain(item: &ItemSummary) -> Option<String> {
    let url = Url::parse(item.source_url.as_deref()?).ok()?;
    let host = url.host_str()?;
    Some(host.strip_prefix("www.").unwrap_or(host).to_string())
}

#[must_use]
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

#[must_use]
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

#[must_use]
pub fn age(created_at: i64, now: i64) -> String {
    age_in(&Local, created_at, now)
}

fn age_in<Tz: TimeZone>(zone: &Tz, created_at: i64, now: i64) -> String
where
    Tz::Offset: std::fmt::Display,
{
    match now.saturating_sub(created_at) {
        elapsed if elapsed < MINUTE_MS => "just now".to_string(),
        elapsed if elapsed < HOUR_MS => format!("{}m ago", elapsed / MINUTE_MS),
        elapsed if elapsed < DAY_MS => format!("{}h ago", elapsed / HOUR_MS),
        elapsed if elapsed < 7 * DAY_MS => format!("{}d ago", elapsed / DAY_MS),
        _ => calendar_date(zone, created_at, now, ""),
    }
}

#[must_use]
pub fn timestamp(created_at: i64, now: i64) -> String {
    timestamp_in(&Local, created_at, now)
}

fn timestamp_in<Tz: TimeZone>(zone: &Tz, created_at: i64, now: i64) -> String
where
    Tz::Offset: std::fmt::Display,
{
    calendar_date(zone, created_at, now, " · %H:%M")
}

fn calendar_date<Tz: TimeZone>(zone: &Tz, created_at: i64, now: i64, time: &str) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let local =
        |millis| DateTime::from_timestamp_millis(millis).map(|date| date.with_timezone(zone));
    let Some(date) = local(created_at) else {
        return String::new();
    };
    let is_this_year = local(now).is_some_and(|today| today.year() == date.year());
    let day = if is_this_year { "%b %-d" } else { "%b %-d, %Y" };
    date.format(&format!("{day}{time}")).to_string()
}

#[must_use]
pub fn summary(item: &ItemSummary) -> Option<&str> {
    let summary = present(item.resolved_summary.as_deref())?;
    let heading = single_line(&title(item));
    (!single_line(summary).eq_ignore_ascii_case(&heading)).then_some(summary)
}

#[must_use]
pub fn body(detail: &ItemDetail) -> Option<String> {
    let raw = present(detail.summary.raw_text.as_deref());
    let is_link = present(detail.summary.source_url.as_deref()).is_some();
    let extracted = if is_link {
        None
    } else {
        extracted_text(detail).filter(|text| raw != Some(*text))
    };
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

#[must_use]
pub fn headline(text: &str) -> String {
    let mut line = single_line(text);
    truncate_chars(&mut line, MAX_HEADLINE_CHARS);
    line
}

#[must_use]
pub fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn truncate_chars(text: &mut String, limit: usize) {
    if let Some((end, _)) = text.char_indices().nth(limit) {
        text.replace_range(end.., "…");
    }
}

#[must_use]
pub fn extracted_text(detail: &ItemDetail) -> Option<&str> {
    detail
        .enrichments
        .iter()
        .filter(|record| record.error.is_none())
        .find_map(|record| present(record.extracted_text.as_deref()))
}

#[must_use]
pub fn byte_size(bytes: usize) -> String {
    const KIB: usize = 1024;
    const MIB: usize = KIB * KIB;
    match bytes {
        MIB.. => format!("{}.{} MiB", bytes / MIB, bytes % MIB * 10 / MIB),
        KIB.. => format!("{} KiB", bytes / KIB),
        _ => format!("{bytes} B"),
    }
}

#[must_use]
pub fn enrichment_errors(detail: &ItemDetail) -> Vec<String> {
    let mut errors: Vec<String> = detail
        .enrichments
        .iter()
        .filter_map(
            |EnrichmentRecord {
                 plugin_id, error, ..
             }| {
                let message = clean_plugin_error(plugin_id, error.as_deref()?)?;
                Some(format!("{plugin_id}: {message}"))
            },
        )
        .collect();
    if errors.is_empty() && detail.summary.status == ItemStatus::Failed {
        errors.push("Enrichment failed".to_string());
    }
    errors
}

fn clean_plugin_error<'a>(plugin_id: &str, raw: &'a str) -> Option<&'a str> {
    let mut message = raw.split(TRACEBACK_MARKER).next()?.trim();
    let plugin_prefix = format!("plugin {plugin_id} ");
    if let Some(rest) = message.strip_prefix(&plugin_prefix) {
        message = rest.trim_start();
    }
    while let Some(rest) = message.strip_prefix("runtime error:") {
        message = rest.trim_start();
    }
    present(Some(message))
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
    fn dates_turn_absolute_after_a_week_and_show_the_year_only_when_it_differs() {
        let at = |year, month, day, hour, minute| {
            chrono::Utc
                .with_ymd_and_hms(year, month, day, hour, minute, 0)
                .unwrap()
                .timestamp_millis()
        };
        let now = at(2026, 6, 15, 12, 0);
        let ages = [
            (now, "just now"),
            (now - 59_000, "just now"),
            (now + HOUR_MS, "just now"),
            (now - 5 * MINUTE_MS, "5m ago"),
            (now - 3 * HOUR_MS, "3h ago"),
            (now - 6 * DAY_MS, "6d ago"),
            (now - 7 * DAY_MS, "Jun 8"),
            (at(2026, 1, 1, 0, 0), "Jan 1"),
            (at(2025, 12, 4, 14, 2), "Dec 4, 2025"),
        ];
        for (created_at, expected) in ages {
            assert_eq!(
                age_in(&chrono::Utc, created_at, now),
                expected,
                "{created_at}"
            );
        }
        let stamps = [
            (at(2026, 6, 8, 9, 5), "Jun 8 · 09:05"),
            (at(2025, 12, 4, 14, 2), "Dec 4, 2025 · 14:02"),
        ];
        for (created_at, expected) in stamps {
            assert_eq!(timestamp_in(&chrono::Utc, created_at, now), expected);
        }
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

    #[test]
    fn body_hides_scraped_webpage_text_but_keeps_notes_and_uploaded_files() {
        let detail = |url: Option<&str>, raw: Option<&str>, extracted: Option<&str>| ItemDetail {
            summary: ItemSummary {
                source_url: url.map(str::to_string),
                raw_text: raw.map(str::to_string),
                ..item("", "Example", "")
            },
            blobs: Vec::new(),
            enrichments: extracted
                .map(|text| EnrichmentRecord {
                    item_id: "item".to_string(),
                    plugin_id: "extractor-web".to_string(),
                    stage: mimir_protocol::JobStage::Extract,
                    detected_kind: None,
                    title: None,
                    summary: None,
                    extracted_text: Some(text.to_string()),
                    category: None,
                    auto_tags: Vec::new(),
                    confidence: None,
                    data: serde_json::Value::Null,
                    error: None,
                    updated_at: 0,
                })
                .into_iter()
                .collect(),
        };

        assert_eq!(
            body(&detail(Some("https://example.com"), None, Some("scraped"))),
            None
        );
        assert_eq!(
            body(&detail(
                Some("https://example.com"),
                Some("my excerpt"),
                Some("scraped")
            )),
            Some("my excerpt".to_string())
        );
        assert_eq!(
            body(&detail(None, None, Some("fn main() {}"))),
            Some("fn main() {}".to_string())
        );
    }
}
