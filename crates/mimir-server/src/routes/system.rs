use axum::Json;
use axum::extract::{Path, State};
use bytes::Bytes;
use mimir_plugin_rt::{HookName, PluginActionContext};
use mimir_protocol::{
    Actor, HealthResponse, PluginActionRequest, PluginActionResponse, PluginInfo, VaultFacets,
};

use crate::auth::AuthenticatedActor;
use crate::error::ApiError;
use crate::routes::optional_json;
use crate::state::AppState;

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
