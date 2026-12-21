use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use mimir_cli::profile::ProfileStore;
use mimir_client_sdk::{Bytes, MimirClient};
use mimir_desktop::palette::palette;
use mimir_desktop::plugins::ClientPlugins;
use mimir_desktop::recall::{RecallCommand, RecallHandle, RecallState, recall};
use mimir_desktop::services::{CaptureDevices, Services, WindowRequest, WindowRequests};
use mimir_platform::{
    Clipboard, ClipboardContent, Notifier, PlatformError, PlatformResult, ScreenshotCapturer,
};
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
