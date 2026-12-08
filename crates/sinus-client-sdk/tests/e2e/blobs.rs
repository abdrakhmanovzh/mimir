use sinus_client_sdk::protocol::CreateItemRequest;
use sinus_client_sdk::{BlobDownload, BlobResponse, Bytes, UploadFile};

use crate::common::{LiveServer, tagged_item};

const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\nnot-really-a-png";

fn screenshot() -> UploadFile {
    UploadFile::new("image/png", PNG_BYTES).with_filename("shot.png")
}

#[tokio::test]
async fn create_item_with_files_stores_blob_metadata() {
    let server = LiveServer::start().await;

    let created = server
        .client()
        .create_item_with_files(&CreateItemRequest::default(), vec![screenshot()])
        .await
        .unwrap();

    assert_eq!(
        created
            .blobs
            .iter()
            .map(|b| (b.filename.as_deref(), b.mime_type.as_str(), b.byte_size))
            .collect::<Vec<_>>(),
        vec![(Some("shot.png"), "image/png", PNG_BYTES.len() as u64)]
    );
}

#[tokio::test]
async fn create_item_with_files_applies_metadata_part() {
    let server = LiveServer::start().await;

    let created = server
        .client()
        .create_item_with_files(&tagged_item("caption", &["screens"]), vec![screenshot()])
        .await
        .unwrap();

    assert_eq!(
        (
            created.summary.raw_text.as_deref(),
            created.summary.user_tags
        ),
        (Some("caption"), vec!["screens".to_string()])
    );
}

#[tokio::test]
async fn create_item_with_files_accepts_multiple_files_without_filenames() {
    let server = LiveServer::start().await;

    let created = server
        .client()
        .create_item_with_files(
            &CreateItemRequest::default(),
            vec![
                UploadFile::new("text/plain", b"first".as_slice()),
                UploadFile::new("text/plain", b"second".as_slice()),
            ],
        )
        .await
        .unwrap();

    assert_eq!(created.blobs.len(), 2);
}

#[tokio::test]
async fn get_blob_downloads_bytes_and_headers() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = client
        .create_item_with_files(&CreateItemRequest::default(), vec![screenshot()])
        .await
        .unwrap();
    let blob = &created.blobs[0];

    let response = client.get_blob(&blob.id, None).await.unwrap();

    assert_eq!(
        response,
        BlobResponse::Found(BlobDownload {
            bytes: Bytes::from_static(PNG_BYTES),
            content_type: "image/png".to_string(),
            etag: Some(format!("\"{}\"", blob.sha256)),
            filename: Some("shot.png".to_string()),
        })
    );
}

#[tokio::test]
async fn get_blob_returns_not_modified_for_matching_etag() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = client
        .create_item_with_files(&CreateItemRequest::default(), vec![screenshot()])
        .await
        .unwrap();
    let blob_id = &created.blobs[0].id;
    let BlobResponse::Found(first) = client.get_blob(blob_id, None).await.unwrap() else {
        panic!("expected a full download first");
    };
    let etag = first.etag.unwrap();

    let response = client.get_blob(blob_id, Some(&etag)).await.unwrap();

    assert_eq!(response, BlobResponse::NotModified { etag: Some(etag) });
}

#[tokio::test]
async fn get_blob_returns_full_download_for_stale_etag() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = client
        .create_item_with_files(&CreateItemRequest::default(), vec![screenshot()])
        .await
        .unwrap();

    let response = client
        .get_blob(&created.blobs[0].id, Some("\"stale\""))
        .await
        .unwrap();

    assert!(
        matches!(response, BlobResponse::Found(_)),
        "unexpected: {response:?}"
    );
}

#[tokio::test]
async fn get_blob_returns_not_found_for_unknown_blob() {
    let server = LiveServer::start().await;

    let err = server.client().get_blob("missing", None).await.unwrap_err();

    assert!(err.is_not_found(), "unexpected: {err:?}");
}
