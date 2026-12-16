use std::process::{Command, Stdio};

use url::Url;

use crate::error::{PlatformError, PlatformResult};

pub fn open_url(url: &str) -> PlatformResult<()> {
    let url = parse_http_url(url).map_err(|reason| {
        PlatformError::Unsupported(format!("refusing to open {url:?}: {reason}"))
    })?;

    let mut command = opener_command();
    command
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);

    let mut child = command
        .spawn()
        .map_err(PlatformError::io("failed to launch the system URL opener"))?;
    let reaper = std::thread::Builder::new().name("mimir-opener".into());
    if let Err(err) = reaper.spawn(move || match child.wait() {
        Ok(status) if !status.success() => {
            tracing::warn!(%status, "system URL opener failed");
        }
        Ok(_) => {}
        Err(err) => tracing::warn!(error = %err, "failed to wait for the system URL opener"),
    }) {
        tracing::warn!(error = %err, "failed to watch the system URL opener");
    }
    Ok(())
}

pub(crate) fn parse_http_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|err| err.to_string())?;
    if matches!(url.scheme(), "http" | "https") {
        Ok(url)
    } else {
        Err(format!(
            "scheme must be http or https, got {:?}",
            url.scheme()
        ))
    }
}

#[cfg(target_os = "macos")]
fn opener_command() -> Command {
    Command::new("open")
}

#[cfg(windows)]
fn opener_command() -> Command {
    let mut command = Command::new("rundll32");
    command.arg("url.dll,FileProtocolHandler");
    command
}

#[cfg(not(any(target_os = "macos", windows)))]
fn opener_command() -> Command {
    Command::new("xdg-open")
}
