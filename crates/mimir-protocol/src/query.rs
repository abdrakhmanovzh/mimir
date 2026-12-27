use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "field", content = "value", rename_all = "snake_case")]
pub enum SearchFilter {
    Kind(String),
    Tag(String),
    Category(String),
    Domain(String),
    HasBlob,
    After(String),
    Before(String),
    Status(String),
    Untagged,
    HasNote,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterTerm {
    pub negated: bool,
    pub filter: SearchFilter,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub text: Vec<String>,
    pub filters: Vec<FilterTerm>,
    pub collection_id: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    #[serde(default)]
    pub deleted: bool,
}

#[must_use]
pub fn parse_search_query(input: &str) -> SearchQuery {
    let mut query = SearchQuery::default();

    for token in search_terms(input) {
        let (negated, body) = match token.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (true, rest),
            _ => (false, token),
        };

        if let Some((key, raw_value)) = body.split_once(':') {
            let value = raw_value.trim_matches('"');
            if !value.is_empty()
                && let Some(filter) = parse_filter(key, value)
            {
                query.filters.push(FilterTerm { negated, filter });
                continue;
            }
        }

        query.text.push(token.trim_matches('"').to_string());
    }

    query
}

fn parse_filter(key: &str, value: &str) -> Option<SearchFilter> {
    if key.eq_ignore_ascii_case("kind") {
        Some(SearchFilter::Kind(value.to_ascii_lowercase()))
    } else if key.eq_ignore_ascii_case("tag") {
        Some(SearchFilter::Tag(value.to_ascii_lowercase()))
    } else if key.eq_ignore_ascii_case("category") {
        Some(SearchFilter::Category(value.to_ascii_lowercase()))
    } else if key.eq_ignore_ascii_case("domain") {
        Some(SearchFilter::Domain(value.to_ascii_lowercase()))
    } else if key.eq_ignore_ascii_case("has") && value.eq_ignore_ascii_case("blob") {
        Some(SearchFilter::HasBlob)
    } else if key.eq_ignore_ascii_case("has") && value.eq_ignore_ascii_case("note") {
        Some(SearchFilter::HasNote)
    } else if key.eq_ignore_ascii_case("is") && value.eq_ignore_ascii_case("untagged") {
        Some(SearchFilter::Untagged)
    } else if key.eq_ignore_ascii_case("status") {
        Some(SearchFilter::Status(value.to_ascii_lowercase()))
    } else if key.eq_ignore_ascii_case("after") {
        Some(SearchFilter::After(value.to_string()))
    } else if key.eq_ignore_ascii_case("before") {
        Some(SearchFilter::Before(value.to_string()))
    } else {
        None
    }
}

#[must_use]
pub fn search_terms(input: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut token_start: Option<usize> = None;
    let mut in_quotes = false;

    for (idx, ch) in input.char_indices() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                if token_start.is_none() {
                    token_start = Some(idx);
                }
            }
            c if c.is_whitespace() && !in_quotes => {
                if let Some(start) = token_start.take() {
                    tokens.push(&input[start..idx]);
                }
            }
            _ => {
                if token_start.is_none() {
                    token_start = Some(idx);
                }
            }
        }
    }

    if let Some(start) = token_start {
        tokens.push(&input[start..]);
    }

    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    type Case<'a> = (&'a str, &'a [&'a str], Vec<(bool, SearchFilter)>);

    #[test]
    fn queries_split_into_free_text_and_normalized_filters() {
        use SearchFilter::{After, Domain, HasBlob, HasNote, Kind, Status, Tag, Untagged};
        let cases: [Case<'_>; 7] = [
            (
                r#"kind:screenshot "gpui bloom" rust"#,
                &["gpui bloom", "rust"],
                vec![(false, Kind("screenshot".into()))],
            ),
            (
                "kind:Screenshot tag:Rust -tag:archive domain:GitHub.com has:blob after:2026-01-01",
                &[],
                vec![
                    (false, Kind("screenshot".into())),
                    (false, Tag("rust".into())),
                    (true, Tag("archive".into())),
                    (false, Domain("github.com".into())),
                    (false, HasBlob),
                    (false, After("2026-01-01".into())),
                ],
            ),
            (
                "status:Failed -STATUS:ready",
                &[],
                vec![
                    (false, Status("failed".into())),
                    (true, Status("ready".into())),
                ],
            ),
            (
                "is:untagged -IS:Untagged",
                &[],
                vec![(false, Untagged), (true, Untagged)],
            ),
            (
                "has:note -Has:NOTE",
                &[],
                vec![(false, HasNote), (true, HasNote)],
            ),
            ("is:starred has:tags", &["is:starred", "has:tags"], vec![]),
            (
                "http://example.com foo:bar",
                &["http://example.com", "foo:bar"],
                vec![],
            ),
        ];
        for (input, text, filters) in cases {
            let query = parse_search_query(input);
            let parsed: Vec<_> = query
                .filters
                .into_iter()
                .map(|term| (term.negated, term.filter))
                .collect();
            assert_eq!(query.text, text, "{input:?}");
            assert_eq!(parsed, filters, "{input:?}");
        }
    }
}
