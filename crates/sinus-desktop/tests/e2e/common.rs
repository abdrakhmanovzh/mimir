use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use image::{ImageFormat, RgbaImage};
use sinus_client_sdk::{SinusClient, UploadFile};
use sinus_core::BlobStore;
use sinus_desktop::recall::{RecallHandle, RecallState, recall};
use sinus_plugin_rt::{PluginRegistry, PluginTarget, RuntimeConfig};
use sinus_protocol::{CreateItemRequest, ItemDetail};
use sinus_server::{
    AppSettings, AppState, ServerHostBridge, Stores, WorkerSettings, build_router, bundled_plugins,
};
use sinus_storage::{LocalFsBlobStore, SqliteStorage};
use tempfile::TempDir;
use tokio::net::TcpListener;

const WAIT_TIMEOUT: Duration = Duration::from_secs(10);

pub struct LiveServer {
    pub client: SinusClient,
    state: AppState,
    _dir: TempDir,
}

impl LiveServer {
    pub async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(SqliteStorage::connect_in_memory().await.unwrap());
        let blob_store: Arc<dyn BlobStore> =
            Arc::new(LocalFsBlobStore::new(dir.path().join("blobs")));
        let stores = Stores::from_sqlite(&db, blob_store);
        let registry = PluginRegistry::load(
            RuntimeConfig {
                embedded_plugins: bundled_plugins(),
                enabled: Some(vec!["auth-none".to_string()]),
                target: PluginTarget::Server,
                ..RuntimeConfig::default()
            },
            Arc::new(ServerHostBridge::new(&stores)),
        )
        .unwrap();
        let state = AppState::new(
            stores,
            registry,
            AppSettings {
                auth_plugin: "auth-none".to_string(),
                max_upload_bytes: 4 * 1024 * 1024,
                worker: WorkerSettings::default(),
            },
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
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
            client: SinusClient::from_url(url).unwrap(),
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

    pub async fn create_image(&self, shade: u8) -> ItemDetail {
        let png = UploadFile::new("image/png", png(shade)).with_filename("shot.png");
        self.client
            .create_item_with_files(&CreateItemRequest::default(), vec![png])
            .await
            .unwrap()
    }
}

impl Drop for LiveServer {
    fn drop(&mut self) {
        self.state.begin_shutdown();
    }
}

fn png(shade: u8) -> Vec<u8> {
    let mut encoded = Cursor::new(Vec::new());
    RgbaImage::from_pixel(8, 8, image::Rgba([shade, 0, 0, 255]))
        .write_to(&mut encoded, ImageFormat::Png)
        .unwrap();
    encoded.into_inner()
}

pub fn start_recall(client: &SinusClient) -> RecallHandle {
    let (handle, driver) = recall();
    tokio::spawn(driver.run(client.clone()));
    handle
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
