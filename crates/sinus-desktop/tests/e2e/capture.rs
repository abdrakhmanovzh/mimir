use std::fs;
use std::path::PathBuf;

use async_trait::async_trait;
use image::ImageFormat;
use sinus_client_sdk::{BlobResponse, Bytes};
use sinus_desktop::capture::{CaptureDraft, MAX_UPLOAD_BYTES};
use sinus_desktop::recall::RecallHandle;
use sinus_platform::{ClipboardContent, PlatformError, PlatformResult, ScreenshotCapturer};
use sinus_protocol::ItemDetail;

use crate::common::{FakeClipboard, LiveServer, encoded_image, start_recall, wait_for};

struct FakeScreenshot(fn() -> PlatformResult<Bytes>);

#[async_trait]
impl ScreenshotCapturer for FakeScreenshot {
    async fn capture_region(&self) -> PlatformResult<Bytes> {
        (self.0)()
    }
}

async fn save(server: &LiveServer, recall: &RecallHandle, draft: CaptureDraft) -> ItemDetail {
    let capture = draft.into_capture(" why it matters ", "#Rust, gpui rust");
    recall.capture(capture.unwrap()).await.unwrap();
    let newest = server.client.list_items(&<_>::default()).await.unwrap();
    let id = &newest.items[0].id;
    wait_for(recall, |state| {
        state.items.first().is_some_and(|item| item.id == *id)
    })
    .await;

    let saved = server.client.get_item(id).await.unwrap();
    assert_eq!(saved.summary.user_note.as_deref(), Some("why it matters"));
    assert_eq!(saved.summary.user_tags, ["rust", "gpui"]);
    saved
}

async fn stored_bytes(server: &LiveServer, blob_id: &str) -> Bytes {
    match server.client.get_blob(blob_id, None).await.unwrap() {
        BlobResponse::Found(blob) => blob.bytes,
        BlobResponse::NotModified { .. } => panic!("no etag was sent"),
    }
}

#[tokio::test]
async fn clipboard_text_is_saved_as_a_link_or_verbatim_text() {
    let server = LiveServer::start().await;
    let recall = start_recall(&server.client);
    let snippet = "  fn main() {\n      run();\n  }\n";
    let cases = [
        (" https://a.dev/x \n", Some("https://a.dev/x"), None),
        (snippet, None, Some(snippet)),
    ];

    for (copied, url, text) in cases {
        let clipboard = FakeClipboard::holding(ClipboardContent::Text(copied.to_string()));
        let draft = CaptureDraft::from_clipboard(&clipboard).await.unwrap();
        let saved = save(&server, &recall, draft).await;
        assert_eq!(saved.summary.source_url.as_deref(), url);
        assert_eq!(saved.summary.raw_text.as_deref(), text);
    }

    let empty = CaptureDraft::from_clipboard(&FakeClipboard::default()).await;
    assert_eq!(empty.unwrap().into_capture("note", "tag"), None);
}

#[tokio::test]
async fn copied_images_and_screenshots_are_uploaded_as_png() {
    let server = LiveServer::start().await;
    let recall = start_recall(&server.client);
    let copied = Bytes::from(encoded_image(40, ImageFormat::Png));
    let clipboard = FakeClipboard::holding(ClipboardContent::ImagePng(copied.clone()));
    let region = FakeScreenshot(|| Ok(encoded_image(90, ImageFormat::Png).into()));

    let drafts = [
        (
            CaptureDraft::from_clipboard(&clipboard).await.unwrap(),
            copied,
            "clipboard.png",
        ),
        (
            CaptureDraft::from_screenshot(&region)
                .await
                .unwrap()
                .unwrap(),
            encoded_image(90, ImageFormat::Png).into(),
            "screenshot.png",
        ),
    ];
    for (draft, png, expected_name) in drafts {
        assert!(matches!(
            &draft,
            CaptureDraft::Files {
                preview: Some(_),
                ..
            }
        ));
        let saved = save(&server, &recall, draft).await;
        let blob = &saved.blobs[0];
        assert_eq!(blob.mime_type, "image/png");
        assert_eq!(blob.filename.as_deref(), Some(expected_name));
        assert_eq!(stored_bytes(&server, &blob.id).await, png);
    }
}

#[tokio::test]
async fn cancelled_screenshot_is_not_an_error_but_a_failed_one_is() {
    let cancelled = FakeScreenshot(|| Err(PlatformError::Cancelled));
    let staged = CaptureDraft::from_screenshot(&cancelled).await;
    assert_eq!(staged.unwrap(), None);

    let broken = FakeScreenshot(|| Err(PlatformError::Screenshot("no portal".into())));
    let failed = CaptureDraft::from_screenshot(&broken).await.unwrap_err();
    assert!(failed.to_string().contains("no portal"), "{failed}");
}

#[tokio::test]
async fn dropped_files_are_uploaded_together_and_unusable_paths_are_named() {
    let server = LiveServer::start().await;
    let recall = start_recall(&server.client);
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, contents: &[u8]| -> PathBuf {
        let path = dir.path().join(name);
        fs::write(&path, contents).unwrap();
        path
    };
    let photo = file("Photo.JPG", &encoded_image_rgb());
    let notes = file("notes.md", b"# hi");

    let draft = CaptureDraft::from_paths(&[photo, notes.clone()]).unwrap();
    assert!(matches!(
        &draft,
        CaptureDraft::Files {
            preview: Some(_),
            ..
        }
    ));
    let saved = save(&server, &recall, draft).await;
    let mut uploaded: Vec<_> = saved
        .blobs
        .iter()
        .map(|blob| (blob.filename.as_deref().unwrap(), blob.mime_type.as_str()))
        .collect();
    uploaded.sort_unstable();
    assert_eq!(
        uploaded,
        [("Photo.JPG", "image/jpeg"), ("notes.md", "text/markdown")]
    );

    let huge = dir.path().join("huge.bin");
    fs::File::create(&huge)
        .unwrap()
        .set_len(MAX_UPLOAD_BYTES + 1)
        .unwrap();
    let folder = dir.path().join("folder");
    fs::create_dir(&folder).unwrap();
    for (bad, reason) in [
        (folder, "folder is not a file"),
        (dir.path().join("gone.txt"), "gone.txt could not be read"),
        (huge, "50 MiB"),
    ] {
        let err = CaptureDraft::from_paths(&[notes.clone(), bad]).unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
    }
}

#[tokio::test]
async fn rejected_capture_reports_the_server_error() {
    let server = LiveServer::start().await;
    let recall = start_recall(&server.client);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("over-server-limit.bin");
    fs::write(&path, vec![0; 5 * 1024 * 1024]).unwrap();

    let draft = CaptureDraft::from_paths(&[path]).unwrap();
    let outcome = recall.capture(draft.into_capture("", "").unwrap()).await;

    assert!(outcome.is_err());
    assert_eq!(recall.state().toast, None);
    let stored = server.client.list_items(&<_>::default()).await.unwrap();
    assert_eq!(stored.items, []);
}

fn encoded_image_rgb() -> Vec<u8> {
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(8, 8)
        .write_to(&mut encoded, ImageFormat::Jpeg)
        .unwrap();
    encoded.into_inner()
}
