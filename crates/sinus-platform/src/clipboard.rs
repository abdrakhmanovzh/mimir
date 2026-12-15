use async_trait::async_trait;
use bytes::Bytes;

use crate::error::PlatformResult;

#[cfg_attr(target_os = "linux", path = "clipboard/linux.rs")]
#[cfg_attr(target_os = "macos", path = "clipboard/macos.rs")]
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    path = "clipboard/unsupported.rs"
)]
mod backend;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardContent {
    Text(String),
    ImagePng(Bytes),
}

#[async_trait]
pub trait Clipboard: Send + Sync {
    async fn read(&self) -> PlatformResult<Option<ClipboardContent>>;
    async fn write_text(&self, text: &str) -> PlatformResult<()>;
    async fn write_png(&self, png: &[u8]) -> PlatformResult<()>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClipboard;

#[async_trait]
impl Clipboard for SystemClipboard {
    async fn read(&self) -> PlatformResult<Option<ClipboardContent>> {
        backend::read().await
    }

    async fn write_text(&self, text: &str) -> PlatformResult<()> {
        backend::write_text(text).await
    }

    async fn write_png(&self, png: &[u8]) -> PlatformResult<()> {
        backend::write_png(png).await
    }
}
