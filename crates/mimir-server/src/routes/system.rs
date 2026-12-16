use axum::Json;
use axum::extract::State;
use mimir_protocol::{Actor, HealthResponse, PluginInfo};

use crate::auth::AuthenticatedActor;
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

pub async fn plugins(
    State(state): State<AppState>,
    _actor: AuthenticatedActor,
) -> Json<Vec<PluginInfo>> {
    Json(state.registry().list_plugins())
}
