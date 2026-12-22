use std::io;

use bytes::Bytes;
use tokio::process::Command;

use super::into_png;
use crate::command;
use crate::error::{PlatformError, PlatformResult};

pub(super) async fn capture_region() -> PlatformResult<Bytes> {
    let dir = tempfile::tempdir().map_err(PlatformError::io("failed to create screenshot dir"))?;
    let shot_path = dir.path().join("screenshot.png");

    let mut screencapture = Command::new("/usr/sbin/screencapture");
    screencapture.args(["-i", "-t", "png"]).arg(&shot_path);
    let output = command::capture(screencapture)
        .await
        .map_err(PlatformError::io("failed to run screencapture"))?;

    match tokio::fs::read(&shot_path).await {
        Ok(data) => into_png(data),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stderr.trim().is_empty() {
                tracing::warn!(status = %output.status, stderr = stderr.trim(), "screencapture saved no image");
            }
            Err(PlatformError::Cancelled)
        }
        Err(err) => Err(PlatformError::io("failed to read the screenshot")(err)),
    }
}
