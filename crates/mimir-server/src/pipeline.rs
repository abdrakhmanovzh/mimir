use mimir_core::CoreResult;
use mimir_plugin_rt::{HookName, PluginRegistry};
use mimir_protocol::JobStage;

use crate::state::AppState;

pub const STAGES: [JobStage; 3] = [JobStage::Extract, JobStage::Classify, JobStage::Post];

#[must_use]
pub const fn stage_hook(stage: JobStage) -> HookName {
    match stage {
        JobStage::Extract => HookName::ItemExtract,
        JobStage::Classify => HookName::ItemClassify,
        JobStage::Post => HookName::ItemPost,
    }
}

#[must_use]
pub fn stage_plugins(
    registry: &PluginRegistry,
    stage: JobStage,
    plugin_id: Option<&str>,
) -> Vec<String> {
    let candidates = registry.plugins_for_hook(stage_hook(stage));
    match plugin_id {
        Some(pid) => candidates.into_iter().filter(|id| id == pid).collect(),
        None => candidates,
    }
}

#[must_use]
pub fn first_stage(registry: &PluginRegistry, plugin_id: Option<&str>) -> Option<JobStage> {
    STAGES
        .into_iter()
        .find(|stage| !stage_plugins(registry, *stage, plugin_id).is_empty())
}

#[must_use]
pub fn next_stage_after(
    registry: &PluginRegistry,
    current: JobStage,
    plugin_id: Option<&str>,
) -> Option<JobStage> {
    STAGES
        .into_iter()
        .skip_while(|stage| *stage != current)
        .skip(1)
        .find(|stage| !stage_plugins(registry, *stage, plugin_id).is_empty())
}

pub async fn enqueue_stage(
    app: &AppState,
    owner_id: &str,
    item_id: &str,
    stage: JobStage,
    plugin_id: Option<String>,
    now_ms: i64,
) -> CoreResult<String> {
    app.item_writer()
        .enqueue_stage(owner_id, item_id, stage, plugin_id, now_ms)
        .await
}
