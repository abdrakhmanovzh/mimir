use std::io;
use std::process::{ExitStatus, Output, Stdio};

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub(crate) async fn capture(mut command: Command) -> io::Result<Output> {
    command
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
}

pub(crate) async fn feed(mut command: Command, input: &[u8]) -> io::Result<ExitStatus> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let written = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(input).await,
        None => Err(io::ErrorKind::BrokenPipe.into()),
    };
    let status = child.wait().await?;
    if status.success() {
        written?;
    }
    Ok(status)
}
