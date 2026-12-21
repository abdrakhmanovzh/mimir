use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Image, ImageFormat};
use mimir_cli::capture::{
    CLIPBOARD_IMAGE_FILENAME, Capture, PNG_MIME, SCREENSHOT_FILENAME, format_tags, non_blank,
    parse_tags, read_files, single_url,
};
use mimir_cli::error::{MimirError, MimirResult};
use mimir_client_sdk::UploadFile;
use mimir_platform::{Clipboard, ClipboardContent, PlatformError, ScreenshotCapturer};
use mimir_protocol::CreateItemRequest;

const MAX_TEXT_BYTES: usize = 1024 * 1024;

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
    pub fn new(text: String, note: String, tags: &[String]) -> MimirResult<Self> {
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

impl CaptureDraft {
    pub async fn from_clipboard(clipboard: &dyn Clipboard) -> MimirResult<Self> {
        match clipboard.read().await? {
            Some(ClipboardContent::ImagePng(png)) => Ok(Self::from_files(vec![
                UploadFile::new(PNG_MIME, png).with_filename(CLIPBOARD_IMAGE_FILENAME),
            ])),
            Some(ClipboardContent::Text(text)) => Self::from_text(text),
            None => Ok(Self::Text(String::new())),
        }
    }

    fn from_text(text: String) -> MimirResult<Self> {
        if text.len() > MAX_TEXT_BYTES {
            return Err(MimirError::Capture(
                "the text is larger than 1 MiB, save it as a file instead".into(),
            ));
        }
        Ok(Self::Text(
            single_url(&text).map(str::to_string).unwrap_or(text),
        ))
    }

    pub async fn from_screenshot(
        screenshots: &dyn ScreenshotCapturer,
    ) -> MimirResult<Option<Self>> {
        match screenshots.capture_region().await {
            Ok(png) => Ok(Some(Self::from_files(vec![
                UploadFile::new(PNG_MIME, png).with_filename(SCREENSHOT_FILENAME),
            ]))),
            Err(PlatformError::Cancelled) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    pub fn from_paths(paths: &[PathBuf]) -> MimirResult<Self> {
        read_files(paths).map(Self::from_files)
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
