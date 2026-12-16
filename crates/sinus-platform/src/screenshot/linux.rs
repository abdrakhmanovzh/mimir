use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use ashpd::PortalError;
use ashpd::desktop::ResponseError;
use ashpd::desktop::screenshot::Screenshot;
use bytes::Bytes;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;
use url::Url;

use crate::command;
use crate::error::{PlatformError, PlatformResult};

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const NIRI_CAPTURE_TIMEOUT: Duration = Duration::from_secs(300);
const NIRI_READY_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) async fn capture_region() -> PlatformResult<Bytes> {
    let portal_error = match request_from_portal().await {
        Ok(screenshot) => return read_portal_file(screenshot.uri().as_str()).await,
        Err(
            ashpd::Error::Response(ResponseError::Cancelled)
            | ashpd::Error::Portal(PortalError::Cancelled(_)),
        ) => return Err(PlatformError::Cancelled),
        Err(err) => err,
    };

    if is_niri_session() {
        tracing::debug!(error = %portal_error, "screenshot portal failed, using niri screenshot UI");
        capture_with_niri().await
    } else if is_installed("slurp") && is_installed("grim") {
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

fn is_niri_session() -> bool {
    std::env::var_os("NIRI_SOCKET").is_some_and(|socket| !socket.is_empty()) && is_installed("niri")
}

async fn capture_with_niri() -> PlatformResult<Bytes> {
    let dir = tempfile::tempdir().map_err(PlatformError::io("failed to create screenshot dir"))?;
    let shot_path = dir.path().join("screenshot.png");

    let mut stream_cmd = Command::new("niri");
    stream_cmd
        .args(["msg", "--json", "event-stream"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut stream_child = stream_cmd
        .spawn()
        .map_err(PlatformError::io("failed to start niri event-stream"))?;
    let stdout = stream_child
        .stdout
        .take()
        .ok_or_else(|| PlatformError::Screenshot("niri event-stream had no stdout pipe".into()))?;
    let mut lines = BufReader::new(stdout).lines();

    let first = timeout(NIRI_READY_TIMEOUT, lines.next_line())
        .await
        .map_err(|_| PlatformError::Screenshot("timed out waiting for niri event-stream".into()))?
        .map_err(PlatformError::io("failed to read niri event-stream"))?;
    if first.is_none() {
        return Err(PlatformError::Screenshot(
            "niri event-stream closed before starting screenshot".into(),
        ));
    }

    let mut trigger = Command::new("niri");
    trigger.args(["msg", "action", "screenshot", "--path"]);
    trigger.arg(&shot_path);
    let output = command::capture(trigger)
        .await
        .map_err(PlatformError::io("failed to run niri screenshot"))?;
    if !output.status.success() {
        return Err(PlatformError::Screenshot(format!(
            "niri screenshot failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    let captured_path = timeout(
        NIRI_CAPTURE_TIMEOUT,
        wait_for_niri_screenshot(&mut lines, &shot_path),
    )
    .await
    .map_err(|_| PlatformError::Cancelled)??;

    let data = tokio::fs::read(&captured_path)
        .await
        .map_err(PlatformError::io(format!(
            "failed to read {}",
            captured_path.display()
        )))?;
    into_png(data)
}

#[derive(Debug, PartialEq, Eq)]
enum NiriScreenshotEvent {
    Saved(std::path::PathBuf),
    NoFile,
}

async fn wait_for_niri_screenshot(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    expected: &Path,
) -> PlatformResult<std::path::PathBuf> {
    while let Some(line) = lines
        .next_line()
        .await
        .map_err(PlatformError::io("failed to read niri event-stream"))?
    {
        match parse_niri_screenshot_event(&line) {
            Some(NiriScreenshotEvent::Saved(path)) if path == expected => return Ok(path),
            Some(NiriScreenshotEvent::Saved(_)) | None => {}
            Some(NiriScreenshotEvent::NoFile) => return Err(PlatformError::Cancelled),
        }
    }
    Err(PlatformError::Screenshot(
        "niri event-stream ended before a screenshot was captured".into(),
    ))
}

fn parse_niri_screenshot_event(line: &str) -> Option<NiriScreenshotEvent> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let captured = value.get("ScreenshotCaptured")?;
    Some(
        captured
            .get("path")
            .and_then(serde_json::Value::as_str)
            .map_or(NiriScreenshotEvent::NoFile, |path| {
                NiriScreenshotEvent::Saved(std::path::PathBuf::from(path))
            }),
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niri_screenshot_event_parser_extracts_path_or_null() {
        let cases = [
            (
                r#"{"ScreenshotCaptured":{"path":"/tmp/s.png"}}"#,
                Some(NiriScreenshotEvent::Saved(std::path::PathBuf::from(
                    "/tmp/s.png",
                ))),
            ),
            (
                r#"{"ScreenshotCaptured":{"path":null}}"#,
                Some(NiriScreenshotEvent::NoFile),
            ),
            (r#"{"WorkspacesChanged":{"workspaces":[]}}"#, None),
            ("not json", None),
        ];
        for (line, expected) in cases {
            assert_eq!(parse_niri_screenshot_event(line), expected, "{line}");
        }
    }
}
