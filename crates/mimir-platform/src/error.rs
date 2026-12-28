use std::io;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
    #[error("invalid desktop config: {0}")]
    Config(String),
    #[error("invalid server config {}: {message}", path.display())]
    ServerConfig { path: PathBuf, message: String },
    #[error("ipc error: {0}")]
    Ipc(String),
    #[error("no running mimir instance at {}", path.display())]
    NotRunning { path: PathBuf },
    #[error("clipboard error: {0}")]
    Clipboard(String),
    #[error("screenshot error: {0}")]
    Screenshot(String),
    #[error("system tray error: {0}")]
    Tray(String),
    #[error("notification error: {0}")]
    Notification(String),
    #[error("cancelled by user")]
    Cancelled,
    #[error("failed to start mimir-server: {0}")]
    ServerStartup(String),
    #[error("update failed: {0}")]
    Update(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
}

impl PlatformError {
    pub(crate) fn io(context: impl Into<String>) -> impl FnOnce(io::Error) -> Self {
        let context = context.into();
        move |source| Self::Io { context, source }
    }
}

pub type PlatformResult<T> = Result<T, PlatformError>;
