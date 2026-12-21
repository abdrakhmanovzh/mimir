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

    mod parse_search_query {
        use super::*;

        #[test]
        fn extracts_quoted_phrases_as_single_free_text_term() {
            let query = parse_search_query(r#"kind:screenshot "gpui bloom" rust"#);
            assert_eq!(query.text, vec!["gpui bloom", "rust"]);
        }

        #[test]
        fn parses_positive_and_negated_filters_with_normalized_case() {
            let query = parse_search_query(
                "kind:Screenshot tag:Rust -tag:archive domain:GitHub.com has:blob after:2026-01-01",
            );
            assert_eq!(
                query.filters,
                vec![
                    FilterTerm {
                        negated: false,
                        filter: SearchFilter::Kind("screenshot".into()),
                    },
                    FilterTerm {
                        negated: false,
                        filter: SearchFilter::Tag("rust".into()),
                    },
                    FilterTerm {
                        negated: true,
                        filter: SearchFilter::Tag("archive".into()),
                    },
                    FilterTerm {
                        negated: false,
                        filter: SearchFilter::Domain("github.com".into()),
                    },
                    FilterTerm {
                        negated: false,
                        filter: SearchFilter::HasBlob,
                    },
                    FilterTerm {
                        negated: false,
                        filter: SearchFilter::After("2026-01-01".into()),
                    },
                ]
            );
        }

        #[test]
        fn parses_status_untagged_and_note_filters_with_negation() {
            let cases = [
                (
                    "status:Failed",
                    false,
                    SearchFilter::Status("failed".into()),
                ),
                ("-STATUS:ready", true, SearchFilter::Status("ready".into())),
                (
                    "status:pending",
                    false,
                    SearchFilter::Status("pending".into()),
                ),
                (
                    "status:processing",
                    false,
                    SearchFilter::Status("processing".into()),
                ),
                ("is:untagged", false, SearchFilter::Untagged),
                ("-IS:Untagged", true, SearchFilter::Untagged),
                ("has:note", false, SearchFilter::HasNote),
                ("-Has:NOTE", true, SearchFilter::HasNote),
            ];
            for (input, negated, filter) in cases {
                let query = parse_search_query(input);
                assert_eq!(
                    (query.text, query.filters),
                    (Vec::<String>::new(), vec![FilterTerm { negated, filter }]),
                    "{input}"
                );
            }
        }

        #[test]
        fn keeps_unrecognized_is_and_has_values_as_free_text() {
            let query = parse_search_query("is:starred has:tags");
            assert_eq!(
                (query.text, query.filters),
                (
                    vec!["is:starred".to_string(), "has:tags".to_string()],
                    vec![]
                )
            );
        }

        #[test]
        fn keeps_unknown_prefixes_as_free_text() {
            let query = parse_search_query("http://example.com foo:bar");
            assert_eq!(query.text, vec!["http://example.com", "foo:bar"]);
        }

        #[test]
        fn produces_no_filters_for_unknown_prefixes() {
            let query = parse_search_query("http://example.com foo:bar");
            assert_eq!(query.filters, []);
        }
    }
}
