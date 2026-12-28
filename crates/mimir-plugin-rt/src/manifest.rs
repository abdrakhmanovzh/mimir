use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

use mimir_protocol::{PluginConfigFieldSpec, PluginConfigFieldType, PluginInfo};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{PluginError, PluginResult};

pub const MANIFEST_FILENAME: &str = "mimir-plugin.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginTarget {
    Server,
    Client,
    Both,
}

impl PluginTarget {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Client => "client",
            Self::Both => "both",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Permission {
    #[serde(rename = "auth.provide")]
    AuthProvide,
    #[serde(rename = "env.read")]
    EnvRead,
    #[serde(rename = "items.read")]
    ItemsRead,
    #[serde(rename = "items.write")]
    ItemsWrite,
    #[serde(rename = "items.enrich")]
    ItemsEnrich,
    #[serde(rename = "blobs.read")]
    BlobsRead,
    #[serde(rename = "blobs.write")]
    BlobsWrite,
    #[serde(rename = "network")]
    Network,
    #[serde(rename = "network.local")]
    NetworkLocal,
    #[serde(rename = "kv")]
    Kv,
    #[serde(rename = "plugins.call")]
    PluginsCall,
    #[serde(rename = "ui.commands")]
    UiCommands,
    #[serde(rename = "ui.preview")]
    UiPreview,
}

impl Permission {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuthProvide => "auth.provide",
            Self::EnvRead => "env.read",
            Self::ItemsRead => "items.read",
            Self::ItemsWrite => "items.write",
            Self::ItemsEnrich => "items.enrich",
            Self::BlobsRead => "blobs.read",
            Self::BlobsWrite => "blobs.write",
            Self::Network => "network",
            Self::NetworkLocal => "network.local",
            Self::Kv => "kv",
            Self::PluginsCall => "plugins.call",
            Self::UiCommands => "ui.commands",
            Self::UiPreview => "ui.preview",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HookName {
    #[serde(rename = "auth.resolve")]
    AuthResolve,
    #[serde(rename = "item.ingest.before")]
    ItemIngestBefore,
    #[serde(rename = "item.extract")]
    ItemExtract,
    #[serde(rename = "item.classify")]
    ItemClassify,
    #[serde(rename = "item.post")]
    ItemPost,
    #[serde(rename = "item.updated")]
    ItemUpdated,
    #[serde(rename = "item.deleted")]
    ItemDeleted,
    #[serde(rename = "plugin.action")]
    PluginAction,
    #[serde(rename = "ui.commands")]
    UiCommands,
    #[serde(rename = "ui.preview")]
    UiPreview,
}

impl HookName {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuthResolve => "auth.resolve",
            Self::ItemIngestBefore => "item.ingest.before",
            Self::ItemExtract => "item.extract",
            Self::ItemClassify => "item.classify",
            Self::ItemPost => "item.post",
            Self::ItemUpdated => "item.updated",
            Self::ItemDeleted => "item.deleted",
            Self::PluginAction => "plugin.action",
            Self::UiCommands => "ui.commands",
            Self::UiPreview => "ui.preview",
        }
    }
}

pub type ConfigFieldType = PluginConfigFieldType;
pub type ConfigFieldSpec = PluginConfigFieldSpec;

const SECRET_KEY_MARKERS: [&str; 4] = ["secret", "password", "token", "api_key"];

#[must_use]
pub fn is_secret_config_key(name: &str, spec: &ConfigFieldSpec) -> bool {
    if spec.secret {
        return true;
    }
    let lowered = name.to_ascii_lowercase();
    !lowered.ends_with("_env")
        && SECRET_KEY_MARKERS
            .iter()
            .any(|marker| lowered.contains(marker))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub target: PluginTarget,
    #[serde(default = "default_entry")]
    pub entry: String,
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default)]
    pub hooks: Vec<HookName>,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    #[serde(default)]
    pub config_schema: BTreeMap<String, ConfigFieldSpec>,
}

fn default_entry() -> String {
    "init.luau".to_string()
}

const fn default_priority() -> i32 {
    100
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedPlugin {
    pub manifest_json: Cow<'static, str>,
    pub source: Cow<'static, str>,
}

impl EmbeddedPlugin {
    #[must_use]
    pub fn new(
        manifest_json: impl Into<Cow<'static, str>>,
        source: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            manifest_json: manifest_json.into(),
            source: source.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginSource {
    Disk { dir: PathBuf, entry_path: PathBuf },
    Embedded(Cow<'static, str>),
}

impl PluginSource {
    pub fn read(&self) -> PluginResult<String> {
        match self {
            Self::Disk { entry_path, .. } => std::fs::read_to_string(entry_path)
                .map_err(|e| PluginError::Io(format!("{}: {e}", entry_path.display()))),
            Self::Embedded(source) => Ok(source.to_string()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoadedManifest {
    pub manifest: PluginManifest,
    pub source: PluginSource,
    pub permissions: HashSet<Permission>,
    pub hooks: HashSet<HookName>,
}

impl LoadedManifest {
    pub fn load_from_dir(dir: &Path) -> PluginResult<Self> {
        let manifest_path = dir.join(MANIFEST_FILENAME);
        let raw = std::fs::read_to_string(&manifest_path)
            .map_err(|e| PluginError::Io(format!("{}: {e}", manifest_path.display())))?;

        let manifest = parse_manifest(&raw, || dir.display().to_string())?;

        let entry_path = dir.join(&manifest.entry);
        if !entry_path.is_file() {
            return Err(PluginError::Manifest {
                plugin: manifest.id,
                message: format!("entry file missing: {}", entry_path.display()),
            });
        }

        let canon_dir = std::fs::canonicalize(dir)
            .map_err(|e| PluginError::Io(format!("{}: {e}", dir.display())))?;
        let canon_entry = std::fs::canonicalize(&entry_path)
            .map_err(|e| PluginError::Io(format!("{}: {e}", entry_path.display())))?;
        if !canon_entry.starts_with(&canon_dir) {
            return Err(PluginError::Manifest {
                plugin: manifest.id,
                message: "entry path escapes plugin directory".to_string(),
            });
        }

        Ok(Self::new(
            manifest,
            PluginSource::Disk {
                dir: canon_dir,
                entry_path: canon_entry,
            },
        ))
    }

    pub fn from_embedded(plugin: &EmbeddedPlugin) -> PluginResult<Self> {
        let manifest = parse_manifest(&plugin.manifest_json, || "embedded".to_string())?;
        Ok(Self::new(
            manifest,
            PluginSource::Embedded(plugin.source.clone()),
        ))
    }

    fn new(manifest: PluginManifest, source: PluginSource) -> Self {
        let permissions = manifest.permissions.iter().copied().collect();
        let hooks = manifest.hooks.iter().copied().collect();
        Self {
            manifest,
            source,
            permissions,
            hooks,
        }
    }

    #[must_use]
    pub fn has_permission(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }

    #[must_use]
    pub fn has_hook(&self, hook: HookName) -> bool {
        self.hooks.contains(&hook)
    }

    pub fn validate_overrides(&self, overrides: &Map<String, Value>) -> PluginResult<()> {
        for (key, value) in overrides {
            let Some(spec) = self.manifest.config_schema.get(key) else {
                return Err(PluginError::Manifest {
                    plugin: self.manifest.id.clone(),
                    message: format!("unknown config key: {key}"),
                });
            };
            validate_config_value(&self.manifest.id, key, spec.field_type, value)?;
        }
        Ok(())
    }

    pub fn resolve_config(&self, overrides: Option<&Map<String, Value>>) -> PluginResult<Value> {
        if let Some(overrides) = overrides {
            for key in overrides.keys() {
                if !self.manifest.config_schema.contains_key(key) {
                    return Err(PluginError::Manifest {
                        plugin: self.manifest.id.clone(),
                        message: format!("unknown config key: {key}"),
                    });
                }
            }
        }

        let mut resolved = Map::new();

        for (key, spec) in &self.manifest.config_schema {
            let value = overrides
                .and_then(|o| o.get(key))
                .cloned()
                .or_else(|| spec.default.clone());

            match value {
                Some(v) => {
                    validate_config_value(&self.manifest.id, key, spec.field_type, &v)?;
                    resolved.insert(key.clone(), v);
                }
                None if spec.required => {
                    return Err(PluginError::Manifest {
                        plugin: self.manifest.id.clone(),
                        message: format!("missing required config key: {key}"),
                    });
                }
                None => {}
            }
        }

        Ok(Value::Object(resolved))
    }

    #[must_use]
    pub fn effective_config(&self, overrides: Option<&Map<String, Value>>) -> Map<String, Value> {
        self.manifest
            .config_schema
            .iter()
            .filter_map(|(key, spec)| {
                overrides
                    .and_then(|o| o.get(key))
                    .filter(|value| !value.is_null())
                    .or(spec.default.as_ref())
                    .map(|value| (key.clone(), value.clone()))
            })
            .collect()
    }

    #[must_use]
    pub fn is_secret_key(&self, key: &str) -> bool {
        self.manifest
            .config_schema
            .get(key)
            .is_some_and(|spec| is_secret_config_key(key, spec))
    }

    #[must_use]
    pub fn to_plugin_info(&self, enabled: bool, config: &Map<String, Value>) -> PluginInfo {
        let config_schema = self
            .manifest
            .config_schema
            .iter()
            .map(|(key, spec)| {
                let mut spec = spec.clone();
                spec.secret = is_secret_config_key(key, &spec);
                if spec.secret {
                    spec.default = None;
                }
                (key.clone(), spec)
            })
            .collect();
        let mut configured_secrets: Vec<String> = config
            .iter()
            .filter(|(key, value)| self.is_secret_key(key) && is_configured_secret(value))
            .map(|(key, _)| key.clone())
            .collect();
        configured_secrets.sort();
        let visible_config = config
            .iter()
            .filter(|(key, _)| !self.is_secret_key(key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        PluginInfo {
            id: self.manifest.id.clone(),
            name: self.manifest.name.clone(),
            version: self.manifest.version.clone(),
            target: self.manifest.target.as_str().to_string(),
            enabled,
            hooks: self
                .manifest
                .hooks
                .iter()
                .map(|h| h.as_str().to_string())
                .collect(),
            permissions: self
                .manifest
                .permissions
                .iter()
                .map(|p| p.as_str().to_string())
                .collect(),
            config_schema,
            config: visible_config,
            configured_secrets,
        }
    }
}

fn is_configured_secret(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        Value::Bool(_) | Value::Number(_) => true,
    }
}

fn parse_manifest(raw: &str, origin: impl FnOnce() -> String) -> PluginResult<PluginManifest> {
    let manifest = serde_json::from_str(raw).map_err(|e| PluginError::Manifest {
        plugin: origin(),
        message: e.to_string(),
    })?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

fn validate_manifest(manifest: &PluginManifest) -> PluginResult<()> {
    if !is_valid_plugin_id(&manifest.id) {
        return Err(PluginError::Manifest {
            plugin: manifest.id.clone(),
            message: "id must be 2-40 lowercase ascii letters, digits, or dashes".to_string(),
        });
    }

    if manifest.name.trim().is_empty() {
        return Err(PluginError::Manifest {
            plugin: manifest.id.clone(),
            message: "name must not be empty".to_string(),
        });
    }

    if manifest.version.trim().is_empty() {
        return Err(PluginError::Manifest {
            plugin: manifest.id.clone(),
            message: "version must not be empty".to_string(),
        });
    }

    let is_safe_entry = !manifest.entry.is_empty()
        && !manifest.entry.contains('\\')
        && Path::new(&manifest.entry)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
    if !is_safe_entry {
        return Err(PluginError::Manifest {
            plugin: manifest.id.clone(),
            message: format!("unsafe entry path: {}", manifest.entry),
        });
    }

    let perms: HashSet<Permission> = manifest.permissions.iter().copied().collect();

    if manifest.hooks.contains(&HookName::AuthResolve) && !perms.contains(&Permission::AuthProvide)
    {
        return Err(PluginError::Manifest {
            plugin: manifest.id.clone(),
            message: "auth.resolve hook requires auth.provide permission".to_string(),
        });
    }

    let is_enrichment_hook = manifest.hooks.contains(&HookName::ItemExtract)
        || manifest.hooks.contains(&HookName::ItemClassify);
    if is_enrichment_hook && !perms.contains(&Permission::ItemsEnrich) {
        return Err(PluginError::Manifest {
            plugin: manifest.id.clone(),
            message: "item.extract / item.classify hooks require items.enrich permission"
                .to_string(),
        });
    }

    if manifest.target == PluginTarget::Client && manifest.hooks.contains(&HookName::PluginAction) {
        return Err(PluginError::Manifest {
            plugin: manifest.id.clone(),
            message: "plugin.action hook is not available to client plugins".to_string(),
        });
    }

    Ok(())
}

fn is_valid_plugin_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.len() < 2 || bytes.len() > 40 {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn validate_config_value(
    plugin_id: &str,
    key: &str,
    expected: ConfigFieldType,
    value: &Value,
) -> PluginResult<()> {
    if !expected.accepts(value) {
        return Err(PluginError::Manifest {
            plugin: plugin_id.to_string(),
            message: format!("invalid type for config key {key}"),
        });
    }

    Ok(())
}
