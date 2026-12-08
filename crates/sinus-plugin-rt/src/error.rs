use thiserror::Error;

#[derive(Debug, Error)]
pub enum PluginError {
    #[error("plugin io error: {0}")]
    Io(String),
    #[error("invalid plugin manifest ({plugin}): {message}")]
    Manifest { plugin: String, message: String },
    #[error("plugin not found: {0}")]
    NotFound(String),
    #[error("permission denied for plugin {plugin}: missing {permission}")]
    PermissionDenied { plugin: String, permission: String },
    #[error("plugin {plugin} timed out during {hook}")]
    Timeout { plugin: String, hook: String },
    #[error("plugin {plugin} runtime error: {message}")]
    Runtime { plugin: String, message: String },
    #[error("plugin {plugin} returned invalid output for {hook}: {message}")]
    InvalidOutput {
        plugin: String,
        hook: String,
        message: String,
    },
    #[error("host bridge error: {0}")]
    Host(String),
}

pub type PluginResult<T> = Result<T, PluginError>;
