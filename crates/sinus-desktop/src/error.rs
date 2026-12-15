use std::io;

use sinus_client_sdk::ClientError;
use sinus_platform::PlatformError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DesktopError {
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error("profile {name:?} is not defined; available profiles: {available}")]
    UnknownProfile { name: String, available: String },
    #[error("environment variable {0} is required by the active profile but is missing or empty")]
    MissingAuthEnv(String),
    #[error("{0}")]
    Rejected(String),
    #[error("failed to start the async runtime: {0}")]
    Runtime(#[source] io::Error),
    #[error("failed to open the launcher window: {0}")]
    Window(String),
}

pub type DesktopResult<T> = Result<T, DesktopError>;
