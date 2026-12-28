use std::path::PathBuf;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::Request;
use mimir_core::BlobStore;
use mimir_plugin_rt::{PluginRegistry, RuntimeConfig};
use mimir_protocol::{Actor, HealthResponse, PluginInfo};
use mimir_server::{
    AppSettings, AppState, ServerConfig, ServerHostBridge, Stores, build_router, bundled_plugins,
};
use mimir_storage::{LocalFsBlobStore, SqliteStorage};
use serde::de::DeserializeOwned;
use serde_json::json;
use tempfile::TempDir;
use tower::ServiceExt;

struct BundledServer {
    router: axum::Router,
    _data_dir: TempDir,
}

impl BundledServer {
    async fn start(plugin_dirs: Vec<PathBuf>) -> Self {
        let data_dir = tempfile::tempdir().unwrap();
        let db = Arc::new(SqliteStorage::connect_in_memory().await.unwrap());
        let blobs: Arc<dyn BlobStore> = Arc::new(LocalFsBlobStore::new(data_dir.path()));
        let stores = Stores::from_sqlite(&db, blobs);
        let mut registry = PluginRegistry::load(
            RuntimeConfig {
                embedded_plugins: bundled_plugins(),
                plugin_dirs,
                enabled: Some(ServerConfig::default().effective_enabled_plugins()),
                ..RuntimeConfig::default()
            },
            Arc::new(ServerHostBridge::new(&stores)),
        )
        .unwrap();
        registry.reload().unwrap();
        let state = AppState::new(stores, registry, AppSettings::default()).unwrap();
        Self {
            router: build_router(state),
            _data_dir: data_dir,
        }
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> T {
        let request = Request::get(path).body(Body::empty()).unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }
}

#[tokio::test]
async fn bundled_plugins_serve_without_any_plugin_directory() {
    let server = BundledServer::start(Vec::new()).await;

    let health: HealthResponse = server.get("/v1/health").await;
    assert_eq!(
        (health.auth_plugin.as_str(), health.plugins),
        (
            "auth-none",
            vec!["auth-none".to_string(), "extractor-web".to_string()]
        )
    );
    assert_eq!(server.get::<Actor>("/v1/me").await.id, "local");

    let installed: Vec<PluginInfo> = server.get("/v1/plugins").await;
    assert_eq!(
        installed
            .iter()
            .map(|plugin| plugin.id.as_str())
            .collect::<Vec<_>>(),
        [
            "auth-none",
            "auth-token",
            "classifier-system1",
            "extractor-web",
            "llm-openai",
            "taxonomy-gardener"
        ]
    );
}

#[tokio::test]
async fn disk_plugin_overrides_the_bundled_plugin_with_the_same_id() {
    let plugin_root = tempfile::tempdir().unwrap();
    let plugin_dir = plugin_root.path().join("my-auth");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let manifest = json!({
        "id": "auth-none",
        "name": "Custom Local Auth",
        "version": "9.0.0",
        "target": "server",
        "hooks": ["auth.resolve"],
        "permissions": ["auth.provide"]
    });
    std::fs::write(plugin_dir.join("mimir-plugin.json"), manifest.to_string()).unwrap();
    std::fs::write(
        plugin_dir.join("init.luau"),
        r#"return { ["auth.resolve"] = function() return { id = "custom", role = "owner" } end }"#,
    )
    .unwrap();

    let server = BundledServer::start(vec![plugin_root.path().to_path_buf()]).await;

    assert_eq!(server.get::<Actor>("/v1/me").await.id, "custom");
    let health: HealthResponse = server.get("/v1/health").await;
    assert!(health.plugins.contains(&"extractor-web".to_string()));
}
