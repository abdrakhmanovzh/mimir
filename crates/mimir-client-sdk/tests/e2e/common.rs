use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use mimir_client_sdk::protocol::{CreateItemRequest, ItemDetail, ItemStatus, ServerEvent};
use mimir_client_sdk::{ClientAuth, EventStream, MimirClient};
use mimir_core::BlobStore;
use mimir_plugin_rt::{PluginRegistry, PluginTarget, RuntimeConfig};
use mimir_server::{
    AppSettings, AppState, ServerHostBridge, Stores, WorkerSettings, build_router, spawn_worker,
};
use mimir_storage::{LocalFsBlobStore, SqliteStorage};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

pub const API_TOKEN: &str = "sdk-test-token";
pub const EVENT_TIMEOUT: Duration = Duration::from_secs(5);

pub struct TestPlugin {
    pub id: &'static str,
    pub manifest: Value,
    pub source: &'static str,
}

pub fn multi_user_auth() -> TestPlugin {
    TestPlugin {
        id: "test-auth-multi",
        manifest: json!({
            "id": "test-auth-multi",
            "name": "Test Multi-User Auth",
            "version": "0.1.0",
            "target": "server",
            "priority": 1,
            "hooks": ["auth.resolve"],
            "permissions": ["auth.provide"]
        }),
        source: r#"
return {
    ["auth.resolve"] = function(req)
        local user = req.headers["x-test-user"]
        if user == nil or user == "" then
            return nil
        end
        return { id = user, role = "owner" }
    end,
}
"#,
    }
}

pub fn extract_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-extract",
        manifest: json!({
            "id": "test-extract",
            "name": "Test Extractor",
            "version": "0.1.0",
            "target": "server",
            "priority": 20,
            "hooks": ["item.extract"],
            "permissions": ["items.read", "items.enrich", "kv"]
        }),
        source: r#"
return {
    ["item.extract"] = function(ctx)
        local calls = mimir.kv.get("calls") or 0
        mimir.kv.set("calls", calls + 1)
        return {
            title = "Extracted " .. (ctx.item.raw_text or "blob"),
            extracted_text = "zanzibar quokka",
            detected_kind = "webpage",
        }
    end,
}
"#,
    }
}

pub fn classify_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-classify",
        manifest: json!({
            "id": "test-classify",
            "name": "Test Classifier",
            "version": "0.1.0",
            "target": "server",
            "priority": 10,
            "hooks": ["item.classify"],
            "permissions": ["items.read", "items.enrich", "kv"]
        }),
        source: r#"
return {
    ["item.classify"] = function(ctx)
        local calls = mimir.kv.get("calls") or 0
        mimir.kv.set("calls", calls + 1)
        return {
            detected_kind = "article",
            category = "research",
            auto_tags = { "classified" },
        }
    end,
}
"#,
    }
}

pub fn action_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-action",
        manifest: json!({
            "id": "test-action",
            "name": "Test Action",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["plugin.action"],
            "permissions": ["items.read"]
        }),
        source: r#"
return {
    ["plugin.action"] = function(ctx)
        local page = mimir.items.search({ q = ctx.input.q })
        return { action = ctx.action, found = #page.items }
    end,
}
"#,
    }
}

pub fn failing_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-fail",
        manifest: json!({
            "id": "test-fail",
            "name": "Always Failing Extractor",
            "version": "0.1.0",
            "target": "server",
            "priority": 40,
            "hooks": ["item.extract"],
            "permissions": ["items.enrich"]
        }),
        source: r#"
return {
    ["item.extract"] = function(ctx)
        error("upstream exploded")
    end,
}
"#,
    }
}

fn workspace_plugins_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("plugins")
}

pub struct ServerBuilder {
    auth_plugin: &'static str,
    plugins: Vec<TestPlugin>,
    env: HashMap<String, String>,
}

impl ServerBuilder {
    pub const fn auth(mut self, plugin: &'static str) -> Self {
        self.auth_plugin = plugin;
        self
    }

    pub fn plugin(mut self, plugin: TestPlugin) -> Self {
        self.plugins.push(plugin);
        self
    }

    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.env.insert(key.to_string(), value.to_string());
        self
    }

    pub async fn start(self) -> LiveServer {
        let dir = tempfile::tempdir().unwrap();
        let plugin_root = dir.path().join("plugins");
        std::fs::create_dir_all(&plugin_root).unwrap();

        let mut enabled = vec![self.auth_plugin.to_string()];
        for plugin in &self.plugins {
            let plugin_dir = plugin_root.join(plugin.id);
            std::fs::create_dir_all(&plugin_dir).unwrap();
            std::fs::write(
                plugin_dir.join("mimir-plugin.json"),
                serde_json::to_vec_pretty(&plugin.manifest).unwrap(),
            )
            .unwrap();
            std::fs::write(plugin_dir.join("init.luau"), plugin.source).unwrap();
            enabled.push(plugin.id.to_string());
        }

        let db = Arc::new(SqliteStorage::connect_in_memory().await.unwrap());
        let blob_store: Arc<dyn BlobStore> =
            Arc::new(LocalFsBlobStore::new(dir.path().join("blobs")));
        let stores = Stores::from_sqlite(&db, blob_store);
        let host = Arc::new(ServerHostBridge::new(&stores).with_env_overrides(self.env));
        let registry = PluginRegistry::load(
            RuntimeConfig {
                plugin_dirs: vec![workspace_plugins_dir(), plugin_root],
                enabled: Some(enabled),
                target: PluginTarget::Server,
                ..RuntimeConfig::default()
            },
            host,
        )
        .unwrap();
        let state = AppState::new(
            stores,
            registry,
            AppSettings {
                auth_plugin: self.auth_plugin.to_string(),
                max_upload_bytes: 1024 * 1024,
                worker: WorkerSettings {
                    poll_interval_ms: 20,
                    base_backoff_ms: 0,
                    max_attempts: 1,
                    ..WorkerSettings::default()
                },
                config_path: None,
            },
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = build_router(state.clone());
        let mut shutdown = state.shutdown_receiver();
        let server = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    let _stopped = shutdown.wait_for(|stopped| *stopped).await;
                })
                .await
                .unwrap();
        });
        let worker = spawn_worker(state.clone(), state.shutdown_receiver());

        LiveServer {
            addr,
            state,
            server,
            worker,
            _dir: dir,
        }
    }
}

pub struct LiveServer {
    pub addr: SocketAddr,
    pub state: AppState,
    server: JoinHandle<()>,
    worker: JoinHandle<()>,
    _dir: TempDir,
}

impl LiveServer {
    pub fn builder() -> ServerBuilder {
        ServerBuilder {
            auth_plugin: "auth-none",
            plugins: Vec::new(),
            env: HashMap::new(),
        }
    }

    pub async fn start() -> Self {
        Self::builder().start().await
    }

    pub fn url(&self) -> String {
        format!("http://{}/", self.addr)
    }

    pub fn client(&self) -> MimirClient {
        MimirClient::from_url(self.url()).unwrap()
    }

    pub fn client_as(&self, user: &str) -> MimirClient {
        self.client()
            .with_auth(ClientAuth::header("x-test-user", user))
            .unwrap()
    }

    pub async fn plugin_calls(&self, plugin_id: &str, owner_id: &str) -> f64 {
        self.state
            .kv
            .get(plugin_id, owner_id, "calls")
            .await
            .unwrap()
            .and_then(|value| value.as_f64())
            .unwrap_or_default()
    }

    pub async fn shutdown(&mut self) {
        self.state.begin_shutdown();
        tokio::time::timeout(EVENT_TIMEOUT, &mut self.server)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(EVENT_TIMEOUT, &mut self.worker)
            .await
            .unwrap()
            .unwrap();
    }
}

impl Drop for LiveServer {
    fn drop(&mut self) {
        self.state.begin_shutdown();
    }
}

pub fn text_item(text: &str) -> CreateItemRequest {
    CreateItemRequest {
        raw_text: Some(text.to_string()),
        ..CreateItemRequest::default()
    }
}

pub fn tagged_item(text: &str, tags: &[&str]) -> CreateItemRequest {
    CreateItemRequest {
        raw_text: Some(text.to_string()),
        user_tags: tags.iter().map(|tag| (*tag).to_string()).collect(),
        ..CreateItemRequest::default()
    }
}

pub async fn create_text(client: &MimirClient, text: &str) -> ItemDetail {
    client.create_item(&text_item(text)).await.unwrap()
}

pub async fn next_event(events: &mut EventStream) -> ServerEvent {
    tokio::time::timeout(EVENT_TIMEOUT, events.next_event())
        .await
        .expect("timed out waiting for server event")
        .expect("event stream ended unexpectedly")
        .expect("event stream yielded an error")
}

pub async fn wait_for_event<F>(events: &mut EventStream, mut predicate: F) -> ServerEvent
where
    F: FnMut(&ServerEvent) -> bool,
{
    loop {
        let event = next_event(events).await;
        if predicate(&event) {
            return event;
        }
    }
}

pub async fn wait_until_settled(events: &mut EventStream, item_id: &str) -> ServerEvent {
    wait_for_event(events, |event| {
        matches!(
            event,
            ServerEvent::ItemUpdated { item_id: id, status: ItemStatus::Ready | ItemStatus::Failed }
                if id == item_id
        )
    })
    .await
}
