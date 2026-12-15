use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sinus_protocol::{BlobRole, BlobSummary, EnrichmentRecord, ItemSummary, Visibility};

use crate::ai::{self, AiPolicy, AiStructuredRequest};
use crate::error::{PluginError, PluginResult};
use crate::http;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
    pub max_bytes: usize,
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

    async fn ai_structured(
        &self,
        req: AiStructuredRequest,
        policy: &AiPolicy,
    ) -> PluginResult<Value> {
        ai::execute(req, policy).await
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
}

#[derive(Debug, Default)]
pub struct DefaultHostBridge;

impl HostBridge for DefaultHostBridge {}
