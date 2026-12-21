use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use bytes::Bytes;
use mimir_plugin_rt::{HookName, PluginActionContext, PluginError};
use mimir_protocol::{
    Actor, ActorRole, HealthResponse, PluginActionRequest, PluginActionResponse, PluginInfo,
    UpdatePluginRequest, VaultFacets,
};

use crate::auth::AuthenticatedActor;
use crate::error::ApiError;
use crate::plugin_settings::{PluginSettingsError, persist_plugin_settings};
use crate::routes::optional_json;
use crate::state::{AppState, validate_auth_plugin};

pub async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    let registry = state.registry();
    Json(HealthResponse {
        status: "ok".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        auth_plugin: state.auth_plugin.to_string(),
        plugins: registry.enabled_ids().to_vec(),
    })
}

pub async fn me(AuthenticatedActor(actor): AuthenticatedActor) -> Json<Actor> {
    Json(actor)
}

pub async fn facets(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
) -> Result<Json<VaultFacets>, ApiError> {
    Ok(Json(state.items.facets(&actor.id).await?))
}

pub async fn plugins(
    State(state): State<AppState>,
    _actor: AuthenticatedActor,
) -> Json<Vec<PluginInfo>> {
    Json(state.registry().list_plugins())
}

pub async fn update_plugin(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path(id): Path<String>,
    body: Result<Json<UpdatePluginRequest>, JsonRejection>,
) -> Result<Json<PluginInfo>, ApiError> {
    let Json(request) = body?;
    if actor.role != ActorRole::Owner {
        return Err(ApiError::forbidden(
            "only owners can change plugin settings",
        ));
    }

    let _guard = state.plugin_lock.lock().await;
    let registry = state.registry();
    if registry.plugin_info(&id).is_none() {
        return Err(ApiError::not_found(format!("plugin {id} is not installed")));
    }
    let auth_plugin = state.auth_plugin.to_string();
    if request.enabled == Some(false) && id == auth_plugin {
        return Err(ApiError::bad_request(
            "cannot disable the active auth plugin",
        ));
    }

    let runtime = registry.runtime_config();
    let mut enabled = runtime
        .enabled
        .clone()
        .unwrap_or_else(|| registry.enabled_ids().to_vec());
    match request.enabled {
        Some(true) if !enabled.contains(&id) => enabled.push(id.clone()),
        Some(false) => enabled.retain(|existing| *existing != id),
        _ => {}
    }
    if !enabled.contains(&auth_plugin) {
        enabled.insert(0, auth_plugin.clone());
    }

    let mut plugin_configs = runtime.plugin_configs.clone();
    let mut overrides = plugin_configs.remove(&id).unwrap_or_default();
    for (key, value) in request.config.unwrap_or_default() {
        if value.is_null() {
            overrides.remove(&key);
        } else {
            overrides.insert(key, value);
        }
    }
    registry
        .validate_config(&id, &overrides)
        .map_err(plugin_rejection)?;
    if !overrides.is_empty() {
        plugin_configs.insert(id.clone(), overrides.clone());
    }

    let pending = std::sync::Arc::clone(&registry);
    let next_enabled = enabled.clone();
    let fresh = tokio::task::spawn_blocking(move || {
        pending.reload_with(Some(next_enabled), plugin_configs)
    })
    .await
    .map_err(|e| ApiError::internal(format!("plugin reload aborted: {e}")))?
    .map_err(plugin_rejection)?;
    validate_auth_plugin(&fresh, &auth_plugin).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let info = fresh
        .plugin_info(&id)
        .ok_or_else(|| ApiError::internal(format!("plugin {id} vanished during reload")))?;

    if let Some(path) = state.config_path.clone() {
        let plugin_id = id.clone();
        tokio::task::spawn_blocking(move || {
            persist_plugin_settings(&path, &enabled, &plugin_id, &overrides)
        })
        .await
        .map_err(|e| ApiError::internal(format!("saving plugin settings aborted: {e}")))?
        .map_err(|err| match err {
            PluginSettingsError::InvalidValue(message) => ApiError::bad_request(message),
            file @ PluginSettingsError::File { .. } => {
                tracing::error!(error = %file, "failed to persist plugin settings");
                ApiError::internal(file.to_string())
            }
        })?;
    }

    state
        .replace_registry(fresh)
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(info))
}

fn plugin_rejection(err: PluginError) -> ApiError {
    match err {
        PluginError::NotFound(message) => ApiError::not_found(message),
        PluginError::Io(_) | PluginError::Host(_) => err.into(),
        other => ApiError::bad_request(other.to_string()),
    }
}

pub async fn plugin_action(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path((id, action)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<PluginActionResponse>, ApiError> {
    if action.trim().is_empty() {
        return Err(ApiError::bad_request("action must not be blank"));
    }
    let request: PluginActionRequest = optional_json(&body, "plugin action request")?;

    let registry = state.registry();
    if !registry
        .plugins_for_hook(HookName::PluginAction)
        .contains(&id)
    {
        return Err(ApiError::not_found(format!(
            "plugin {id} is not enabled or does not provide actions"
        )));
    }

    let ctx = PluginActionContext {
        action,
        input: request.input,
        collections: state.collections.list_collections(&actor.id).await?,
    };
    let result = registry.run_action_hook(&id, &actor.id, &ctx).await?;

    Ok(Json(PluginActionResponse {
        plugin_id: id,
        action: ctx.action,
        result,
    }))
}
