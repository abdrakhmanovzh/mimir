use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::routing::post;
use image::{ImageFormat, RgbaImage};
use mimir_cli::ai::commands::run_ai_command;
use mimir_cli::cli::{Invocation, parse_args};
use mimir_cli::error::MimirResult;
use mimir_cli::garden::commands::run_garden_command;
use mimir_cli::plugin_settings::{CLASSIFIER_PLUGIN, classifier_settings, find_plugin};
use mimir_client_sdk::{ClientAuth, ClientConfig, MimirClient, UploadFile};
use mimir_core::{BlobStore, EnrichmentInput, ItemPatch};
use mimir_platform::{AiClassifierSettings, load_ai_settings};
use mimir_plugin_rt::{PluginRegistry, PluginTarget, RuntimeConfig};
use mimir_protocol::{CreateItemRequest, ItemDetail, ItemSummary, JobStage, PatchField};
use mimir_server::{
    AppSettings, AppState, ServerConfig, ServerHostBridge, Stores, WorkerSettings, build_router,
    bundled_plugins, run_startup_recovery, spawn_worker,
};
use mimir_storage::{LocalFsBlobStore, SqliteStorage};
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;

pub mod releases;

pub const MANAGED_SERVER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/managed-server.sh");
pub const GARDEN_API_KEY: &str = "sk-garden";
pub const TRUE_DESCRIPTION: &str = "The content is about baking bread";

pub struct ServerSetup {
    pub bind: String,
    pub auth_plugin: String,
    pub enabled: Vec<String>,
    pub plugin_configs: BTreeMap<String, Map<String, Value>>,
    pub data_dir: Option<PathBuf>,
    pub runs_jobs: bool,
    pub token: Option<String>,
    pub config_path: Option<PathBuf>,
}

pub struct LiveServer {
    pub client: MimirClient,
    pub url: String,
    state: AppState,
    _dir: TempDir,
}

impl LiveServer {
    pub async fn start() -> Self {
        Self::launch(None).await
    }

    pub async fn start_with_token(token: &str) -> Self {
        Self::launch(Some(token)).await
    }

    async fn launch(token: Option<&str>) -> Self {
        let auth_plugin = token.map_or("auth-none", |_| "auth-token");
        Self::serve(ServerSetup {
            bind: "127.0.0.1:0".to_string(),
            auth_plugin: auth_plugin.to_string(),
            enabled: vec![auth_plugin.to_string()],
            plugin_configs: BTreeMap::new(),
            data_dir: None,
            runs_jobs: false,
            token: token.map(str::to_string),
            config_path: None,
        })
        .await
    }

    pub async fn serve(setup: ServerSetup) -> Self {
        let ServerSetup {
            bind,
            auth_plugin,
            enabled,
            plugin_configs,
            data_dir,
            runs_jobs,
            token,
            config_path,
        } = setup;
        let secrets = token
            .clone()
            .map(|token| ("MIMIR_API_TOKEN".to_string(), token));
        let dir = tempfile::tempdir().unwrap();
        let data_dir = data_dir.unwrap_or_else(|| dir.path().to_path_buf());
        let database = format!("sqlite://{}", data_dir.join("mimir.db").display());
        let db = Arc::new(SqliteStorage::connect(&database).await.unwrap());
        let blob_store: Arc<dyn BlobStore> =
            Arc::new(LocalFsBlobStore::new(data_dir.join("blobs")));
        let stores = Stores::from_sqlite(&db, blob_store);
        let registry = PluginRegistry::load(
            RuntimeConfig {
                embedded_plugins: bundled_plugins(),
                enabled: Some(enabled),
                target: PluginTarget::Server,
                plugin_configs,
                ..RuntimeConfig::default()
            },
            Arc::new(
                ServerHostBridge::new(&stores).with_env_overrides(secrets.into_iter().collect()),
            ),
        )
        .unwrap();
        let state = AppState::new(
            stores,
            registry,
            AppSettings {
                auth_plugin,
                max_upload_bytes: 4 * 1024 * 1024,
                worker: WorkerSettings::default(),
                config_path,
            },
        )
        .unwrap();

        if runs_jobs {
            run_startup_recovery(&state).await.unwrap();
            drop(spawn_worker(state.clone(), state.shutdown_receiver()));
        }

        let listener = TcpListener::bind(bind).await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let router = build_router(state.clone());
        let mut shutdown = state.shutdown_receiver();
        tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    let _stopped = shutdown.wait_for(|stopped| *stopped).await;
                })
                .await
                .unwrap();
        });

        Self {
            client: MimirClient::new(
                ClientConfig::new(&url)
                    .with_auth(token.map_or(ClientAuth::None, ClientAuth::bearer)),
            )
            .unwrap(),
            url,
            state,
            _dir: dir,
        }
    }

    pub async fn create_text(&self, text: &str) -> String {
        let request = CreateItemRequest {
            raw_text: Some(text.to_string()),
            ..CreateItemRequest::default()
        };
        self.client.create_item(&request).await.unwrap().summary.id
    }

    pub async fn enrich(&self, item_id: &str, title: &str, auto_tags: &[&str]) -> ItemSummary {
        self.record_enrichment(EnrichmentInput {
            item_id: item_id.to_string(),
            plugin_id: "classifier".to_string(),
            stage: JobStage::Classify,
            detected_kind: None,
            title: Some(title.to_string()),
            summary: None,
            extracted_text: None,
            category: None,
            auto_tags: auto_tags.iter().map(|tag| (*tag).to_string()).collect(),
            confidence: None,
            data: Value::Null,
            error: None,
            updated_at: 1,
        })
        .await
    }

    pub async fn record_enrichment(&self, enrichment: EnrichmentInput) -> ItemSummary {
        let items = &self.state.items;
        let item_id = enrichment.item_id.clone();
        items.upsert_enrichment(enrichment).await.unwrap();
        items.recompute_resolved(&item_id, &[], 1).await.unwrap()
    }

    pub async fn create_image(&self, shade: u8) -> ItemDetail {
        let png = encoded_image(shade, ImageFormat::Png);
        self.upload(UploadFile::new("image/png", png).with_filename("shot.png"))
            .await
    }

    pub async fn set_preview(&self, item: &ItemSummary, blob_id: &str) {
        let patch = ItemPatch {
            preview_blob_id: PatchField::Value(blob_id.to_string()),
            updated_at: item.updated_at + 1,
            ..ItemPatch::default()
        };
        let items = &self.state.items;
        items
            .update_item(&item.owner_id, &item.id, patch)
            .await
            .unwrap();
    }

    pub async fn upload(&self, file: UploadFile) -> ItemDetail {
        self.client
            .create_item_with_files(&CreateItemRequest::default(), vec![file])
            .await
            .unwrap()
    }
}

impl Drop for LiveServer {
    fn drop(&mut self) {
        self.state.begin_shutdown();
    }
}

#[must_use]
pub fn encoded_image(shade: u8, format: ImageFormat) -> Vec<u8> {
    let mut encoded = Cursor::new(Vec::new());
    RgbaImage::from_pixel(8, 8, image::Rgba([shade, 0, 0, 255]))
        .write_to(&mut encoded, format)
        .unwrap();
    encoded.into_inner()
}

pub fn write_config(dir: &Path, bind: &str) {
    std::fs::write(
        dir.join("test-binary"),
        std::env::current_exe().unwrap().to_str().unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("desktop.toml"),
        format!(
            r#"
            active_profile = "local"
            [profiles.local]
            mode = "local_managed"
            bind = "{bind}"
            data_dir = "{dir}"
            config_path = "{dir}/mimir.toml"
            server_bin = "{MANAGED_SERVER}"
            "#,
            dir = dir.display(),
        ),
    )
    .unwrap();
    std::fs::write(dir.join("mimir.toml"), "").unwrap();
}

async fn garden_answer(State(prompts): State<Arc<Mutex<Vec<Value>>>>, body: String) -> String {
    let request: Value = serde_json::from_str(&body).unwrap();
    let prompt: Value =
        serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
    let ids: Vec<&Value> = ["untagged_items", "tagged_items"]
        .into_iter()
        .flat_map(|list| prompt[list].as_array().unwrap())
        .map(|item| &item["id"])
        .collect();
    let answer = json!({
        "new_tags": [{
            "name": "baking",
            "true_description": TRUE_DESCRIPTION,
            "false_description": "Baking is only mentioned",
            "reason": "Bread comes up often",
            "matching_item_ids": ids,
        }],
        "improved_tags": [],
        "new_collections": [{
            "name": "Kitchen",
            "reason": "A home for recipes",
            "matching_item_ids": ids,
        }],
    });
    prompts.lock().unwrap().push(prompt);
    json!({ "choices": [{ "message": { "content": answer.to_string() } }] }).to_string()
}

async fn classifier_answer(body: String) -> String {
    let request: Value = serde_json::from_str(&body).unwrap();
    let answers: Map<String, Value> = request["questions"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(id, question)| {
            let answer = match id.as_str() {
                "detected_kind" => json!({ "choice": "note", "confidence": 0.9 }),
                _ if question.to_string().contains(TRUE_DESCRIPTION)
                    || id.starts_with("collection:") =>
                {
                    json!({ "noul": 0.99 })
                }
                _ => json!({ "noul": 0.01 }),
            };
            (id.clone(), answer)
        })
        .collect();
    json!({ "answers": answers }).to_string()
}

pub async fn start_models() -> (String, Arc<Mutex<Vec<Value>>>) {
    let prompts = Arc::<Mutex<Vec<Value>>>::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/v1/chat/completions", post(garden_answer))
        .route("/v1/systemone", post(classifier_answer))
        .with_state(Arc::clone(&prompts));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, prompts)
}

async fn mimir(dir: &Path, command: &str, input: &str) -> MimirResult<String> {
    let line = format!("{command} --config {}", dir.join("desktop.toml").display());
    match parse_args(line.split(' ').map(str::to_string)) {
        Ok(Invocation::Ai(options)) => run_ai_command(options, &mut input.as_bytes()).await,
        Ok(Invocation::Garden(options)) => run_garden_command(options, &mut input.as_bytes()).await,
        other => panic!("{command:?} is not a plugin command: {other:?}"),
    }
}

pub async fn tags_of(client: &MimirClient, id: &str, expected: &[&str]) {
    let settled = async {
        loop {
            if let Ok(item) = client.get_item(id).await
                && item.summary.resolved_tags == expected
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), settled)
        .await
        .unwrap();
}

pub struct GardenVault {
    pub dir: TempDir,
    pub bind: String,
    pub client: MimirClient,
    pub models: String,
    pub prompts: Arc<Mutex<Vec<Value>>>,
}

impl GardenVault {
    pub async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bind = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .unwrap()
            .to_string();
        write_config(dir.path(), &bind);
        let (models, prompts) = start_models().await;
        Self {
            client: MimirClient::from_url(format!("http://{bind}")).unwrap(),
            dir,
            bind,
            models,
            prompts,
        }
    }

    #[must_use]
    pub fn server_config(&self) -> PathBuf {
        self.dir.path().join("mimir.toml")
    }

    #[must_use]
    pub fn saved_taxonomy(&self) -> AiClassifierSettings {
        load_ai_settings(&self.server_config()).unwrap()
    }

    pub async fn live_taxonomy(&self) -> AiClassifierSettings {
        let plugins = self.client.list_plugins().await.unwrap();
        classifier_settings(find_plugin(&plugins, CLASSIFIER_PLUGIN).unwrap()).settings
    }

    pub async fn run(&self, command: &str, input: &str) -> MimirResult<String> {
        mimir(self.dir.path(), command, input).await
    }

    pub async fn enable_classifier(&self) {
        let command = format!("ai configure --enable --url {} --tags rust", self.models);
        self.run(&command, "").await.unwrap();
    }

    pub async fn enable_gardener(&self) -> String {
        let command = format!(
            "garden configure --enable --url {} --model thinker --max-items 5 --api-key-stdin",
            self.models
        );
        self.run(&command, &format!("{GARDEN_API_KEY}\n"))
            .await
            .unwrap()
    }
}

#[cfg(unix)]
pub async fn serve_managed_from_env() {
    use tokio::signal::unix::{SignalKind, signal};

    let (Ok(bind), Ok(config_path), Ok(data_dir)) = (
        std::env::var("MIMIR_TEST_SERVER_BIND"),
        std::env::var("MIMIR_TEST_SERVER_CONFIG"),
        std::env::var("MIMIR_TEST_SERVER_DATA"),
    ) else {
        return;
    };
    let mut terminate = signal(SignalKind::terminate()).unwrap();
    let config = ServerConfig::load_from_path(Path::new(&config_path)).unwrap();
    let _server = LiveServer::serve(ServerSetup {
        bind,
        enabled: config.effective_enabled_plugins(),
        auth_plugin: config.auth.plugin,
        plugin_configs: config.plugins.config,
        data_dir: Some(data_dir.into()),
        runs_jobs: true,
        token: None,
        config_path: Some(config_path.into()),
    })
    .await;
    tokio::select! {
        _ = terminate.recv() => {}
        () = tokio::time::sleep(Duration::from_secs(60)) => {}
    }
}
