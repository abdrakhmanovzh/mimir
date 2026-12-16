use bytes::Bytes;
use mimir_core::{BlobStore, CoreError};
use mimir_storage::{LocalFsBlobStore, sha256_hex, storage_key_for_sha};
use tempfile::tempdir;

#[tokio::test]
async fn put_and_get_round_trips_blob_bytes() {
    let dir = tempdir().unwrap();
    let store = LocalFsBlobStore::new(dir.path());
    let payload = Bytes::from_static(b"hello mimir");
    let key = storage_key_for_sha(&sha256_hex(&payload));

    store.put(&key, payload.clone()).await.unwrap();
    let loaded = store.get(&key).await.unwrap();

    assert_eq!(loaded, Some(payload));
}

#[tokio::test]
async fn get_returns_none_for_missing_blob() {
    let dir = tempdir().unwrap();
    let store = LocalFsBlobStore::new(dir.path());

    let loaded = store.get("ab/cd/missing").await.unwrap();

    assert_eq!(loaded, None);
}

#[tokio::test]
async fn delete_removes_existing_blob() {
    let dir = tempdir().unwrap();
    let store = LocalFsBlobStore::new(dir.path());
    let key = "ab/cd/blob";

    store.put(key, Bytes::from_static(b"data")).await.unwrap();
    store.delete(key).await.unwrap();

    assert!(!store.exists(key).await.unwrap());
}

#[tokio::test]
async fn rejects_parent_traversal_key() {
    let dir = tempdir().unwrap();
    let store = LocalFsBlobStore::new(dir.path());

    let err = store
        .put("../escape", Bytes::from_static(b"x"))
        .await
        .unwrap_err();

    assert!(matches!(err, CoreError::InvalidInput(_)));
}

#[tokio::test]
async fn rejects_absolute_key() {
    let dir = tempdir().unwrap();
    let store = LocalFsBlobStore::new(dir.path());

    let err = store.get("/etc/passwd").await.unwrap_err();

    assert!(matches!(err, CoreError::InvalidInput(_)));
}

#[test]
fn storage_key_handles_non_ascii_without_panicking() {
    assert_eq!(storage_key_for_sha("ééé"), "ééé");
}
