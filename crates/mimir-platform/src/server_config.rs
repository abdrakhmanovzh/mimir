use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::error::{PlatformError, PlatformResult};
use crate::opener::parse_http_url;
use crate::paths::default_config_dir;
use crate::profile::write_atomically;

pub const DEFAULT_AI_PROTOCOL: &str = "systemone";
pub const DEFAULT_AI_BASE_URL: &str = "https://api.typesafe.ai/v1";
pub const DEFAULT_AI_MODEL: &str = "jev-latest";

const SERVER_CONFIG_FILENAME: &str = "mimir.toml";
const CLASSIFIER_PLUGIN: &str = "classifier-system1";
const EXTRACTOR_PLUGIN: &str = "extractor-web";
const DEFAULT_AUTH_PLUGIN: &str = "auth-none";

#[derive(Clone, PartialEq, Eq)]
pub struct AiClassifierSettings {
    pub enabled: bool,
    pub protocol: String,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub api_key_env: Option<String>,
}

impl Default for AiClassifierSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            protocol: DEFAULT_AI_PROTOCOL.to_string(),
            base_url: DEFAULT_AI_BASE_URL.to_string(),
            model: DEFAULT_AI_MODEL.to_string(),
            api_key: None,
            api_key_env: None,
        }
    }
}

impl fmt::Debug for AiClassifierSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiClassifierSettings")
            .field("enabled", &self.enabled)
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("api_key_env", &self.api_key_env)
            .finish()
    }
}

impl AiClassifierSettings {
    fn validate(&self) -> Result<(), String> {
        parse_http_url(&self.base_url)
            .map_err(|reason| format!("invalid ai base_url {:?}: {reason}", self.base_url))?;
        for (name, value) in [("protocol", &self.protocol), ("model", &self.model)] {
            if value.trim().is_empty() {
                return Err(format!("ai {name} must not be empty"));
            }
        }
        Ok(())
    }
}

#[must_use]
pub fn default_server_config_path() -> PathBuf {
    default_config_dir().join(SERVER_CONFIG_FILENAME)
}

pub fn load_ai_settings(path: &Path) -> PlatformResult<AiClassifierSettings> {
    let table = read_table(path)?;
    let plugins = table.get("plugins");
    let config = plugins
        .and_then(|plugins| plugins.get("config"))
        .and_then(|config| config.get(CLASSIFIER_PLUGIN));
    let setting = |name: &str| {
        config
            .and_then(|config| config.get(name))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let enabled = plugins
        .and_then(|plugins| plugins.get("enabled"))
        .and_then(Value::as_array)
        .is_some_and(|enabled| lists(enabled, CLASSIFIER_PLUGIN));

    let defaults = AiClassifierSettings::default();
    Ok(AiClassifierSettings {
        enabled,
        protocol: setting("protocol").unwrap_or(defaults.protocol),
        base_url: setting("base_url").unwrap_or(defaults.base_url),
        model: setting("model").unwrap_or(defaults.model),
        api_key: setting("api_key"),
        api_key_env: setting("api_key_env"),
    })
}

pub fn save_ai_settings(path: &Path, settings: &AiClassifierSettings) -> PlatformResult<()> {
    let invalid = |message: String| PlatformError::ServerConfig {
        path: path.to_path_buf(),
        message,
    };
    settings.validate().map_err(invalid)?;

    let mut table = read_table(path)?;
    apply(&mut table, settings).map_err(invalid)?;
    let raw = toml::to_string_pretty(&table).map_err(|err| invalid(err.to_string()))?;
    write_atomically(path, raw.as_bytes()).map_err(PlatformError::io(format!(
        "failed to save {}",
        path.display()
    )))
}

fn read_table(path: &Path) -> PlatformResult<Table> {
    match fs::read_to_string(path) {
        Ok(raw) => raw
            .parse()
            .map_err(|err: toml::de::Error| PlatformError::ServerConfig {
                path: path.to_path_buf(),
                message: err.message().to_string(),
            }),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Table::new()),
        Err(source) => Err(PlatformError::Io {
            context: format!("failed to read {}", path.display()),
            source,
        }),
    }
}

fn apply(table: &mut Table, settings: &AiClassifierSettings) -> Result<(), String> {
    let auth_plugin = table
        .get("auth")
        .and_then(|auth| auth.get("plugin"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_AUTH_PLUGIN)
        .to_string();
    let plugins = subtable(table, "plugins")?;

    if settings.enabled {
        let enabled = plugins
            .entry("enabled")
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or("plugins.enabled must be an array")?;
        for plugin in [&auth_plugin, EXTRACTOR_PLUGIN, CLASSIFIER_PLUGIN] {
            if !lists(enabled, plugin) {
                enabled.push(plugin.into());
            }
        }
    } else if let Some(enabled) = plugins.get_mut("enabled").and_then(Value::as_array_mut) {
        enabled.retain(|plugin| plugin.as_str() != Some(CLASSIFIER_PLUGIN));
    }

    let config = subtable(subtable(plugins, "config")?, CLASSIFIER_PLUGIN)?;
    for (name, value) in [
        ("protocol", Some(settings.protocol.as_str())),
        ("base_url", Some(settings.base_url.as_str())),
        ("model", Some(settings.model.as_str())),
        ("api_key", settings.api_key.as_deref()),
        ("api_key_env", settings.api_key_env.as_deref()),
    ] {
        match value {
            Some(value) => config.insert(name.into(), value.trim().into()),
            None => config.remove(name),
        };
    }
    Ok(())
}

fn subtable<'a>(table: &'a mut Table, name: &str) -> Result<&'a mut Table, String> {
    table
        .entry(name)
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| format!("{name} must be a table"))
}

fn lists(plugins: &[Value], plugin: &str) -> bool {
    plugins.iter().any(|listed| listed.as_str() == Some(plugin))
}
