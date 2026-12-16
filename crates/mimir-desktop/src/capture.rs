use std::borrow::Borrow;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{Image, ImageFormat};
use mimir_client_sdk::UploadFile;
use mimir_platform::{Clipboard, ClipboardContent, PlatformError, ScreenshotCapturer};
use mimir_protocol::{CreateItemRequest, ItemSummary, PatchField, UpdateItemRequest};
use url::Url;

use crate::error::{DesktopError, DesktopResult};
use crate::presentation;

pub const MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 1024 * 1024;
pub const CLIPBOARD_IMAGE_FILENAME: &str = "clipboard.png";
pub const SCREENSHOT_FILENAME: &str = "screenshot.png";
const PNG_MIME: &str = "image/png";
const FALLBACK_MIME: &str = "application/octet-stream";

#[derive(Debug, Clone, PartialEq)]
pub enum CaptureDraft {
    Text(String),
    Files {
        files: Vec<UploadFile>,
        preview: Option<Arc<Image>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CaptureSeed {
    pub draft: CaptureDraft,
    pub note: String,
    pub tags: String,
}

impl CaptureSeed {
    pub fn new(text: String, note: String, tags: &[String]) -> DesktopResult<Self> {
        Ok(Self {
            draft: CaptureDraft::from_text(text)?,
            note,
            tags: format_tags(tags),
        })
    }
}

impl From<CaptureDraft> for CaptureSeed {
    fn from(draft: CaptureDraft) -> Self {
        Self {
            draft,
            note: String::new(),
            tags: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    pub request: CreateItemRequest,
    pub files: Vec<UploadFile>,
}

impl CaptureDraft {
    pub async fn from_clipboard(clipboard: &dyn Clipboard) -> DesktopResult<Self> {
        match clipboard.read().await? {
            Some(ClipboardContent::ImagePng(png)) => Ok(Self::from_files(vec![
                UploadFile::new(PNG_MIME, png).with_filename(CLIPBOARD_IMAGE_FILENAME),
            ])),
            Some(ClipboardContent::Text(text)) => Self::from_text(text),
            None => Ok(Self::Text(String::new())),
        }
    }

    fn from_text(text: String) -> DesktopResult<Self> {
        if text.len() > MAX_TEXT_BYTES {
            return Err(DesktopError::Capture(
                "the text is larger than 1 MiB, save it as a file instead".into(),
            ));
        }
        Ok(Self::Text(
            single_url(&text).map(str::to_string).unwrap_or(text),
        ))
    }

    pub async fn from_screenshot(
        screenshots: &dyn ScreenshotCapturer,
    ) -> DesktopResult<Option<Self>> {
        match screenshots.capture_region().await {
            Ok(png) => Ok(Some(Self::from_files(vec![
                UploadFile::new(PNG_MIME, png).with_filename(SCREENSHOT_FILENAME),
            ]))),
            Err(PlatformError::Cancelled) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    pub fn from_paths(paths: &[PathBuf]) -> DesktopResult<Self> {
        let mut total_bytes = 0;
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let name = path.file_name().unwrap_or(path.as_os_str());
            let name = name.to_string_lossy().into_owned();
            let unreadable =
                |err| DesktopError::Capture(format!("{name} could not be read: {err}"));

            let metadata = fs::metadata(path).map_err(unreadable)?;
            if !metadata.is_file() {
                return Err(DesktopError::Capture(format!("{name} is not a file")));
            }
            total_bytes += metadata.len();
            if total_bytes > MAX_UPLOAD_BYTES {
                return Err(DesktopError::Capture(
                    "dropped files exceed the 50 MiB limit".into(),
                ));
            }
            let bytes = fs::read(path).map_err(unreadable)?;
            files.push(UploadFile::new(mime_type(path), bytes).with_filename(name));
        }
        if files.is_empty() {
            return Err(DesktopError::Capture("no files were dropped".into()));
        }
        Ok(Self::from_files(files))
    }

    fn from_files(files: Vec<UploadFile>) -> Self {
        let preview = files.first().and_then(|file| {
            let format = ImageFormat::from_mime_type(&file.mime_type)?;
            Some(Arc::new(Image::from_bytes(format, file.bytes.to_vec())))
        });
        Self::Files { files, preview }
    }

    #[must_use]
    pub fn into_capture(self, note: &str, tags: &str) -> Option<Capture> {
        let mut request = CreateItemRequest {
            user_note: non_blank(note),
            user_tags: parse_tags(tags),
            ..CreateItemRequest::default()
        };
        let files = match self {
            Self::Files { files, .. } => files,
            Self::Text(text) => {
                match single_url(&text) {
                    Some(url) => request.source_url = Some(url.to_string()),
                    None => request.raw_text = Some(non_blank(&text).map(|_| text)?),
                }
                Vec::new()
            }
        };
        Some(Capture { request, files })
    }
}

#[must_use]
pub fn single_url(text: &str) -> Option<&str> {
    let candidate = text.trim();
    if candidate.contains(char::is_whitespace) {
        return None;
    }
    let url = Url::parse(candidate).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(candidate)
}

#[must_use]
pub fn parse_tags(input: &str) -> Vec<String> {
    let mut tags = Vec::new();
    for word in input.split(|c: char| c == ',' || c.is_whitespace()) {
        let tag = word.trim_start_matches('#').to_lowercase();
        if !tag.is_empty() && !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    tags
}

#[must_use]
pub fn format_tags<S: Borrow<str>>(tags: &[S]) -> String {
    tags.join(", ")
}

#[must_use]
pub fn edit_request(
    item: &ItemSummary,
    title: &str,
    note: &str,
    tags: &str,
) -> Option<UpdateItemRequest> {
    let (user_tags, removed_tags) = edited_tags(item, tags);
    let request = UpdateItemRequest {
        user_note: edited_text(item.user_note.as_deref(), note),
        user_title: edited_text(item.user_title.as_deref(), title),
        user_tags: (user_tags != item.user_tags).then_some(user_tags),
        removed_tags: (removed_tags != item.removed_tags).then_some(removed_tags),
        ..UpdateItemRequest::default()
    };
    (request != UpdateItemRequest::default()).then_some(request)
}

fn edited_text(current: Option<&str>, edited: &str) -> PatchField<String> {
    if edited == current.unwrap_or_default() {
        PatchField::Missing
    } else {
        non_blank(edited).map_or(PatchField::Null, PatchField::Value)
    }
}

fn edited_tags(item: &ItemSummary, input: &str) -> (Vec<String>, Vec<String>) {
    let shown = presentation::tags(item);
    if input == format_tags(&shown) {
        return (item.user_tags.clone(), item.removed_tags.clone());
    }

    let mut kept = Vec::new();
    for entry in input.split(',').map(str::trim) {
        let tags = if shown.contains(&entry) {
            vec![entry.to_string()]
        } else {
            parse_tags(entry)
        };
        for tag in tags {
            if !kept.contains(&tag) {
                kept.push(tag);
            }
        }
    }

    let is_auto = |tag: &String| item.resolved_tags.contains(tag) && !item.user_tags.contains(tag);
    let newly_removed = item
        .resolved_tags
        .iter()
        .filter(|tag| !item.removed_tags.contains(tag));
    let removed_tags = item
        .removed_tags
        .iter()
        .chain(newly_removed)
        .filter(|tag| !kept.contains(tag))
        .cloned()
        .collect();
    kept.retain(|tag| !is_auto(tag));
    (kept, removed_tags)
}

fn non_blank(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn mime_type(path: &Path) -> &'static str {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    match extension.to_ascii_lowercase().as_str() {
        "png" => PNG_MIME,
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "zip" => "application/zip",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "csv" => "text/csv",
        "md" | "markdown" => "text/markdown",
        "js" | "mjs" => "text/javascript",
        "txt" | "log" | "toml" | "yaml" | "yml" | "ini" | "conf" | "rs" | "py" | "go" | "c"
        | "h" | "cpp" | "hpp" | "java" | "kt" | "swift" | "rb" | "lua" | "luau" | "sh" | "sql"
        | "ts" | "tsx" | "jsx" | "nix" | "diff" | "patch" => "text/plain",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => FALLBACK_MIME,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lone_http_address_is_a_url() {
        let cases = [
            (" https://a.dev/x?q=1\n", Some("https://a.dev/x?q=1")),
            ("http://localhost:7420", Some("http://localhost:7420")),
            ("https://a.dev and more", None),
            ("https://a.dev\nhttps://b.dev", None),
            ("ftp://a.dev", None),
            ("javascript:alert(1)", None),
            ("https://", None),
            ("a.dev", None),
            ("", None),
        ];
        for (text, expected) in cases {
            assert_eq!(single_url(text), expected, "{text:?}");
        }
    }

    #[test]
    fn tags_are_split_normalized_and_deduplicated() {
        let cases: [(&str, &[&str]); 4] = [
            (" Rust, gpui\twayland ", &["rust", "gpui", "wayland"]),
            ("#rust rust,,RUST , #", &["rust"]),
            ("c++ c# Überblick", &["c++", "c#", "überblick"]),
            (" , ", &[]),
        ];
        for (input, expected) in cases {
            assert_eq!(parse_tags(input), expected, "{input:?}");
        }
    }

    #[test]
    fn mime_type_follows_the_last_extension_in_any_case() {
        let cases = [
            ("/a/SHOT.PNG", "image/png"),
            ("photo.jpeg", "image/jpeg"),
            ("paper.pdf", "application/pdf"),
            ("main.rs", "text/plain"),
            ("backup.png.xyz", "application/octet-stream"),
            (".png", "application/octet-stream"),
            ("Makefile", "application/octet-stream"),
        ];
        for (path, expected) in cases {
            assert_eq!(mime_type(Path::new(path)), expected, "{path:?}");
        }
    }
}
