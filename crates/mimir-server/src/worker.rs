use std::collections::HashMap;
use std::sync::Arc;

use mimir_core::{CoreError, CoreResult, EnrichmentInput, ItemPatch, JobRecord};
use mimir_plugin_rt::{EnrichmentOutput, HookContext, PluginRegistry};
use mimir_protocol::{
    CollectionKind, CollectionSummary, EnrichmentRecord, ItemDetail, ItemStatus, JobStage,
    ServerEvent,
};
use serde_json::Value;
use tokio::sync::watch;
use tokio::task::{self, JoinError, JoinHandle, JoinSet};

use crate::pipeline::{enqueue_stage, next_stage_after, stage_plugins};
use crate::state::AppState;
use crate::time::now_ms;

const MAX_BACKOFF_MS: u64 = 15 * 60 * 1000;
const MAX_BACKOFF_SHIFT: u32 = 20;

pub async fn run_startup_recovery(state: &AppState) -> CoreResult<u64> {
    let requeued = state.jobs.requeue_stuck_running(now_ms()).await?;
    if requeued > 0 {
        tracing::info!(requeued, "requeued jobs left running by a previous process");
        state.worker_notify.notify_one();
    }
    Ok(requeued)
}

#[must_use]
pub fn spawn_worker(state: AppState, mut shutdown: watch::Receiver<bool>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let poll_interval = state.worker.poll_interval();
        let concurrency = state.worker.concurrency.max(1);
        let mut in_flight = InFlight::default();
        loop {
            if *shutdown.borrow() {
                break;
            }

            in_flight.fill(&state, &shutdown, concurrency).await;

            tokio::select! {
                Some(joined) = in_flight.tasks.join_next_with_id(), if !in_flight.tasks.is_empty() => {
                    in_flight.settle(&state, joined).await;
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                () = state.worker_notify.notified() => {}
                () = tokio::time::sleep(poll_interval) => {}
            }
        }
        while let Some(joined) = in_flight.tasks.join_next_with_id().await {
            in_flight.settle(&state, joined).await;
        }
        tracing::debug!("worker stopped");
    })
}

#[derive(Default)]
struct InFlight {
    tasks: JoinSet<()>,
    jobs: HashMap<task::Id, JobRecord>,
}

impl InFlight {
    async fn fill(
        &mut self,
        state: &AppState,
        shutdown: &watch::Receiver<bool>,
        concurrency: usize,
    ) {
        while self.tasks.len() < concurrency && !*shutdown.borrow() {
            match state.jobs.claim_next(now_ms()).await {
                Ok(Some(job)) => {
                    let task_state = state.clone();
                    let task_job = job.clone();
                    let handle = self
                        .tasks
                        .spawn(async move { run_job(&task_state, &task_job).await });
                    self.jobs.insert(handle.id(), job);
                }
                Ok(None) => break,
                Err(err) => {
                    tracing::error!(error = %err, "worker failed to claim job");
                    break;
                }
            }
        }
    }

    async fn settle(&mut self, state: &AppState, joined: Result<(task::Id, ()), JoinError>) {
        let err = match joined {
            Ok((id, ())) => {
                self.jobs.remove(&id);
                return;
            }
            Err(err) => err,
        };
        let Some(job) = self.jobs.remove(&err.id()) else {
            tracing::error!(error = %err, "worker task for an unknown job aborted");
            return;
        };
        tracing::error!(job = %job.id, item = %job.item_id, error = %err, "worker job task aborted");
        let cause = CoreError::Internal(format!("job task aborted: {err}"));
        handle_execution_error(state, &job, &cause).await;
    }
}

pub async fn run_ready_jobs(state: &AppState) -> CoreResult<usize> {
    let mut processed = 0;
    while process_next_job(state).await? {
        processed += 1;
    }
    Ok(processed)
}

pub async fn process_next_job(state: &AppState) -> CoreResult<bool> {
    let Some(job) = state.jobs.claim_next(now_ms()).await? else {
        return Ok(false);
    };
    run_job(state, &job).await;
    Ok(true)
}

async fn run_job(state: &AppState, job: &JobRecord) {
    if let Err(err) = execute_job(state, job).await {
        tracing::error!(job = %job.id, item = %job.item_id, error = %err, "job execution failed");
        handle_execution_error(state, job, &err).await;
    }
}

async fn execute_job(state: &AppState, job: &JobRecord) -> CoreResult<()> {
    let registry = state.registry();

    let Some(mut detail) = state.items.get_item(&job.owner_id, &job.item_id).await? else {
        state.jobs.complete(&job.id, now_ms()).await?;
        return Ok(());
    };

    if detail.summary.status == ItemStatus::Pending {
        detail.summary = set_status(state, job, ItemStatus::Processing).await?;
    }

    let targets = target_plugins(&registry, job, &detail);
    let ctx = HookContext {
        item: detail.summary,
        blobs: detail.blobs,
        enrichments: detail.enrichments,
        collections: state.collections.list_collections(&job.owner_id).await?,
    };

    let mut failures: Vec<(String, String)> = Vec::new();
    for plugin_id in targets {
        match registry
            .run_enrichment_hook(&plugin_id, job.stage, &ctx)
            .await
        {
            Ok(Some(mut output)) => {
                let collection_ids = std::mem::take(&mut output.collection_ids);
                file_into_collections(state, job, &ctx.collections, &collection_ids).await?;
                state
                    .items
                    .upsert_enrichment(enrichment_input(job, &plugin_id, output, None))
                    .await?;
            }
            Ok(None) => {
                if has_errored_record(&ctx.enrichments, &plugin_id, job.stage) {
                    state
                        .items
                        .upsert_enrichment(enrichment_input(
                            job,
                            &plugin_id,
                            EnrichmentOutput::default(),
                            None,
                        ))
                        .await?;
                }
            }
            Err(err) => {
                let message = err.to_string();
                tracing::warn!(plugin = %plugin_id, item = %job.item_id, error = %message, "plugin stage failed");
                state
                    .items
                    .upsert_enrichment(enrichment_input(
                        job,
                        &plugin_id,
                        EnrichmentOutput::default(),
                        Some(message.clone()),
                    ))
                    .await?;
                failures.push((plugin_id, message));
            }
        }
    }

    state
        .items
        .recompute_resolved(&job.item_id, registry.enabled_ids(), now_ms())
        .await?;

    if failures.is_empty() {
        state.jobs.complete(&job.id, now_ms()).await?;
        return advance(state, &registry, job).await;
    }

    let summary = failures
        .iter()
        .map(|(pid, err)| format!("{pid}: {err}"))
        .collect::<Vec<_>>()
        .join("; ");

    if job.attempts < job.max_attempts {
        let now = now_ms();
        let retry_at = now.saturating_add(backoff_ms(state.worker.base_backoff_ms, job.attempts));
        state
            .jobs
            .fail(&job.id, &summary, Some(retry_at), now)
            .await?;
        return Ok(());
    }

    state.jobs.fail(&job.id, &summary, None, now_ms()).await?;
    for (plugin_id, error) in failures {
        state.events.publish(
            &job.owner_id,
            ServerEvent::JobFailed {
                item_id: job.item_id.clone(),
                plugin_id: Some(plugin_id),
                error,
            },
        );
    }
    advance(state, &registry, job).await
}

async fn file_into_collections(
    state: &AppState,
    job: &JobRecord,
    collections: &[CollectionSummary],
    requested_ids: &[String],
) -> CoreResult<()> {
    let requested = collections.iter().filter(|collection| {
        collection.kind == CollectionKind::Manual && requested_ids.contains(&collection.id)
    });
    for collection in requested {
        match state
            .collections
            .add_item_to_collection(&job.owner_id, &collection.id, &job.item_id, now_ms())
            .await
        {
            Ok(()) | Err(CoreError::NotFound(_) | CoreError::InvalidInput(_)) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

async fn advance(state: &AppState, registry: &PluginRegistry, job: &JobRecord) -> CoreResult<()> {
    if let Some(next) = next_stage_after(registry, job.stage, job.plugin_id.as_deref()) {
        enqueue_stage(
            state,
            &job.owner_id,
            &job.item_id,
            next,
            job.plugin_id.clone(),
            now_ms(),
        )
        .await?;
        state.events.publish(
            &job.owner_id,
            ServerEvent::ItemUpdated {
                item_id: job.item_id.clone(),
                status: ItemStatus::Processing,
            },
        );
        state.worker_notify.notify_one();
        return Ok(());
    }

    finalize(state, job).await
}

async fn finalize(state: &AppState, job: &JobRecord) -> CoreResult<()> {
    let Some(detail) = state.items.get_item(&job.owner_id, &job.item_id).await? else {
        return Ok(());
    };
    let status = if detail.enrichments.iter().any(|e| e.error.is_some()) {
        ItemStatus::Failed
    } else {
        ItemStatus::Ready
    };
    set_status(state, job, status).await?;
    Ok(())
}

async fn set_status(
    state: &AppState,
    job: &JobRecord,
    status: ItemStatus,
) -> CoreResult<mimir_protocol::ItemSummary> {
    let summary = state
        .items
        .update_item(
            &job.owner_id,
            &job.item_id,
            ItemPatch {
                status: Some(status),
                updated_at: now_ms(),
                ..ItemPatch::default()
            },
        )
        .await?;
    state.events.publish(
        &job.owner_id,
        ServerEvent::ItemUpdated {
            item_id: job.item_id.clone(),
            status,
        },
    );
    Ok(summary)
}

async fn handle_execution_error(state: &AppState, job: &JobRecord, err: &CoreError) {
    let now = now_ms();
    let item_gone = matches!(
        state.items.get_item(&job.owner_id, &job.item_id).await,
        Ok(None)
    );
    if item_gone {
        if let Err(complete_err) = state.jobs.complete(&job.id, now).await {
            tracing::debug!(job = %job.id, error = %complete_err, "job for deleted item already removed");
        }
        return;
    }

    let message = err.to_string();
    if job.attempts < job.max_attempts {
        let retry_at = now.saturating_add(backoff_ms(state.worker.base_backoff_ms, job.attempts));
        if let Err(fail_err) = state
            .jobs
            .fail(&job.id, &message, Some(retry_at), now)
            .await
        {
            tracing::error!(job = %job.id, error = %fail_err, "failed to reschedule job");
        }
        return;
    }

    if let Err(fail_err) = state.jobs.fail(&job.id, &message, None, now).await {
        tracing::error!(job = %job.id, error = %fail_err, "failed to mark job as failed");
    }
    state.events.publish(
        &job.owner_id,
        ServerEvent::JobFailed {
            item_id: job.item_id.clone(),
            plugin_id: job.plugin_id.clone(),
            error: message,
        },
    );
    if let Err(status_err) = set_status(state, job, ItemStatus::Failed).await {
        tracing::error!(item = %job.item_id, error = %status_err, "failed to mark item as failed");
    }
}

fn target_plugins(
    registry: &Arc<PluginRegistry>,
    job: &JobRecord,
    detail: &ItemDetail,
) -> Vec<String> {
    let candidates = stage_plugins(registry, job.stage, job.plugin_id.as_deref());
    if job.plugin_id.is_some() || job.attempts <= 1 {
        return candidates;
    }
    candidates
        .into_iter()
        .filter(|pid| !has_successful_record(&detail.enrichments, pid, job.stage))
        .collect()
}

fn has_successful_record(records: &[EnrichmentRecord], plugin_id: &str, stage: JobStage) -> bool {
    records
        .iter()
        .any(|r| r.plugin_id == plugin_id && r.stage == stage && r.error.is_none())
}

fn has_errored_record(records: &[EnrichmentRecord], plugin_id: &str, stage: JobStage) -> bool {
    records
        .iter()
        .any(|r| r.plugin_id == plugin_id && r.stage == stage && r.error.is_some())
}

fn enrichment_input(
    job: &JobRecord,
    plugin_id: &str,
    output: EnrichmentOutput,
    error: Option<String>,
) -> EnrichmentInput {
    EnrichmentInput {
        item_id: job.item_id.clone(),
        plugin_id: plugin_id.to_string(),
        stage: job.stage,
        detected_kind: output.detected_kind,
        title: output.title,
        summary: output.summary,
        extracted_text: output.extracted_text,
        category: output.category,
        auto_tags: output.auto_tags,
        confidence: output.confidence,
        data: if output.data.is_null() {
            Value::Object(serde_json::Map::new())
        } else {
            output.data
        },
        error,
        updated_at: now_ms(),
    }
}

#[must_use]
pub fn backoff_ms(base_ms: u64, attempts: u32) -> i64 {
    let shift = attempts.saturating_sub(1).min(MAX_BACKOFF_SHIFT);
    let delay = base_ms.saturating_mul(1_u64 << shift).min(MAX_BACKOFF_MS);
    i64::try_from(delay).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_per_attempt_and_caps() {
        assert_eq!(
            (
                backoff_ms(2000, 1),
                backoff_ms(2000, 2),
                backoff_ms(2000, 3),
                backoff_ms(2000, 40),
                backoff_ms(0, 5),
            ),
            (2000, 4000, 8000, i64::try_from(MAX_BACKOFF_MS).unwrap(), 0)
        );
    }
}
