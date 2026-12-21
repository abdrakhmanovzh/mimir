use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use image::{ImageFormat, RgbaImage};
use mimir_client_sdk::{Bytes, ClientAuth, ClientConfig, MimirClient, UploadFile};
use mimir_core::{BlobStore, EnrichmentInput, ItemPatch};
use mimir_desktop::palette::palette;
use mimir_desktop::plugins::ClientPlugins;
use mimir_desktop::profile::ProfileStore;
use mimir_desktop::recall::{RecallCommand, RecallHandle, RecallState, recall};
use mimir_desktop::services::{CaptureDevices, Services, WindowRequest, WindowRequests};
use mimir_platform::{
    Clipboard, ClipboardContent, Notifier, PlatformError, PlatformResult, ScreenshotCapturer,
};
use mimir_plugin_rt::{PluginRegistry, PluginTarget, RuntimeConfig};
use mimir_protocol::{CreateItemRequest, ItemDetail, ItemSummary, JobStage, PatchField};
use mimir_server::{
    AppSettings, AppState, ServerHostBridge, Stores, WorkerSettings, build_router, bundled_plugins,
    run_startup_recovery, spawn_worker,
};
use mimir_storage::{LocalFsBlobStore, SqliteStorage};
use serde_json::{Map, Value};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const WAIT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct FakeClipboard(Mutex<Option<ClipboardContent>>);

impl FakeClipboard {
    pub const fn holding(content: ClipboardContent) -> Self {
        Self(Mutex::new(Some(content)))
    }

    pub fn content(&self) -> Option<ClipboardContent> {
        self.0.lock().unwrap().clone()
    }

    fn put(&self, content: ClipboardContent) {
        self.0.lock().unwrap().replace(content);
    }
}

#[async_trait]
impl Clipboard for FakeClipboard {
    async fn read(&self) -> PlatformResult<Option<ClipboardContent>> {
        Ok(self.content())
    }

    async fn write_text(&self, text: &str) -> PlatformResult<()> {
        self.put(ClipboardContent::Text(text.to_string()));
        Ok(())
    }

    async fn write_png(&self, png: &[u8]) -> PlatformResult<()> {
        self.put(ClipboardContent::ImagePng(Bytes::copy_from_slice(png)));
        Ok(())
    }
}

pub struct FakeScreenshot(pub fn() -> PlatformResult<Bytes>);

#[async_trait]
impl ScreenshotCapturer for FakeScreenshot {
    async fn capture_region(&self) -> PlatformResult<Bytes> {
        (self.0)()
    }
}

pub struct FakeNotifier(UnboundedSender<(String, String)>);

impl FakeNotifier {
    pub fn channel() -> (Self, UnboundedReceiver<(String, String)>) {
        let (sender, notices) = unbounded_channel();
        (Self(sender), notices)
    }
}

#[async_trait]
impl Notifier for FakeNotifier {
    async fn notify(&self, title: &str, body: &str) {
        let _ = self.0.send((title.to_string(), body.to_string()));
    }
}

pub fn idle_devices() -> CaptureDevices {
    CaptureDevices {
        clipboard: Arc::new(FakeClipboard::default()),
        screenshots: Arc::new(FakeScreenshot(|| Err(PlatformError::Cancelled))),
        notifier: Arc::new(FakeNotifier::channel().0),
    }
}

pub struct Launched {
    pub services: Services,
    pub recall: RecallHandle,
    pub windows: UnboundedReceiver<WindowRequest>,
}

pub fn launch(socket: &Path, profiles: ProfileStore, devices: CaptureDevices) -> Launched {
    let (handle, driver) = recall(Arc::clone(&devices.clipboard), ClientPlugins::default());
    let (_, palette) = palette(Arc::clone(&devices.clipboard), ClientPlugins::default());
    let (requests, windows) = WindowRequests::channel();
    let recall = (handle.clone(), driver);
    let services =
        Services::start_without_tray(socket, profiles, recall, palette, requests, devices).unwrap();
    Launched {
        services,
        recall: handle,
        windows,
    }
}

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

pub fn encoded_image(shade: u8, format: ImageFormat) -> Vec<u8> {
    let mut encoded = Cursor::new(Vec::new());
    RgbaImage::from_pixel(8, 8, image::Rgba([shade, 0, 0, 255]))
        .write_to(&mut encoded, format)
        .unwrap();
    encoded.into_inner()
}

pub fn start_recall(client: &MimirClient) -> RecallHandle {
    start_recall_with(client, Arc::new(FakeClipboard::default()))
}

pub fn start_recall_with(client: &MimirClient, clipboard: Arc<FakeClipboard>) -> RecallHandle {
    start_recall_with_plugins(client, clipboard, ClientPlugins::default())
}

pub fn start_recall_with_plugins(
    client: &MimirClient,
    clipboard: Arc<FakeClipboard>,
    plugins: ClientPlugins,
) -> RecallHandle {
    let (handle, mut driver) = recall(clipboard, plugins);
    let client = client.clone();
    tokio::spawn(async move { driver.run(client).await });
    handle
}

pub async fn select(recall: &RecallHandle, id: &str) -> RecallState {
    wait_for(recall, |state| state.items.iter().any(|item| item.id == id)).await;
    recall.send(RecallCommand::Select(id.to_string()));
    wait_for(recall, |state| {
        state
            .detail
            .ready()
            .is_some_and(|detail| detail.summary.id == id)
    })
    .await
}

pub async fn wait_for_toast(recall: &RecallHandle, message: &str) -> RecallState {
    wait_for(recall, |state| {
        state
            .toast
            .as_ref()
            .is_some_and(|toast| toast.message.contains(message))
    })
    .await
}

pub async fn wait_for(
    recall: &RecallHandle,
    predicate: impl FnMut(&RecallState) -> bool,
) -> RecallState {
    let mut updates = recall.subscribe();
    tokio::time::timeout(WAIT_TIMEOUT, updates.wait_for(predicate))
        .await
        .unwrap_or_else(|_| panic!("state never matched, last was {:#?}", recall.state()))
        .unwrap()
        .clone()
}
