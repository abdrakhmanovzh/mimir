use std::collections::HashMap;
use std::time::{Duration, Instant};

use html5ever::ParseOpts;
use html5ever::driver;
use html5ever::tendril::{StrTendril, TendrilSink};
use scraper::node::Element;
use scraper::{ElementRef, Html, HtmlTreeSink, Node};
use serde::Serialize;
use thiserror::Error;
use url::Url;

use crate::error::{PluginError, PluginResult};

const PARSE_BUDGET: Duration = Duration::from_secs(5);
const PARSE_CHUNK_BYTES: usize = 16 * 1024;
const MIN_CONTENT_CHARS: usize = 25;
const MAX_CONTENT_CANDIDATES: usize = 32;
const HTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";

#[derive(Debug, Error)]
enum HtmlError {
    #[error("html is too complex to parse within {} ms", .0.as_millis())]
    BudgetExceeded(Duration),
}

impl From<HtmlError> for PluginError {
    fn from(err: HtmlError) -> Self {
        Self::Host(err.to_string())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct HtmlExtract {
    pub title: Option<String>,
    pub description: Option<String>,
    pub canonical_url: Option<String>,
    pub og_image: Option<String>,
    pub site_name: Option<String>,
    pub author: Option<String>,
    pub text: String,
}

pub fn extract(html: &str, base_url: Option<&str>) -> PluginResult<HtmlExtract> {
    let document = parse_within(html, PARSE_BUDGET)?;
    let base = base_url.and_then(|raw| Url::parse(raw).ok());
    let mut head = HeadMetadata::collect(&document);

    Ok(HtmlExtract {
        title: head
            .take_meta(&["og:title", "twitter:title"])
            .or_else(|| head.title.take()),
        description: head.take_meta(&["og:description", "description", "twitter:description"]),
        canonical_url: head
            .canonical
            .take()
            .map(|href| resolve_url(href, base.as_ref())),
        og_image: head
            .take_meta(&[
                "og:image",
                "og:image:url",
                "og:image:secure_url",
                "twitter:image",
                "twitter:image:src",
            ])
            .map(|src| resolve_url(src, base.as_ref())),
        site_name: head.take_meta(&["og:site_name"]),
        author: head.take_meta(&["author"]),
        text: main_text(&document),
    })
}

fn parse_within(html: &str, budget: Duration) -> Result<Html, HtmlError> {
    let started = Instant::now();
    let mut parser = driver::parse_document(
        HtmlTreeSink::new(Html::new_document()),
        ParseOpts::default(),
    );
    let mut rest = html;
    while !rest.is_empty() {
        if started.elapsed() >= budget {
            return Err(HtmlError::BudgetExceeded(budget));
        }
        let (chunk, tail) = rest.split_at(rest.floor_char_boundary(PARSE_CHUNK_BYTES));
        parser.process(StrTendril::from(chunk));
        rest = tail;
    }
    Ok(parser.finish())
}

#[derive(Debug, Default)]
struct HeadMetadata {
    title: Option<String>,
    canonical: Option<String>,
    meta: HashMap<String, String>,
}

impl HeadMetadata {
    fn collect(document: &Html) -> Self {
        let mut head = Self::default();
        for element in document.root_element().descendent_elements() {
            let value = element.value();
            match value.name() {
                "meta" => head.record_meta(value),
                "title" if head.title.is_none() && *value.name.ns == *HTML_NAMESPACE => {
                    head.title = non_empty(&element.text().collect::<String>());
                }
                "link" if head.canonical.is_none() && is_canonical(value) => {
                    head.canonical = value.attr("href").and_then(non_empty);
                }
                _ => {}
            }
        }
        head
    }

    fn record_meta(&mut self, element: &Element) {
        let Some(content) = element.attr("content").and_then(non_empty) else {
            return;
        };
        let Some(key) = element.attr("property").or_else(|| element.attr("name")) else {
            return;
        };
        self.meta
            .entry(key.trim().to_ascii_lowercase())
            .or_insert(content);
    }

    fn take_meta(&mut self, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|key| self.meta.remove(*key))
    }
}

fn is_canonical(element: &Element) -> bool {
    element.attr("rel").is_some_and(|rel| {
        rel.split_ascii_whitespace()
            .any(|token| token.eq_ignore_ascii_case("canonical"))
    })
}

fn non_empty(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

fn resolve_url(raw: String, base: Option<&Url>) -> String {
    base.and_then(|base| base.join(&raw).ok())
        .map_or(raw, String::from)
}

fn main_text(document: &Html) -> String {
    longest_text(document, "article")
        .or_else(|| longest_text(document, "main"))
        .unwrap_or_else(|| {
            let root = document.root_element();
            let body = root
                .child_elements()
                .find(|element| element.value().name() == "body");
            readable_text(body.unwrap_or(root))
        })
}

fn longest_text(document: &Html, name: &str) -> Option<String> {
    document
        .root_element()
        .descendent_elements()
        .filter(|element| element.value().name() == name)
        .take(MAX_CONTENT_CANDIDATES)
        .filter(|element| !is_inside_boilerplate(*element))
        .map(readable_text)
        .filter(|text| text.chars().nth(MIN_CONTENT_CHARS - 1).is_some())
        .max_by_key(String::len)
}

fn is_inside_boilerplate(element: ElementRef<'_>) -> bool {
    element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| is_boilerplate(ancestor.value().name()))
}

fn readable_text(root: ElementRef<'_>) -> String {
    let mut builder = TextBuilder::default();
    let mut node = *root;

    loop {
        let child = match node.value() {
            Node::Text(text) => {
                builder.push(text);
                None
            }
            Node::Element(element) if !is_boilerplate(element.name()) => {
                builder.widen(gap_around(element.name()));
                node.first_child()
            }
            _ => None,
        };
        if let Some(child) = child {
            node = child;
            continue;
        }

        loop {
            if let Node::Element(element) = node.value() {
                builder.widen(gap_around(element.name()));
            }
            if node == *root {
                return builder.text;
            }
            if let Some(sibling) = node.next_sibling() {
                node = sibling;
                break;
            }
            let Some(parent) = node.parent() else {
                return builder.text;
            };
            node = parent;
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    #[default]
    None,
    Space,
    Line,
    Paragraph,
}

impl Gap {
    const fn as_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Space => " ",
            Self::Line => "\n",
            Self::Paragraph => "\n\n",
        }
    }
}

#[derive(Debug, Default)]
struct TextBuilder {
    text: String,
    gap: Gap,
}

impl TextBuilder {
    fn widen(&mut self, gap: Gap) {
        self.gap = self.gap.max(gap);
    }

    fn push(&mut self, raw: &str) {
        if raw.starts_with(char::is_whitespace) {
            self.widen(Gap::Space);
        }
        for word in raw.split_whitespace() {
            if !self.text.is_empty() {
                self.text.push_str(self.gap.as_str());
            }
            self.text.push_str(word);
            self.gap = Gap::Space;
        }
        if raw.ends_with(|c: char| !c.is_whitespace()) {
            self.gap = Gap::None;
        }
    }
}

fn is_boilerplate(name: &str) -> bool {
    matches!(
        name,
        "script"
            | "style"
            | "noscript"
            | "template"
            | "svg"
            | "nav"
            | "header"
            | "footer"
            | "aside"
            | "head"
    )
}

fn gap_around(name: &str) -> Gap {
    match name {
        "td" | "th" => Gap::Space,
        "br" | "li" | "tr" | "dt" | "dd" | "option" => Gap::Line,
        "address" | "article" | "aside" | "blockquote" | "body" | "details" | "dialog" | "div"
        | "dl" | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2" | "h3"
        | "h4" | "h5" | "h6" | "header" | "hr" | "main" | "nav" | "ol" | "p" | "pre"
        | "section" | "summary" | "table" | "ul" => Gap::Paragraph,
        _ => Gap::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_metadata_precedence_and_resolves_relative_urls() {
        let html = r#"<head>
            <title>Plain</title>
            <meta property="og:title" content="Graph">
            <meta name="description" content="Fallback">
            <meta property="og:description" content="Graph description">
            <meta property="og:site_name" content="Example Site">
            <meta name="Author" content="Robin">
            <link rel="Canonical" href="/posts/1">
            <meta property="og:image" content="../img/cover.png">
        </head>"#;

        let extracted = extract(html, Some("https://example.com/blog/post/")).unwrap();
        assert_eq!(extracted.title.as_deref(), Some("Graph"));
        assert_eq!(extracted.description.as_deref(), Some("Graph description"));
        assert_eq!(extracted.site_name.as_deref(), Some("Example Site"));
        assert_eq!(extracted.author.as_deref(), Some("Robin"));
        assert_eq!(
            extracted.canonical_url.as_deref(),
            Some("https://example.com/posts/1")
        );
        assert_eq!(
            extracted.og_image.as_deref(),
            Some("https://example.com/blog/img/cover.png")
        );

        let svg_only = "<body><svg><title>Icon</title></svg><p>Body</p></body>";
        assert_eq!(extract(svg_only, None).unwrap().title, None);
    }

    #[test]
    fn strips_boilerplate_prefers_article_and_normalizes_whitespace() {
        let with_article = "<body><header>Logo</header><nav>Home</nav><script>let a = 1;</script>
            <style>p{}</style><aside><article>A related teaser that is long enough to count.</article></aside>
            <article><h1>Head\n line</h1><p>One  <b>bold</b>,&nbsp; two</p><ul><li>a</li><li>b</li></ul></article>
            <footer>Legal</footer></body>";
        assert_eq!(
            extract(with_article, None).unwrap().text,
            "Head line\n\nOne bold, two\n\na\nb"
        );

        let short_article =
            "<body><article>Loading</article><p>Server rendered content.</p></body>";
        assert_eq!(
            extract(short_article, None).unwrap().text,
            "Loading\n\nServer rendered content."
        );
    }

    #[test]
    fn handles_deep_nesting_multibyte_chunks_and_parse_budget() {
        let nested = format!("{}deep{}", "<div>".repeat(5_000), "</div>".repeat(5_000));
        assert_eq!(extract(&nested, None).unwrap().text, "deep");

        let story = "naïve café — ".repeat(5_000);
        let chunked = format!("<body><p>{story}</p></body>");
        assert_eq!(extract(&chunked, None).unwrap().text, story.trim_end());

        assert!(matches!(
            parse_within("<p>text</p>", Duration::ZERO),
            Err(HtmlError::BudgetExceeded(_))
        ));
    }
}
