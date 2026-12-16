use std::mem::discriminant;

use mimir_protocol::{FilterTerm, SearchFilter, parse_search_query, search_terms};

#[must_use]
pub fn active_kind(query: &str) -> Option<String> {
    let filters = parse_search_query(query).filters;
    filters.into_iter().find_map(|term| match term {
        FilterTerm {
            negated: false,
            filter: SearchFilter::Kind(kind),
        } => Some(kind),
        _ => None,
    })
}

#[must_use]
pub fn without_kind(query: &str) -> String {
    let mut terms = search_terms(query);
    terms.retain(|term| active_kind(term).is_none());
    terms.join(" ")
}

#[must_use]
pub fn with_filter(query: &str, filter: &SearchFilter) -> String {
    let mut terms = search_terms(query);
    terms.retain(|term| !is_replaced(term, filter));
    let added = written(filter);
    terms.push(&added);
    terms.join(" ")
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
    use super::*;

    #[test]
    fn written_filters_replace_conflicting_ones_and_parse_back() {
        let kind = |kind: &str| SearchFilter::Kind(kind.to_string());
        let tag = |tag: &str| SearchFilter::Tag(tag.to_string());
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

        assert_eq!(without_kind("a kind:note -kind:image b"), "a -kind:image b");
        assert_eq!(active_kind("-kind:image kind:Note"), Some("note".into()));
        assert_eq!(active_kind("-kind:image"), None);
    }
}
