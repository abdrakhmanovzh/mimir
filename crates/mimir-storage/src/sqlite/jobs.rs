use async_trait::async_trait;
use mimir_core::{CoreError, CoreResult, JobRecord, JobStore, NewJob};
use mimir_protocol::{JobStage, JobStatus};
use sqlx::{Row, sqlite::SqliteRow};

use crate::sqlite::{SqliteStorage, map_sqlx_err};

#[async_trait]
impl JobStore for SqliteStorage {
    async fn enqueue(&self, job: NewJob) -> CoreResult<String> {
        sqlx::query(
            "INSERT INTO jobs (
                id, owner_id, item_id, stage, plugin_id, status,
                attempts, max_attempts, run_after, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, 'queued', 0, ?, ?, ?, ?)",
        )
        .bind(&job.id)
        .bind(&job.owner_id)
        .bind(&job.item_id)
        .bind(job.stage.as_str())
        .bind(&job.plugin_id)
        .bind(i64::from(job.max_attempts))
        .bind(job.run_after)
        .bind(job.created_at)
        .bind(job.created_at)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        Ok(job.id)
    }

    async fn claim_next(&self, now_ms: i64) -> CoreResult<Option<JobRecord>> {
        let row = sqlx::query(
            "UPDATE jobs
             SET status = 'running', attempts = attempts + 1, updated_at = ?
             WHERE id = (
                 SELECT id FROM jobs
                 WHERE status = 'queued' AND run_after <= ?
                   AND EXISTS (SELECT 1 FROM items i WHERE i.id = jobs.item_id AND i.deleted_at IS NULL)
                   AND NOT EXISTS (
                       SELECT 1 FROM jobs r WHERE r.item_id = jobs.item_id AND r.status = 'running'
                   )
                 ORDER BY run_after ASC, created_at ASC, id ASC
                 LIMIT 1
             ) AND status = 'queued'
             RETURNING id, owner_id, item_id, stage, plugin_id, status,
                       attempts, max_attempts, run_after, last_error, created_at, updated_at",
        )
        .bind(now_ms)
        .bind(now_ms)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        row.as_ref().map(row_to_job).transpose()
    }

    async fn complete(&self, id: &str, now_ms: i64) -> CoreResult<()> {
        sqlx::query(
            "UPDATE jobs SET status = 'completed', last_error = NULL, updated_at = ? WHERE id = ?",
        )
        .bind(now_ms)
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        Ok(())
    }

    async fn fail(
        &self,
        id: &str,
        error: &str,
        next_run_after_ms: Option<i64>,
        now_ms: i64,
    ) -> CoreResult<()> {
        match next_run_after_ms {
            Some(run_after) => {
                sqlx::query(
                    "UPDATE jobs
                     SET status = 'queued', last_error = ?, run_after = ?, updated_at = ?
                     WHERE id = ?",
                )
                .bind(error)
                .bind(run_after)
                .bind(now_ms)
                .bind(id)
                .execute(&self.pool)
                .await
                .map_err(map_sqlx_err)?;
            }
            None => {
                sqlx::query(
                    "UPDATE jobs
                     SET status = 'failed', last_error = ?, updated_at = ?
                     WHERE id = ?",
                )
                .bind(error)
                .bind(now_ms)
                .bind(id)
                .execute(&self.pool)
                .await
                .map_err(map_sqlx_err)?;
            }
        }
        Ok(())
    }

    async fn requeue_stuck_running(&self, now_ms: i64) -> CoreResult<u64> {
        let res = sqlx::query(
            "UPDATE jobs SET status = 'queued', updated_at = ? WHERE status = 'running'",
        )
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_err)?;

        Ok(res.rows_affected())
    }

    async fn cancel_queued_for_item(
        &self,
        item_id: &str,
        plugin_id: Option<&str>,
    ) -> CoreResult<u64> {
        let res = match plugin_id {
            Some(pid) => sqlx::query(
                "DELETE FROM jobs WHERE item_id = ? AND plugin_id = ? AND status = 'queued'",
            )
            .bind(item_id)
            .bind(pid)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx_err)?,
            None => sqlx::query("DELETE FROM jobs WHERE item_id = ? AND status = 'queued'")
                .bind(item_id)
                .execute(&self.pool)
                .await
                .map_err(map_sqlx_err)?,
        };

        Ok(res.rows_affected())
    }
}

fn row_to_job(row: &SqliteRow) -> CoreResult<JobRecord> {
    let stage_str: String = row.try_get("stage").map_err(map_sqlx_err)?;
    let status_str: String = row.try_get("status").map_err(map_sqlx_err)?;
    let attempts_i64: i64 = row.try_get("attempts").map_err(map_sqlx_err)?;
    let max_attempts_i64: i64 = row.try_get("max_attempts").map_err(map_sqlx_err)?;

    let stage = JobStage::parse(&stage_str)
        .ok_or_else(|| CoreError::Storage(format!("invalid job stage: {stage_str}")))?;
    let status = JobStatus::parse(&status_str)
        .ok_or_else(|| CoreError::Storage(format!("invalid job status: {status_str}")))?;
    let attempts = u32::try_from(attempts_i64)
        .map_err(|_| CoreError::Storage(format!("invalid job attempts: {attempts_i64}")))?;
    let max_attempts = u32::try_from(max_attempts_i64)
        .map_err(|_| CoreError::Storage(format!("invalid job max_attempts: {max_attempts_i64}")))?;

    Ok(JobRecord {
        id: row.try_get("id").map_err(map_sqlx_err)?,
        owner_id: row.try_get("owner_id").map_err(map_sqlx_err)?,
        item_id: row.try_get("item_id").map_err(map_sqlx_err)?,
        stage,
        plugin_id: row.try_get("plugin_id").map_err(map_sqlx_err)?,
        status,
        attempts,
        max_attempts,
        run_after: row.try_get("run_after").map_err(map_sqlx_err)?,
        last_error: row.try_get("last_error").map_err(map_sqlx_err)?,
        created_at: row.try_get("created_at").map_err(map_sqlx_err)?,
        updated_at: row.try_get("updated_at").map_err(map_sqlx_err)?,
    })
}
