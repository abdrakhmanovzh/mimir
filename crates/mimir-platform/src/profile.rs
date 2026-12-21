use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tempfile::NamedTempFile;

use crate::error::{PlatformError, PlatformResult};
use crate::http_url::parse_http_url;
use crate::paths::{default_desktop_config_path, expand_home, home_dir};
use crate::server_config::default_server_config_path;

pub const DEFAULT_PROFILE: &str = "local";
pub const DEFAULT_STARTUP_TIMEOUT_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopConfig {
    pub active_profile: String,
    pub profiles: BTreeMap<String, ProfileConfig>,
    #[serde(skip_serializing_if = "DesktopPluginsConfig::is_empty")]
    pub plugins: DesktopPluginsConfig,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopPluginsConfig {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dirs: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<Vec<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub config: BTreeMap<String, Map<String, Value>>,
}

impl DesktopPluginsConfig {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty() && self.enabled.is_none() && self.config.is_empty()
    }
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            active_profile: DEFAULT_PROFILE.to_string(),
            profiles: BTreeMap::from([(
                DEFAULT_PROFILE.to_string(),
                ProfileConfig::LocalManaged(LocalServerConfig::default()),
            )]),
            plugins: DesktopPluginsConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ProfileConfig {
    LocalManaged(LocalServerConfig),
    Remote(RemoteProfileConfig),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LocalServerConfig {
    pub bind: SocketAddr,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_dir: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_bin: Option<PathBuf>,
    pub startup_timeout_ms: u64,
}

impl Default for LocalServerConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from((Ipv4Addr::LOCALHOST, 7420)),
            data_dir: None,
            config_path: None,
            server_bin: None,
            startup_timeout_ms: DEFAULT_STARTUP_TIMEOUT_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteProfileConfig {
    pub base_url: String,
    #[serde(default)]
    pub auth: RemoteAuth,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RemoteAuth {
    #[default]
    None,
    BearerEnv {
        env: String,
    },
    Bearer {
        token: String,
    },
    HeaderEnv {
        name: String,
        env: String,
    },
}

impl fmt::Debug for RemoteAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::BearerEnv { env } => f.debug_struct("BearerEnv").field("env", env).finish(),
            Self::Bearer { .. } => f
                .debug_struct("Bearer")
                .field("token", &"<redacted>")
                .finish(),
            Self::HeaderEnv { name, env } => f
                .debug_struct("HeaderEnv")
                .field("name", name)
                .field("env", env)
                .finish(),
        }
    }
}

impl DesktopConfig {
    pub fn load(explicit: Option<&Path>) -> PlatformResult<Self> {
        let path = explicit.map_or_else(default_desktop_config_path, Path::to_path_buf);
        match fs::read_to_string(&path) {
            Ok(raw) => Self::from_toml_str(&raw),
            Err(err) if explicit.is_none() && err.kind() == io::ErrorKind::NotFound => {
                Ok(Self::default())
            }
            Err(source) => Err(PlatformError::Io {
                context: format!("failed to read {}", path.display()),
                source,
            }),
        }
    }

    pub fn from_toml_str(raw: &str) -> PlatformResult<Self> {
        let mut config: Self =
            toml::from_str(raw).map_err(|err| PlatformError::Config(err.to_string()))?;
        config.validate()?;
        config.expand_paths(home_dir().as_deref());
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> PlatformResult<()> {
        self.validate()?;
        let raw =
            toml::to_string_pretty(self).map_err(|err| PlatformError::Config(err.to_string()))?;
        write_atomically(path, raw.as_bytes()).map_err(PlatformError::io(format!(
            "failed to save {}",
            path.display()
        )))
    }

    pub fn active(&self) -> PlatformResult<(&str, &ProfileConfig)> {
        self.profiles
            .get_key_value(&self.active_profile)
            .map(|(name, profile)| (name.as_str(), profile))
            .ok_or_else(|| {
                PlatformError::Config(format!(
                    "active_profile {:?} is not defined in profiles",
                    self.active_profile
                ))
            })
    }

    fn validate(&self) -> PlatformResult<()> {
        self.active()?;
        self.profiles.iter().try_for_each(|(name, profile)| {
            profile
                .validate()
                .map_err(|reason| PlatformError::Config(format!("profile {name:?}: {reason}")))
        })
    }

    fn expand_paths(&mut self, home: Option<&Path>) {
        for dir in &mut self.plugins.dirs {
            *dir = expand_home(dir, home);
        }
        for profile in self.profiles.values_mut() {
            if let ProfileConfig::LocalManaged(local) = profile {
                for path in [
                    &mut local.data_dir,
                    &mut local.config_path,
                    &mut local.server_bin,
                ]
                .into_iter()
                .flatten()
                {
                    *path = expand_home(path, home);
                }
            }
        }
    }
}

impl ProfileConfig {
    #[must_use]
    pub fn base_url(&self) -> String {
        match self {
            Self::LocalManaged(local) => local.base_url(),
            Self::Remote(remote) => remote.base_url.trim_end_matches('/').to_string(),
        }
    }

    fn validate(&self) -> Result<(), String> {
        match self {
            Self::LocalManaged(local) if local.startup_timeout_ms == 0 => {
                Err("startup_timeout_ms must be greater than zero".into())
            }
            Self::LocalManaged(local) if local.bind.port() == 0 => {
                Err("bind must use a fixed port".into())
            }
            Self::LocalManaged(_) => Ok(()),
            Self::Remote(remote) => {
                parse_http_url(&remote.base_url).map_err(|reason| {
                    format!("invalid base_url {:?}: {reason}", remote.base_url)
                })?;
                remote.auth.validate()
            }
        }
    }
}

impl RemoteAuth {
    fn validate(&self) -> Result<(), String> {
        let filled = |label: &str, value: &str| {
            if value.trim().is_empty() {
                Err(format!("auth {label} must not be empty"))
            } else {
                Ok(())
            }
        };
        match self {
            Self::None => Ok(()),
            Self::Bearer { token } => filled("token", token),
            Self::BearerEnv { env } => filled("env", env),
            Self::HeaderEnv { name, env } => {
                filled("header name", name).and_then(|()| filled("env", env))
            }
        }
    }
}

impl LocalServerConfig {
    #[must_use]
    pub fn base_url(&self) -> String {
        let host = match self.bind.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            ip => ip,
        };
        format!("http://{}", SocketAddr::new(host, self.bind.port()))
    }

    #[must_use]
    pub fn server_config_path(&self) -> PathBuf {
        self.config_path
            .clone()
            .unwrap_or_else(default_server_config_path)
    }

    #[must_use]
    pub const fn startup_timeout(&self) -> Duration {
        Duration::from_millis(self.startup_timeout_ms)
    }
}

pub(crate) fn write_atomically(path: &Path, contents: &[u8]) -> io::Result<()> {
    let target = match fs::canonicalize(path) {
        Ok(resolved) => resolved,
        Err(err) if err.kind() == io::ErrorKind::NotFound => path.to_path_buf(),
        Err(err) => return Err(err),
    };
    let dir = target
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;

    let mut file = NamedTempFile::new_in(dir)?;
    file.write_all(contents)?;
    file.as_file().sync_all()?;
    file.persist(&target)?;
    Ok(())
}
