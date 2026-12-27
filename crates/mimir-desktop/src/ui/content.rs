use mimir_cli::presentation::{self, single_line};
use mimir_protocol::ItemSummary;
use url::Url;

use super::icons::kind_name;
use super::widgets::pixels;

const EXCERPT_CHARS: usize = 700;
const LONGEST_HEADING: usize = 80;

pub(super) fn preview_size(item: &ItemSummary) -> Option<(f32, f32)> {
    item.preview_width
        .zip(item.preview_height)
        .filter(|&(wide, tall)| wide > 0 && tall > 0)
        .map(|(wide, tall)| (pixels(wide), pixels(tall)))
}

pub(super) fn is_picture(item: &ItemSummary) -> bool {
    item.preview_blob_id.is_some() && matches!(item.resolved_kind.as_str(), "image" | "screenshot")
}

pub(super) fn has_picture_page(item: &ItemSummary) -> bool {
    is_picture(item) || (item.preview_blob_id.is_some() && item.source_url.is_none())
}

pub(super) fn is_code(item: &ItemSummary) -> bool {
    matches!(item.resolved_kind.as_str(), "snippet" | "code")
}

pub(super) fn is_note(item: &ItemSummary) -> bool {
    item.source_url.is_none() && matches!(item.resolved_kind.as_str(), "note" | "quote")
}

pub(super) fn note_text(item: &ItemSummary) -> (Option<String>, Option<String>) {
    let title = single_line(&presentation::title(item));
    let Some(raw) = presentation::present(item.raw_text.as_deref()) else {
        return (Some(title), presentation::summary(item).map(str::to_string));
    };
    let (first, rest) = raw.split_once('\n').unwrap_or((raw, ""));
    let rest = rest.trim();
    let is_heading = single_line(first).eq_ignore_ascii_case(&title)
        && !rest.is_empty()
        && title.chars().count() <= LONGEST_HEADING;
    let opens_with_title = single_line(raw)
        .to_lowercase()
        .starts_with(title.trim_end_matches('…').to_lowercase().as_str());
    let mut shown = if is_heading { rest } else { raw }.to_string();
    presentation::truncate_chars(&mut shown, EXCERPT_CHARS);
    (
        (is_heading || !opens_with_title).then_some(title),
        Some(shown),
    )
}

pub(super) fn code_excerpt(code: &str, most: usize) -> String {
    let lines: Vec<String> = code
        .lines()
        .map(|line| line.trim_end().replace('\t', "    "))
        .skip_while(String::is_empty)
        .take(most)
        .collect();
    let indent = lines
        .iter()
        .filter(|line| !line.is_empty())
        .map(|line| line.len() - line.trim_start_matches(' ').len())
        .min()
        .unwrap_or(0);
    let shown: Vec<&str> = lines
        .iter()
        .map(|line| line.get(indent..).unwrap_or_default())
        .collect();
    shown.join("\n").trim_end().to_string()
}

pub(super) fn file_type(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, extension)| extension)
        .filter(|extension| {
            (1..=5).contains(&extension.len())
                && extension
                    .chars()
                    .all(|letter| letter.is_ascii_alphanumeric())
        })
        .map_or_else(|| kind_name("file"), str::to_uppercase)
}

pub(super) fn card_body(item: &ItemSummary) -> Option<String> {
    let raw = presentation::present(item.raw_text.as_deref());
    let shown = presentation::summary(item).or_else(|| {
        let title = single_line(&presentation::title(item));
        raw.filter(|raw| !single_line(raw).eq_ignore_ascii_case(&title))
    })?;
    let mut shown = shown.trim().to_string();
    presentation::truncate_chars(&mut shown, EXCERPT_CHARS);
    Some(shown)
}

pub(super) struct Citation {
    pub(super) source: String,
    pub(super) title: Option<String>,
    pub(super) body: Option<String>,
}

impl Citation {
    pub(super) fn new(item: &ItemSummary) -> Self {
        let mut title = Some(single_line(&presentation::title(item)));
        let mut source = None;
        if let Some(raw) = presentation::present(item.source_url.as_deref())
            && let Ok(url) = Url::parse(raw)
            && let Some(host) = url.host_str()
        {
            let domain = host.strip_prefix("www.").unwrap_or(host);
            source = Some(match url.port() {
                Some(port) => format!("{domain}:{port}"),
                None => domain.to_string(),
            });
            if presentation::present(item.user_title.as_deref()).is_none()
                && title
                    .as_deref()
                    .is_some_and(|s| s == raw || s == domain || s == host)
            {
                let path = url.path().trim_end_matches('/');
                title = (!path.is_empty()).then(|| path.to_string());
            }
        }
        if matches!(source.as_deref(), Some("x.com" | "twitter.com"))
            && presentation::present(item.user_title.as_deref()).is_none()
            && card_body(item).is_some()
            && let Some((author, _)) = title
                .as_deref()
                .and_then(|title| title.split_once(" on X: "))
        {
            title = Some(author.to_string());
        }
        let source = source.unwrap_or_else(|| kind_name(&item.resolved_kind));
        let body = card_body(item).filter(|body| {
            Some(body.as_str()) != item.source_url.as_deref()
                && !body.eq_ignore_ascii_case(&source)
                && title.as_ref() != Some(body)
        });
        Self {
            source,
            title,
            body,
        }
    }
}

pub(super) fn is_file_name(title: &str) -> bool {
    title.rsplit_once('.').is_some_and(|(_, extension)| {
        ["png", "jpg", "jpeg", "webp", "gif", "avif"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}
