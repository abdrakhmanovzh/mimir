use std::sync::Arc;

use crate::common::{API_TOKEN, TestApp, workspace_plugins_dir};
use axum::http::StatusCode;
use mimir_core::BlobStore;
use mimir_plugin_rt::{DefaultHostBridge, PluginRegistry, PluginTarget, RuntimeConfig};
use mimir_protocol::{Actor, ActorRole, ErrorResponse, HealthResponse, PluginInfo};
use mimir_server::{AppSettings, AppState, StartupError, Stores};
use mimir_storage::{LocalFsBlobStore, SqliteStorage};
use serde_json::json;

async fn token_app() -> TestApp {
    TestApp::builder()
        .auth("auth-token")
        .env("MIMIR_API_TOKEN", API_TOKEN)
        .build()
        .await
}

#[tokio::test]
async fn health_reports_version_auth_plugin_and_enabled_plugins() {
    let app = TestApp::new().await;

    let health: HealthResponse = app.get("/v1/health").await.json();

    assert_eq!(
        health,
        HealthResponse {
            status: "ok".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            auth_plugin: "auth-none".into(),
            plugins: vec!["auth-none".into()],
        }
    );
}

#[tokio::test]
async fn auth_none_resolves_local_owner_for_me() {
    let app = TestApp::new().await;

    let actor: Actor = app.get("/v1/me").await.json();

    assert_eq!(
        actor,
        Actor {
            id: "local".into(),
            role: ActorRole::Owner,
        }
    );
}

#[tokio::test]
async fn auth_none_lists_plugins_with_enabled_flags() {
    let app = TestApp::new().await;

    let plugins: Vec<PluginInfo> = app.get("/v1/plugins").await.json();
    let auth_none = plugins.iter().find(|p| p.id == "auth-none").unwrap();

    assert_eq!(
        (auth_none.enabled, auth_none.hooks.clone()),
        (true, vec!["auth.resolve".to_string()])
    );
}

#[tokio::test]
async fn auth_token_health_is_public() {
    let app = token_app().await;

    let response = app.get("/v1/health").await;

    assert_eq!(response.status, StatusCode::OK);
}

#[tokio::test]
async fn auth_token_accepts_valid_bearer_token() {
    let app = token_app().await;
    let authed = app.with_header("authorization", &format!("Bearer {API_TOKEN}"));

    let actor: Actor = authed.get("/v1/me").await.json();

    assert_eq!(actor.id, "local");
}

#[tokio::test]
async fn auth_token_lists_plugins_with_valid_token() {
    let app = token_app().await;
    let authed = app.with_header("authorization", &format!("Bearer {API_TOKEN}"));

    let response = authed.get("/v1/plugins").await;
    let plugins: Vec<PluginInfo> = response.json();

    assert!(plugins.iter().any(|p| p.id == "auth-token" && p.enabled));
}

#[tokio::test]
async fn auth_token_rejects_missing_token_with_json_error() {
    let app = token_app().await;

    let response = app.get("/v1/me").await;
    let error: ErrorResponse = response.json();

    assert_eq!(
        (response.status, error.code.as_str()),
        (StatusCode::UNAUTHORIZED, "unauthorized")
    );
}

#[tokio::test]
async fn auth_token_rejects_wrong_token() {
    let app = token_app().await;
    let wrong = app.with_header("authorization", "Bearer not-the-token");

    let me = wrong.get("/v1/me").await.status;
    let plugins = wrong.get("/v1/plugins").await.status;
    let items = wrong.get("/v1/items").await.status;

    assert_eq!(
        (me, plugins, items),
        (
            StatusCode::UNAUTHORIZED,
            StatusCode::UNAUTHORIZED,
            StatusCode::UNAUTHORIZED
        )
    );
}

#[tokio::test]
async fn auth_token_rejects_non_bearer_scheme() {
    let app = token_app().await;
    let basic = app.with_header("authorization", &format!("Basic {API_TOKEN}"));

    assert_eq!(basic.get("/v1/me").await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unknown_routes_return_json_not_found() {
    let app = TestApp::new().await;

    let response = app.get("/v1/nope").await;
    let error: ErrorResponse = response.json();

    assert_eq!(
        (response.status, error.code.as_str()),
        (StatusCode::NOT_FOUND, "not_found")
    );
}

#[tokio::test]
async fn malformed_json_body_returns_json_bad_request() {
    let app = TestApp::new().await;

    let response = app.post("/v1/collections", json!({ "name": 5 })).await;
    let error: ErrorResponse = response.json();

    assert_eq!(
        (response.status, error.code.as_str()),
        (StatusCode::BAD_REQUEST, "bad_request")
    );
}

async fn build_state(
    auth_plugin: &str,
    enabled: Option<Vec<String>>,
) -> Result<AppState, StartupError> {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(SqliteStorage::connect_in_memory().await.unwrap());
    let blobs: Arc<dyn BlobStore> = Arc::new(LocalFsBlobStore::new(dir.path().join("blobs")));
    let registry = PluginRegistry::load(
        RuntimeConfig {
            plugin_dirs: vec![workspace_plugins_dir()],
            enabled,
            target: PluginTarget::Server,
            ..RuntimeConfig::default()
        },
        Arc::new(DefaultHostBridge),
    )
    .unwrap();
    AppState::new(
        Stores::from_sqlite(&db, blobs),
        registry,
        AppSettings {
            auth_plugin: auth_plugin.to_string(),
            ..AppSettings::default()
        },
    )
}

#[tokio::test]
async fn startup_rejects_missing_auth_plugin() {
    let err = build_state("auth-missing", None).await.err().unwrap();
    assert_eq!(err, StartupError::AuthPluginMissing("auth-missing".into()));
}

#[tokio::test]
async fn startup_rejects_disabled_auth_plugin() {
    let err = build_state("auth-token", Some(vec!["auth-none".into()]))
        .await
        .err()
        .unwrap();
    assert_eq!(err, StartupError::AuthPluginDisabled("auth-token".into()));
}
