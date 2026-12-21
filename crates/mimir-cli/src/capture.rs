use std::borrow::Borrow;
use std::fs;
use std::path::{Path, PathBuf};

use mimir_client_sdk::UploadFile;
use mimir_protocol::CreateItemRequest;
use url::Url;

use crate::error::{MimirError, MimirResult};

pub const MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;
pub const CLIPBOARD_IMAGE_FILENAME: &str = "clipboard.png";
pub const SCREENSHOT_FILENAME: &str = "screenshot.png";
pub const PNG_MIME: &str = "image/png";
const FALLBACK_MIME: &str = "application/octet-stream";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    pub request: CreateItemRequest,
    pub files: Vec<UploadFile>,
}

pub fn read_files(paths: &[PathBuf]) -> MimirResult<Vec<UploadFile>> {
    let mut total_bytes = 0;
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let name = path.file_name().unwrap_or(path.as_os_str());
        let name = name.to_string_lossy().into_owned();
        let unreadable = |err| MimirError::Capture(format!("{name} could not be read: {err}"));

        let metadata = fs::metadata(path).map_err(unreadable)?;
        if !metadata.is_file() {
            return Err(MimirError::Capture(format!("{name} is not a file")));
        }
        total_bytes += metadata.len();
        if total_bytes > MAX_UPLOAD_BYTES {
            return Err(MimirError::Capture(
                "dropped files exceed the 50 MiB limit".into(),
            ));
        }
        let bytes = fs::read(path).map_err(unreadable)?;
        files.push(UploadFile::new(mime_type(path), bytes).with_filename(name));
    }
    if files.is_empty() {
        return Err(MimirError::Capture("no files were dropped".into()));
    }
    Ok(files)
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
pub fn non_blank(text: &str) -> Option<String> {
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
