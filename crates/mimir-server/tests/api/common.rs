use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use bytes::Bytes;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use mimir_core::BlobStore;
use mimir_plugin_rt::{PluginRegistry, PluginTarget, RuntimeConfig};
use mimir_protocol::ItemDetail;
use mimir_server::{
    AppSettings, AppState, ServerHostBridge, Stores, WorkerSettings, build_router, run_ready_jobs,
};
use mimir_storage::{LocalFsBlobStore, SqliteStorage};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

pub const API_TOKEN: &str = "test-secret-token";

pub struct TestPlugin {
    pub id: &'static str,
    pub manifest: Value,
    pub source: &'static str,
}

pub fn workspace_plugins_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("plugins")
}

fn override_with_local_network(id: &str, plugin_root: &Path) {
    let original = workspace_plugins_dir().join(id);
    let copy = plugin_root.join(id);
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::copy(original.join("init.luau"), copy.join("init.luau")).unwrap();

    let raw = std::fs::read(original.join("mimir-plugin.json")).unwrap();
    let mut manifest: Value = serde_json::from_slice(&raw).unwrap();
    let permissions = manifest["permissions"].as_array_mut().unwrap();
    permissions.push(json!("network.local"));
    std::fs::write(copy.join("mimir-plugin.json"), manifest.to_string()).unwrap();
}

pub fn sample_png(width: u32, height: u32) -> Vec<u8> {
    let mut png = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, Rgb([20, 120, 220])))
        .write_to(&mut png, ImageFormat::Png)
        .unwrap();
    png.into_inner()
}

pub fn id_of(value: &Value) -> String {
    value["id"].as_str().unwrap().to_string()
}

pub async fn detail(app: &TestApp, id: &str) -> ItemDetail {
    let response = app.get(&format!("/v1/items/{id}")).await;
    assert_eq!(response.status, StatusCode::OK);
    response.json()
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

pub fn ingest_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-ingest",
        manifest: json!({
            "id": "test-ingest",
            "name": "Test Ingest Normalizer",
            "version": "0.1.0",
            "target": "server",
            "priority": 5,
            "hooks": ["item.ingest.before"],
            "permissions": []
        }),
        source: r#"
return {
    ["item.ingest.before"] = function(draft)
        if draft.raw_text == "reject me" then
            error("capture rejected by policy")
        end
        if draft.source_url ~= nil then
            draft.source_url = string.gsub(draft.source_url, "%?utm_source=[^&]*$", "")
        end
        local tags = {}
        for _, tag in ipairs(draft.user_tags or {}) do
            table.insert(tags, tag)
        end
        table.insert(tags, "ingested")
        draft.user_tags = tags
        return draft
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
        local base = ctx.item.raw_text or ctx.item.source_url or "blob"
        return {
            title = "Extracted " .. base,
            extracted_text = "zanzibar quokka " .. base,
            detected_kind = "webpage",
            auto_tags = { "extracted" },
            data = { blob_count = #ctx.blobs },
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
        local extracted = nil
        for _, e in ipairs(ctx.enrichments) do
            if e.stage == "extract" and e.extracted_text ~= nil then
                extracted = e.extracted_text
            end
        end
        return {
            detected_kind = "Article",
            category = "Research",
            summary = extracted,
            auto_tags = { "Classified" },
            confidence = 0.75,
        }
    end,
}
"#,
    }
}

pub fn filing_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-filing",
        manifest: json!({
            "id": "test-filing",
            "name": "Test Collection Filing",
            "version": "0.1.0",
            "target": "server",
            "priority": 20,
            "hooks": ["item.extract"],
            "permissions": ["items.enrich"]
        }),
        source: r#"
return {
    ["item.extract"] = function(ctx)
        local names = {}
        for _, collection in ctx.collections do
            table.insert(names, `{collection.name}:{collection.kind}`)
        end
        table.sort(names)
        return {
            collection_ids = string.split(ctx.item.raw_text, " "),
            data = { names = names },
        }
    end,
}
"#,
    }
}

pub fn post_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-post",
        manifest: json!({
            "id": "test-post",
            "name": "Test Post Hook",
            "version": "0.1.0",
            "target": "server",
            "priority": 30,
            "hooks": ["item.post", "item.deleted"],
            "permissions": ["items.read", "kv"]
        }),
        source: r#"
return {
    ["item.post"] = function(ctx)
        mimir.kv.set("last_post", { item_id = ctx.item.id, kind = ctx.item.resolved_kind })
        return nil
    end,
    ["item.deleted"] = function(payload)
        mimir.kv.set("deleted:" .. payload.item_id, true)
        return nil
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
            "permissions": ["items.enrich", "kv"]
        }),
        source: r#"
return {
    ["item.extract"] = function(ctx)
        local calls = mimir.kv.get("calls") or 0
        mimir.kv.set("calls", calls + 1)
        error("upstream exploded")
    end,
}
"#,
    }
}

pub fn flaky_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-flaky",
        manifest: json!({
            "id": "test-flaky",
            "name": "Flaky Extractor",
            "version": "0.1.0",
            "target": "server",
            "priority": 50,
            "hooks": ["item.extract"],
            "permissions": ["items.enrich", "kv"]
        }),
        source: r#"
return {
    ["item.extract"] = function(ctx)
        local calls = mimir.kv.get("calls") or 0
        mimir.kv.set("calls", calls + 1)
        if calls == 0 then
            error("transient failure")
        end
        return { category = "recovered" }
    end,
}
"#,
    }
}

pub fn preview_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-preview",
        manifest: json!({
            "id": "test-preview",
            "name": "Test Preview Generator",
            "version": "0.1.0",
            "target": "server",
            "priority": 20,
            "hooks": ["item.extract"],
            "permissions": ["items.enrich", "blobs.read", "blobs.write"]
        }),
        source: r#"
return {
    ["item.extract"] = function(ctx)
        local blob = mimir.blobs.read(ctx.blobs[1].id)
        local source = mimir.image.inspect(blob.bytes)
        local thumb = mimir.image.thumbnail(blob.bytes, {
            max_width = 64,
            max_height = 64,
            format = "webp",
        })
        local preview = mimir.blobs.write({
            mime_type = thumb.mime_type,
            bytes = thumb.bytes,
            width = thumb.width,
            height = thumb.height,
        })
        return {
            detected_kind = "image",
            data = { width = source.width, height = source.height, preview = preview.id },
        }
    end,
}
"#,
    }
}

pub struct TestAppBuilder {
    auth_plugin: String,
    plugins: Vec<TestPlugin>,
    builtins: Vec<String>,
    plugin_configs: BTreeMap<String, Map<String, Value>>,
    local_network: Vec<String>,
    env: HashMap<String, String>,
    worker: WorkerSettings,
    max_upload_bytes: usize,
    db: Option<Arc<SqliteStorage>>,
    data_dir: Option<Arc<TempDir>>,
    config_path: Option<PathBuf>,
    extra_plugin_dirs: Vec<PathBuf>,
}

impl TestAppBuilder {
    pub fn config_path(mut self, path: PathBuf) -> Self {
        self.config_path = Some(path);
        self
    }

    pub fn plugin_dir(mut self, dir: PathBuf) -> Self {
        self.extra_plugin_dirs.push(dir);
        self
    }

    pub fn auth(mut self, plugin: &str) -> Self {
        self.auth_plugin = plugin.to_string();
        self
    }

    pub fn plugin(mut self, plugin: TestPlugin) -> Self {
        self.plugins.push(plugin);
        self
    }

    pub fn builtin(mut self, id: &str) -> Self {
        self.builtins.push(id.to_string());
        self
    }

    pub fn plugin_config(mut self, id: &str, config: Map<String, Value>) -> Self {
        self.plugin_configs.insert(id.to_string(), config);
        self
    }

    pub fn local_network(mut self, id: &str) -> Self {
        self.local_network.push(id.to_string());
        self
    }

    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.env.insert(key.to_string(), value.to_string());
        self
    }

    pub const fn worker(mut self, worker: WorkerSettings) -> Self {
        self.worker = worker;
        self
    }

    pub const fn max_upload_bytes(mut self, max: usize) -> Self {
        self.max_upload_bytes = max;
        self
    }

    pub fn reuse_storage(mut self, other: &TestApp) -> Self {
        self.db = Some(Arc::clone(&other.db));
        self.data_dir = Some(Arc::clone(&other.dir));
        self
    }

    pub async fn build(self) -> TestApp {
        let dir = self
            .data_dir
            .unwrap_or_else(|| Arc::new(tempfile::tempdir().unwrap()));
        let plugin_root = dir.path().join(format!("plugins-{}", mimir_core::new_id()));
        std::fs::create_dir_all(&plugin_root).unwrap();

        let mut enabled = vec![self.auth_plugin.clone()];
        enabled.extend(self.builtins);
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
        for id in &self.local_network {
            override_with_local_network(id, &plugin_root);
        }

        let db = match self.db {
            Some(db) => db,
            None => Arc::new(SqliteStorage::connect_in_memory().await.unwrap()),
        };
        let blob_store: Arc<dyn BlobStore> =
            Arc::new(LocalFsBlobStore::new(dir.path().join("blobs")));
        let stores = Stores::from_sqlite(&db, blob_store);

        let host = Arc::new(ServerHostBridge::new(&stores).with_env_overrides(self.env));
        let registry = PluginRegistry::load(
            RuntimeConfig {
                plugin_dirs: [
                    vec![workspace_plugins_dir(), plugin_root],
                    self.extra_plugin_dirs,
                ]
                .concat(),
                enabled: Some(enabled),
                target: PluginTarget::Server,
                plugin_configs: self.plugin_configs,
                ..RuntimeConfig::default()
            },
            host,
        )
        .unwrap();

        let state = AppState::new(
            stores,
            registry,
            AppSettings {
                auth_plugin: self.auth_plugin,
                max_upload_bytes: self.max_upload_bytes,
                worker: self.worker,
                config_path: self.config_path,
            },
        )
        .unwrap();

        TestApp {
            router: build_router(state.clone()),
            state,
            db,
            dir,
            headers: Vec::new(),
        }
    }
}

pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl TestResponse {
    pub fn json<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "invalid json ({e}) status={} body={}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    pub fn value(&self) -> Value {
        self.json()
    }

    pub fn header(&self, name: header::HeaderName) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }
}

pub struct TestApp {
    pub state: AppState,
    pub router: Router,
    pub db: Arc<SqliteStorage>,
    pub dir: Arc<TempDir>,
    headers: Vec<(String, String)>,
}

impl TestApp {
    pub fn builder() -> TestAppBuilder {
        TestAppBuilder {
            auth_plugin: "auth-none".to_string(),
            plugins: Vec::new(),
            builtins: Vec::new(),
            plugin_configs: BTreeMap::new(),
            local_network: Vec::new(),
            env: HashMap::new(),
            worker: WorkerSettings {
                poll_interval_ms: 50,
                base_backoff_ms: 0,
                max_attempts: 3,
                ..WorkerSettings::default()
            },
            max_upload_bytes: 1024 * 1024,
            db: None,
            data_dir: None,
            config_path: None,
            extra_plugin_dirs: Vec::new(),
        }
    }

    pub async fn new() -> Self {
        Self::builder().build().await
    }

    pub fn as_user(&self, user: &str) -> Self {
        Self {
            state: self.state.clone(),
            router: self.router.clone(),
            db: Arc::clone(&self.db),
            dir: Arc::clone(&self.dir),
            headers: vec![("x-test-user".to_string(), user.to_string())],
        }
    }

    pub fn with_header(&self, name: &str, value: &str) -> Self {
        let mut headers = self.headers.clone();
        headers.push((name.to_string(), value.to_string()));
        Self {
            state: self.state.clone(),
            router: self.router.clone(),
            db: Arc::clone(&self.db),
            dir: Arc::clone(&self.dir),
            headers,
        }
    }

    pub async fn send(&self, mut request: Request<Body>) -> TestResponse {
        for (name, value) in &self.headers {
            request.headers_mut().insert(
                header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        TestResponse {
            status,
            headers,
            body,
        }
    }

    pub async fn request(&self, method: Method, path: &str, body: Option<Value>) -> TestResponse {
        let builder = Request::builder().method(method).uri(path);
        let request = match body {
            Some(json) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&json).unwrap()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        };
        self.send(request).await
    }

    pub async fn get(&self, path: &str) -> TestResponse {
        self.request(Method::GET, path, None).await
    }

    pub async fn post(&self, path: &str, body: Value) -> TestResponse {
        self.request(Method::POST, path, Some(body)).await
    }

    pub async fn patch(&self, path: &str, body: Value) -> TestResponse {
        self.request(Method::PATCH, path, Some(body)).await
    }

    pub async fn delete(&self, path: &str) -> TestResponse {
        self.request(Method::DELETE, path, None).await
    }

    pub async fn multipart(&self, path: &str, parts: &[Part<'_>]) -> TestResponse {
        let boundary = "mimir-test-boundary-7MA4YWxkTrZu0gW";
        let request = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(encode_multipart(boundary, parts)))
            .unwrap();
        self.send(request).await
    }

    pub async fn create_text(&self, text: &str, tags: &[&str]) -> Value {
        let response = self
            .post("/v1/items", json!({ "raw_text": text, "user_tags": tags }))
            .await;
        assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
        response.value()
    }

    pub async fn run_jobs(&self) -> usize {
        run_ready_jobs(&self.state).await.unwrap()
    }

    pub async fn kv(&self, plugin: &str, owner: &str, key: &str) -> Option<Value> {
        self.state.kv.get(plugin, owner, key).await.unwrap()
    }
}

pub enum Part<'a> {
    Text(&'a str, &'a str),
    File {
        name: &'a str,
        filename: &'a str,
        content_type: &'a str,
        bytes: &'a [u8],
    },
}

pub fn encode_multipart(boundary: &str, parts: &[Part<'_>]) -> Vec<u8> {
    let mut body = Vec::new();
    for part in parts {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        match part {
            Part::Text(name, value) => {
                body.extend_from_slice(
                    format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
                );
                body.extend_from_slice(value.as_bytes());
            }
            Part::File {
                name,
                filename,
                content_type,
                bytes,
            } => {
                body.extend_from_slice(
                    format!(
                        "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
                    )
                    .as_bytes(),
                );
                body.extend_from_slice(bytes);
            }
        }
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}
