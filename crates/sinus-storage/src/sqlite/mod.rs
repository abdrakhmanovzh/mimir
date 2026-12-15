mod collections;
mod items;
mod jobs;
mod kv;

use std::str::FromStr;
use std::time::Duration;

use serde::de::DeserializeOwned;
use sinus_core::{CoreError, CoreResult};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

#[derive(Debug, Clone)]
pub struct SqliteStorage {
    pool: SqlitePool,
}

impl SqliteStorage {
    pub async fn connect(database_url: &str) -> CoreResult<Self> {
        let is_memory = database_url == ":memory:"
            || database_url == "sqlite::memory:"
            || database_url.contains("mode=memory");

        let mut options = SqliteConnectOptions::from_str(database_url)
            .map_err(|e| CoreError::Storage(format!("invalid sqlite url: {e}")))?
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));

        if !is_memory {
            options = options.journal_mode(SqliteJournalMode::Wal);
        }

        let max_conns = if is_memory { 1 } else { 8 };
        let pool = SqlitePoolOptions::new()
            .max_connections(max_conns)
            .connect_with(options)
            .await
            .map_err(map_sqlx_err)?;

        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|e| CoreError::Storage(format!("migration failed: {e}")))?;

        Ok(Self { pool })
    }

    pub async fn connect_in_memory() -> CoreResult<Self> {
        Self::connect("sqlite::memory:").await
    }

    #[must_use]
    pub const fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub(crate) async fn begin_write(&self) -> CoreResult<sqlx::Transaction<'static, sqlx::Sqlite>> {
        self.pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(map_sqlx_err)
    }
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "used directly as a map_err callback"
)]
pub(crate) fn map_sqlx_err(err: sqlx::Error) -> CoreError {
    if let sqlx::Error::Database(ref db_err) = err {
        if db_err.is_unique_violation() {
            return CoreError::Conflict(db_err.message().to_string());
        }
        if db_err.is_foreign_key_violation() {
            return CoreError::InvalidInput(db_err.message().to_string());
        }
    }
    CoreError::Storage(err.to_string())
}

pub(crate) fn decode_json<T: DeserializeOwned>(raw: &str, field: &str) -> CoreResult<T> {
    serde_json::from_str(raw)
        .map_err(|e| CoreError::Storage(format!("invalid json in {field}: {e}")))
}

pub(crate) fn encode_json<T: serde::Serialize>(value: &T, field: &str) -> CoreResult<String> {
    serde_json::to_string(value)
        .map_err(|e| CoreError::Storage(format!("failed to encode {field}: {e}")))
}
