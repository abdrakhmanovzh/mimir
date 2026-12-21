use std::io::Write;
use std::path::{Path, PathBuf};

use mimir_core::new_id;
use serde_json::{Map, Value};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PluginSettingsError {
    #[error("config value cannot be stored in mimir.toml: {0}")]
    InvalidValue(String),
    #[error("failed to update {path}: {message}")]
    File { path: PathBuf, message: String },
}

pub fn render_plugin_settings(
    existing: Option<&str>,
    enabled: &[String],
    plugin_id: &str,
    overrides: &Map<String, Value>,
) -> Result<String, PluginSettingsError> {
    let invalid_file = |message: String| PluginSettingsError::File {
        path: PathBuf::new(),
        message,
    };
    let mut root: toml::Table = match existing {
        Some(raw) => raw
            .parse()
            .map_err(|e: toml::de::Error| invalid_file(e.to_string()))?,
        None => toml::Table::new(),
    };

    let plugins = section(&mut root, "plugins").map_err(invalid_file)?;
    plugins.insert(
        "enabled".to_string(),
        toml::Value::Array(enabled.iter().cloned().map(toml::Value::String).collect()),
    );

    let configs = section(plugins, "config").map_err(invalid_file)?;
    if overrides.is_empty() {
        configs.remove(plugin_id);
    } else {
        let value = toml::Value::try_from(Value::Object(overrides.clone()))
            .map_err(|e| PluginSettingsError::InvalidValue(e.to_string()))?;
        configs.insert(plugin_id.to_string(), value);
    }
    if configs.is_empty() {
        plugins.remove("config");
    }

    toml::to_string(&root).map_err(|e| PluginSettingsError::InvalidValue(e.to_string()))
}

fn section<'a>(table: &'a mut toml::Table, key: &str) -> Result<&'a mut toml::Table, String> {
    match table
        .entry(key.to_string())
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
    {
        toml::Value::Table(inner) => Ok(inner),
        _ => Err(format!("`{key}` must be a table")),
    }
}

pub fn persist_plugin_settings(
    path: &Path,
    enabled: &[String],
    plugin_id: &str,
    overrides: &Map<String, Value>,
) -> Result<(), PluginSettingsError> {
    let file_error = |message: String| PluginSettingsError::File {
        path: path.to_path_buf(),
        message,
    };
    let existing = match std::fs::read_to_string(path) {
        Ok(raw) => Some(raw),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(file_error(err.to_string())),
    };
    let rendered = render_plugin_settings(existing.as_deref(), enabled, plugin_id, overrides)
        .map_err(|err| match err {
            PluginSettingsError::File { message, .. } => file_error(message),
            invalid @ PluginSettingsError::InvalidValue(_) => invalid,
        })?;
    write_atomically(path, rendered.as_bytes()).map_err(|e| file_error(e.to_string()))
}

fn write_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .map_or_else(|| "mimir.toml".into(), |name| name.to_string_lossy());
    let temp = parent.join(format!(".{file_name}.{}.tmp", new_id()));

    let written = write_private(&temp, contents).and_then(|()| std::fs::rename(&temp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}
