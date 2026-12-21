use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use mimir_protocol::{
    BlobRole, BlobSummary, CollectionSummary, EnrichmentRecord, ItemDetail, ItemSummary, Page,
    PatchField, Visibility,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{PluginError, PluginResult};
use crate::http;

pub const DEFAULT_ITEMS_SEARCH_LIMIT: u32 = 50;
pub const MAX_ITEMS_SEARCH_LIMIT: u32 = 100;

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
    #[serde(default)]
    pub collections: Vec<CollectionSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemUpdatedPrevious {
    pub user_title: Option<String>,
    pub user_note: Option<String>,
    pub user_category: Option<String>,
    pub user_tags: Vec<String>,
    pub removed_tags: Vec<String>,
    pub visibility: Visibility,
}

impl From<&ItemSummary> for ItemUpdatedPrevious {
    fn from(item: &ItemSummary) -> Self {
        Self {
            user_title: item.user_title.clone(),
            user_note: item.user_note.clone(),
            user_category: item.user_category.clone(),
            user_tags: item.user_tags.clone(),
            removed_tags: item.removed_tags.clone(),
            visibility: item.visibility,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemUpdatedContext {
    pub item: ItemSummary,
    pub previous: ItemUpdatedPrevious,
    pub enrichments: Vec<EnrichmentRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginActionContext {
    pub action: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub input: Value,
    #[serde(default)]
    pub collections: Vec<CollectionSummary>,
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
    #[serde(default)]
    pub collection_ids: Vec<String>,
    pub confidence: Option<f32>,
    #[serde(default)]
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
    pub max_bytes: usize,
    pub follow_redirects: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpPolicy {
    pub allowed_hosts: Vec<String>,
    pub max_redirects: usize,
    pub allow_private_ips: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobData {
    pub summary: BlobSummary,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobWriteRequest {
    pub item_id: String,
    pub role: BlobRole,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub filename: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemsSearchRequest {
    pub query: String,
    pub limit: u32,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemCreateRequest {
    pub source_url: Option<String>,
    pub raw_text: Option<String>,
    pub user_note: Option<String>,
    pub user_tags: Vec<String>,
    pub visibility: Visibility,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemUpdateRequest {
    pub user_note: PatchField<String>,
    pub user_title: PatchField<String>,
    pub user_category: PatchField<String>,
    pub user_tags: Option<Vec<String>>,
    pub removed_tags: Option<Vec<String>>,
}

fn item_writes_unconfigured() -> PluginError {
    PluginError::Host("item writes are not configured".to_string())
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

    async fn http_request(
        &self,
        req: HttpRequest,
        policy: &HttpPolicy,
    ) -> PluginResult<HttpResponse> {
        http::execute(req, policy).await
    }

    async fn blob_read(&self, _owner_id: &str, _blob_id: &str) -> PluginResult<Option<BlobData>> {
        Ok(None)
    }

    async fn blob_write(
        &self,
        _owner_id: &str,
        _req: BlobWriteRequest,
    ) -> PluginResult<BlobSummary> {
        Err(PluginError::Host(
            "blob storage is not configured".to_string(),
        ))
    }

    async fn items_search(
        &self,
        _owner_id: &str,
        _req: ItemsSearchRequest,
    ) -> PluginResult<Page<ItemSummary>> {
        Err(PluginError::Host(
            "item storage is not configured".to_string(),
        ))
    }

    async fn items_get(&self, _owner_id: &str, _item_id: &str) -> PluginResult<Option<ItemDetail>> {
        Err(PluginError::Host(
            "item storage is not configured".to_string(),
        ))
    }

    async fn items_create(
        &self,
        _owner_id: &str,
        _req: ItemCreateRequest,
    ) -> PluginResult<ItemSummary> {
        Err(item_writes_unconfigured())
    }

    async fn items_update(
        &self,
        _owner_id: &str,
        _item_id: &str,
        _req: ItemUpdateRequest,
    ) -> PluginResult<ItemSummary> {
        Err(item_writes_unconfigured())
    }

    async fn items_reprocess(
        &self,
        _owner_id: &str,
        _item_id: &str,
        _plugin_id: Option<String>,
    ) -> PluginResult<ItemSummary> {
        Err(item_writes_unconfigured())
    }
}

#[derive(Debug, Default)]
pub struct DefaultHostBridge;

impl HostBridge for DefaultHostBridge {}
