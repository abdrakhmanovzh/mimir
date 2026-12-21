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
    single_article(document)
        .or_else(|| longest_text(document, "main"))
        .unwrap_or_else(|| {
            let root = document.root_element();
            let body = root
                .child_elements()
                .find(|element| element.value().name() == "body");
            readable_text(body.unwrap_or(root))
        })
}

fn single_article(document: &Html) -> Option<String> {
    let mut articles = document
        .root_element()
        .descendent_elements()
        .filter(|element| element.value().name() == "article")
        .filter(|element| {
            !is_ignored(element.value())
                && !is_inside_ignored(*element)
                && !is_nested_in(*element, "article")
        })
        .take(MAX_CONTENT_CANDIDATES)
        .map(readable_text)
        .filter(|text| text.chars().nth(MIN_CONTENT_CHARS - 1).is_some());
    let first = articles.next()?;
    articles.next().is_none().then_some(first)
}

fn longest_text(document: &Html, name: &str) -> Option<String> {
    document
        .root_element()
        .descendent_elements()
        .filter(|element| element.value().name() == name)
        .take(MAX_CONTENT_CANDIDATES)
        .filter(|element| !is_ignored(element.value()) && !is_inside_ignored(*element))
        .map(readable_text)
        .filter(|text| text.chars().nth(MIN_CONTENT_CHARS - 1).is_some())
        .max_by_key(String::len)
}

fn is_inside_ignored(element: ElementRef<'_>) -> bool {
    element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| is_ignored(ancestor.value()))
}

fn is_nested_in(element: ElementRef<'_>, name: &str) -> bool {
    element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| ancestor.value().name() == name)
}

fn has_sibling_named(element: ElementRef<'_>, name: &str) -> bool {
    element
        .parent()
        .and_then(ElementRef::wrap)
        .is_some_and(|parent| {
            parent
                .child_elements()
                .any(|child| child != element && child.value().name() == name)
        })
}

fn is_pre_line_element(element: ElementRef<'_>) -> bool {
    let name = element.value().name();
    gap_around(name) >= Gap::Line || (name == "code" && has_sibling_named(element, "code"))
}

fn readable_text(root: ElementRef<'_>) -> String {
    let mut builder = TextBuilder::default();
    let mut node = *root;
    let mut pre_depth: usize = 0;

    loop {
        let child = match node.value() {
            Node::Text(text) => {
                if pre_depth > 0 {
                    builder.push_pre(text);
                } else {
                    builder.push(text);
                }
                None
            }
            Node::Element(element) if node == *root || !is_ignored(element) => {
                if element.name() == "pre" {
                    if pre_depth == 0 {
                        builder.begin_pre();
                    }
                    pre_depth += 1;
                } else if pre_depth > 0 {
                    if ElementRef::wrap(node).is_some_and(is_pre_line_element) {
                        builder.mark_pre_line();
                    }
                } else {
                    builder.widen(gap_around(element.name()));
                }
                node.first_child()
            }
            _ => None,
        };
        if let Some(child) = child {
            node = child;
            continue;
        }

        loop {
            if let Node::Element(element) = node.value()
                && (node == *root || !is_ignored(element))
            {
                if element.name() == "pre" && pre_depth > 0 {
                    pre_depth -= 1;
                    if pre_depth == 0 {
                        builder.finish_pre();
                    }
                } else if pre_depth > 0 {
                    if ElementRef::wrap(node).is_some_and(is_pre_line_element) {
                        builder.mark_pre_line();
                    }
                } else {
                    builder.widen(gap_around(element.name()));
                }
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
    pre_buf: String,
    pre_line_break: bool,
}

impl TextBuilder {
    fn widen(&mut self, gap: Gap) {
        self.gap = self.gap.max(gap);
    }

    fn begin_pre(&mut self) {
        self.widen(Gap::Paragraph);
        self.pre_buf.clear();
        self.pre_line_break = false;
    }

    const fn mark_pre_line(&mut self) {
        self.pre_line_break = true;
    }

    fn push_pre(&mut self, raw: &str) {
        if raw.is_empty() {
            return;
        }
        if self.pre_line_break
            && !self.pre_buf.is_empty()
            && !self.pre_buf.ends_with('\n')
            && !raw.starts_with(['\n', '\r'])
        {
            self.pre_buf.push('\n');
        }
        self.pre_line_break = false;
        let mut chars = raw.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                self.pre_buf.push('\n');
            } else {
                self.pre_buf.push(ch);
            }
        }
    }

    fn finish_pre(&mut self) {
        let cleaned = trim_leading_blank_lines(&self.pre_buf).trim_end();
        if !cleaned.is_empty() {
            if !self.text.is_empty() {
                self.text.push_str(self.gap.as_str());
            }
            self.text.push_str(cleaned);
            self.gap = Gap::Paragraph;
        }
        self.pre_buf.clear();
        self.pre_line_break = false;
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

fn trim_leading_blank_lines(mut text: &str) -> &str {
    while let Some(newline) = text.find('\n') {
        if text[..newline].trim().is_empty() {
            text = &text[newline + 1..];
        } else {
            break;
        }
    }
    text
}

fn is_ignored(element: &Element) -> bool {
    is_boilerplate(element.name()) || is_hidden(element) || is_boilerplate_role(element)
}

fn is_hidden(element: &Element) -> bool {
    element.attr("hidden").is_some()
        || element
            .attr("aria-hidden")
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
}

fn is_boilerplate_role(element: &Element) -> bool {
    element.attr("role").is_some_and(|role| {
        matches!(
            role.trim().to_ascii_lowercase().as_str(),
            "navigation" | "banner" | "contentinfo" | "complementary" | "dialog" | "search"
        )
    })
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
            | "iframe"
            | "canvas"
            | "dialog"
            | "menu"
            | "form"
    )
}

fn gap_around(name: &str) -> Gap {
    match name {
        "td" | "th" | "button" | "label" | "caption" | "legend" | "input" | "select"
        | "textarea" => Gap::Space,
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
    fn handles_multi_article_main_hidden_chrome_and_preformatted_code() {
        let cases = [
            (
                "<body><main><h1>Hero title</h1>\
                 <article>First feature card with enough text to qualify.</article>\
                 <article>Second feature card with enough text to qualify.</article>\
                 </main></body>",
                "Hero title\n\nFirst feature card with enough text to qualify.\n\nSecond feature card with enough text to qualify.",
            ),
            (
                "<body><main><p>Sidebar chatter</p><article><p>Main post body with enough text.</p>\
                 <article>Nested comment reply that is also long enough.</article></article></main></body>",
                "Main post body with enough text.\n\nNested comment reply that is also long enough.",
            ),
            (
                "<body><main><p>Visible copy</p><div aria-hidden=\"true\"><pre>1code</pre></div>\
                 <section hidden><p>Hidden tab</p></section></main></body>",
                "Visible copy",
            ),
            (
                "<body><p>Example</p><pre>\nfn main() {\r\n    println!(\"hi\");\n}\n</pre><p>Done</p></body>",
                "Example\n\nfn main() {\n    println!(\"hi\");\n}\n\nDone",
            ),
            (
                "<body><pre><code><span aria-hidden=\"true\">1</span><span>let a = 1;</span></code>\
                 <code><span aria-hidden=\"true\">2</span><span>let b = 2;</span></code></pre></body>",
                "let a = 1;\nlet b = 2;",
            ),
            (
                "<body><pre><div>first line</div><div>second line</div></pre><pre>  \n </pre></body>",
                "first line\nsecond line",
            ),
            (
                "<body><div role=\"navigation\">Menu</div><form><p>Subscribe</p></form>\
                 <main><p><span>Figma</span><button>Heavy</button></p></main></body>",
                "Figma Heavy",
            ),
        ];
        for (html, expected) in cases {
            assert_eq!(extract(html, None).unwrap().text, expected, "{html}");
        }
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
