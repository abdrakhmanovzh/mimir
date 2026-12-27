use async_trait::async_trait;
use chrono::{DateTime, NaiveDate};
use mimir_core::{
    CoreError, CoreResult, DeleteMode, DeleteOutcome, EmptyTrashOutcome, EnrichmentInput,
    ItemPatch, ItemStore, NewBlob, NewItem, StoredBlob, UserOverrides, normalize_tags,
    resolve_enrichments,
};
use mimir_protocol::{
    BlobRole, BlobSummary, CollectionKind, EnrichmentRecord, FacetCount, FilterTerm, ItemDetail,
    ItemStatus, ItemSummary, JobStage, Page, PatchField, SearchFilter, SearchQuery, VaultFacets,
    Visibility, parse_search_query,
};
use serde_json::Value;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection, Transaction, sqlite::SqliteRow};

use crate::sqlite::{SqliteStorage, decode_json, encode_json, map_sqlx_err};

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

const FACET_TOTALS: &str = "SELECT COALESCE(SUM(deleted_at IS NULL), 0) AS total,
            COALESCE(SUM(deleted_at IS NOT NULL), 0) AS trash
     FROM items WHERE owner_id = ?";

const FACET_CATEGORIES: &str = "SELECT resolved_category AS name, COUNT(*) AS count
     FROM items
     WHERE owner_id = ? AND deleted_at IS NULL
       AND resolved_category IS NOT NULL AND resolved_category != ''
     GROUP BY resolved_category
     ORDER BY count DESC, name ASC";

const FACET_KINDS: &str = "SELECT resolved_kind AS name, COUNT(*) AS count
     FROM items
     WHERE owner_id = ? AND deleted_at IS NULL AND resolved_kind != ''
     GROUP BY resolved_kind
     ORDER BY count DESC, name ASC";

const FACET_TAGS: &str = "SELECT tag.value AS name, COUNT(DISTINCT i.id) AS count
     FROM items i, json_each(i.resolved_tags_json) tag
     WHERE i.owner_id = ? AND i.deleted_at IS NULL
       AND tag.type = 'text' AND tag.value != ''
     GROUP BY tag.value
     ORDER BY count DESC, name ASC";

macro_rules! select_active_item {
    ($condition:literal) => {
        concat!(
            "SELECT i.id, i.owner_id, i.source_url, i.raw_text, i.user_note, i.user_title,
                    i.user_category, i.user_tags_json, i.removed_tags_json, i.visibility,
                    i.status, i.resolved_kind, i.resolved_title, i.resolved_summary,
                    i.resolved_category, i.resolved_tags_json, i.preview_blob_id,
                    pb.width AS preview_width, pb.height AS preview_height,
                    i.created_at, i.updated_at
             FROM items i LEFT JOIN blobs pb ON pb.id = i.preview_blob_id
             WHERE i.deleted_at IS NULL AND ",
            $condition
        )
    };
}

const SELECT_ITEM_BY_ID_AND_OWNER: &str = select_active_item!("i.id = ? AND i.owner_id = ?");

const SELECT_ITEM_BY_ID: &str = select_active_item!("i.id = ?");

const SELECT_LATEST_ITEM_BY_URL: &str = select_active_item!(
    "i.owner_id = ? AND i.source_url = ? ORDER BY i.created_at DESC, i.id DESC LIMIT 1"
);

const SELECT_BLOBS_BY_ITEM: &str =
    "SELECT id, owner_id, item_id, role, mime_type, byte_size, sha256,
            filename, width, height, storage_key, created_at
     FROM blobs WHERE item_id = ? AND owner_id = ? ORDER BY created_at ASC";

const SELECT_BLOB_BY_ID: &str =
    "SELECT b.id, b.owner_id, b.item_id, b.role, b.mime_type, b.byte_size, b.sha256,
            b.filename, b.width, b.height, b.storage_key, b.created_at
     FROM blobs b
     INNER JOIN items i ON i.id = b.item_id AND i.owner_id = b.owner_id
     WHERE b.id = ? AND b.owner_id = ? AND i.deleted_at IS NULL";

enum CollectionScope {
    None,
    Manual(String),
    Smart(SearchQuery),
}

#[async_trait]
impl ItemStore for SqliteStorage {
    async fn create_item(&self, item: NewItem) -> CoreResult<ItemSummary> {
        let user_tags = normalize_tags(&item.user_tags);
        let user_tags_json = encode_json(&user_tags, "user_tags")?;
        let source_domain = item.source_url.as_deref().and_then(extract_domain);

        let mut tx = self.begin_write().await?;

        sqlx::query(
            "INSERT INTO items (
                id, owner_id, source_url, source_domain, raw_text, user_note, user_tags_json,
                visibility, status, resolved_kind, resolved_tags_json, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'unknown', ?, ?, ?)",
        )
        .bind(&item.id)
        .bind(&item.owner_id)
        .bind(&item.source_url)
        .bind(&source_domain)
        .bind(&item.raw_text)
        .bind(&item.user_note)
        .bind(&user_tags_json)
        .bind(item.visibility.as_str())
        .bind(ItemStatus::Pending.as_str())
        .bind(&user_tags_json)
        .bind(item.created_at)
        .bind(item.created_at)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_err)?;

        let summary = ItemSummary {
            id: item.id,
            owner_id: item.owner_id,
            source_url: item.source_url,
            raw_text: item.raw_text,
            user_note: item.user_note,
            user_title: None,
            user_category: None,
            user_tags: user_tags.clone(),
            removed_tags: Vec::new(),
            visibility: item.visibility,
            status: ItemStatus::Pending,
            resolved_kind: "unknown".to_string(),
            resolved_title: None,
            resolved_summary: None,
            resolved_category: None,
            resolved_tags: user_tags,
            preview_blob_id: None,
            preview_width: None,
            preview_height: None,
            created_at: item.created_at,
            updated_at: item.created_at,
        };

        sync_fts(&mut tx, &summary, "").await?;
        tx.commit().await.map_err(map_sqlx_err)?;

        Ok(summary)
    }

    async fn get_item(&self, owner_id: &str, id: &str) -> CoreResult<Option<ItemDetail>> {
        let row = sqlx::query(SELECT_ITEM_BY_ID_AND_OWNER)
            .bind(id)
            .bind(owner_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_err)?;

        let Some(row) = row else {
            return Ok(None);
        };

        let summary = row_to_item_summary(&row)?;

        let blob_rows = sqlx::query(SELECT_BLOBS_BY_ITEM)
            .bind(id)
            .bind(owner_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_err)?;

        let mut blobs = Vec::with_capacity(blob_rows.len());
        for blob_row in &blob_rows {
            blobs.push(row_to_stored_blob(blob_row)?.summary);
        }

        let enrichment_rows = sqlx::query(
            "SELECT item_id, plugin_id, stage, detected_kind, title, summary, extracted_text,
                    category, auto_tags_json, confidence, data_json, error, updated_at
             FROM item_enrichments
             WHERE item_id = ?
             ORDER BY updated_at DESC, plugin_id ASC",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        let mut enrichments = Vec::with_capacity(enrichment_rows.len());
        for e_row in &enrichment_rows {
            enrichments.push(row_to_enrichment(e_row)?);
        }

        Ok(Some(ItemDetail {
            summary,
            blobs,
            enrichments,
        }))
    }

    async fn update_item(
        &self,
        owner_id: &str,
        id: &str,
        patch: ItemPatch,
    ) -> CoreResult<ItemSummary> {
        let mut tx = self.begin_write().await?;

        let existing_row = sqlx::query(SELECT_ITEM_BY_ID_AND_OWNER)
            .bind(id)
            .bind(owner_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_err)?;

        let Some(existing_row) = existing_row else {
            return Err(CoreError::NotFound(format!("item {id}")));
        };

        let mut summary = row_to_item_summary(&existing_row)?;
        let note_changed = !patch.user_note.is_missing();
        let title_changed = !patch.user_title.is_missing();
        let category_changed = !patch.user_category.is_missing();
        let tags_changed = patch.user_tags.is_some() || patch.removed_tags.is_some();
        let preview_changed = !patch.preview_blob_id.is_missing();

        apply_patch_field(&mut summary.user_note, patch.user_note);
        apply_patch_field(&mut summary.user_title, patch.user_title);
        apply_patch_field(&mut summary.user_category, patch.user_category);
        apply_patch_field(&mut summary.preview_blob_id, patch.preview_blob_id);
        if let Some(tags) = patch.user_tags {
            let previous = std::mem::replace(&mut summary.user_tags, normalize_tags(&tags));
            summary
                .removed_tags
                .retain(|tag| previous.contains(tag) || !summary.user_tags.contains(tag));
        }
        if let Some(tags) = patch.removed_tags {
            summary.removed_tags = normalize_tags(&tags);
        }
        if let Some(visibility) = patch.visibility {
            summary.visibility = visibility;
        }
        if let Some(status) = patch.status {
            summary.status = status;
        }
        summary.updated_at = patch.updated_at;
        if preview_changed {
            (summary.preview_width, summary.preview_height) =
                fetch_preview_dimensions(&mut tx, owner_id, summary.preview_blob_id.as_deref())
                    .await?;
        }

        let extracted_for_fts = if note_changed || title_changed || category_changed || tags_changed
        {
            let enrichments = fetch_enrichments_tx(&mut tx, id).await?;
            let resolved = resolve_enrichments(&user_overrides(&summary), &enrichments, &[]);
            if title_changed {
                summary.resolved_title = resolved.title;
            }
            if category_changed {
                summary.resolved_category = resolved.category;
            }
            if tags_changed {
                summary.resolved_tags = resolved.tags;
            }
            Some(resolved.extracted_text)
        } else {
            None
        };

        let user_tags_json = encode_json(&summary.user_tags, "user_tags")?;
        let removed_tags_json = encode_json(&summary.removed_tags, "removed_tags")?;
        let resolved_tags_json = encode_json(&summary.resolved_tags, "resolved_tags")?;

        sqlx::query(
            "UPDATE items
             SET user_note = ?, user_title = ?, user_category = ?, user_tags_json = ?,
                 removed_tags_json = ?, visibility = ?, status = ?, resolved_title = ?,
                 resolved_category = ?, resolved_tags_json = ?, preview_blob_id = ?,
                 updated_at = ?
             WHERE id = ? AND owner_id = ?",
        )
        .bind(&summary.user_note)
        .bind(&summary.user_title)
        .bind(&summary.user_category)
        .bind(&user_tags_json)
        .bind(&removed_tags_json)
        .bind(summary.visibility.as_str())
        .bind(summary.status.as_str())
        .bind(&summary.resolved_title)
        .bind(&summary.resolved_category)
        .bind(&resolved_tags_json)
        .bind(&summary.preview_blob_id)
        .bind(summary.updated_at)
        .bind(id)
        .bind(owner_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_err)?;

        if let Some(extracted_text) = extracted_for_fts {
            sync_fts(&mut tx, &summary, &extracted_text).await?;
        }
        tx.commit().await.map_err(map_sqlx_err)?;

        Ok(summary)
    }

    async fn delete_item(
        &self,
        owner_id: &str,
        id: &str,
        mode: DeleteMode,
        now_ms: i64,
    ) -> CoreResult<DeleteOutcome> {
        let mut tx = self.begin_write().await?;

        let candidate_keys = match mode {
            DeleteMode::Soft => Vec::new(),
            DeleteMode::Hard => {
                let rows = sqlx::query(
                    "SELECT DISTINCT storage_key FROM blobs WHERE item_id = ? AND owner_id = ?",
                )
                .bind(id)
                .bind(owner_id)
                .fetch_all(&mut *tx)
                .await
                .map_err(map_sqlx_err)?;
                rows.iter()
                    .map(|row| row.try_get("storage_key").map_err(map_sqlx_err))
                    .collect::<CoreResult<Vec<String>>>()?
            }
        };

        let affected = match mode {
            DeleteMode::Soft => sqlx::query(
                "UPDATE items SET deleted_at = ?, updated_at = ?
                 WHERE id = ? AND owner_id = ? AND deleted_at IS NULL",
            )
            .bind(now_ms)
            .bind(now_ms)
            .bind(id)
            .bind(owner_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_err)?
            .rows_affected(),
            DeleteMode::Hard => sqlx::query("DELETE FROM items WHERE id = ? AND owner_id = ?")
                .bind(id)
                .bind(owner_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_err)?
                .rows_affected(),
        };

        let mut unreferenced_blob_keys = Vec::new();
        if affected > 0 {
            sqlx::query("DELETE FROM items_fts WHERE item_id = ? AND owner_id = ?")
                .bind(id)
                .bind(owner_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_err)?;

            if mode == DeleteMode::Soft {
                sqlx::query(
                    "DELETE FROM jobs WHERE item_id = ? AND owner_id = ? AND status = 'queued'",
                )
                .bind(id)
                .bind(owner_id)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_err)?;
            }

            unreferenced_blob_keys = unreferenced_keys(&mut tx, candidate_keys).await?;
        }

        tx.commit().await.map_err(map_sqlx_err)?;
        Ok(DeleteOutcome {
            deleted: affected > 0,
            unreferenced_blob_keys,
        })
    }

    async fn empty_trash(&self, owner_id: &str) -> CoreResult<EmptyTrashOutcome> {
        let mut tx = self.begin_write().await?;

        let deleted_ids = sqlx::query(
            "SELECT id FROM items WHERE owner_id = ? AND deleted_at IS NOT NULL
             ORDER BY deleted_at DESC, id DESC",
        )
        .bind(owner_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_err)?
        .iter()
        .map(|row| row.try_get("id").map_err(map_sqlx_err))
        .collect::<CoreResult<Vec<String>>>()?;

        if deleted_ids.is_empty() {
            tx.commit().await.map_err(map_sqlx_err)?;
            return Ok(EmptyTrashOutcome::default());
        }

        let candidate_keys = sqlx::query(
            "SELECT DISTINCT b.storage_key FROM blobs b
             INNER JOIN items i ON i.id = b.item_id
             WHERE i.owner_id = ? AND i.deleted_at IS NOT NULL",
        )
        .bind(owner_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_err)?
        .iter()
        .map(|row| row.try_get("storage_key").map_err(map_sqlx_err))
        .collect::<CoreResult<Vec<String>>>()?;

        sqlx::query(
            "DELETE FROM items_fts WHERE owner_id = ? AND item_id IN (
                 SELECT id FROM items WHERE owner_id = ? AND deleted_at IS NOT NULL
             )",
        )
        .bind(owner_id)
        .bind(owner_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_err)?;

        sqlx::query("DELETE FROM items WHERE owner_id = ? AND deleted_at IS NOT NULL")
            .bind(owner_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_err)?;

        let unreferenced_blob_keys = unreferenced_keys(&mut tx, candidate_keys).await?;
        tx.commit().await.map_err(map_sqlx_err)?;

        Ok(EmptyTrashOutcome {
            deleted_ids,
            unreferenced_blob_keys,
        })
    }

    async fn restore_item(
        &self,
        owner_id: &str,
        id: &str,
        now_ms: i64,
    ) -> CoreResult<Option<ItemSummary>> {
        let mut tx = self.begin_write().await?;

        let restored = sqlx::query(
            "UPDATE items SET deleted_at = NULL, updated_at = ?
             WHERE id = ? AND owner_id = ? AND deleted_at IS NOT NULL",
        )
        .bind(now_ms)
        .bind(id)
        .bind(owner_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_err)?
        .rows_affected();

        if restored == 0 {
            return Ok(None);
        }

        let row = sqlx::query(SELECT_ITEM_BY_ID_AND_OWNER)
            .bind(id)
            .bind(owner_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_err)?;
        let summary = row_to_item_summary(&row)?;
        let enrichments = fetch_enrichments_tx(&mut tx, id).await?;
        sync_fts(&mut tx, &summary, &collect_extracted_text(&enrichments)).await?;
        tx.commit().await.map_err(map_sqlx_err)?;

        Ok(Some(summary))
    }

    async fn find_active_by_source_url(
        &self,
        owner_id: &str,
        source_url: &str,
    ) -> CoreResult<Option<ItemSummary>> {
        sqlx::query(SELECT_LATEST_ITEM_BY_URL)
            .bind(owner_id)
            .bind(source_url)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_err)?
            .as_ref()
            .map(row_to_item_summary)
            .transpose()
    }

    async fn upsert_enrichment(&self, enrichment: EnrichmentInput) -> CoreResult<()> {
        let auto_tags = normalize_tags(&enrichment.auto_tags);
        let auto_tags_json = encode_json(&auto_tags, "auto_tags")?;
        let data_json = encode_json(&enrichment.data, "data")?;

        sqlx::query(
            "INSERT INTO item_enrichments (
                item_id, plugin_id, stage, detected_kind, title, summary, extracted_text,
                category, auto_tags_json, confidence, data_json, error, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(item_id, plugin_id, stage) DO UPDATE SET
                detected_kind = excluded.detected_kind,
                title = excluded.title,
                summary = excluded.summary,
                extracted_text = excluded.extracted_text,
                category = excluded.category,
                auto_tags_json = excluded.auto_tags_json,
                confidence = excluded.confidence,
                data_json = excluded.data_json,
                error = excluded.error,
                updated_at = excluded.updated_at",
        )
        .bind(&enrichment.item_id)
        .bind(&enrichment.plugin_id)
        .bind(enrichment.stage.as_str())
        .bind(&enrichment.detected_kind)
        .bind(&enrichment.title)
        .bind(&enrichment.summary)
        .bind(&enrichment.extracted_text)
        .bind(&enrichment.category)
        .bind(&auto_tags_json)
        .bind(enrichment.confidence)
        .bind(&data_json)
        .bind(&enrichment.error)
        .bind(enrichment.updated_at)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        Ok(())
    }

    async fn delete_enrichments(&self, item_id: &str, plugin_id: Option<&str>) -> CoreResult<()> {
        match plugin_id {
            Some(pid) => {
                sqlx::query("DELETE FROM item_enrichments WHERE item_id = ? AND plugin_id = ?")
                    .bind(item_id)
                    .bind(pid)
                    .execute(&self.pool)
                    .await
                    .map_err(map_sqlx_err)?;
            }
            None => {
                sqlx::query("DELETE FROM item_enrichments WHERE item_id = ?")
                    .bind(item_id)
                    .execute(&self.pool)
                    .await
                    .map_err(map_sqlx_err)?;
            }
        }
        Ok(())
    }

    async fn recompute_resolved(
        &self,
        item_id: &str,
        plugin_priority: &[String],
        now_ms: i64,
    ) -> CoreResult<ItemSummary> {
        let mut tx = self.begin_write().await?;

        let row = sqlx::query(SELECT_ITEM_BY_ID)
            .bind(item_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_err)?;

        let Some(row) = row else {
            return Err(CoreError::NotFound(format!("item {item_id}")));
        };

        let mut summary = row_to_item_summary(&row)?;
        let enrichments = fetch_enrichments_tx(&mut tx, item_id).await?;
        let resolved =
            resolve_enrichments(&user_overrides(&summary), &enrichments, plugin_priority);

        summary.resolved_kind = resolved.kind;
        summary.resolved_title = resolved.title;
        summary.resolved_summary = resolved.summary;
        summary.resolved_category = resolved.category;
        summary.resolved_tags = resolved.tags;
        summary.updated_at = now_ms;

        let resolved_tags_json = encode_json(&summary.resolved_tags, "resolved_tags")?;

        sqlx::query(
            "UPDATE items
             SET resolved_kind = ?, resolved_title = ?, resolved_summary = ?,
                 resolved_category = ?, resolved_tags_json = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(&summary.resolved_kind)
        .bind(&summary.resolved_title)
        .bind(&summary.resolved_summary)
        .bind(&summary.resolved_category)
        .bind(&resolved_tags_json)
        .bind(summary.updated_at)
        .bind(item_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_err)?;

        sync_fts(&mut tx, &summary, &resolved.extracted_text).await?;
        tx.commit().await.map_err(map_sqlx_err)?;

        Ok(summary)
    }

    async fn facets(&self, owner_id: &str) -> CoreResult<VaultFacets> {
        let mut tx = self.pool.begin().await.map_err(map_sqlx_err)?;

        let totals = sqlx::query(FACET_TOTALS)
            .bind(owner_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_err)?;
        let total = facet_count(totals.try_get("total").map_err(map_sqlx_err)?)?;
        let trash = facet_count(totals.try_get("trash").map_err(map_sqlx_err)?)?;

        let categories = fetch_facet_counts(&mut tx, FACET_CATEGORIES, owner_id).await?;
        let tags = fetch_facet_counts(&mut tx, FACET_TAGS, owner_id).await?;
        let kinds = fetch_facet_counts(&mut tx, FACET_KINDS, owner_id).await?;

        tx.commit().await.map_err(map_sqlx_err)?;

        Ok(VaultFacets {
            total,
            trash,
            categories,
            tags,
            kinds,
        })
    }

    async fn search(&self, owner_id: &str, query: SearchQuery) -> CoreResult<Page<ItemSummary>> {
        let mut text_terms = query.text;
        let mut filters = query.filters;
        let manual_collection_id =
            match resolve_collection_scope(&self.pool, owner_id, query.collection_id.as_deref())
                .await?
            {
                CollectionScope::None => None,
                CollectionScope::Manual(cid) => Some(cid),
                CollectionScope::Smart(smart) => {
                    text_terms.extend(smart.text);
                    filters.extend(smart.filters);
                    None
                }
            };

        let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let fetch_limit = i64::from(limit) + 1;

        let (sort_column, deleted_filter) = if query.deleted {
            ("i.deleted_at", " AND i.deleted_at IS NOT NULL")
        } else {
            ("i.created_at", " AND i.deleted_at IS NULL")
        };

        let mut qb = QueryBuilder::<Sqlite>::new(
            "SELECT i.id, i.owner_id, i.source_url, i.raw_text, i.user_note, i.user_title,
                    i.user_category, i.user_tags_json, i.removed_tags_json, i.visibility,
                    i.status, i.resolved_kind, i.resolved_title, i.resolved_summary,
                    i.resolved_category, i.resolved_tags_json, i.preview_blob_id,
                    pb.width AS preview_width, pb.height AS preview_height,
                    i.created_at, i.updated_at, ",
        );
        qb.push(sort_column);
        qb.push(
            " AS sort_key FROM items i LEFT JOIN blobs pb ON pb.id = i.preview_blob_id \
             WHERE i.owner_id = ",
        );
        qb.push_bind(owner_id);
        qb.push(deleted_filter);

        if let Some(cid) = manual_collection_id {
            qb.push(" AND EXISTS (SELECT 1 FROM collection_items ci WHERE ci.collection_id = ");
            qb.push_bind(cid);
            qb.push(" AND ci.item_id = i.id)");
        }

        if !text_terms.is_empty() {
            let fts_query = build_fts_query(&text_terms);
            qb.push(" AND i.id IN (SELECT item_id FROM items_fts WHERE owner_id = ");
            qb.push_bind(owner_id);
            qb.push(" AND items_fts MATCH ");
            qb.push_bind(fts_query);
            qb.push(")");
        }

        for term in filters {
            apply_filter(&mut qb, term)?;
        }

        if let Some(cursor) = query.cursor.as_deref() {
            let (sort_key, id) = decode_cursor(cursor)?;
            qb.push(format_args!(" AND ({sort_column} < "));
            qb.push_bind(sort_key);
            qb.push(format_args!(" OR ({sort_column} = "));
            qb.push_bind(sort_key);
            qb.push(" AND i.id < ");
            qb.push_bind(id);
            qb.push("))");
        }

        qb.push(format_args!(
            " ORDER BY {sort_column} DESC, i.id DESC LIMIT "
        ));
        qb.push_bind(fetch_limit);

        let rows = qb
            .build()
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_err)?;

        let limit_usize = usize::try_from(limit)
            .map_err(|e| CoreError::Internal(format!("limit overflow: {e}")))?;
        let has_more = rows.len() > limit_usize;
        let page_rows = &rows[..rows.len().min(limit_usize)];

        let items = page_rows
            .iter()
            .map(row_to_item_summary)
            .collect::<CoreResult<Vec<_>>>()?;

        let next_cursor = match page_rows.last() {
            Some(last) if has_more => {
                let sort_key: i64 = last.try_get("sort_key").map_err(map_sqlx_err)?;
                let id: String = last.try_get("id").map_err(map_sqlx_err)?;
                Some(format!("{sort_key}:{id}"))
            }
            _ => None,
        };

        Ok(Page { items, next_cursor })
    }

    async fn create_blob_meta(&self, blob: NewBlob) -> CoreResult<StoredBlob> {
        let byte_size = i64::try_from(blob.byte_size)
            .map_err(|_| CoreError::InvalidInput("blob byte_size exceeds i64".to_string()))?;
        let width = blob.width.map(i64::from);
        let height = blob.height.map(i64::from);

        sqlx::query(
            "INSERT INTO blobs (
                id, owner_id, item_id, role, mime_type, byte_size, sha256,
                filename, width, height, storage_key, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&blob.id)
        .bind(&blob.owner_id)
        .bind(&blob.item_id)
        .bind(blob.role.as_str())
        .bind(&blob.mime_type)
        .bind(byte_size)
        .bind(&blob.sha256)
        .bind(&blob.filename)
        .bind(width)
        .bind(height)
        .bind(&blob.storage_key)
        .bind(blob.created_at)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        Ok(StoredBlob {
            summary: BlobSummary {
                id: blob.id,
                item_id: blob.item_id,
                role: blob.role,
                mime_type: blob.mime_type,
                byte_size: blob.byte_size,
                sha256: blob.sha256,
                filename: blob.filename,
                width: blob.width,
                height: blob.height,
                created_at: blob.created_at,
            },
            owner_id: blob.owner_id,
            storage_key: blob.storage_key,
        })
    }

    async fn get_blob_meta(&self, owner_id: &str, id: &str) -> CoreResult<Option<StoredBlob>> {
        let row = sqlx::query(SELECT_BLOB_BY_ID)
            .bind(id)
            .bind(owner_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_err)?;

        row.as_ref().map(row_to_stored_blob).transpose()
    }

    async fn find_blob_by_sha(&self, owner_id: &str, sha256: &str) -> CoreResult<Option<String>> {
        let row =
            sqlx::query("SELECT storage_key FROM blobs WHERE owner_id = ? AND sha256 = ? LIMIT 1")
                .bind(owner_id)
                .bind(sha256)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_sqlx_err)?;

        match row {
            Some(r) => Ok(Some(r.try_get("storage_key").map_err(map_sqlx_err)?)),
            None => Ok(None),
        }
    }
}

async fn unreferenced_keys(
    conn: &mut SqliteConnection,
    candidates: Vec<String>,
) -> CoreResult<Vec<String>> {
    let mut unreferenced = Vec::new();
    for key in candidates {
        let referenced = sqlx::query("SELECT 1 FROM blobs WHERE storage_key = ? LIMIT 1")
            .bind(&key)
            .fetch_optional(&mut *conn)
            .await
            .map_err(map_sqlx_err)?
            .is_some();
        if !referenced {
            unreferenced.push(key);
        }
    }
    Ok(unreferenced)
}

async fn resolve_collection_scope(
    pool: &sqlx::SqlitePool,
    owner_id: &str,
    collection_id: Option<&str>,
) -> CoreResult<CollectionScope> {
    let Some(collection_id) = collection_id else {
        return Ok(CollectionScope::None);
    };

    let row = sqlx::query("SELECT kind, query FROM collections WHERE id = ? AND owner_id = ?")
        .bind(collection_id)
        .bind(owner_id)
        .fetch_optional(pool)
        .await
        .map_err(map_sqlx_err)?;

    let Some(row) = row else {
        return Err(CoreError::NotFound(format!("collection {collection_id}")));
    };

    let kind_str: String = row.try_get("kind").map_err(map_sqlx_err)?;
    let kind = CollectionKind::parse(&kind_str)
        .ok_or_else(|| CoreError::Storage(format!("invalid collection kind: {kind_str}")))?;

    match kind {
        CollectionKind::Manual => Ok(CollectionScope::Manual(collection_id.to_string())),
        CollectionKind::Smart => {
            let smart_q: Option<String> = row.try_get("query").map_err(map_sqlx_err)?;
            Ok(CollectionScope::Smart(
                smart_q.as_deref().map_or_default(parse_search_query),
            ))
        }
    }
}

async fn fetch_facet_counts(
    conn: &mut SqliteConnection,
    sql: &str,
    owner_id: &str,
) -> CoreResult<Vec<FacetCount>> {
    let rows = sqlx::query(sql)
        .bind(owner_id)
        .fetch_all(conn)
        .await
        .map_err(map_sqlx_err)?;
    rows.iter()
        .map(|row| {
            Ok(FacetCount {
                name: row.try_get("name").map_err(map_sqlx_err)?,
                count: facet_count(row.try_get("count").map_err(map_sqlx_err)?)?,
            })
        })
        .collect()
}

fn facet_count(raw: i64) -> CoreResult<u64> {
    u64::try_from(raw).map_err(|_| CoreError::Storage(format!("negative facet count: {raw}")))
}

fn apply_patch_field(target: &mut Option<String>, patch: PatchField<String>) {
    match patch {
        PatchField::Missing => {}
        PatchField::Null => *target = None,
        PatchField::Value(value) => *target = Some(value),
    }
}

fn user_overrides(summary: &ItemSummary) -> UserOverrides<'_> {
    UserOverrides {
        title: summary.user_title.as_deref(),
        category: summary.user_category.as_deref(),
        tags: &summary.user_tags,
        removed_tags: &summary.removed_tags,
    }
}

async fn sync_fts(
    tx: &mut Transaction<'_, Sqlite>,
    summary: &ItemSummary,
    extracted_text: &str,
) -> CoreResult<()> {
    sqlx::query("DELETE FROM items_fts WHERE item_id = ? AND owner_id = ?")
        .bind(&summary.id)
        .bind(&summary.owner_id)
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_err)?;

    let tags_joined = summary.resolved_tags.join(" ");

    sqlx::query(
        "INSERT INTO items_fts (
            item_id, owner_id, title, summary, user_note, raw_text, extracted_text, tags, source_url
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&summary.id)
    .bind(&summary.owner_id)
    .bind(summary.resolved_title.as_deref().unwrap_or(""))
    .bind(summary.resolved_summary.as_deref().unwrap_or(""))
    .bind(summary.user_note.as_deref().unwrap_or(""))
    .bind(summary.raw_text.as_deref().unwrap_or(""))
    .bind(extracted_text)
    .bind(&tags_joined)
    .bind(summary.source_url.as_deref().unwrap_or(""))
    .execute(&mut **tx)
    .await
    .map_err(map_sqlx_err)?;

    Ok(())
}

async fn fetch_enrichments_tx(
    tx: &mut Transaction<'_, Sqlite>,
    item_id: &str,
) -> CoreResult<Vec<EnrichmentRecord>> {
    let rows = sqlx::query(
        "SELECT item_id, plugin_id, stage, detected_kind, title, summary, extracted_text,
                category, auto_tags_json, confidence, data_json, error, updated_at
         FROM item_enrichments
         WHERE item_id = ?
         ORDER BY updated_at DESC, plugin_id ASC",
    )
    .bind(item_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(map_sqlx_err)?;

    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(row_to_enrichment(row)?);
    }
    Ok(out)
}

fn collect_extracted_text(enrichments: &[EnrichmentRecord]) -> String {
    enrichments
        .iter()
        .filter(|e| e.error.is_none())
        .filter_map(|e| e.extracted_text.as_deref().map(str::trim))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn build_fts_query(terms: &[String]) -> String {
    terms
        .iter()
        .map(|term| {
            let (word, prefix) = match term.strip_suffix('*') {
                Some(word) if word.ends_with(char::is_alphanumeric) => (word, "*"),
                _ => (term.as_str(), ""),
            };
            let escaped = word.replace('"', "\"\"");
            format!("\"{escaped}\"{prefix}")
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn extract_domain(raw_url: &str) -> Option<String> {
    url::Url::parse(raw_url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_ascii_lowercase))
}

fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn apply_filter(qb: &mut QueryBuilder<'_, Sqlite>, term: FilterTerm) -> CoreResult<()> {
    match term.filter {
        SearchFilter::Kind(value) => {
            if term.negated {
                qb.push(" AND i.resolved_kind != ");
            } else {
                qb.push(" AND i.resolved_kind = ");
            }
            qb.push_bind(value);
        }
        SearchFilter::Category(value) => {
            if term.negated {
                qb.push(" AND (i.resolved_category IS NULL OR i.resolved_category != ");
                qb.push_bind(value);
                qb.push(")");
            } else {
                qb.push(" AND i.resolved_category = ");
                qb.push_bind(value);
            }
        }
        SearchFilter::Tag(value) => {
            if term.negated {
                qb.push(
                    " AND NOT EXISTS (SELECT 1 FROM json_each(i.resolved_tags_json) WHERE value = ",
                );
            } else {
                qb.push(
                    " AND EXISTS (SELECT 1 FROM json_each(i.resolved_tags_json) WHERE value = ",
                );
            }
            qb.push_bind(value);
            qb.push(")");
        }
        SearchFilter::Domain(domain) => {
            let sub_pattern = format!("%.{}", escape_like(&domain));
            if term.negated {
                qb.push(" AND (i.source_domain IS NULL OR NOT (i.source_domain = ");
                qb.push_bind(domain);
                qb.push(" OR i.source_domain LIKE ");
                qb.push_bind(sub_pattern);
                qb.push(" ESCAPE '\\'))");
            } else {
                qb.push(" AND (i.source_domain = ");
                qb.push_bind(domain);
                qb.push(" OR i.source_domain LIKE ");
                qb.push_bind(sub_pattern);
                qb.push(" ESCAPE '\\')");
            }
        }
        SearchFilter::HasBlob => {
            if term.negated {
                qb.push(" AND NOT EXISTS (SELECT 1 FROM blobs b WHERE b.item_id = i.id)");
            } else {
                qb.push(" AND EXISTS (SELECT 1 FROM blobs b WHERE b.item_id = i.id)");
            }
        }
        SearchFilter::Status(value) => {
            if term.negated {
                qb.push(" AND i.status != ");
            } else {
                qb.push(" AND i.status = ");
            }
            qb.push_bind(value);
        }
        SearchFilter::Untagged => {
            if term.negated {
                qb.push(" AND EXISTS (");
            } else {
                qb.push(" AND NOT EXISTS (");
            }
            qb.push(
                "SELECT 1 FROM json_each(i.resolved_tags_json) WHERE type = 'text' AND value != '')",
            );
        }
        SearchFilter::HasNote => {
            if term.negated {
                qb.push(" AND (i.user_note IS NULL OR trim(i.user_note) = '')");
            } else {
                qb.push(" AND i.user_note IS NOT NULL AND trim(i.user_note) != ''");
            }
        }
        SearchFilter::After(raw) => {
            let ts = parse_timestamp_ms(&raw)?;
            if term.negated {
                qb.push(" AND i.created_at < ");
            } else {
                qb.push(" AND i.created_at >= ");
            }
            qb.push_bind(ts);
        }
        SearchFilter::Before(raw) => {
            let ts = parse_timestamp_ms(&raw)?;
            if term.negated {
                qb.push(" AND i.created_at >= ");
            } else {
                qb.push(" AND i.created_at < ");
            }
            qb.push_bind(ts);
        }
    }
    Ok(())
}

fn parse_timestamp_ms(raw: &str) -> CoreResult<i64> {
    if let Ok(ms) = raw.parse::<i64>() {
        return Ok(ms);
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Ok(dt.timestamp_millis());
    }
    if let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        && let Some(dt) = date.and_hms_opt(0, 0, 0)
    {
        return Ok(dt.and_utc().timestamp_millis());
    }
    Err(CoreError::InvalidInput(format!(
        "invalid date filter: {raw}"
    )))
}

fn decode_cursor(cursor: &str) -> CoreResult<(i64, String)> {
    let Some((ts_str, id)) = cursor.split_once(':') else {
        return Err(CoreError::InvalidInput(format!("invalid cursor: {cursor}")));
    };
    let ts = ts_str
        .parse::<i64>()
        .map_err(|_| CoreError::InvalidInput(format!("invalid cursor: {cursor}")))?;
    if id.is_empty() {
        return Err(CoreError::InvalidInput(format!("invalid cursor: {cursor}")));
    }
    Ok((ts, id.to_string()))
}

fn row_to_item_summary(row: &SqliteRow) -> CoreResult<ItemSummary> {
    let user_tags_json: String = row.try_get("user_tags_json").map_err(map_sqlx_err)?;
    let removed_tags_json: String = row.try_get("removed_tags_json").map_err(map_sqlx_err)?;
    let resolved_tags_json: String = row.try_get("resolved_tags_json").map_err(map_sqlx_err)?;
    let visibility_str: String = row.try_get("visibility").map_err(map_sqlx_err)?;
    let status_str: String = row.try_get("status").map_err(map_sqlx_err)?;

    let visibility = Visibility::parse(&visibility_str)
        .ok_or_else(|| CoreError::Storage(format!("invalid visibility: {visibility_str}")))?;
    let status = ItemStatus::parse(&status_str)
        .ok_or_else(|| CoreError::Storage(format!("invalid item status: {status_str}")))?;

    Ok(ItemSummary {
        id: row.try_get("id").map_err(map_sqlx_err)?,
        owner_id: row.try_get("owner_id").map_err(map_sqlx_err)?,
        source_url: row.try_get("source_url").map_err(map_sqlx_err)?,
        raw_text: row.try_get("raw_text").map_err(map_sqlx_err)?,
        user_note: row.try_get("user_note").map_err(map_sqlx_err)?,
        user_title: row.try_get("user_title").map_err(map_sqlx_err)?,
        user_category: row.try_get("user_category").map_err(map_sqlx_err)?,
        user_tags: decode_json(&user_tags_json, "user_tags_json")?,
        removed_tags: decode_json(&removed_tags_json, "removed_tags_json")?,
        visibility,
        status,
        resolved_kind: row.try_get("resolved_kind").map_err(map_sqlx_err)?,
        resolved_title: row.try_get("resolved_title").map_err(map_sqlx_err)?,
        resolved_summary: row.try_get("resolved_summary").map_err(map_sqlx_err)?,
        resolved_category: row.try_get("resolved_category").map_err(map_sqlx_err)?,
        resolved_tags: decode_json(&resolved_tags_json, "resolved_tags_json")?,
        preview_blob_id: row.try_get("preview_blob_id").map_err(map_sqlx_err)?,
        preview_width: dimension(row, "preview_width")?,
        preview_height: dimension(row, "preview_height")?,
        created_at: row.try_get("created_at").map_err(map_sqlx_err)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_err)?,
    })
}

async fn fetch_preview_dimensions(
    conn: &mut SqliteConnection,
    owner_id: &str,
    blob_id: Option<&str>,
) -> CoreResult<(Option<u32>, Option<u32>)> {
    let Some(blob_id) = blob_id else {
        return Ok((None, None));
    };
    let row = sqlx::query(
        "SELECT width AS preview_width, height AS preview_height
         FROM blobs WHERE id = ? AND owner_id = ?",
    )
    .bind(blob_id)
    .bind(owner_id)
    .fetch_optional(conn)
    .await
    .map_err(map_sqlx_err)?;
    match row {
        Some(row) => Ok((
            dimension(&row, "preview_width")?,
            dimension(&row, "preview_height")?,
        )),
        None => Ok((None, None)),
    }
}

fn dimension(row: &SqliteRow, column: &str) -> CoreResult<Option<u32>> {
    let value: Option<i64> = row.try_get(column).map_err(map_sqlx_err)?;
    Ok(value.and_then(|v| u32::try_from(v).ok()))
}

fn row_to_stored_blob(row: &SqliteRow) -> CoreResult<StoredBlob> {
    let role_str: String = row.try_get("role").map_err(map_sqlx_err)?;
    let role = BlobRole::parse(&role_str)
        .ok_or_else(|| CoreError::Storage(format!("invalid blob role: {role_str}")))?;
    let byte_size_i64: i64 = row.try_get("byte_size").map_err(map_sqlx_err)?;
    let byte_size = u64::try_from(byte_size_i64)
        .map_err(|_| CoreError::Storage(format!("negative blob byte_size: {byte_size_i64}")))?;
    let width_i64: Option<i64> = row.try_get("width").map_err(map_sqlx_err)?;
    let height_i64: Option<i64> = row.try_get("height").map_err(map_sqlx_err)?;

    let width = width_i64
        .map(u32::try_from)
        .transpose()
        .map_err(|_| CoreError::Storage("invalid blob width".to_string()))?;
    let height = height_i64
        .map(u32::try_from)
        .transpose()
        .map_err(|_| CoreError::Storage("invalid blob height".to_string()))?;

    Ok(StoredBlob {
        summary: BlobSummary {
            id: row.try_get("id").map_err(map_sqlx_err)?,
            item_id: row.try_get("item_id").map_err(map_sqlx_err)?,
            role,
            mime_type: row.try_get("mime_type").map_err(map_sqlx_err)?,
            byte_size,
            sha256: row.try_get("sha256").map_err(map_sqlx_err)?,
            filename: row.try_get("filename").map_err(map_sqlx_err)?,
            width,
            height,
            created_at: row.try_get("created_at").map_err(map_sqlx_err)?,
        },
        owner_id: row.try_get("owner_id").map_err(map_sqlx_err)?,
        storage_key: row.try_get("storage_key").map_err(map_sqlx_err)?,
    })
}

fn row_to_enrichment(row: &SqliteRow) -> CoreResult<EnrichmentRecord> {
    let stage_str: String = row.try_get("stage").map_err(map_sqlx_err)?;
    let stage = JobStage::parse(&stage_str)
        .ok_or_else(|| CoreError::Storage(format!("invalid job stage: {stage_str}")))?;
    let auto_tags_json: String = row.try_get("auto_tags_json").map_err(map_sqlx_err)?;
    let data_json: String = row.try_get("data_json").map_err(map_sqlx_err)?;
    let data: Value = decode_json(&data_json, "data_json")?;

    Ok(EnrichmentRecord {
        item_id: row.try_get("item_id").map_err(map_sqlx_err)?,
        plugin_id: row.try_get("plugin_id").map_err(map_sqlx_err)?,
        stage,
        detected_kind: row.try_get("detected_kind").map_err(map_sqlx_err)?,
        title: row.try_get("title").map_err(map_sqlx_err)?,
        summary: row.try_get("summary").map_err(map_sqlx_err)?,
        extracted_text: row.try_get("extracted_text").map_err(map_sqlx_err)?,
        category: row.try_get("category").map_err(map_sqlx_err)?,
        auto_tags: decode_json(&auto_tags_json, "auto_tags_json")?,
        confidence: row.try_get("confidence").map_err(map_sqlx_err)?,
        data,
        error: row.try_get("error").map_err(map_sqlx_err)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_err)?,
    })
}
