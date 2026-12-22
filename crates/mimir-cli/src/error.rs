use std::io;
use std::path::PathBuf;

use mimir_client_sdk::ClientError;
use mimir_platform::PlatformError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MimirError {
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error("profile {name:?} is not defined; available profiles: {available}")]
    UnknownProfile { name: String, available: String },
    #[error("profile {0:?} already exists; edit it instead, or pick another name")]
    DuplicateProfile(String),
    #[error("profile name {0:?} is invalid: it must not be empty or contain spaces")]
    InvalidProfileName(String),
    #[error("{0:?} is the only profile, so it cannot be removed")]
    LastProfile(String),
    #[error("could not reach {url}: {reason}")]
    Unreachable { url: String, reason: String },
    #[error("{url} rejected the credentials: {reason}")]
    Unauthorized { url: String, reason: String },
    #[error("{url} did not answer like a Mimir server: {reason}")]
    UnexpectedAnswer { url: String, reason: String },
    #[error("failed to read the secret from standard input: {0}")]
    SecretInput(#[source] io::Error),
    #[error("failed to read standard input: {0}")]
    Input(#[source] io::Error),
    #[error("the MCP connection failed: {0}")]
    Mcp(#[source] io::Error),
    #[error("environment variable {0} is required by the selected profile but is missing or empty")]
    MissingAuthEnv(String),
    #[error(
        "the local server was not started by Mimir, so restart it yourself to apply the change"
    )]
    UnmanagedServer,
    #[error(
        "the Taxonomy Gardener is not running on this server; enable it with `mimir garden enable`, then restart the server if Mimir does not manage it"
    )]
    GardenerUnavailable,
    #[error("{0}")]
    Rejected(String),
    #[error("failed to write the answer as JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Capture(String),
    #[error("failed to write {}: {source}", path.display())]
    WriteFile {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to remove {}: {source}", path.display())]
    RemoveDir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to write to standard output: {0}")]
    Output(#[source] io::Error),
    #[error("interrupted before the server confirmed it")]
    Interrupted,
    #[error("failed to start the async runtime: {0}")]
    Runtime(#[source] io::Error),
    #[error(
        "mimir-desktop is not installed; install it to use the desktop launcher, or use the CLI (e.g. `mimir item list`, `mimir mcp`)"
    )]
    DesktopMissing,
    #[error("failed to start {}: {source}", path.display())]
    DesktopLaunch {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub type MimirResult<T> = Result<T, MimirError>;
