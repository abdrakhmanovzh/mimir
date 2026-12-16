use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use url::Url;

use crate::error::{PlatformError, PlatformResult};
use crate::paths::default_opened_files_dir;

pub fn open_file(path: &Path) -> PlatformResult<()> {
    let shown = path.display();
    let metadata =
        fs::metadata(path).map_err(PlatformError::io(format!("failed to open {shown}")))?;
    if !metadata.is_file() {
        return Err(PlatformError::Unsupported(format!(
            "refusing to open {shown}: it is not a file"
        )));
    }
    let path = fs::canonicalize(path).map_err(PlatformError::io(format!(
        "failed to resolve {}",
        path.display()
    )))?;
    open::that_detached(&path).map_err(PlatformError::io(format!(
        "no application could open {}",
        path.display()
    )))
}

pub fn opened_files_dir() -> PlatformResult<PathBuf> {
    let dir = default_opened_files_dir();
    create_private_dir(&dir)?;
    Ok(dir)
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> PlatformResult<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};

    let failed = || PlatformError::io(format!("failed to create {}", dir.display()));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(failed())?;
    let metadata = fs::symlink_metadata(dir).map_err(failed())?;
    let is_private = metadata.is_dir()
        && metadata.uid() == rustix::process::geteuid().as_raw()
        && metadata.mode() & 0o777 == 0o700;
    if is_private {
        Ok(())
    } else {
        Err(PlatformError::Unsupported(format!(
            "refusing to use {}: other users can access it",
            dir.display()
        )))
    }
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> PlatformResult<()> {
    fs::create_dir_all(dir).map_err(PlatformError::io(format!(
        "failed to create {}",
        dir.display()
    )))
}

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
