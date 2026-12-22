use async_trait::async_trait;
use bytes::Bytes;

use crate::error::PlatformResult;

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
