use std::future::{Ready, ready};

use tokio::process::Command;

use super::ClipboardContent;
use crate::command;
use crate::error::{PlatformError, PlatformResult};

pub(super) async fn read() -> PlatformResult<Option<ClipboardContent>> {
    let output = command::capture(utf8_command("pbpaste"))
        .await
        .map_err(PlatformError::io("failed to run pbpaste"))?;
    if !output.status.success() {
        return Err(PlatformError::Clipboard(format!(
            "pbpaste failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok((!text.is_empty()).then_some(ClipboardContent::Text(text)))
}

pub(super) async fn write_text(text: &str) -> PlatformResult<()> {
    let status = command::feed(utf8_command("pbcopy"), text.as_bytes())
        .await
        .map_err(PlatformError::io("failed to run pbcopy"))?;
    if status.success() {
        Ok(())
    } else {
        Err(PlatformError::Clipboard(format!("pbcopy failed: {status}")))
    }
}

pub(super) fn write_png(_png: &[u8]) -> Ready<PlatformResult<()>> {
    ready(Err(PlatformError::Unsupported(
        "writing images to the clipboard is not available on macOS yet".into(),
    )))
}

fn utf8_command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.env("LC_CTYPE", "UTF-8");
    command
}
