use std::mem::discriminant;

use mimir_protocol::{SearchFilter, parse_search_query, search_terms};

#[must_use]
pub fn active_kind(query: &str) -> Option<String> {
    positive_filters(query).find_map(|filter| match filter {
        SearchFilter::Kind(kind) => Some(kind),
        _ => None,
    })
}

#[must_use]
pub fn active_tag(query: &str) -> Option<String> {
    positive_filters(query).find_map(|filter| match filter {
        SearchFilter::Tag(tag) => Some(tag),
        _ => None,
    })
}

#[must_use]
pub fn without_kind(query: &str) -> String {
    without(query, |filter| matches!(filter, SearchFilter::Kind(_)))
}

#[must_use]
pub fn without_tag(query: &str) -> String {
    without(query, |filter| matches!(filter, SearchFilter::Tag(_)))
}

#[must_use]
pub fn has_any_topic(query: &str) -> bool {
    positive_filters(query).any(|filter| is_topic(&filter))
}

#[must_use]
pub fn has_topic(query: &str, topic: &SearchFilter) -> bool {
    let topic = normalized(topic);
    positive_filters(query).any(|filter| filter == topic)
}

#[must_use]
pub fn with_topic(query: &str, topic: &SearchFilter) -> String {
    if has_topic(query, topic) {
        let topic = normalized(topic);
        return without(query, |filter| *filter == topic);
    }
    let rest = without(query, is_topic);
    with_filter(&rest, topic)
}

#[must_use]
pub fn with_filter(query: &str, filter: &SearchFilter) -> String {
    let mut terms = search_terms(query);
    terms.retain(|term| !is_replaced(term, filter));
    let added = written(filter);
    terms.push(&added);
    terms.join(" ")
}

#[must_use]
pub fn effective_query(query: &str, kind: Option<&str>, tag: Option<&str>) -> String {
    let mut combined = query.trim().to_string();
    if let Some(kind) = kind
        && active_kind(&combined).is_none()
    {
        combined = with_filter(&combined, &SearchFilter::Kind(kind.to_string()));
    }
    if let Some(tag) = tag
        && !mentions_tag(&combined, tag)
    {
        combined = with_filter(&combined, &SearchFilter::Tag(tag.to_string()));
    }
    combined
}

fn mentions_tag(query: &str, tag: &str) -> bool {
    parse_search_query(query)
        .filters
        .into_iter()
        .any(|term| match term.filter {
            SearchFilter::Tag(existing) => existing.eq_ignore_ascii_case(tag),
            _ => false,
        })
}

fn positive_filters(query: &str) -> impl Iterator<Item = SearchFilter> {
    parse_search_query(query)
        .filters
        .into_iter()
        .filter(|term| !term.negated)
        .map(|term| term.filter)
}

fn without(query: &str, removes: impl Fn(&SearchFilter) -> bool) -> String {
    let mut terms = search_terms(query);
    terms.retain(|term| !positive_filters(term).any(|filter| removes(&filter)));
    terms.join(" ")
}

const fn is_topic(filter: &SearchFilter) -> bool {
    matches!(
        filter,
        SearchFilter::Kind(_) | SearchFilter::Category(_) | SearchFilter::Tag(_)
    )
}

fn normalized(filter: &SearchFilter) -> SearchFilter {
    parse_search_query(&written(filter))
        .filters
        .into_iter()
        .next()
        .map_or_else(|| filter.clone(), |term| term.filter)
}

fn is_replaced(term: &str, filter: &SearchFilter) -> bool {
    parse_search_query(term).filters.iter().any(|existing| {
        let is_exclusive = !matches!(filter, SearchFilter::Tag(_));
        existing.filter == *filter
            || (is_exclusive
                && !existing.negated
                && discriminant(&existing.filter) == discriminant(filter))
    })
}

fn written(filter: &SearchFilter) -> String {
    let (key, value) = match filter {
        SearchFilter::Kind(kind) => ("kind", kind.as_str()),
        SearchFilter::Tag(tag) => ("tag", tag.as_str()),
        SearchFilter::Category(category) => ("category", category.as_str()),
        SearchFilter::Domain(domain) => ("domain", domain.as_str()),
        SearchFilter::HasBlob => ("has", "blob"),
        SearchFilter::After(date) => ("after", date.as_str()),
        SearchFilter::Before(date) => ("before", date.as_str()),
        SearchFilter::Status(status) => ("status", status.as_str()),
        SearchFilter::Untagged => ("is", "untagged"),
        SearchFilter::HasNote => ("has", "note"),
    };
    let value = value.replace('"', "");
    if value.contains(char::is_whitespace) {
        format!("{key}:\"{value}\"")
    } else {
        format!("{key}:{value}")
    }
}

#[cfg(test)]
mod tests {
    use mimir_protocol::FilterTerm;

    use super::*;

    fn kind(kind: &str) -> SearchFilter {
        SearchFilter::Kind(kind.to_string())
    }

    fn tag(tag: &str) -> SearchFilter {
        SearchFilter::Tag(tag.to_string())
    }

    #[test]
    fn written_filters_replace_conflicting_ones_and_parse_back() {
        let cases = [
            ("", kind("note"), "kind:note"),
            (
                "rust KIND:image tag:ai",
                kind("note"),
                "rust tag:ai kind:note",
            ),
            (
                "-kind:image -kind:note",
                kind("note"),
                "-kind:image kind:note",
            ),
            ("tag:ai", tag("rust"), "tag:ai tag:rust"),
            ("tag:rust -tag:ai", tag("rust"), "-tag:ai tag:rust"),
            (
                r#""two words" tag:ai"#,
                tag("machine learning"),
                r#""two words" tag:ai tag:"machine learning""#,
            ),
        ];
        for (query, filter, expected) in cases {
            let written = with_filter(query, &filter);
            assert_eq!(written, expected, "{query:?}");
            assert_eq!(with_filter(&written, &filter), written, "{query:?}");
            let added = FilterTerm {
                negated: false,
                filter,
            };
            let parsed = parse_search_query(&written);
            assert_eq!(parsed.filters.last(), Some(&added), "{query:?}");
        }
    }

    #[test]
    fn positive_filters_are_found_and_removed_by_type() {
        let query = r#"a kind:Note -kind:image category:"Deep Work" -tag:x tag:Rust b"#;
        assert_eq!(active_kind(query), Some("note".into()));
        assert_eq!(active_tag(query), Some("rust".into()));
        assert_eq!(
            without_kind(query),
            r#"a -kind:image category:"Deep Work" -tag:x tag:Rust b"#
        );
        assert_eq!(
            without_tag(query),
            r#"a kind:Note -kind:image category:"Deep Work" -tag:x b"#
        );
        assert_eq!(active_kind("-kind:image"), None);
        assert!(has_any_topic(r#"a category:"Deep Work""#));
        assert!(!has_any_topic("a -kind:image -tag:x"));
    }

    #[test]
    fn rail_topics_are_exclusive_toggles_that_keep_free_text() {
        let steps = [
            ("rust", tag("Recipes"), "rust tag:Recipes"),
            ("rust tag:recipes", tag("Recipes"), "rust"),
            (
                "rust kind:note tag:ai -tag:old category:x",
                tag("Deep Work"),
                r#"rust -tag:old tag:"Deep Work""#,
            ),
            ("category:x tag:ai", tag("ai"), "category:x"),
            ("category:x tag:ai", kind("image"), "kind:image"),
            ("", tag("rust"), "tag:rust"),
        ];
        for (query, topic, expected) in steps {
            let switched = with_topic(query, &topic);
            assert_eq!(switched, expected, "{query:?} {topic:?}");
            let is_on = has_topic(&switched, &topic);
            assert_eq!(is_on, !has_topic(query, &topic), "{query:?} {topic:?}");
        }
    }

    #[test]
    fn effective_query_combines_rail_filters_with_typed_search() {
        let cases = [
            ("", None, None, ""),
            ("", Some("screenshot"), None, "kind:screenshot"),
            (
                "login",
                Some("screenshot"),
                Some("design"),
                "login kind:screenshot tag:design",
            ),
            (
                "kind:article",
                Some("screenshot"),
                Some("design"),
                "kind:article tag:design",
            ),
            (
                "-tag:design",
                Some("screenshot"),
                Some("design"),
                "-tag:design kind:screenshot",
            ),
            (
                "tag:rust",
                None,
                Some("Deep Work"),
                r#"tag:rust tag:"Deep Work""#,
            ),
        ];
        for (query, kind, tag, expected) in cases {
            assert_eq!(
                effective_query(query, kind, tag),
                expected,
                "{query:?} {kind:?} {tag:?}"
            );
        }
    }
}
