use std::collections::VecDeque;
use std::future::pending;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use image::ImageFormat;
use sinus_client_sdk::Bytes;
use sinus_desktop::cli::Action;
use sinus_desktop::instance::{Wake, wake};
use sinus_desktop::profile::ProfileStore;
use sinus_desktop::services::{CaptureDevices, InstantCapture, WindowCommand, WindowRequest};
use sinus_platform::{
    Clipboard, ClipboardContent, PlatformError, PlatformResult, ScreenshotCapturer,
};
use sinus_protocol::ItemDetail;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::time::timeout;

use crate::common::{FakeClipboard, FakeNotifier, LiveServer, encoded_image, idle_devices, launch};

const LIMIT: Duration = Duration::from_secs(10);

enum Selection {
    Unanswered,
    Finished(PlatformResult<Bytes>),
}

struct ScriptedScreen(Mutex<VecDeque<Selection>>);

impl ScriptedScreen {
    async fn wait_for_remaining(&self, count: usize) {
        let reached = async {
            while self.0.lock().unwrap().len() > count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(LIMIT, reached).await.unwrap();
    }
}

#[async_trait]
impl ScreenshotCapturer for ScriptedScreen {
    async fn capture_region(&self) -> PlatformResult<Bytes> {
        let next = self.0.lock().unwrap().pop_front().unwrap();
        match next {
            Selection::Unanswered => pending().await,
            Selection::Finished(outcome) => outcome,
        }
    }
}

fn store(dir: &Path, profile: &str) -> ProfileStore {
    let path = dir.join("desktop.toml");
    let config = format!("[profiles.local]\nmode = \"remote\"\n{profile}\n");
    std::fs::write(&path, config).unwrap();
    ProfileStore::load(Some(path), None).unwrap()
}

async fn next_notice(notices: &mut UnboundedReceiver<(String, String)>) -> (String, String) {
    timeout(LIMIT, notices.recv()).await.unwrap().unwrap()
}

async fn select_region(socket: &Path, windows: &mut UnboundedReceiver<WindowRequest>) {
    assert_eq!(
        wake(socket, Action::CaptureScreenshot).await.unwrap(),
        Wake::Delivered
    );
    let request = timeout(LIMIT, windows.recv()).await.unwrap().unwrap();
    assert_eq!(request.command, WindowCommand::Hide);
    request.complete(Ok(()));
}

async fn newest(server: &LiveServer) -> ItemDetail {
    let stored = server.client.list_items(&<_>::default()).await.unwrap();
    server.client.get_item(&stored.items[0].id).await.unwrap()
}

#[test]
fn instant_captures_are_saved_and_announced_without_opening_a_window() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("ipc.sock");
    let runtime = Runtime::new().unwrap();
    let server = runtime.block_on(LiveServer::start());
    let profiles = store(dir.path(), &format!("base_url = \"{}\"", server.url));
    let clipboard = Arc::new(FakeClipboard::holding(ClipboardContent::Text(
        " https://a.dev/x?b=1&c=2\n".into(),
    )));
    let screens = Arc::new(ScriptedScreen(Mutex::new(VecDeque::from([
        Selection::Unanswered,
        Selection::Finished(Ok(encoded_image(90, ImageFormat::Png).into())),
        Selection::Finished(Err(PlatformError::Cancelled)),
        Selection::Finished(Err(PlatformError::Screenshot("no portal".into()))),
    ]))));
    let (notifier, mut notices) = FakeNotifier::channel();
    let mut launched = launch(
        &socket,
        profiles,
        CaptureDevices {
            clipboard: Arc::clone(&clipboard) as _,
            screenshots: Arc::clone(&screens) as _,
            notifier: Arc::new(notifier),
        },
    );
    let notice = |title: &str, body: &str| (title.to_string(), body.to_string());

    launched.services.save_instantly(InstantCapture::Clipboard);
    runtime.block_on(async {
        assert_eq!(
            next_notice(&mut notices).await,
            notice("Saved link: https://a.dev/x?b=1&c=2", "")
        );
        let link = newest(&server).await.summary;
        assert_eq!(link.source_url.as_deref(), Some("https://a.dev/x?b=1&c=2"));

        let capture = async || {
            let woken = wake(&socket, Action::Capture).await.unwrap();
            assert_eq!(woken, Wake::Delivered);
        };
        clipboard.write_text("a plain\n thought").await.unwrap();
        capture().await;
        assert_eq!(
            next_notice(&mut notices).await,
            notice("Saved to Sinus", "a plain thought")
        );
        let text = newest(&server).await.summary;
        assert_eq!(text.raw_text.as_deref(), Some("a plain\n thought"));

        let png = encoded_image(40, ImageFormat::Png);
        clipboard.write_png(&png).await.unwrap();
        capture().await;
        assert_eq!(next_notice(&mut notices).await, notice("Saved image", ""));
        let image = newest(&server).await;
        assert_eq!(image.blobs[0].filename.as_deref(), Some("clipboard.png"));
        assert_eq!(
            launched.windows.try_recv().unwrap_err(),
            TryRecvError::Empty
        );

        select_region(&socket, &mut launched.windows).await;
        screens.wait_for_remaining(3).await;
        select_region(&socket, &mut launched.windows).await;
        assert_eq!(
            next_notice(&mut notices).await,
            notice("Saved screenshot", "")
        );
        let screenshot = newest(&server).await;
        assert_eq!(
            screenshot.blobs[0].filename.as_deref(),
            Some("screenshot.png")
        );

        select_region(&socket, &mut launched.windows).await;
        screens.wait_for_remaining(1).await;
        clipboard.write_text(" \n").await.unwrap();
        capture().await;
        assert_eq!(
            next_notice(&mut notices).await,
            notice("Nothing to save", "The clipboard is empty")
        );

        select_region(&socket, &mut launched.windows).await;
        assert_eq!(
            next_notice(&mut notices).await,
            notice(
                "Could not save the screenshot",
                "screenshot error: no portal"
            )
        );
        let stored = server.client.list_items(&<_>::default()).await.unwrap();
        assert_eq!(stored.items.len(), 4);
        assert_eq!(
            launched.windows.try_recv().unwrap_err(),
            TryRecvError::Empty
        );
    });
    launched.services.join();
}

#[test]
fn instant_capture_reports_a_server_that_cannot_be_used() {
    let dir = tempfile::tempdir().unwrap();
    let profiles = store(
        dir.path(),
        "base_url = \"https://vault.example.com\"\nauth = { type = \"bearer_env\", env = \"SINUS_TEST_ABSENT_TOKEN\" }",
    );
    let (notifier, mut notices) = FakeNotifier::channel();
    let launched = launch(
        &dir.path().join("ipc.sock"),
        profiles,
        CaptureDevices {
            clipboard: Arc::new(FakeClipboard::holding(ClipboardContent::Text("x".into()))),
            notifier: Arc::new(notifier),
            ..idle_devices()
        },
    );
    launched.services.save_instantly(InstantCapture::Clipboard);

    let (title, body) = Runtime::new().unwrap().block_on(next_notice(&mut notices));
    assert_eq!(title, "Could not save the clipboard");
    assert!(body.contains("SINUS_TEST_ABSENT_TOKEN"), "{body}");
    launched.services.join();
}
