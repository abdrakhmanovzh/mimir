use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sinus_protocol::{BlobSummary, EnrichmentRecord, ItemSummary, Visibility};

use crate::error::PluginResult;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuthRequest {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngestDraft {
    pub owner_id: String,
    pub source_url: Option<String>,
    pub raw_text: Option<String>,
    pub user_note: Option<String>,
    pub user_tags: Vec<String>,
    pub visibility: Visibility,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookContext {
    pub item: ItemSummary,
    pub blobs: Vec<BlobSummary>,
    pub enrichments: Vec<EnrichmentRecord>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EnrichmentOutput {
    pub detected_kind: Option<String>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub extracted_text: Option<String>,
    pub category: Option<String>,
    #[serde(default)]
    pub auto_tags: Vec<String>,
    pub confidence: Option<f32>,
    #[serde(default)]
    pub data: Value,
}

#[async_trait]
pub trait HostBridge: Send + Sync {
    fn env_var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn log(&self, plugin_id: &str, level: &str, message: &str) {
        match level {
            "error" => tracing::error!(plugin = plugin_id, "{message}"),
            "warn" => tracing::warn!(plugin = plugin_id, "{message}"),
            "debug" => tracing::debug!(plugin = plugin_id, "{message}"),
            _ => tracing::info!(plugin = plugin_id, "{message}"),
        }
    }

    async fn kv_get(
        &self,
        _plugin_id: &str,
        _owner_id: &str,
        _key: &str,
    ) -> PluginResult<Option<Value>> {
        Ok(None)
    }

    async fn kv_set(
        &self,
        _plugin_id: &str,
        _owner_id: &str,
        _key: &str,
        _value: Value,
    ) -> PluginResult<()> {
        Ok(())
    }

    async fn kv_delete(&self, _plugin_id: &str, _owner_id: &str, _key: &str) -> PluginResult<()> {
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct DefaultHostBridge;

impl HostBridge for DefaultHostBridge {}
