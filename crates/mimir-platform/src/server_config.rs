use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::error::{PlatformError, PlatformResult};
use crate::http_url::parse_http_url;
use crate::paths::default_config_dir;
use crate::profile::write_atomically;

pub const DEFAULT_AI_PROTOCOL: &str = "systemone";
pub const DEFAULT_AI_BASE_URL: &str = "https://api.typesafe.ai/v1";
pub const DEFAULT_AI_MODEL: &str = "jev-latest";
pub const DEFAULT_AI_TAGS: &[&str] = &[
    "rust", "ai", "web", "linux", "docs", "tutorial", "tool", "idea", "quote", "bug", "receipt",
    "todo", "design", "reading", "security", "database", "cli", "api", "ui", "video",
];
pub const DEFAULT_AI_TAG_THRESHOLD: f64 = 0.80;
pub const DEFAULT_GARDENER_BASE_URL: &str =
    "https://generativelanguage.googleapis.com/v1beta/openai";
pub const DEFAULT_GARDENER_MODEL: &str = "gemini-2.5-flash";
pub const DEFAULT_GARDENER_MAX_ITEMS: u32 = 40;

const SERVER_CONFIG_FILENAME: &str = "mimir.toml";
const CLASSIFIER_PLUGIN: &str = "classifier-system1";
const GARDENER_PLUGIN: &str = "taxonomy-gardener";
const EXTRACTOR_PLUGIN: &str = "extractor-web";
const DEFAULT_AUTH_PLUGIN: &str = "auth-none";
pub const MAX_GARDENER_ITEMS: u32 = 100;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagDescription {
    pub true_description: String,
    pub false_description: String,
}

#[derive(Clone, PartialEq)]
pub struct AiClassifierSettings {
    pub enabled: bool,
    pub protocol: String,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub api_key_env: Option<String>,
    pub tags: Vec<String>,
    pub tag_threshold: f64,
    pub tag_descriptions: BTreeMap<String, TagDescription>,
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
            tags: normalize_labels(DEFAULT_AI_TAGS),
            tag_threshold: DEFAULT_AI_TAG_THRESHOLD,
            tag_descriptions: BTreeMap::new(),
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
            .field("tags", &self.tags)
            .field("tag_threshold", &self.tag_threshold)
            .field("tag_descriptions", &self.tag_descriptions)
            .finish()
    }
}

impl AiClassifierSettings {
    fn validate(&self) -> Result<(), String> {
        validate_endpoint("ai", &self.base_url, &self.model)?;
        if self.protocol.trim().is_empty() {
            return Err("ai protocol must not be empty".to_string());
        }
        if !is_probability(self.tag_threshold) {
            return Err(format!(
                "ai tag_threshold must be a number from 0 to 1, got {}",
                self.tag_threshold
            ));
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct GardenerSettings {
    pub enabled: bool,
    pub llm_plugin: Option<String>,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub api_key_env: Option<String>,
    pub max_items: u32,
}

impl Default for GardenerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            llm_plugin: None,
            base_url: DEFAULT_GARDENER_BASE_URL.to_string(),
            model: DEFAULT_GARDENER_MODEL.to_string(),
            api_key: None,
            api_key_env: None,
            max_items: DEFAULT_GARDENER_MAX_ITEMS,
        }
    }
}

impl fmt::Debug for GardenerSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GardenerSettings")
            .field("enabled", &self.enabled)
            .field("llm_plugin", &self.llm_plugin)
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("api_key_env", &self.api_key_env)
            .field("max_items", &self.max_items)
            .finish()
    }
}

impl GardenerSettings {
    fn validate(&self) -> Result<(), String> {
        if self.llm_plugin.is_none() {
            validate_endpoint("gardener", &self.base_url, &self.model)?;
        }
        if !(1..=MAX_GARDENER_ITEMS).contains(&self.max_items) {
            return Err(format!(
                "gardener max_items must be from 1 to {MAX_GARDENER_ITEMS}, got {}",
                self.max_items
            ));
        }
        Ok(())
    }
}

fn validate_endpoint(owner: &str, base_url: &str, model: &str) -> Result<(), String> {
    parse_http_url(base_url)
        .map_err(|reason| format!("invalid {owner} base_url {base_url:?}: {reason}"))?;
    if model.trim().is_empty() {
        return Err(format!("{owner} model must not be empty"));
    }
    Ok(())
}

#[must_use]
pub fn normalize_labels(labels: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
    let mut seen = HashSet::new();
    labels
        .into_iter()
        .map(|label| label.as_ref().trim().to_lowercase())
        .filter(|label| !label.is_empty() && seen.insert(label.clone()))
        .collect()
}

#[must_use]
pub fn default_server_config_path() -> PathBuf {
    default_config_dir().join(SERVER_CONFIG_FILENAME)
}

#[must_use]
pub fn server_restart_fingerprint(path: &Path) -> Option<u64> {
    let raw = fs::read_to_string(path).ok()?;
    let mut hasher = DefaultHasher::new();
    match raw.parse::<Table>() {
        Ok(mut table) => {
            if let Some(Value::Table(plugins)) = table.get_mut("plugins") {
                plugins.remove("enabled");
                plugins.remove("config");
                if plugins.is_empty() {
                    table.remove("plugins");
                }
            }
            table.to_string().hash(&mut hasher);
        }
        Err(_) => raw.hash(&mut hasher),
    }
    Some(hasher.finish())
}

pub fn load_ai_settings(path: &Path) -> PlatformResult<AiClassifierSettings> {
    let table = read_table(path)?;
    let plugin = PluginSection::new(&table, CLASSIFIER_PLUGIN);
    let invalid = |message: String| invalid_config(path, message);
    let labels = |name: &str, default: Vec<String>| {
        plugin
            .value(name)
            .map_or(Ok(default), |value| read_labels(name, value))
            .map_err(invalid)
    };

    let defaults = AiClassifierSettings::default();
    Ok(AiClassifierSettings {
        enabled: plugin.enabled,
        protocol: plugin.text("protocol").unwrap_or(defaults.protocol),
        base_url: plugin.text("base_url").unwrap_or(defaults.base_url),
        model: plugin.text("model").unwrap_or(defaults.model),
        api_key: plugin.text("api_key"),
        api_key_env: plugin.text("api_key_env"),
        tags: labels("tags", defaults.tags)?,
        tag_threshold: plugin
            .value("tag_threshold")
            .map_or(Ok(defaults.tag_threshold), read_tag_threshold)
            .map_err(invalid)?,
        tag_descriptions: plugin
            .value("tag_descriptions")
            .map_or_else(|| Ok(BTreeMap::new()), read_tag_descriptions)
            .map_err(invalid)?,
    })
}

pub fn save_ai_settings(path: &Path, settings: &AiClassifierSettings) -> PlatformResult<()> {
    let settings = AiClassifierSettings {
        tags: normalize_labels(&settings.tags),
        tag_descriptions: normalize_descriptions(&settings.tag_descriptions),
        ..settings.clone()
    };
    settings
        .validate()
        .map_err(|message| invalid_config(path, message))?;
    edit_table(path, |table| apply_ai(table, &settings))
}

pub fn load_gardener_settings(path: &Path) -> PlatformResult<GardenerSettings> {
    let table = read_table(path)?;
    let plugin = PluginSection::new(&table, GARDENER_PLUGIN);
    let defaults = GardenerSettings::default();
    Ok(GardenerSettings {
        enabled: plugin.enabled,
        llm_plugin: plugin.text("llm_plugin"),
        base_url: plugin.text("base_url").unwrap_or(defaults.base_url),
        model: plugin.text("model").unwrap_or(defaults.model),
        api_key: plugin.text("api_key"),
        api_key_env: plugin.text("api_key_env"),
        max_items: plugin
            .value("max_items")
            .map_or(Ok(defaults.max_items), read_max_items)
            .map_err(|message| invalid_config(path, message))?,
    })
}

pub fn save_gardener_settings(path: &Path, settings: &GardenerSettings) -> PlatformResult<()> {
    let settings = GardenerSettings {
        llm_plugin: settings
            .llm_plugin
            .clone()
            .filter(|plugin| !plugin.trim().is_empty()),
        ..settings.clone()
    };
    settings
        .validate()
        .map_err(|message| invalid_config(path, message))?;
    edit_table(path, |table| {
        set_enabled(table, GARDENER_PLUGIN, settings.enabled)?;
        let config = plugin_config(table, GARDENER_PLUGIN)?;
        write_texts(
            config,
            [
                ("llm_plugin", settings.llm_plugin.as_deref()),
                ("base_url", Some(settings.base_url.as_str())),
                ("model", Some(settings.model.as_str())),
                ("api_key", settings.api_key.as_deref()),
                ("api_key_env", settings.api_key_env.as_deref()),
            ],
        );
        config.insert("max_items".into(), i64::from(settings.max_items).into());
        Ok(())
    })
}

struct PluginSection<'a> {
    enabled: bool,
    config: Option<&'a Value>,
}

impl<'a> PluginSection<'a> {
    fn new(table: &'a Table, plugin: &str) -> Self {
        let plugins = table.get("plugins");
        Self {
            enabled: plugins
                .and_then(|plugins| plugins.get("enabled"))
                .and_then(Value::as_array)
                .is_some_and(|enabled| lists(enabled, plugin)),
            config: plugins
                .and_then(|plugins| plugins.get("config"))
                .and_then(|config| config.get(plugin)),
        }
    }

    fn value(&self, name: &str) -> Option<&'a Value> {
        self.config.and_then(|config| config.get(name))
    }

    fn text(&self, name: &str) -> Option<String> {
        self.value(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    }
}

fn invalid_config(path: &Path, message: String) -> PlatformError {
    PlatformError::ServerConfig {
        path: path.to_path_buf(),
        message,
    }
}

fn read_labels(name: &str, value: &Value) -> Result<Vec<String>, String> {
    value
        .as_array()
        .and_then(|labels| labels.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
        .map(normalize_labels)
        .ok_or_else(|| format!("{CLASSIFIER_PLUGIN} {name} must be an array of strings"))
}

fn read_tag_threshold(value: &Value) -> Result<f64, String> {
    let threshold = match value {
        Value::Float(threshold) => Some(*threshold),
        Value::Integer(threshold) => i32::try_from(*threshold).ok().map(f64::from),
        _ => None,
    };
    threshold
        .filter(|threshold| is_probability(*threshold))
        .ok_or_else(|| format!("{CLASSIFIER_PLUGIN} tag_threshold must be a number from 0 to 1"))
}

fn read_tag_descriptions(value: &Value) -> Result<BTreeMap<String, TagDescription>, String> {
    let described = value
        .as_table()
        .ok_or_else(|| format!("{CLASSIFIER_PLUGIN} tag_descriptions must be a table"))?
        .iter()
        .map(|(tag, entry)| {
            let description = read_tag_description(entry).ok_or_else(|| {
                format!(
                    "{CLASSIFIER_PLUGIN} tag_descriptions.{tag} must be a table with the strings \
                     true_description and false_description"
                )
            })?;
            Ok((tag.clone(), description))
        })
        .collect::<Result<_, String>>()?;
    Ok(normalize_descriptions(&described))
}

fn read_tag_description(value: &Value) -> Option<TagDescription> {
    let entry = value.as_table()?;
    let text = |name: &str| {
        entry
            .get(name)
            .map_or(Some(""), Value::as_str)
            .map(str::to_string)
    };
    Some(TagDescription {
        true_description: text("true_description")?,
        false_description: text("false_description")?,
    })
}

fn normalize_descriptions(
    descriptions: &BTreeMap<String, TagDescription>,
) -> BTreeMap<String, TagDescription> {
    descriptions
        .iter()
        .map(|(tag, description)| {
            (
                tag.trim().to_lowercase(),
                TagDescription {
                    true_description: description.true_description.trim().to_string(),
                    false_description: description.false_description.trim().to_string(),
                },
            )
        })
        .filter(|(tag, description)| !tag.is_empty() && *description != TagDescription::default())
        .collect()
}

fn read_max_items(value: &Value) -> Result<u32, String> {
    value
        .as_integer()
        .and_then(|count| u32::try_from(count).ok())
        .filter(|count| (1..=MAX_GARDENER_ITEMS).contains(count))
        .ok_or_else(|| {
            format!(
                "{GARDENER_PLUGIN} max_items must be a whole number from 1 to {MAX_GARDENER_ITEMS}"
            )
        })
}

fn is_probability(value: f64) -> bool {
    (0.0..=1.0).contains(&value)
}

fn read_table(path: &Path) -> PlatformResult<Table> {
    match fs::read_to_string(path) {
        Ok(raw) => raw
            .parse()
            .map_err(|err: toml::de::Error| invalid_config(path, err.message().to_string())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Table::new()),
        Err(source) => Err(PlatformError::Io {
            context: format!("failed to read {}", path.display()),
            source,
        }),
    }
}

fn edit_table(
    path: &Path,
    edit: impl FnOnce(&mut Table) -> Result<(), String>,
) -> PlatformResult<()> {
    let invalid = |message: String| invalid_config(path, message);
    let mut table = read_table(path)?;
    edit(&mut table).map_err(invalid)?;
    let raw = toml::to_string_pretty(&table).map_err(|err| invalid(err.to_string()))?;
    write_atomically(path, raw.as_bytes()).map_err(PlatformError::io(format!(
        "failed to save {}",
        path.display()
    )))
}

fn apply_ai(table: &mut Table, settings: &AiClassifierSettings) -> Result<(), String> {
    set_enabled(table, CLASSIFIER_PLUGIN, settings.enabled)?;
    let config = plugin_config(table, CLASSIFIER_PLUGIN)?;
    write_texts(
        config,
        [
            ("protocol", Some(settings.protocol.as_str())),
            ("base_url", Some(settings.base_url.as_str())),
            ("model", Some(settings.model.as_str())),
            ("api_key", settings.api_key.as_deref()),
            ("api_key_env", settings.api_key_env.as_deref()),
        ],
    );
    config.remove("categories");
    config.insert("tags".into(), settings.tags.clone().into());
    config.insert("tag_threshold".into(), settings.tag_threshold.into());
    if settings.tag_descriptions.is_empty() {
        config.remove("tag_descriptions");
    } else {
        let descriptions = settings
            .tag_descriptions
            .iter()
            .map(|(tag, description)| (tag.clone(), description_table(description).into()))
            .collect::<Table>();
        config.insert("tag_descriptions".into(), descriptions.into());
    }
    Ok(())
}

fn description_table(description: &TagDescription) -> Table {
    [
        ("true_description", &description.true_description),
        ("false_description", &description.false_description),
    ]
    .into_iter()
    .filter(|(_, text)| !text.is_empty())
    .map(|(name, text)| (name.to_string(), text.clone().into()))
    .collect()
}

fn set_enabled(table: &mut Table, plugin: &str, enable: bool) -> Result<(), String> {
    let auth_plugin = table
        .get("auth")
        .and_then(|auth| auth.get("plugin"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_AUTH_PLUGIN)
        .to_string();
    let plugins = subtable(table, "plugins")?;

    if enable {
        let enabled = plugins
            .entry("enabled")
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or("plugins.enabled must be an array")?;
        for required in [&auth_plugin, EXTRACTOR_PLUGIN, plugin] {
            if !lists(enabled, required) {
                enabled.push(required.into());
            }
        }
    } else if let Some(enabled) = plugins.get_mut("enabled").and_then(Value::as_array_mut) {
        enabled.retain(|listed| listed.as_str() != Some(plugin));
    }
    Ok(())
}

fn plugin_config<'a>(table: &'a mut Table, plugin: &str) -> Result<&'a mut Table, String> {
    subtable(subtable(subtable(table, "plugins")?, "config")?, plugin)
}

fn write_texts<'a>(
    config: &mut Table,
    settings: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) {
    for (name, value) in settings {
        match value {
            Some(value) => config.insert(name.into(), value.trim().into()),
            None => config.remove(name),
        };
    }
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
