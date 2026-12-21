use std::path::{Path, PathBuf};

use gpui::ImageFormat;
use mimir_protocol::{BlobRole, BlobSummary, ItemDetail};

const MAX_FILE_NAME_CHARS: usize = 80;
const MAX_DIRECT_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

#[must_use]
pub fn preview_blob_id(detail: &ItemDetail) -> Option<&str> {
    detail
        .blobs
        .iter()
        .find(|blob| blob.role == BlobRole::Original && is_direct_image(blob))
        .map(|blob| blob.id.as_str())
        .or(detail.summary.preview_blob_id.as_deref())
        .or_else(|| {
            detail
                .blobs
                .iter()
                .find(|blob| blob.mime_type.starts_with("image/"))
                .map(|blob| blob.id.as_str())
        })
}

fn is_direct_image(blob: &BlobSummary) -> bool {
    let mime = blob.mime_type.split(';').next().unwrap_or_default().trim();
    blob.byte_size <= MAX_DIRECT_IMAGE_BYTES
        && ImageFormat::from_mime_type(&mime.to_ascii_lowercase()).is_some()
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
    use mimir_protocol::{ItemStatus, ItemSummary, Visibility};

    use super::*;

    fn blob(id: &str, role: BlobRole, mime_type: &str, byte_size: u64) -> BlobSummary {
        BlobSummary {
            id: id.into(),
            item_id: "item".into(),
            role,
            mime_type: mime_type.into(),
            byte_size,
            sha256: String::new(),
            width: None,
            height: None,
            filename: None,
            created_at: 0,
        }
    }

    fn detail(preview_blob_id: Option<&str>, blobs: Vec<BlobSummary>) -> ItemDetail {
        ItemDetail {
            summary: ItemSummary {
                id: "item".into(),
                owner_id: "local".into(),
                source_url: None,
                raw_text: None,
                user_note: None,
                user_title: None,
                user_category: None,
                user_tags: Vec::new(),
                removed_tags: Vec::new(),
                visibility: Visibility::Private,
                status: ItemStatus::Ready,
                resolved_kind: "image".into(),
                resolved_title: None,
                resolved_summary: None,
                resolved_category: None,
                resolved_tags: Vec::new(),
                preview_blob_id: preview_blob_id.map(str::to_string),
                preview_width: None,
                preview_height: None,
                created_at: 0,
                updated_at: 0,
            },
            blobs,
            enrichments: Vec::new(),
        }
    }

    #[test]
    fn preview_prefers_full_res_decodable_original_over_thumbnail() {
        let cases = [
            (
                detail(
                    Some("thumb"),
                    vec![
                        blob("thumb", BlobRole::Preview, "image/webp", 5_000),
                        blob("orig", BlobRole::Original, "image/png", 200_000),
                    ],
                ),
                Some("orig"),
            ),
            (
                detail(
                    Some("og"),
                    vec![blob("og", BlobRole::Preview, "image/webp", 12_000)],
                ),
                Some("og"),
            ),
            (
                detail(
                    Some("thumb"),
                    vec![
                        blob("orig", BlobRole::Original, "image/heic", 200_000),
                        blob("thumb", BlobRole::Preview, "image/webp", 8_000),
                    ],
                ),
                Some("thumb"),
            ),
            (
                detail(
                    Some("thumb"),
                    vec![
                        blob(
                            "orig",
                            BlobRole::Original,
                            "image/png",
                            MAX_DIRECT_IMAGE_BYTES + 1,
                        ),
                        blob("thumb", BlobRole::Preview, "image/webp", 8_000),
                    ],
                ),
                Some("thumb"),
            ),
            (
                detail(
                    None,
                    vec![blob("doc", BlobRole::Original, "application/pdf", 10_000)],
                ),
                None,
            ),
        ];
        for (item, expected) in cases {
            assert_eq!(preview_blob_id(&item), expected);
        }
    }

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
