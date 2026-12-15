use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use tokio::net::{UnixListener, UnixStream};
use tokio::time::timeout;

use super::already_running;
use crate::error::{PlatformError, PlatformResult};

const PROBE_TIMEOUT: Duration = Duration::from_millis(250);

pub(super) type Listener = UnixListener;
pub(super) type Stream = UnixStream;

pub(super) fn create_private_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

pub(super) async fn connect(path: &Path) -> io::Result<Stream> {
    UnixStream::connect(path).await
}

pub(super) async fn listen(path: &Path) -> io::Result<Listener> {
    let listener = UnixListener::bind(path)?;
    tokio::fs::set_permissions(path, Permissions::from_mode(0o600)).await?;
    Ok(listener)
}

pub(super) async fn clear_stale(path: &Path) -> PlatformResult<()> {
    let Ok(probe) = timeout(PROBE_TIMEOUT, connect(path)).await else {
        return Err(already_running());
    };
    match probe {
        Ok(_) => Err(already_running()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => remove_stale_socket(path),
        Err(source) => Err(PlatformError::Io {
            context: format!("failed to probe {}", path.display()),
            source,
        }),
    }
}

fn remove_stale_socket(path: &Path) -> PlatformResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(PlatformError::io(format!(
        "failed to inspect {}",
        path.display()
    )))?;
    if !metadata.file_type().is_socket() {
        return Err(PlatformError::Ipc(format!(
            "{} exists and is not a socket",
            path.display()
        )));
    }
    fs::remove_file(path).map_err(PlatformError::io(format!(
        "failed to remove stale socket {}",
        path.display()
    )))
}
