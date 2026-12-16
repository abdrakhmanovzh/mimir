use async_trait::async_trait;
use mimir_core::{CoreResult, PluginKvStore};
use serde_json::Value;

use crate::sqlite::{SqliteStorage, decode_json, encode_json, map_sqlx_err};

#[async_trait]
impl PluginKvStore for SqliteStorage {
    async fn get(&self, plugin_id: &str, owner_id: &str, key: &str) -> CoreResult<Option<Value>> {
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT value_json FROM plugin_kv WHERE plugin_id = ? AND owner_id = ? AND key = ?",
        )
        .bind(plugin_id)
        .bind(owner_id)
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        raw.as_deref()
            .map(|json| decode_json(json, "value_json"))
            .transpose()
    }

    async fn set(
        &self,
        plugin_id: &str,
        owner_id: &str,
        key: &str,
        value: Value,
        now_ms: i64,
    ) -> CoreResult<()> {
        let value_json = encode_json(&value, "value_json")?;

        sqlx::query(
            "INSERT INTO plugin_kv (plugin_id, owner_id, key, value_json, updated_at)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(plugin_id, owner_id, key) DO UPDATE SET
                 value_json = excluded.value_json,
                 updated_at = excluded.updated_at",
        )
        .bind(plugin_id)
        .bind(owner_id)
        .bind(key)
        .bind(&value_json)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        Ok(())
    }

    async fn delete(&self, plugin_id: &str, owner_id: &str, key: &str) -> CoreResult<()> {
        sqlx::query("DELETE FROM plugin_kv WHERE plugin_id = ? AND owner_id = ? AND key = ?")
            .bind(plugin_id)
            .bind(owner_id)
            .bind(key)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx_err)?;

        Ok(())
    }
}
