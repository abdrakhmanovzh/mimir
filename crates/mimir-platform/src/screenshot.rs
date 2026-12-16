use async_trait::async_trait;
use bytes::Bytes;

use crate::error::PlatformResult;

#[cfg_attr(target_os = "linux", path = "screenshot/linux.rs")]
#[cfg_attr(not(target_os = "linux"), path = "screenshot/unsupported.rs")]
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
