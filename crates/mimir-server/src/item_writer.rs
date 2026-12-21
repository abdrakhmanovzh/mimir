use std::sync::Arc;

use mimir_core::{
    CoreError, CoreResult, ItemPatch, ItemStore, JobStore, NewItem, NewJob, new_id, normalize_tags,
};
use mimir_plugin_rt::{HookName, ItemUpdatedContext, ItemUpdatedPrevious, PluginRegistry};
use mimir_protocol::{ItemStatus, ItemSummary, JobStage, PatchField, ServerEvent, Visibility};
use tokio::sync::Notify;

use crate::events::EventBus;
use crate::pipeline::first_stage;

#[derive(Clone)]
pub struct ItemWriter {
    pub items: Arc<dyn ItemStore>,
    pub jobs: Arc<dyn JobStore>,
    pub events: EventBus,
    pub worker_notify: Arc<Notify>,
    pub max_attempts: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewCapture {
    pub source_url: Option<String>,
    pub raw_text: Option<String>,
    pub user_note: Option<String>,
    pub user_tags: Vec<String>,
    pub visibility: Visibility,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReprocessTarget {
    pub plugin_id: Option<String>,
    pub first: Option<JobStage>,
}

impl ItemWriter {
    pub async fn enqueue_stage(
        &self,
        owner_id: &str,
        item_id: &str,
        stage: JobStage,
        plugin_id: Option<String>,
        now_ms: i64,
    ) -> CoreResult<String> {
        self.jobs
            .enqueue(NewJob {
                id: new_id(),
                owner_id: owner_id.to_string(),
                item_id: item_id.to_string(),
                stage,
                plugin_id,
                max_attempts: self.max_attempts,
                run_after: now_ms,
                created_at: now_ms,
            })
            .await
    }

    pub async fn start_pipeline(
        &self,
        registry: &PluginRegistry,
        owner_id: &str,
        item: ItemSummary,
        now: i64,
    ) -> CoreResult<ItemSummary> {
        if let Some(first) = first_stage(registry, None) {
            self.enqueue_stage(owner_id, &item.id, first, None, now)
                .await?;
            return Ok(item);
        }
        self.items
            .update_item(
                owner_id,
                &item.id,
                ItemPatch {
                    status: Some(ItemStatus::Ready),
                    updated_at: now,
                    ..ItemPatch::default()
                },
            )
            .await
    }

    pub fn announce_created(&self, owner_id: &str, summary: &ItemSummary) {
        self.events.publish(
            owner_id,
            ServerEvent::ItemCreated {
                item_id: summary.id.clone(),
                status: summary.status,
            },
        );
        self.worker_notify.notify_one();
    }

    pub async fn capture(
        &self,
        registry: &Arc<PluginRegistry>,
        owner_id: &str,
        capture: NewCapture,
        now: i64,
    ) -> CoreResult<ItemSummary> {
        let source_url = clean_text(capture.source_url);
        let raw_text = clean_text(capture.raw_text);
        if source_url.is_none() && raw_text.is_none() {
            return Err(CoreError::InvalidInput(
                "capture must include source_url or raw_text".to_string(),
            ));
        }
        if let Some(url) = source_url.as_deref() {
            url::Url::parse(url)
                .map_err(|e| CoreError::InvalidInput(format!("invalid source_url: {e}")))?;
        }

        let user_note = clean_text(capture.user_note);
        if let Some(url) = source_url.as_deref()
            && let Some(existing) = self.items.find_active_by_source_url(owner_id, url).await?
        {
            return self
                .merge_capture(
                    registry,
                    owner_id,
                    existing,
                    user_note,
                    &capture.user_tags,
                    now,
                )
                .await;
        }

        let item = self
            .items
            .create_item(NewItem {
                id: new_id(),
                owner_id: owner_id.to_string(),
                source_url,
                raw_text,
                user_note,
                user_tags: capture.user_tags,
                visibility: capture.visibility,
                created_at: now,
            })
            .await?;
        let summary = self.start_pipeline(registry, owner_id, item, now).await?;
        self.announce_created(owner_id, &summary);
        Ok(summary)
    }

    pub async fn merge_capture(
        &self,
        registry: &Arc<PluginRegistry>,
        owner_id: &str,
        existing: ItemSummary,
        note: Option<String>,
        tags: &[String],
        now: i64,
    ) -> CoreResult<ItemSummary> {
        let user_tags = normalize_tags(&[existing.user_tags.as_slice(), tags].concat());
        let patch = ItemPatch {
            user_note: merge_note(existing.user_note, note),
            user_tags: (user_tags != existing.user_tags).then_some(user_tags),
            updated_at: now,
            ..ItemPatch::default()
        };
        self.apply_user_patch(registry, owner_id, &existing.id, patch)
            .await
    }

    pub async fn apply_user_patch(
        &self,
        registry: &Arc<PluginRegistry>,
        owner_id: &str,
        id: &str,
        patch: ItemPatch,
    ) -> CoreResult<ItemSummary> {
        let now = patch.updated_at;
        let affects_resolved = !patch.user_title.is_missing()
            || !patch.user_category.is_missing()
            || patch.user_tags.is_some()
            || patch.removed_tags.is_some();

        let previous = if registry.plugins_for_hook(HookName::ItemUpdated).is_empty() {
            None
        } else {
            self.items
                .get_item(owner_id, id)
                .await?
                .map(|detail| ItemUpdatedPrevious::from(&detail.summary))
        };

        let mut summary = self.items.update_item(owner_id, id, patch).await?;
        if affects_resolved {
            summary = self
                .items
                .recompute_resolved(id, registry.enabled_ids(), now)
                .await?;
        }

        self.events.publish(
            owner_id,
            ServerEvent::ItemUpdated {
                item_id: summary.id.clone(),
                status: summary.status,
            },
        );

        if let Some(previous) = previous {
            self.announce_updated(registry, owner_id, previous, id)
                .await;
        }
        Ok(summary)
    }

    async fn announce_updated(
        &self,
        registry: &Arc<PluginRegistry>,
        owner_id: &str,
        previous: ItemUpdatedPrevious,
        id: &str,
    ) {
        let detail = match self.items.get_item(owner_id, id).await {
            Ok(Some(detail)) => detail,
            Ok(None) => return,
            Err(err) => {
                tracing::warn!(item = %id, error = %err, "failed to load item for item.updated hooks");
                return;
            }
        };
        let ctx = ItemUpdatedContext {
            item: detail.summary,
            previous,
            enrichments: detail.enrichments,
        };
        let registry = Arc::clone(registry);
        tokio::spawn(async move {
            for (plugin_id, err) in registry.run_updated_hooks(&ctx).await {
                tracing::warn!(plugin = %plugin_id, item = %ctx.item.id, error = %err, "item.updated hook failed");
            }
        });
    }

    pub async fn reprocess(
        &self,
        registry: &PluginRegistry,
        owner_id: &str,
        id: &str,
        target: &ReprocessTarget,
        now: i64,
    ) -> CoreResult<ItemSummary> {
        let plugin_id = target.plugin_id.as_deref();
        self.items.delete_enrichments(id, plugin_id).await?;
        self.jobs.cancel_queued_for_item(id, plugin_id).await?;
        self.items
            .recompute_resolved(id, registry.enabled_ids(), now)
            .await?;

        let status = if target.first.is_some() {
            ItemStatus::Pending
        } else {
            ItemStatus::Ready
        };

        let summary = self
            .items
            .update_item(
                owner_id,
                id,
                ItemPatch {
                    status: Some(status),
                    updated_at: now,
                    ..ItemPatch::default()
                },
            )
            .await?;

        if let Some(stage) = target.first {
            self.enqueue_stage(owner_id, id, stage, target.plugin_id.clone(), now)
                .await?;
        }

        self.events.publish(
            owner_id,
            ServerEvent::ItemUpdated {
                item_id: summary.id.clone(),
                status: summary.status,
            },
        );
        self.worker_notify.notify_one();

        Ok(summary)
    }
}

pub fn reprocess_target(
    registry: &PluginRegistry,
    plugin_id: Option<String>,
) -> CoreResult<ReprocessTarget> {
    let plugin_id = plugin_id.filter(|p| !p.is_empty());
    if let Some(pid) = plugin_id.as_deref()
        && !registry.enabled_ids().iter().any(|enabled| enabled == pid)
    {
        return Err(CoreError::NotFound(format!("plugin {pid} is not enabled")));
    }

    let first = first_stage(registry, plugin_id.as_deref());
    if let (Some(pid), None) = (plugin_id.as_deref(), first) {
        return Err(CoreError::InvalidInput(format!(
            "plugin {pid} does not declare any pipeline stage hooks"
        )));
    }

    Ok(ReprocessTarget { plugin_id, first })
}

#[must_use]
pub fn clean_text(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

#[must_use]
pub fn clean_override(field: PatchField<String>) -> PatchField<String> {
    match field {
        PatchField::Value(value) => match value.trim() {
            "" => PatchField::Null,
            trimmed => PatchField::Value(trimmed.to_string()),
        },
        other => other,
    }
}

fn merge_note(existing: Option<String>, added: Option<String>) -> PatchField<String> {
    match (clean_text(existing), added) {
        (_, None) => PatchField::Missing,
        (Some(existing), Some(added)) if existing.contains(added.trim()) => PatchField::Missing,
        (Some(existing), Some(added)) => PatchField::Value(format!("{existing}\n\n{added}")),
        (None, Some(added)) => PatchField::Value(added),
    }
}
