use async_trait::async_trait;
use bytes::Bytes;

use crate::error::PlatformResult;

#[cfg_attr(target_os = "linux", path = "screenshot/linux.rs")]
#[cfg_attr(target_os = "macos", path = "screenshot/macos.rs")]
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    path = "screenshot/unsupported.rs"
)]
mod backend;

#[async_trait]
pub trait ScreenshotCapturer: Send + Sync {
    async fn capture_region(&self) -> PlatformResult<Bytes>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemScreenshot;

#[async_trait]
impl ScreenshotCapturer for SystemScreenshot {
    async fn capture_region(&self) -> PlatformResult<Bytes> {
        backend::capture_region().await
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn into_png(data: Vec<u8>) -> PlatformResult<Bytes> {
    const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

    if data.starts_with(PNG_SIGNATURE) {
        Ok(Bytes::from(data))
    } else {
        Err(crate::error::PlatformError::Screenshot(
            "captured image is not a PNG".into(),
        ))
    }
}
