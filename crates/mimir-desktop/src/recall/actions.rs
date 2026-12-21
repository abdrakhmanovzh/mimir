use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;

use image::{ImageFormat, guess_format, load_from_memory};
use mimir_client_sdk::{Bytes, MimirClient};
use mimir_platform::Clipboard;
use mimir_protocol::{BlobRole, ItemDetail};
use tokio::task::spawn_blocking;

use super::blob_cache::{BlobCache, CachedBlob};
use mimir_cli::error::{MimirError, MimirResult};
use mimir_cli::presentation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Primary<'a> {
    Image(&'a str),
    Link(&'a str),
    Text(&'a str),
    Title(&'a str),
}

impl<'a> Primary<'a> {
    fn of(detail: &'a ItemDetail) -> Option<Self> {
        let item = &detail.summary;
        let kind = item.resolved_kind.as_str();
        let link = non_blank(item.source_url.as_deref()).map(Self::Link);
        let raw_text = non_blank(item.raw_text.as_deref()).map(Self::Text);
        let extracted = presentation::extracted_text(detail).map(Self::Text);

        let is_visual = matches!(kind, "image" | "screenshot");
        if (is_visual || (link.is_none() && raw_text.is_none()))
            && let Some(blob_id) = image_blob_id(detail)
        {
            return Some(Self::Image(blob_id));
        }
        if matches!(kind, "note" | "snippet" | "code") {
            raw_text.or(extracted).or(link)
        } else {
            link.or(raw_text)
                .or(extracted)
                .or_else(|| non_blank(item.resolved_title.as_deref()).map(Self::Title))
        }
    }
}

pub async fn copy_primary(
    client: &MimirClient,
    blobs: &BlobCache,
    clipboard: &dyn Clipboard,
    detail: &ItemDetail,
) -> MimirResult<&'static str> {
    let (text, message) = match Primary::of(detail) {
        None => {
            return Err(MimirError::Rejected("this item has nothing to copy".into()));
        }
        Some(Primary::Image(blob_id)) => {
            let blob = match blobs.get(blob_id) {
                Some(blob) => blob,
                None => blobs.fetch(client, &detail.summary.id, blob_id).await?,
            };
            clipboard.write_png(&into_png(blob).await?).await?;
            return Ok("Copied image");
        }
        Some(Primary::Link(url)) => (url, "Copied link"),
        Some(Primary::Text(text)) => (text, "Copied text"),
        Some(Primary::Title(title)) => (title, "Copied title"),
    };
    clipboard.write_text(text).await?;
    Ok(message)
}

pub async fn save_blob(
    client: &MimirClient,
    blobs: &BlobCache,
    item_id: &str,
    blob_id: &str,
    path: PathBuf,
) -> MimirResult<()> {
    let blob = blobs.fetch(client, item_id, blob_id).await?;
    let written = async {
        if let Some(folder) = path.parent() {
            tokio::fs::create_dir_all(folder).await?;
        }
        tokio::fs::write(&path, &blob.bytes).await
    };
    let written = written.await;
    written.map_err(|source| MimirError::WriteFile { path, source })
}

async fn into_png(blob: Arc<CachedBlob>) -> MimirResult<Bytes> {
    if guess_format(&blob.bytes).is_ok_and(|format| format == ImageFormat::Png) {
        return Ok(blob.bytes.clone());
    }
    let unsupported = MimirError::Rejected(format!(
        "{} cannot be copied as a PNG image",
        blob.content_type
    ));
    let converted = spawn_blocking(move || {
        let mut png = Cursor::new(Vec::new());
        load_from_memory(&blob.bytes)?.write_to(&mut png, ImageFormat::Png)?;
        Ok::<_, image::ImageError>(Bytes::from(png.into_inner()))
    });
    match converted.await {
        Ok(Ok(png)) => Ok(png),
        Ok(Err(err)) => {
            tracing::debug!(error = %err, "failed to convert an image to PNG");
            Err(unsupported)
        }
        Err(err) => {
            tracing::error!(error = %err, "image conversion task failed");
            Err(unsupported)
        }
    }
}

fn image_blob_id(detail: &ItemDetail) -> Option<&str> {
    let mut images = detail
        .blobs
        .iter()
        .filter(|blob| blob.mime_type.starts_with("image/"));
    images
        .clone()
        .find(|blob| blob.role == BlobRole::Original)
        .or_else(|| images.next())
        .map(|blob| blob.id.as_str())
}

fn non_blank(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use mimir_protocol::{
        BlobSummary, EnrichmentRecord, ItemStatus, ItemSummary, JobStage, Visibility,
    };

    use super::*;

    fn detail(kind: &str, url: &str, raw: &str, extracted: &str, blobs: &[&str]) -> ItemDetail {
        let filled = |text: &str| (!text.is_empty()).then(|| text.to_string());
        ItemDetail {
            summary: ItemSummary {
                id: "item".into(),
                owner_id: "local".into(),
                source_url: filled(url),
                raw_text: filled(raw),
                user_note: None,
                user_title: None,
                user_category: None,
                user_tags: Vec::new(),
                removed_tags: Vec::new(),
                visibility: Visibility::Private,
                status: ItemStatus::Ready,
                resolved_kind: kind.into(),
                resolved_title: Some("title".into()),
                resolved_summary: None,
                resolved_category: None,
                resolved_tags: Vec::new(),
                preview_blob_id: None,
                preview_width: None,
                preview_height: None,
                created_at: 0,
                updated_at: 0,
            },
            blobs: blobs
                .iter()
                .enumerate()
                .map(|(index, mime)| BlobSummary {
                    id: format!("blob-{index}"),
                    item_id: "item".into(),
                    role: if index == 0 {
                        BlobRole::Preview
                    } else {
                        BlobRole::Original
                    },
                    mime_type: (*mime).into(),
                    byte_size: 1,
                    sha256: String::new(),
                    filename: None,
                    width: None,
                    height: None,
                    created_at: 0,
                })
                .collect(),
            enrichments: vec![EnrichmentRecord {
                item_id: "item".into(),
                plugin_id: "extractor-web".into(),
                stage: JobStage::Extract,
                detected_kind: None,
                title: None,
                summary: None,
                extracted_text: filled(extracted),
                category: None,
                auto_tags: Vec::new(),
                confidence: None,
                data: serde_json::Value::Null,
                error: None,
                updated_at: 0,
            }],
        }
    }

    #[test]
    fn primary_content_depends_on_the_kind_and_what_is_present() {
        use Primary::{Image, Link, Text, Title};
        let png: &[&str] = &["image/png"];
        let both: &[&str] = &["image/webp", "image/png"];
        let pdf: &[&str] = &["application/pdf"];
        let cases = [
            (detail("article", "u", "r", "e", png), Link("u")),
            (detail("link", " ", "r", "e", png), Text("r")),
            (detail("article", "", "", "e", &[]), Text("e")),
            (detail("unknown", "", "", "", pdf), Title("title")),
            (detail("snippet", "u", "  r", "e", &[]), Text("  r")),
            (detail("note", "u", "", "e", &[]), Text("e")),
            (detail("note", "u", "", "", &[]), Link("u")),
            (detail("screenshot", "u", "r", "e", png), Image("blob-0")),
            (detail("image", "u", "", "", both), Image("blob-1")),
            (detail("image", "u", "", "", &[]), Link("u")),
            (detail("unknown", "", "", "e", png), Image("blob-0")),
        ];
        for (detail, expected) in cases {
            assert_eq!(Primary::of(&detail), Some(expected), "{detail:?}");
        }
    }
}
