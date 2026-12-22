use std::io;
use std::process::{Output, Stdio};

use tokio::process::Command;

pub(crate) async fn capture(mut command: Command) -> io::Result<Output> {
    command
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
}
