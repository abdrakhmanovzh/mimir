use std::os::unix::fs::PermissionsExt;

use ashpd::PortalError;
use ashpd::desktop::ResponseError;
use ashpd::desktop::screenshot::Screenshot;
use bytes::Bytes;
use tokio::process::Command;
use url::Url;

use crate::command;
use crate::error::{PlatformError, PlatformResult};

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

pub(super) async fn capture_region() -> PlatformResult<Bytes> {
    let portal_error = match request_from_portal().await {
        Ok(screenshot) => return read_portal_file(screenshot.uri().as_str()).await,
        Err(
            ashpd::Error::Response(ResponseError::Cancelled)
            | ashpd::Error::Portal(PortalError::Cancelled(_)),
        ) => return Err(PlatformError::Cancelled),
        Err(err) => err,
    };

    if is_installed("slurp") && is_installed("grim") {
        tracing::debug!(error = %portal_error, "screenshot portal failed, using slurp and grim");
        capture_with_grim().await
    } else {
        Err(PlatformError::Screenshot(format!(
            "{portal_error}; install slurp and grim to capture without the desktop portal"
        )))
    }
}

async fn request_from_portal() -> ashpd::Result<Screenshot> {
    Screenshot::request()
        .interactive(true)
        .modal(true)
        .send()
        .await?
        .response()
}

async fn read_portal_file(uri: &str) -> PlatformResult<Bytes> {
    let path = Url::parse(uri)
        .ok()
        .filter(|url| url.scheme() == "file")
        .and_then(|url| url.to_file_path().ok())
        .ok_or_else(|| {
            PlatformError::Screenshot(format!("portal returned a non-file location: {uri}"))
        })?;
    let data = tokio::fs::read(&path)
        .await
        .map_err(PlatformError::io(format!(
            "failed to read {}",
            path.display()
        )))?;
    into_png(data)
}

async fn capture_with_grim() -> PlatformResult<Bytes> {
    let selection = command::capture(Command::new("slurp"))
        .await
        .map_err(PlatformError::io("failed to run slurp"))?;
    if !selection.status.success() {
        let stderr = String::from_utf8_lossy(&selection.stderr);
        return Err(if stderr.contains("selection cancelled") {
            PlatformError::Cancelled
        } else {
            PlatformError::Screenshot(format!("slurp failed: {}", stderr.trim()))
        });
    }

    let geometry = String::from_utf8_lossy(&selection.stdout);
    let mut grim = Command::new("grim");
    grim.args(["-t", "png", "-g", geometry.trim(), "-"]);
    let capture = command::capture(grim)
        .await
        .map_err(PlatformError::io("failed to run grim"))?;
    if !capture.status.success() {
        return Err(PlatformError::Screenshot(format!(
            "grim failed: {}",
            String::from_utf8_lossy(&capture.stderr).trim()
        )));
    }
    into_png(capture.stdout)
}

fn into_png(data: Vec<u8>) -> PlatformResult<Bytes> {
    if data.starts_with(PNG_SIGNATURE) {
        Ok(Bytes::from(data))
    } else {
        Err(PlatformError::Screenshot(
            "captured image is not a PNG".into(),
        ))
    }
}

fn is_installed(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            dir.join(program)
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
    })
}
