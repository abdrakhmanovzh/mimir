use std::collections::BTreeMap;
use std::fmt;

use mimir_client_sdk::MimirClient;
use mimir_platform::{
    AiClassifierSettings, GardenerSettings, MAX_GARDENER_ITEMS, TagDescription, normalize_labels,
};
use mimir_protocol::{PluginInfo, UpdatePluginRequest};
use serde_json::{Map, Value, json};
use url::Url;

use crate::error::{MimirError, MimirResult};

pub const CLASSIFIER_PLUGIN: &str = "classifier-system1";
pub const GARDENER_PLUGIN: &str = "taxonomy-gardener";
const API_KEY: &str = "api_key";
const API_KEY_ENV: &str = "api_key_env";

#[derive(Debug, Clone, PartialEq)]
pub struct Saved<T> {
    pub settings: T,
    pub has_saved_api_key: bool,
}

pub type SavedClassifier = Saved<AiClassifierSettings>;
pub type SavedGardener = Saved<GardenerSettings>;

#[derive(Clone, PartialEq, Eq)]
pub enum KeyChange {
    Keep,
    Set(String),
    Env(String),
    Clear,
}

impl fmt::Debug for KeyChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keep => f.write_str("Keep"),
            Self::Set(_) => f.write_str("Set(<redacted>)"),
            Self::Env(env) => f.debug_tuple("Env").field(env).finish(),
            Self::Clear => f.write_str("Clear"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsChange<T> {
    pub settings: T,
    pub key: KeyChange,
}

struct Config<'a>(&'a Map<String, Value>);

impl Config<'_> {
    fn text(&self, key: &str) -> Option<String> {
        self.0
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    }

    fn labels(&self, key: &str) -> Option<Vec<String>> {
        let labels = self.0.get(key)?.as_array()?;
        Some(normalize_labels(labels.iter().filter_map(Value::as_str)))
    }
}

#[must_use]
pub fn classifier_settings(plugin: &PluginInfo) -> SavedClassifier {
    let config = Config(&plugin.config);
    let defaults = AiClassifierSettings::default();
    Saved {
        settings: AiClassifierSettings {
            enabled: plugin.enabled,
            protocol: config.text("protocol").unwrap_or(defaults.protocol),
            base_url: config.text("base_url").unwrap_or(defaults.base_url),
            model: config.text("model").unwrap_or(defaults.model),
            api_key: None,
            api_key_env: config.text(API_KEY_ENV),
            tags: config.labels("tags").unwrap_or(defaults.tags),
            tag_threshold: plugin
                .config
                .get("tag_threshold")
                .and_then(Value::as_f64)
                .unwrap_or(defaults.tag_threshold),
            tag_descriptions: plugin
                .config
                .get("tag_descriptions")
                .and_then(Value::as_object)
                .map_or_else(BTreeMap::new, read_descriptions),
        },
        has_saved_api_key: has_saved_api_key(plugin),
    }
}

#[must_use]
pub fn gardener_settings(plugin: &PluginInfo) -> SavedGardener {
    let config = Config(&plugin.config);
    let defaults = GardenerSettings::default();
    Saved {
        settings: GardenerSettings {
            enabled: plugin.enabled,
            llm_plugin: config.text("llm_plugin"),
            base_url: config.text("base_url").unwrap_or(defaults.base_url),
            model: config.text("model").unwrap_or(defaults.model),
            api_key: None,
            api_key_env: config.text(API_KEY_ENV),
            max_items: plugin
                .config
                .get("max_items")
                .and_then(Value::as_u64)
                .and_then(|count| u32::try_from(count).ok())
                .unwrap_or(defaults.max_items),
        },
        has_saved_api_key: has_saved_api_key(plugin),
    }
}

fn has_saved_api_key(plugin: &PluginInfo) -> bool {
    plugin
        .configured_secrets
        .iter()
        .any(|secret| secret == API_KEY)
}

fn read_descriptions(descriptions: &Map<String, Value>) -> BTreeMap<String, TagDescription> {
    descriptions
        .iter()
        .map(|(tag, entry)| {
            let text = |name: &str| {
                entry
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            };
            let description = TagDescription {
                true_description: text("true_description"),
                false_description: text("false_description"),
            };
            (tag.trim().to_lowercase(), description)
        })
        .filter(|(tag, description)| !tag.is_empty() && *description != TagDescription::default())
        .collect()
}

#[must_use]
pub fn classifier_request(change: &SettingsChange<AiClassifierSettings>) -> UpdatePluginRequest {
    let settings = &change.settings;
    let mut config = Map::new();
    config.insert("protocol".into(), json!(settings.protocol.trim()));
    config.insert("base_url".into(), json!(settings.base_url.trim()));
    config.insert("model".into(), json!(settings.model.trim()));
    config.insert("tags".into(), json!(normalize_labels(&settings.tags)));
    config.insert("tag_threshold".into(), json!(settings.tag_threshold));
    config.insert("categories".into(), Value::Null);
    insert_key(&mut config, &change.key);
    UpdatePluginRequest {
        enabled: Some(settings.enabled),
        config: Some(config),
    }
}

#[must_use]
pub fn gardener_request(change: &SettingsChange<GardenerSettings>) -> UpdatePluginRequest {
    let settings = &change.settings;
    let mut config = Map::new();
    config.insert("llm_plugin".into(), json!(settings.llm_plugin));
    config.insert("base_url".into(), json!(settings.base_url.trim()));
    config.insert("model".into(), json!(settings.model.trim()));
    config.insert("max_items".into(), json!(settings.max_items));
    insert_key(&mut config, &change.key);
    UpdatePluginRequest {
        enabled: Some(settings.enabled),
        config: Some(config),
    }
}

#[must_use]
pub fn taxonomy_request(settings: &AiClassifierSettings) -> UpdatePluginRequest {
    let descriptions: Map<String, Value> = settings
        .tag_descriptions
        .iter()
        .map(|(tag, description)| (tag.trim().to_lowercase(), description))
        .filter(|(tag, description)| !tag.is_empty() && **description != TagDescription::default())
        .map(|(tag, description)| {
            let entry = json!({
                "true_description": description.true_description.trim(),
                "false_description": description.false_description.trim(),
            });
            (tag, entry)
        })
        .collect();
    let mut config = Map::new();
    config.insert("tags".into(), json!(normalize_labels(&settings.tags)));
    config.insert("tag_descriptions".into(), Value::Object(descriptions));
    UpdatePluginRequest {
        enabled: None,
        config: Some(config),
    }
}

fn insert_key(config: &mut Map<String, Value>, key: &KeyChange) {
    let (api_key, api_key_env) = match key {
        KeyChange::Keep => return,
        KeyChange::Set(key) => (json!(key.trim()), Value::Null),
        KeyChange::Env(env) => (Value::Null, json!(env.trim())),
        KeyChange::Clear => (Value::Null, Value::Null),
    };
    config.insert(API_KEY.into(), api_key);
    config.insert(API_KEY_ENV.into(), api_key_env);
}

pub fn validate_classifier(settings: &AiClassifierSettings) -> Result<(), String> {
    validate_endpoint(&settings.base_url, &settings.model)?;
    if settings.protocol.trim().is_empty() {
        return Err("Enter the protocol".to_string());
    }
    if !(0.0..=1.0).contains(&settings.tag_threshold) {
        return Err(format!(
            "The tag threshold must be a number from 0 to 1, not {}",
            settings.tag_threshold
        ));
    }
    Ok(())
}

pub fn validate_gardener(settings: &GardenerSettings) -> Result<(), String> {
    if settings.llm_plugin.is_none() {
        validate_endpoint(&settings.base_url, &settings.model)?;
    }
    if !(1..=MAX_GARDENER_ITEMS).contains(&settings.max_items) {
        return Err(format!(
            "Max items must be from 1 to {MAX_GARDENER_ITEMS}, not {}",
            settings.max_items
        ));
    }
    Ok(())
}

fn validate_endpoint(base_url: &str, model: &str) -> Result<(), String> {
    let is_http = Url::parse(base_url.trim())
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host());
    if !is_http {
        return Err(format!(
            "The base URL must be an http or https address, not {base_url:?}"
        ));
    }
    if model.trim().is_empty() {
        return Err("Enter the model name".to_string());
    }
    Ok(())
}

#[must_use]
pub fn find_plugin<'a>(plugins: &'a [PluginInfo], plugin_id: &str) -> Option<&'a PluginInfo> {
    plugins.iter().find(|plugin| plugin.id == plugin_id)
}

#[must_use]
pub fn missing_plugin(plugin_id: &str) -> MimirError {
    MimirError::Rejected(format!(
        "plugin {plugin_id} is not installed on this server; run `mimir plugins` to see them"
    ))
}

pub async fn server_plugin(client: &MimirClient, plugin_id: &str) -> MimirResult<PluginInfo> {
    let plugins = client.list_plugins().await?;
    find_plugin(&plugins, plugin_id)
        .cloned()
        .ok_or_else(|| missing_plugin(plugin_id))
}

pub async fn update_plugin(
    client: &MimirClient,
    plugin_id: &str,
    request: &UpdatePluginRequest,
) -> MimirResult<PluginInfo> {
    client
        .update_plugin(plugin_id, request)
        .await
        .map_err(|err| {
            if err.is_not_found() {
                missing_plugin(plugin_id)
            } else {
                err.into()
            }
        })
}

#[cfg(test)]
mod tests {
    use mimir_protocol::PluginConfigFieldSpec;

    use super::*;

    fn plugin(config: Value, secrets: &[&str]) -> PluginInfo {
        let Value::Object(config) = config else {
            panic!("{config} is not an object");
        };
        PluginInfo {
            id: CLASSIFIER_PLUGIN.into(),
            name: "Classifier".into(),
            version: "0.1.0".into(),
            target: "server".into(),
            enabled: true,
            hooks: Vec::new(),
            permissions: Vec::new(),
            config_schema: BTreeMap::<String, PluginConfigFieldSpec>::new(),
            config,
            configured_secrets: secrets.iter().map(|secret| (*secret).to_string()).collect(),
        }
    }

    #[test]
    fn server_config_round_trips_and_keys_change_only_as_asked() {
        let saved = classifier_settings(&plugin(
            json!({
                "protocol": "openai",
                "base_url": "https://api.openai.com/v1",
                "model": " ",
                "api_key_env": "",
                "tags": ["Rust", "rust", " ai "],
                "tag_threshold": 1,
                "tag_descriptions": {
                    "Rust": { "true_description": " About Rust " },
                    "empty": {},
                },
            }),
            &["api_key"],
        ));
        let defaults = AiClassifierSettings::default();
        assert_eq!(
            saved,
            Saved {
                settings: AiClassifierSettings {
                    enabled: true,
                    protocol: "openai".into(),
                    base_url: "https://api.openai.com/v1".into(),
                    model: defaults.model,
                    api_key: None,
                    api_key_env: None,
                    tags: vec!["rust".into(), "ai".into()],
                    tag_threshold: 1.0,
                    tag_descriptions: [(
                        "rust".to_string(),
                        TagDescription {
                            true_description: "About Rust".into(),
                            false_description: String::new(),
                        },
                    )]
                    .into(),
                },
                has_saved_api_key: true,
            }
        );
        assert!(!classifier_settings(&plugin(json!({}), &[])).has_saved_api_key);

        let key_fields = |key: KeyChange| {
            let request = classifier_request(&SettingsChange {
                settings: saved.settings.clone(),
                key,
            });
            let config = request.config.unwrap_or_default();
            (
                config.get(API_KEY).cloned(),
                config.get(API_KEY_ENV).cloned(),
            )
        };
        let cases = [
            (KeyChange::Keep, (None, None)),
            (
                KeyChange::Set(" sk-new ".into()),
                (Some(json!("sk-new")), Some(Value::Null)),
            ),
            (
                KeyChange::Env("AI_KEY".into()),
                (Some(Value::Null), Some(json!("AI_KEY"))),
            ),
            (KeyChange::Clear, (Some(Value::Null), Some(Value::Null))),
        ];
        for (key, expected) in cases {
            assert_eq!(key_fields(key.clone()), expected, "{key:?}");
        }

        let taxonomy = taxonomy_request(&saved.settings);
        assert_eq!(taxonomy.enabled, None);
        assert_eq!(
            Value::Object(taxonomy.config.unwrap_or_default()),
            json!({
                "tags": ["rust", "ai"],
                "tag_descriptions": {
                    "rust": { "true_description": "About Rust", "false_description": "" },
                },
            })
        );
    }
}
