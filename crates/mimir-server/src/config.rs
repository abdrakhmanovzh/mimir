use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value};
use thiserror::Error;

pub const DEFAULT_CONFIG_FILENAME: &str = "mimir.toml";
pub const DEFAULT_MAX_UPLOAD_BYTES: usize = 50 * 1024 * 1024;
const DEFAULT_PIPELINE_PLUGINS: [&str; 1] = ["extractor-web"];

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config {path}: {message}")]
    Read { path: PathBuf, message: String },
    #[error("invalid config {path}: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("invalid config: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    pub server: ServerSection,
    pub storage: StorageSection,
    pub auth: AuthSection,
    pub plugins: PluginsSection,
    pub worker: WorkerSettings,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerSection {
    pub bind: SocketAddr,
    pub data_dir: PathBuf,
    pub max_upload_bytes: usize,
}

impl Default for ServerSection {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 7420)),
            data_dir: default_data_dir(),
            max_upload_bytes: DEFAULT_MAX_UPLOAD_BYTES,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseBackend {
    #[default]
    Sqlite,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobBackend {
    #[default]
    LocalFs,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageSection {
    pub database: DatabaseBackend,
    pub blobs: BlobBackend,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthSection {
    pub plugin: String,
}

impl Default for AuthSection {
    fn default() -> Self {
        Self {
            plugin: "auth-none".to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginsSection {
    pub dirs: Vec<PathBuf>,
    pub enabled: Option<Vec<String>>,
    pub hot_reload: bool,
    pub config: BTreeMap<String, Map<String, Value>>,
}

impl Default for PluginsSection {
    fn default() -> Self {
        Self {
            dirs: vec![
                PathBuf::from("./plugins"),
                PathBuf::from("~/.config/mimir/plugins"),
            ],
            enabled: None,
            hot_reload: false,
            config: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkerSettings {
    pub poll_interval_ms: u64,
    pub base_backoff_ms: u64,
    pub max_attempts: u32,
    pub concurrency: usize,
}

impl Default for WorkerSettings {
    fn default() -> Self {
        Self {
            poll_interval_ms: 1000,
            base_backoff_ms: 2000,
            max_attempts: 3,
            concurrency: 4,
        }
    }
}

impl WorkerSettings {
    #[must_use]
    pub const fn poll_interval(&self) -> Duration {
        Duration::from_millis(self.poll_interval_ms)
    }
}

impl ServerConfig {
    pub fn from_toml_str(raw: &str) -> Result<Self, ConfigError> {
        Self::parse(raw, Path::new("<inline>"))
    }

    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        let raw = std::fs::read_to_string(path).map_err(|e| ConfigError::Read {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?;
        Self::parse(&raw, path)
    }

    pub fn load(explicit: Option<&Path>) -> Result<Self, ConfigError> {
        if let Some(path) = explicit {
            return Self::load_from_path(path);
        }
        let fallback = Path::new(DEFAULT_CONFIG_FILENAME);
        if fallback.is_file() {
            return Self::load_from_path(fallback);
        }
        let mut config = Self::default();
        config.expand_paths(home_dir().as_deref());
        Ok(config)
    }

    fn parse(raw: &str, path: &Path) -> Result<Self, ConfigError> {
        let mut config: Self = toml::from_str(raw).map_err(|e| ConfigError::Parse {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?;
        config.validate()?;
        config.expand_paths(home_dir().as_deref());
        Ok(config)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.auth.plugin.trim().is_empty() {
            return Err(ConfigError::Invalid("auth.plugin must not be empty".into()));
        }
        if self.server.max_upload_bytes == 0 {
            return Err(ConfigError::Invalid(
                "server.max_upload_bytes must be greater than zero".into(),
            ));
        }
        if self.worker.max_attempts == 0 {
            return Err(ConfigError::Invalid(
                "worker.max_attempts must be at least 1".into(),
            ));
        }
        if self.worker.poll_interval_ms == 0 {
            return Err(ConfigError::Invalid(
                "worker.poll_interval_ms must be greater than zero".into(),
            ));
        }
        if self.worker.concurrency == 0 {
            return Err(ConfigError::Invalid(
                "worker.concurrency must be at least 1".into(),
            ));
        }
        Ok(())
    }

    pub fn expand_paths(&mut self, home: Option<&Path>) {
        self.server.data_dir = expand_home(&self.server.data_dir, home);
        self.plugins.dirs = self
            .plugins
            .dirs
            .iter()
            .map(|dir| expand_home(dir, home))
            .collect();
    }

    pub fn set_data_dir(&mut self, dir: &Path) {
        self.server.data_dir = expand_home(dir, home_dir().as_deref());
    }

    #[must_use]
    pub fn effective_enabled_plugins(&self) -> Vec<String> {
        if let Some(enabled) = &self.plugins.enabled {
            return enabled.clone();
        }
        let auth_plugin = self.auth.plugin.as_str();
        std::iter::once(auth_plugin)
            .chain(
                DEFAULT_PIPELINE_PLUGINS
                    .into_iter()
                    .filter(|id| *id != auth_plugin),
            )
            .map(str::to_string)
            .collect()
    }

    #[must_use]
    pub fn database_path(&self) -> PathBuf {
        self.server.data_dir.join("mimir.db")
    }

    #[must_use]
    pub fn blobs_dir(&self) -> PathBuf {
        self.server.data_dir.join("blobs")
    }
}

#[must_use]
pub fn resolve_config_path(
    explicit: Option<&Path>,
    local_exists: bool,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return Some(expand_home(path, home));
    }
    if local_exists {
        return Some(PathBuf::from(DEFAULT_CONFIG_FILENAME));
    }
    home.map(|h| {
        h.join(".config")
            .join("mimir")
            .join(DEFAULT_CONFIG_FILENAME)
    })
}

#[must_use]
pub fn expand_home(path: &Path, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return path.to_path_buf();
    };
    match path.strip_prefix("~") {
        Ok(rest)
            if path
                .to_str()
                .is_some_and(|s| s == "~" || s.starts_with("~/")) =>
        {
            home.join(rest)
        }
        _ => path.to_path_buf(),
    }
}

#[must_use]
pub fn default_data_dir() -> PathBuf {
    data_dir_from(
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        home_dir(),
    )
}

#[must_use]
pub fn data_dir_from(xdg_data_home: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    if let Some(xdg) = xdg_data_home.filter(|p| p.is_absolute()) {
        return xdg.join("mimir");
    }
    home.map_or_else(
        || PathBuf::from(".mimir"),
        |h| h.join(".local").join("share").join("mimir"),
    )
}

#[must_use]
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_toml_yields_local_defaults() {
        let config = ServerConfig::from_toml_str("").unwrap();
        assert_eq!(
            (
                config.server.bind.to_string(),
                config.auth.plugin.as_str(),
                config.server.max_upload_bytes,
                config.effective_enabled_plugins(),
                config.worker,
            ),
            (
                "127.0.0.1:7420".to_string(),
                "auth-none",
                DEFAULT_MAX_UPLOAD_BYTES,
                vec!["auth-none".to_string(), "extractor-web".to_string()],
                WorkerSettings::default(),
            )
        );
    }

    #[test]
    fn parses_full_config_with_plugin_overrides() {
        let config = ServerConfig::from_toml_str(
            r#"
            [server]
            bind = "0.0.0.0:9000"
            data_dir = "/srv/mimir"
            max_upload_bytes = 1024

            [storage]
            database = "sqlite"
            blobs = "local_fs"

            [auth]
            plugin = "auth-token"

            [plugins]
            dirs = ["/opt/plugins"]
            enabled = ["auth-token", "classifier-system1"]
            hot_reload = true

            [plugins.config.classifier-system1]
            model = "jev-latest"

            [worker]
            poll_interval_ms = 250
            base_backoff_ms = 10
            max_attempts = 5
            concurrency = 8
            "#,
        )
        .unwrap();

        assert_eq!(
            (
                config.server.bind.port(),
                config.effective_enabled_plugins(),
                config.server.data_dir,
                config.auth.plugin,
                config.plugins.config["classifier-system1"]["model"].clone(),
                config.worker.max_attempts,
                config.worker.concurrency,
            ),
            (
                9000,
                vec!["auth-token".to_string(), "classifier-system1".to_string()],
                PathBuf::from("/srv/mimir"),
                "auth-token".to_string(),
                Value::String("jev-latest".into()),
                5,
                8,
            )
        );
    }

    #[test]
    fn rejects_unsupported_storage_backend() {
        let err = ServerConfig::from_toml_str("[storage]\ndatabase = \"postgres\"\n").unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }));
    }

    #[test]
    fn rejects_unknown_keys() {
        let err = ServerConfig::from_toml_str("[server]\nport = 1\n").unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }));
    }

    #[test]
    fn rejects_zero_max_attempts_and_concurrency() {
        for raw in [
            "[worker]\nmax_attempts = 0\n",
            "[worker]\nconcurrency = 0\n",
        ] {
            let err = ServerConfig::from_toml_str(raw).unwrap_err();
            assert!(matches!(err, ConfigError::Invalid(_)), "{raw}");
        }
    }

    #[test]
    fn expands_tilde_prefixed_paths_only() {
        let home = Path::new("/home/user");
        assert_eq!(
            (
                expand_home(Path::new("~/.config/mimir"), Some(home)),
                expand_home(Path::new("~"), Some(home)),
                expand_home(Path::new("~other/x"), Some(home)),
                expand_home(Path::new("./plugins"), Some(home)),
                expand_home(Path::new("~/x"), None),
            ),
            (
                PathBuf::from("/home/user/.config/mimir"),
                PathBuf::from("/home/user"),
                PathBuf::from("~other/x"),
                PathBuf::from("./plugins"),
                PathBuf::from("~/x"),
            )
        );
    }

    #[test]
    fn data_dir_prefers_absolute_xdg_data_home() {
        assert_eq!(
            (
                data_dir_from(Some("/xdg".into()), Some("/home/u".into())),
                data_dir_from(Some("relative".into()), Some("/home/u".into())),
                data_dir_from(None, Some("/home/u".into())),
            ),
            (
                PathBuf::from("/xdg/mimir"),
                PathBuf::from("/home/u/.local/share/mimir"),
                PathBuf::from("/home/u/.local/share/mimir"),
            )
        );
    }
}
