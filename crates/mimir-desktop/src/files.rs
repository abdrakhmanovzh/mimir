use std::path::{Path, PathBuf};

use mimir_protocol::{BlobRole, BlobSummary, ItemDetail};

const MAX_FILE_NAME_CHARS: usize = 80;

#[must_use]
pub fn preview_blob_id(detail: &ItemDetail) -> Option<&str> {
    detail.summary.preview_blob_id.as_deref().or_else(|| {
        detail
            .blobs
            .iter()
            .find(|blob| blob.mime_type.starts_with("image/"))
            .map(|blob| blob.id.as_str())
    })
}

#[must_use]
pub fn attached(detail: &ItemDetail) -> Vec<&BlobSummary> {
    let shown = preview_blob_id(detail);
    detail
        .blobs
        .iter()
        .filter(|blob| blob.role != BlobRole::Preview && shown != Some(blob.id.as_str()))
        .collect()
}

#[must_use]
pub fn file_name(blob: &BlobSummary) -> String {
    blob.filename
        .as_deref()
        .and_then(safe_name)
        .unwrap_or_else(|| blob.role.as_str().to_string())
}

#[must_use]
pub fn opened_path(dir: &Path, blob: &BlobSummary) -> PathBuf {
    let folder = safe_name(&blob.id).unwrap_or_else(|| blob.role.as_str().to_string());
    dir.join(folder).join(file_name(blob))
}

fn safe_name(name: &str) -> Option<String> {
    let name: Vec<char> = name
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let skipped = name.len().saturating_sub(MAX_FILE_NAME_CHARS);
    let name: String = name.into_iter().skip(skipped).collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_from_a_server_never_leave_their_folder() {
        let cases = [
            ("Paper (final).pdf", Some("Paper (final).pdf")),
            ("../../etc/passwd", Some("_.._etc_passwd")),
            ("/etc/passwd", Some("_etc_passwd")),
            ("C:\\evil.exe", Some("C__evil.exe")),
            (".bashrc", Some("bashrc")),
            ("a\nb\0.txt", Some("a_b_.txt")),
            ("..", None),
            ("  ", None),
        ];
        for (name, expected) in cases {
            assert_eq!(safe_name(name).as_deref(), expected, "{name:?}");
        }
        let long = format!("{}.pdf", "é".repeat(300));
        let shortened = safe_name(&long).unwrap();
        assert!(shortened.len() < 255 && shortened.ends_with("é.pdf"));
    }
}
