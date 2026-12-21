use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock, Weak};

use async_trait::async_trait;
use bytes::Bytes;
use mimir_core::{
    BlobStore, CoreError, CoreResult, ItemPatch, ItemStore, NewBlob, PluginKvStore, new_id,
    normalize_tags,
};
use mimir_plugin_rt::{
    BlobData, BlobWriteRequest, HostBridge, ItemCreateRequest, ItemUpdateRequest,
    ItemsSearchRequest, MAX_ITEMS_SEARCH_LIMIT, PluginError, PluginRegistry, PluginResult,
};
use mimir_protocol::{
    BlobRole, BlobSummary, ItemDetail, ItemSummary, Page, PatchField, SearchQuery,
    parse_search_query,
};
use mimir_storage::{sha256_hex, storage_key_for_sha};
use serde_json::Value;

use crate::item_writer::{ItemWriter, NewCapture, clean_override, reprocess_target};
use crate::state::Stores;
use crate::time::now_ms;

type SharedRegistry = RwLock<Arc<PluginRegistry>>;

#[derive(Clone)]
struct LinkedRuntime {
    writer: ItemWriter,
    registry: Weak<SharedRegistry>,
}

#[derive(Clone, Default)]
pub struct HostLink(Arc<RwLock<Option<LinkedRuntime>>>);

impl HostLink {
    pub fn attach(&self, writer: ItemWriter, registry: &Arc<SharedRegistry>) {
        let mut guard = self.0.write().unwrap_or_else(PoisonError::into_inner);
        *guard = Some(LinkedRuntime {
            writer,
            registry: Arc::downgrade(registry),
        });
    }

    fn resolve(&self) -> PluginResult<(ItemWriter, Arc<PluginRegistry>)> {
        let linked = self
            .0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| PluginError::Host("item writes are not configured".to_string()))?;
        let registry = linked
            .registry
            .upgrade()
            .map(|shared| Arc::clone(&shared.read().unwrap_or_else(PoisonError::into_inner)))
            .ok_or_else(|| PluginError::Host("server is shutting down".to_string()))?;
        Ok((linked.writer, registry))
    }
}

pub struct ServerHostBridge {
    items: Arc<dyn ItemStore>,
    blobs: Arc<dyn BlobStore>,
    kv: Arc<dyn PluginKvStore>,
    link: HostLink,
    env_overrides: HashMap<String, String>,
}

impl ServerHostBridge {
    #[must_use]
    pub fn new(stores: &Stores) -> Self {
        Self {
            items: Arc::clone(&stores.items),
            blobs: Arc::clone(&stores.blobs),
            kv: Arc::clone(&stores.kv),
            link: stores.host_link.clone(),
            env_overrides: HashMap::new(),
        }
    }

    #[must_use]
    pub fn with_env_overrides(mut self, overrides: HashMap<String, String>) -> Self {
        self.env_overrides = overrides;
        self
    }

    async fn load_blob(&self, owner_id: &str, blob_id: &str) -> CoreResult<Option<BlobData>> {
        let Some(stored) = self.items.get_blob_meta(owner_id, blob_id).await? else {
            return Ok(None);
        };
        let Some(bytes) = self.blobs.get(&stored.storage_key).await? else {
            tracing::warn!(blob = %blob_id, key = %stored.storage_key, "blob bytes missing from store");
            return Ok(None);
        };
        Ok(Some(BlobData {
            summary: stored.summary,
            bytes: bytes.to_vec(),
        }))
    }

    async fn store_derived_blob(
        &self,
        owner_id: &str,
        req: BlobWriteRequest,
    ) -> CoreResult<BlobSummary> {
        if req.role == BlobRole::Original {
            return Err(CoreError::Forbidden(
                "plugins must not write original blobs".to_string(),
            ));
        }
        if self.items.get_item(owner_id, &req.item_id).await?.is_none() {
            return Err(CoreError::NotFound(format!("item {}", req.item_id)));
        }

        let now = now_ms();
        let byte_size = req.bytes.len() as u64;
        let sha256 = sha256_hex(&req.bytes);
        let storage_key = match self.items.find_blob_by_sha(owner_id, &sha256).await? {
            Some(key) if self.blobs.exists(&key).await? => key,
            _ => {
                let key = storage_key_for_sha(&sha256);
                self.blobs.put(&key, Bytes::from(req.bytes)).await?;
                key
            }
        };

        let stored = self
            .items
            .create_blob_meta(NewBlob {
                id: new_id(),
                owner_id: owner_id.to_string(),
                item_id: req.item_id,
                role: req.role,
                mime_type: req.mime_type,
                byte_size,
                sha256,
                filename: req.filename,
                width: req.width,
                height: req.height,
                storage_key,
                created_at: now,
            })
            .await?;

        if stored.summary.role == BlobRole::Preview {
            self.items
                .update_item(
                    owner_id,
                    &stored.summary.item_id,
                    ItemPatch {
                        preview_blob_id: PatchField::Value(stored.summary.id.clone()),
                        updated_at: now,
                        ..ItemPatch::default()
                    },
                )
                .await?;
        }

        Ok(stored.summary)
    }
}

#[async_trait]
impl HostBridge for ServerHostBridge {
    fn env_var(&self, name: &str) -> Option<String> {
        self.env_overrides
            .get(name)
            .cloned()
            .or_else(|| std::env::var(name).ok())
    }

    async fn kv_get(
        &self,
        plugin_id: &str,
        owner_id: &str,
        key: &str,
    ) -> PluginResult<Option<Value>> {
        self.kv
            .get(plugin_id, owner_id, key)
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn kv_set(
        &self,
        plugin_id: &str,
        owner_id: &str,
        key: &str,
        value: Value,
    ) -> PluginResult<()> {
        self.kv
            .set(plugin_id, owner_id, key, value, now_ms())
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn kv_delete(&self, plugin_id: &str, owner_id: &str, key: &str) -> PluginResult<()> {
        self.kv
            .delete(plugin_id, owner_id, key)
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn blob_read(&self, owner_id: &str, blob_id: &str) -> PluginResult<Option<BlobData>> {
        self.load_blob(owner_id, blob_id)
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn blob_write(&self, owner_id: &str, req: BlobWriteRequest) -> PluginResult<BlobSummary> {
        self.store_derived_blob(owner_id, req)
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn items_search(
        &self,
        owner_id: &str,
        req: ItemsSearchRequest,
    ) -> PluginResult<Page<ItemSummary>> {
        let query = SearchQuery {
            cursor: req.cursor.filter(|cursor| !cursor.is_empty()),
            limit: Some(req.limit.clamp(1, MAX_ITEMS_SEARCH_LIMIT)),
            ..parse_search_query(&req.query)
        };
        self.items
            .search(owner_id, query)
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn items_get(&self, owner_id: &str, item_id: &str) -> PluginResult<Option<ItemDetail>> {
        self.items
            .get_item(owner_id, item_id)
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn items_create(
        &self,
        owner_id: &str,
        req: ItemCreateRequest,
    ) -> PluginResult<ItemSummary> {
        let (writer, registry) = self.link.resolve()?;
        let capture = NewCapture {
            source_url: req.source_url,
            raw_text: req.raw_text,
            user_note: req.user_note,
            user_tags: req.user_tags,
            visibility: req.visibility,
        };
        writer
            .capture(&registry, owner_id, capture, now_ms())
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn items_update(
        &self,
        owner_id: &str,
        item_id: &str,
        req: ItemUpdateRequest,
    ) -> PluginResult<ItemSummary> {
        let (writer, registry) = self.link.resolve()?;
        let patch = ItemPatch {
            user_note: req.user_note,
            user_title: clean_override(req.user_title),
            user_category: clean_override(req.user_category),
            user_tags: req.user_tags,
            removed_tags: req.removed_tags.as_deref().map(normalize_tags),
            updated_at: now_ms(),
            ..ItemPatch::default()
        };
        writer
            .apply_user_patch(&registry, owner_id, item_id, patch)
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn items_reprocess(
        &self,
        owner_id: &str,
        item_id: &str,
        plugin_id: Option<String>,
    ) -> PluginResult<ItemSummary> {
        let (writer, registry) = self.link.resolve()?;
        let reprocess = async {
            if self.items.get_item(owner_id, item_id).await?.is_none() {
                return Err(CoreError::NotFound(format!("item {item_id}")));
            }
            let target = reprocess_target(&registry, plugin_id)?;
            writer
                .reprocess(&registry, owner_id, item_id, &target, now_ms())
                .await
        };
        reprocess
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use mimir_core::NewItem;
    use mimir_protocol::Visibility;
    use mimir_storage::{LocalFsBlobStore, SqliteStorage};
    use tempfile::TempDir;

    use super::*;

    async fn host_with_item(owner_id: &str, item_id: &str) -> (ServerHostBridge, Stores, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(SqliteStorage::connect_in_memory().await.unwrap());
        let stores = Stores::from_sqlite(&db, Arc::new(LocalFsBlobStore::new(dir.path())));
        stores
            .items
            .create_item(NewItem {
                id: item_id.to_string(),
                owner_id: owner_id.to_string(),
                source_url: None,
                raw_text: Some("note".to_string()),
                user_note: None,
                user_tags: Vec::new(),
                visibility: Visibility::Private,
                created_at: 1,
            })
            .await
            .unwrap();
        (ServerHostBridge::new(&stores), stores, dir)
    }

    fn write_request(item_id: &str, role: BlobRole) -> BlobWriteRequest {
        BlobWriteRequest {
            item_id: item_id.to_string(),
            role,
            mime_type: "image/png".to_string(),
            bytes: vec![0, 159, 146, 150],
            filename: None,
            width: None,
            height: None,
        }
    }

    #[tokio::test]
    async fn blob_host_enforces_owner_isolation_and_blocks_original_writes() {
        let (host, stores, _dir) = host_with_item("alice", "item-1").await;

        assert!(matches!(
            host.blob_write("alice", write_request("item-1", BlobRole::Original))
                .await,
            Err(PluginError::Host(_))
        ));
        assert!(matches!(
            host.blob_write("bob", write_request("item-1", BlobRole::Archive))
                .await,
            Err(PluginError::Host(_))
        ));

        let summary = host
            .blob_write("alice", write_request("item-1", BlobRole::Archive))
            .await
            .unwrap();
        assert_eq!(host.blob_read("bob", &summary.id).await.unwrap(), None);
        assert_eq!(
            stores
                .items
                .get_item("alice", "item-1")
                .await
                .unwrap()
                .unwrap()
                .summary
                .preview_blob_id,
            None
        );
    }
}
