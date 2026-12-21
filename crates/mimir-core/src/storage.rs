use async_trait::async_trait;
use bytes::Bytes;
use mimir_protocol::{
    BlobRole, BlobSummary, CollectionKind, CollectionSummary, ItemDetail, ItemStatus, ItemSummary,
    JobStage, JobStatus, Page, PatchField, SearchQuery, VaultFacets, Visibility,
};
use serde_json::Value;

use crate::error::CoreResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteMode {
    Soft,
    Hard,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteOutcome {
    pub deleted: bool,
    pub unreferenced_blob_keys: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmptyTrashOutcome {
    pub deleted_ids: Vec<String>,
    pub unreferenced_blob_keys: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct NewItem {
    pub id: String,
    pub owner_id: String,
    pub source_url: Option<String>,
    pub raw_text: Option<String>,
    pub user_note: Option<String>,
    pub user_tags: Vec<String>,
    pub visibility: Visibility,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct ItemPatch {
    pub user_note: PatchField<String>,
    pub user_title: PatchField<String>,
    pub user_category: PatchField<String>,
    pub user_tags: Option<Vec<String>>,
    pub removed_tags: Option<Vec<String>>,
    pub visibility: Option<Visibility>,
    pub status: Option<ItemStatus>,
    pub preview_blob_id: PatchField<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct NewBlob {
    pub id: String,
    pub owner_id: String,
    pub item_id: String,
    pub role: BlobRole,
    pub mime_type: String,
    pub byte_size: u64,
    pub sha256: String,
    pub filename: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub storage_key: String,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct StoredBlob {
    pub summary: BlobSummary,
    pub owner_id: String,
    pub storage_key: String,
}

#[derive(Debug, Clone)]
pub struct EnrichmentInput {
    pub item_id: String,
    pub plugin_id: String,
    pub stage: JobStage,
    pub detected_kind: Option<String>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub extracted_text: Option<String>,
    pub category: Option<String>,
    pub auto_tags: Vec<String>,
    pub confidence: Option<f32>,
    pub data: Value,
    pub error: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct NewCollection {
    pub id: String,
    pub owner_id: String,
    pub name: String,
    pub kind: CollectionKind,
    pub query: Option<String>,
    pub visibility: Visibility,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct CollectionPatch {
    pub name: Option<String>,
    pub query: PatchField<String>,
    pub visibility: Option<Visibility>,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct NewJob {
    pub id: String,
    pub owner_id: String,
    pub item_id: String,
    pub stage: JobStage,
    pub plugin_id: Option<String>,
    pub max_attempts: u32,
    pub run_after: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct JobRecord {
    pub id: String,
    pub owner_id: String,
    pub item_id: String,
    pub stage: JobStage,
    pub plugin_id: Option<String>,
    pub status: JobStatus,
    pub attempts: u32,
    pub max_attempts: u32,
    pub run_after: i64,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[async_trait]
pub trait ItemStore: Send + Sync {
    async fn create_item(&self, item: NewItem) -> CoreResult<ItemSummary>;
    async fn get_item(&self, owner_id: &str, id: &str) -> CoreResult<Option<ItemDetail>>;
    async fn update_item(
        &self,
        owner_id: &str,
        id: &str,
        patch: ItemPatch,
    ) -> CoreResult<ItemSummary>;
    async fn delete_item(
        &self,
        owner_id: &str,
        id: &str,
        mode: DeleteMode,
        now_ms: i64,
    ) -> CoreResult<DeleteOutcome>;
    async fn empty_trash(&self, owner_id: &str) -> CoreResult<EmptyTrashOutcome>;
    async fn restore_item(
        &self,
        owner_id: &str,
        id: &str,
        now_ms: i64,
    ) -> CoreResult<Option<ItemSummary>>;
    async fn find_active_by_source_url(
        &self,
        owner_id: &str,
        source_url: &str,
    ) -> CoreResult<Option<ItemSummary>>;
    async fn upsert_enrichment(&self, enrichment: EnrichmentInput) -> CoreResult<()>;
    async fn delete_enrichments(&self, item_id: &str, plugin_id: Option<&str>) -> CoreResult<()>;
    async fn recompute_resolved(
        &self,
        item_id: &str,
        plugin_priority: &[String],
        now_ms: i64,
    ) -> CoreResult<ItemSummary>;
    async fn search(&self, owner_id: &str, query: SearchQuery) -> CoreResult<Page<ItemSummary>>;
    async fn facets(&self, owner_id: &str) -> CoreResult<VaultFacets>;
    async fn create_blob_meta(&self, blob: NewBlob) -> CoreResult<StoredBlob>;
    async fn get_blob_meta(&self, owner_id: &str, id: &str) -> CoreResult<Option<StoredBlob>>;
    async fn find_blob_by_sha(&self, owner_id: &str, sha256: &str) -> CoreResult<Option<String>>;
}

#[async_trait]
pub trait BlobStore: Send + Sync {
    async fn put(&self, key: &str, bytes: Bytes) -> CoreResult<()>;
    async fn get(&self, key: &str) -> CoreResult<Option<Bytes>>;
    async fn delete(&self, key: &str) -> CoreResult<()>;
    async fn exists(&self, key: &str) -> CoreResult<bool>;
}

#[async_trait]
pub trait CollectionStore: Send + Sync {
    async fn create_collection(&self, collection: NewCollection) -> CoreResult<CollectionSummary>;
    async fn list_collections(&self, owner_id: &str) -> CoreResult<Vec<CollectionSummary>>;
    async fn get_collection(
        &self,
        owner_id: &str,
        id: &str,
    ) -> CoreResult<Option<CollectionSummary>>;
    async fn update_collection(
        &self,
        owner_id: &str,
        id: &str,
        patch: CollectionPatch,
    ) -> CoreResult<CollectionSummary>;
    async fn delete_collection(&self, owner_id: &str, id: &str) -> CoreResult<bool>;
    async fn add_item_to_collection(
        &self,
        owner_id: &str,
        collection_id: &str,
        item_id: &str,
        added_at: i64,
    ) -> CoreResult<()>;
    async fn remove_item_from_collection(
        &self,
        owner_id: &str,
        collection_id: &str,
        item_id: &str,
    ) -> CoreResult<bool>;
}

#[async_trait]
pub trait JobStore: Send + Sync {
    async fn enqueue(&self, job: NewJob) -> CoreResult<String>;
    async fn claim_next(&self, now_ms: i64) -> CoreResult<Option<JobRecord>>;
    async fn complete(&self, id: &str, now_ms: i64) -> CoreResult<()>;
    async fn fail(
        &self,
        id: &str,
        error: &str,
        next_run_after_ms: Option<i64>,
        now_ms: i64,
    ) -> CoreResult<()>;
    async fn requeue_stuck_running(&self, now_ms: i64) -> CoreResult<u64>;
    async fn cancel_queued_for_item(
        &self,
        item_id: &str,
        plugin_id: Option<&str>,
    ) -> CoreResult<u64>;
}

#[async_trait]
pub trait PluginKvStore: Send + Sync {
    async fn get(&self, plugin_id: &str, owner_id: &str, key: &str) -> CoreResult<Option<Value>>;
    async fn set(
        &self,
        plugin_id: &str,
        owner_id: &str,
        key: &str,
        value: Value,
        now_ms: i64,
    ) -> CoreResult<()>;
    async fn delete(&self, plugin_id: &str, owner_id: &str, key: &str) -> CoreResult<()>;
}
