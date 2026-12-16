use std::collections::{HashMap, HashSet};

use mimir_protocol::EnrichmentRecord;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEnrichment {
    pub kind: String,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub extracted_text: String,
}

#[must_use]
pub fn normalize_tag(raw: &str) -> Option<String> {
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

#[must_use]
pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    push_unique_tags(tags, &mut seen, &mut result);
    result
}

#[must_use]
pub fn resolve_enrichments(
    user_tags: &[String],
    enrichments: &[EnrichmentRecord],
    plugin_priority: &[String],
) -> ResolvedEnrichment {
    let rank: HashMap<&str, usize> = plugin_priority
        .iter()
        .enumerate()
        .map(|(idx, id)| (id.as_str(), idx))
        .collect();

    let mut ordered: Vec<&EnrichmentRecord> =
        enrichments.iter().filter(|e| e.error.is_none()).collect();

    ordered.sort_by(|a, b| {
        let ra = rank
            .get(a.plugin_id.as_str())
            .copied()
            .unwrap_or(usize::MAX);
        let rb = rank
            .get(b.plugin_id.as_str())
            .copied()
            .unwrap_or(usize::MAX);
        ra.cmp(&rb)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.plugin_id.cmp(&b.plugin_id))
    });

    let mut kind: Option<String> = None;
    let mut title: Option<String> = None;
    let mut summary: Option<String> = None;
    let mut category: Option<String> = None;
    let mut extracted_parts = Vec::new();
    let mut seen_tags = HashSet::new();
    let mut tags = Vec::new();

    push_unique_tags(user_tags, &mut seen_tags, &mut tags);

    for entry in ordered {
        if kind.is_none() {
            kind = non_empty(entry.detected_kind.as_deref()).map(str::to_ascii_lowercase);
        }
        if title.is_none() {
            title = non_empty(entry.title.as_deref()).map(str::to_string);
        }
        if summary.is_none() {
            summary = non_empty(entry.summary.as_deref()).map(str::to_string);
        }
        if category.is_none() {
            category = non_empty(entry.category.as_deref()).map(str::to_ascii_lowercase);
        }
        if let Some(text) = non_empty(entry.extracted_text.as_deref()) {
            extracted_parts.push(text);
        }
        push_unique_tags(&entry.auto_tags, &mut seen_tags, &mut tags);
    }

    ResolvedEnrichment {
        kind: kind.unwrap_or_else(|| "unknown".to_string()),
        title,
        summary,
        category,
        tags,
        extracted_text: extracted_parts.join("\n\n"),
    }
}

fn push_unique_tags(tags: &[String], seen: &mut HashSet<String>, out: &mut Vec<String>) {
    for tag in tags {
        if let Some(clean) = normalize_tag(tag)
            && !seen.contains(&clean)
        {
            seen.insert(clean.clone());
            out.push(clean);
        }
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use mimir_protocol::JobStage;
    use serde_json::json;

    use super::*;

    fn enrichment(
        plugin_id: &str,
        kind: Option<&str>,
        title: Option<&str>,
        tags: &[&str],
        error: Option<&str>,
    ) -> EnrichmentRecord {
        EnrichmentRecord {
            item_id: "item-1".into(),
            plugin_id: plugin_id.into(),
            stage: JobStage::Classify,
            detected_kind: kind.map(str::to_string),
            title: title.map(str::to_string),
            summary: None,
            extracted_text: None,
            category: None,
            auto_tags: tags.iter().map(|t| (*t).to_string()).collect(),
            confidence: Some(0.9),
            data: json!({}),
            error: error.map(str::to_string),
            updated_at: 100,
        }
    }

    mod normalize_tags {
        use super::*;

        #[test]
        fn trims_lowercases_skips_blank_and_deduplicates() {
            let input = vec![
                " Rust ".into(),
                String::new(),
                "   ".into(),
                "rust".into(),
                "GPUI".into(),
            ];
            assert_eq!(normalize_tags(&input), vec!["rust", "gpui"]);
        }
    }

    mod resolve_enrichments {
        use super::*;

        #[test]
        fn selects_kind_from_highest_priority_plugin() {
            let entries = vec![
                enrichment("extractor-web", Some("webpage"), None, &[], None),
                enrichment("classifier-system1", Some("Article"), None, &[], None),
            ];
            let priority = vec!["classifier-system1".into(), "extractor-web".into()];

            let resolved = resolve_enrichments(&[], &entries, &priority);

            assert_eq!(resolved.kind, "article");
        }

        #[test]
        fn falls_back_to_lower_priority_plugin_when_field_is_missing() {
            let entries = vec![
                enrichment("extractor-web", None, Some("Extracted Title"), &[], None),
                enrichment("classifier-system1", Some("article"), None, &[], None),
            ];
            let priority = vec!["classifier-system1".into(), "extractor-web".into()];

            let resolved = resolve_enrichments(&[], &entries, &priority);

            assert_eq!(resolved.title.as_deref(), Some("Extracted Title"));
        }

        #[test]
        fn ignores_errored_enrichments() {
            let entries = vec![enrichment(
                "broken-plugin",
                Some("ignored"),
                Some("Broken"),
                &["bad"],
                Some("timeout"),
            )];

            let resolved = resolve_enrichments(&[], &entries, &["broken-plugin".into()]);

            assert_eq!(resolved.kind, "unknown");
        }

        #[test]
        fn places_user_tags_before_plugin_tags_without_duplicates() {
            let entries = vec![
                enrichment("extractor-web", None, None, &["Web", "Rust"], None),
                enrichment("classifier-system1", None, None, &["rust", "systems"], None),
            ];
            let user_tags = vec!["  Research ".into(), "rust".into()];
            let priority = vec!["classifier-system1".into(), "extractor-web".into()];

            let resolved = resolve_enrichments(&user_tags, &entries, &priority);

            assert_eq!(resolved.tags, vec!["research", "rust", "systems", "web"]);
        }
    }
}
