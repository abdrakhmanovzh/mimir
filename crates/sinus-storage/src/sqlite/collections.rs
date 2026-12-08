use async_trait::async_trait;
use sinus_core::{CollectionPatch, CollectionStore, CoreError, CoreResult, NewCollection};
use sinus_protocol::{CollectionKind, CollectionSummary, PatchField, Visibility};
use sqlx::{Row, sqlite::SqliteRow};

use crate::sqlite::{SqliteStorage, map_sqlx_err};

const SELECT_COLLECTION_BY_ID: &str =
    "SELECT id, owner_id, name, kind, query, visibility, created_at, updated_at
     FROM collections WHERE id = ? AND owner_id = ?";

const SELECT_COLLECTIONS_BY_OWNER: &str =
    "SELECT id, owner_id, name, kind, query, visibility, created_at, updated_at
     FROM collections WHERE owner_id = ? ORDER BY created_at DESC, id DESC";

#[async_trait]
impl CollectionStore for SqliteStorage {
    async fn create_collection(&self, collection: NewCollection) -> CoreResult<CollectionSummary> {
        sqlx::query(
            "INSERT INTO collections (id, owner_id, name, kind, query, visibility, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&collection.id)
        .bind(&collection.owner_id)
        .bind(&collection.name)
        .bind(collection.kind.as_str())
        .bind(&collection.query)
        .bind(collection.visibility.as_str())
        .bind(collection.created_at)
        .bind(collection.created_at)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        Ok(CollectionSummary {
            id: collection.id,
            owner_id: collection.owner_id,
            name: collection.name,
            kind: collection.kind,
            query: collection.query,
            visibility: collection.visibility,
            created_at: collection.created_at,
            updated_at: collection.created_at,
        })
    }

    async fn list_collections(&self, owner_id: &str) -> CoreResult<Vec<CollectionSummary>> {
        let rows = sqlx::query(SELECT_COLLECTIONS_BY_OWNER)
            .bind(owner_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push(row_to_collection(row)?);
        }
        Ok(out)
    }

    async fn get_collection(
        &self,
        owner_id: &str,
        id: &str,
    ) -> CoreResult<Option<CollectionSummary>> {
        let row = sqlx::query(SELECT_COLLECTION_BY_ID)
            .bind(id)
            .bind(owner_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_err)?;

        row.as_ref().map(row_to_collection).transpose()
    }

    async fn update_collection(
        &self,
        owner_id: &str,
        id: &str,
        patch: CollectionPatch,
    ) -> CoreResult<CollectionSummary> {
        let mut tx = self.pool.begin().await.map_err(map_sqlx_err)?;

        let row = sqlx::query(SELECT_COLLECTION_BY_ID)
            .bind(id)
            .bind(owner_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx_err)?;

        let Some(row) = row else {
            return Err(CoreError::NotFound(format!("collection {id}")));
        };

        let mut summary = row_to_collection(&row)?;

        if let Some(name) = patch.name {
            summary.name = name;
        }
        match patch.query {
            PatchField::Missing => {}
            PatchField::Null => summary.query = None,
            PatchField::Value(query) => summary.query = Some(query),
        }
        if let Some(visibility) = patch.visibility {
            summary.visibility = visibility;
        }
        summary.updated_at = patch.updated_at;

        sqlx::query(
            "UPDATE collections
             SET name = ?, query = ?, visibility = ?, updated_at = ?
             WHERE id = ? AND owner_id = ?",
        )
        .bind(&summary.name)
        .bind(&summary.query)
        .bind(summary.visibility.as_str())
        .bind(summary.updated_at)
        .bind(id)
        .bind(owner_id)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_err)?;

        tx.commit().await.map_err(map_sqlx_err)?;
        Ok(summary)
    }

    async fn delete_collection(&self, owner_id: &str, id: &str) -> CoreResult<bool> {
        let res = sqlx::query("DELETE FROM collections WHERE id = ? AND owner_id = ?")
            .bind(id)
            .bind(owner_id)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx_err)?;
        Ok(res.rows_affected() > 0)
    }

    async fn add_item_to_collection(
        &self,
        owner_id: &str,
        collection_id: &str,
        item_id: &str,
        added_at: i64,
    ) -> CoreResult<()> {
        let col = self.get_collection(owner_id, collection_id).await?;
        let Some(col) = col else {
            return Err(CoreError::NotFound(format!("collection {collection_id}")));
        };
        if col.kind != CollectionKind::Manual {
            return Err(CoreError::InvalidInput(
                "cannot manually add items to a smart collection".to_string(),
            ));
        }

        let item_exists: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM items WHERE id = ? AND owner_id = ? AND deleted_at IS NULL",
        )
        .bind(item_id)
        .bind(owner_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        if item_exists.is_none() {
            return Err(CoreError::NotFound(format!("item {item_id}")));
        }

        sqlx::query(
            "INSERT INTO collection_items (collection_id, item_id, added_at)
             VALUES (?, ?, ?)
             ON CONFLICT(collection_id, item_id) DO NOTHING",
        )
        .bind(collection_id)
        .bind(item_id)
        .bind(added_at)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        Ok(())
    }

    async fn remove_item_from_collection(
        &self,
        owner_id: &str,
        collection_id: &str,
        item_id: &str,
    ) -> CoreResult<bool> {
        let col = self.get_collection(owner_id, collection_id).await?;
        if col.is_none() {
            return Err(CoreError::NotFound(format!("collection {collection_id}")));
        }

        let res =
            sqlx::query("DELETE FROM collection_items WHERE collection_id = ? AND item_id = ?")
                .bind(collection_id)
                .bind(item_id)
                .execute(&self.pool)
                .await
                .map_err(map_sqlx_err)?;

        Ok(res.rows_affected() > 0)
    }
}

fn row_to_collection(row: &SqliteRow) -> CoreResult<CollectionSummary> {
    let kind_str: String = row.try_get("kind").map_err(map_sqlx_err)?;
    let visibility_str: String = row.try_get("visibility").map_err(map_sqlx_err)?;

    let kind = CollectionKind::parse(&kind_str)
        .ok_or_else(|| CoreError::Storage(format!("invalid collection kind: {kind_str}")))?;
    let visibility = Visibility::parse(&visibility_str)
        .ok_or_else(|| CoreError::Storage(format!("invalid visibility: {visibility_str}")))?;

    Ok(CollectionSummary {
        id: row.try_get("id").map_err(map_sqlx_err)?,
        owner_id: row.try_get("owner_id").map_err(map_sqlx_err)?,
        name: row.try_get("name").map_err(map_sqlx_err)?,
        kind,
        query: row.try_get("query").map_err(map_sqlx_err)?,
        visibility,
        created_at: row.try_get("created_at").map_err(map_sqlx_err)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_err)?,
    })
}
