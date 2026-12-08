mod blobs;
mod collections;
mod events;
mod items;
mod system;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, post};
use tower_http::trace::TraceLayer;

use crate::error::ApiError;
use crate::state::AppState;

pub fn build_router(state: AppState) -> Router {
    let body_limit = state.max_upload_bytes.saturating_add(64 * 1024);

    Router::new()
        .route("/v1/health", get(system::health))
        .route("/v1/me", get(system::me))
        .route("/v1/plugins", get(system::plugins))
        .route("/v1/events", get(events::stream))
        .route("/v1/items", post(items::create).get(items::list))
        .route(
            "/v1/items/{id}",
            get(items::get_one)
                .patch(items::update)
                .delete(items::remove),
        )
        .route("/v1/items/{id}/reprocess", post(items::reprocess))
        .route("/v1/blobs/{id}", get(blobs::download))
        .route(
            "/v1/collections",
            get(collections::list).post(collections::create),
        )
        .route(
            "/v1/collections/{id}",
            axum::routing::patch(collections::update).delete(collections::remove),
        )
        .route("/v1/collections/{id}/items", post(collections::add_item))
        .route(
            "/v1/collections/{id}/items/{item_id}",
            delete(collections::remove_item),
        )
        .fallback(fallback)
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn fallback() -> ApiError {
    ApiError::not_found("route not found")
}
