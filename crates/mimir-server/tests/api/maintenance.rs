use std::path::PathBuf;
use std::time::Duration;

use axum::http::StatusCode;
use mimir_protocol::{
    BulkReprocessResponse, EmptyTrashResponse, ItemDetail, ItemStatus, ItemSummary, Page,
};
use mimir_storage::storage_key_for_sha;
use serde_json::{Value, json};

use crate::common::{Part, TestApp, TestPlugin, detail, id_of, multi_user_auth, post_plugin};

fn selective_fail_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-selective",
        manifest: json!({
            "id": "test-selective",
            "name": "Selective Failing Extractor",
            "version": "0.1.0",
            "target": "server",
            "priority": 20,
            "hooks": ["item.extract"],
            "permissions": ["items.read", "items.enrich", "kv"]
        }),
        source: r#"
return {
    ["item.extract"] = function(ctx)
        local key = "calls:" .. ctx.item.id
        mimir.kv.set(key, (mimir.kv.get(key) or 0) + 1)
        if string.find(ctx.item.raw_text or "", "broken") then
            error("cannot extract")
        end
        return { category = "fine" }
    end,
}
"#,
    }
}

async fn search_ids(app: &TestApp, q: &str) -> Vec<String> {
    let encoded: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
    let response = app.get(&format!("/v1/items?q={encoded}")).await;
    assert_eq!(response.status, StatusCode::OK, "{q}");
    let page: Page<ItemSummary> = response.json();
    let mut ids: Vec<String> = page.items.into_iter().map(|item| item.id).collect();
    ids.sort();
    ids
}

fn sorted(ids: &[&str]) -> Vec<String> {
    let mut ids: Vec<String> = ids.iter().map(|id| (*id).to_string()).collect();
    ids.sort();
    ids
}

async fn upload(app: &TestApp, bytes: &[u8]) -> ItemDetail {
    let response = app
        .multipart(
            "/v1/items",
            &[Part::File {
                name: "file",
                filename: "shared.bin",
                content_type: "application/octet-stream",
                bytes,
            }],
        )
        .await;
    assert_eq!(response.status, StatusCode::CREATED);
    response.json()
}

fn blob_path(app: &TestApp, detail: &ItemDetail) -> PathBuf {
    app.dir
        .path()
        .join("blobs")
        .join(storage_key_for_sha(&detail.blobs[0].sha256))
}

async fn wait_for_kv(app: &TestApp, plugin: &str, owner: &str, key: &str) -> Option<Value> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(value) = app.kv(plugin, owner, key).await {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .ok()
}

#[tokio::test]
async fn search_filters_by_status_tags_presence_and_note() {
    let app = TestApp::builder()
        .plugin(selective_fail_plugin())
        .build()
        .await;
    let failed = id_of(
        &app.post(
            "/v1/items",
            json!({ "raw_text": "broken capture", "user_note": "check upstream" }),
        )
        .await
        .value(),
    );
    app.run_jobs().await;
    let tagged = id_of(&app.create_text("tagged capture", &["rust"]).await);
    let plain = id_of(&app.create_text("plain capture", &[]).await);

    let cases = [
        ("status:failed", sorted(&[&failed])),
        ("-status:failed", sorted(&[&tagged, &plain])),
        ("STATUS:Pending", sorted(&[&tagged, &plain])),
        ("status:ready", Vec::new()),
        ("is:untagged", sorted(&[&failed, &plain])),
        ("-is:untagged", sorted(&[&tagged])),
        ("has:note", sorted(&[&failed])),
        ("-has:note", sorted(&[&tagged, &plain])),
        ("is:untagged -has:note", sorted(&[&plain])),
    ];
    for (q, expected) in cases {
        assert_eq!(search_ids(&app, q).await, expected, "{q}");
    }
}

#[tokio::test]
async fn hard_delete_removes_blob_file_only_after_last_reference() {
    let app = TestApp::new().await;
    let first = upload(&app, b"gc-shared-bytes").await;
    let second = upload(&app, b"gc-shared-bytes").await;
    let path = blob_path(&app, &first);

    let first_deleted = app
        .delete(&format!("/v1/items/{}?hard=true", first.summary.id))
        .await
        .status;
    let kept_after_first = path.exists();
    let second_deleted = app
        .delete(&format!("/v1/items/{}?hard=true", second.summary.id))
        .await
        .status;

    assert_eq!(
        (
            first_deleted,
            kept_after_first,
            second_deleted,
            path.exists()
        ),
        (StatusCode::NO_CONTENT, true, StatusCode::NO_CONTENT, false)
    );
}

#[tokio::test]
async fn empty_trash_purges_only_trashed_items_and_orphaned_blobs() {
    let app = TestApp::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .plugin(post_plugin())
        .build()
        .await;
    let alice = app.as_user("alice");
    let bob = app.as_user("bob");

    let shared_alice = upload(&alice, b"cross-owner-bytes").await;
    let shared_bob = upload(&bob, b"cross-owner-bytes").await;
    let private = upload(&alice, b"alice-only-bytes").await;
    let kept = id_of(&alice.create_text("keep me", &[]).await);
    for id in [&shared_alice.summary.id, &private.summary.id] {
        assert_eq!(
            alice.delete(&format!("/v1/items/{id}")).await.status,
            StatusCode::NO_CONTENT
        );
    }

    let response = alice.delete("/v1/trash").await;
    assert_eq!(response.status, StatusCode::OK);
    let purged: EmptyTrashResponse = response.json();
    let trash: Page<ItemSummary> = alice.get("/v1/items?deleted=true").await.json();
    let restore = alice
        .post(
            &format!("/v1/items/{}/restore", shared_alice.summary.id),
            json!({}),
        )
        .await
        .status;
    let hook = wait_for_kv(
        &app,
        "test-post",
        "alice",
        &format!("deleted:{}", private.summary.id),
    )
    .await;
    let second: EmptyTrashResponse = alice.delete("/v1/trash").await.json();

    assert_eq!(
        (
            purged.purged,
            trash.items.len(),
            restore,
            blob_path(&alice, &shared_alice).exists(),
            blob_path(&alice, &private).exists(),
            alice.get(&format!("/v1/items/{kept}")).await.status,
            bob.get(&format!("/v1/blobs/{}", shared_bob.blobs[0].id))
                .await
                .status,
            hook,
            second.purged,
        ),
        (
            2,
            0,
            StatusCode::NOT_FOUND,
            true,
            false,
            StatusCode::OK,
            StatusCode::OK,
            Some(json!(true)),
            0,
        )
    );
}

#[tokio::test]
async fn bulk_reprocess_requeues_matching_active_items() {
    let app = TestApp::builder()
        .plugin(selective_fail_plugin())
        .build()
        .await;
    let broken_a = id_of(&app.create_text("broken alpha", &[]).await);
    let broken_b = id_of(&app.create_text("broken beta", &[]).await);
    let trashed = id_of(&app.create_text("broken trashed", &[]).await);
    let healthy = id_of(&app.create_text("healthy gamma", &[]).await);
    app.run_jobs().await;
    app.delete(&format!("/v1/items/{trashed}")).await;

    let response = app
        .post("/v1/items/reprocess", json!({ "q": "status:failed" }))
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED);
    let queued: BulkReprocessResponse = response.json();
    let mut queued_ids = queued.queued_ids.clone();
    queued_ids.sort();
    let pending = (
        detail(&app, &broken_a).await.summary.status,
        detail(&app, &healthy).await.summary.status,
    );
    let processed = app.run_jobs().await;

    let limited: BulkReprocessResponse = app
        .post(
            "/v1/items/reprocess",
            json!({ "q": "status:failed", "limit": 1 }),
        )
        .await
        .json();
    app.run_jobs().await;

    let targeted: BulkReprocessResponse = app
        .post(
            "/v1/items/reprocess",
            json!({ "q": "healthy", "plugin_id": "test-selective" }),
        )
        .await
        .json();
    app.run_jobs().await;
    let healthy_calls = app
        .kv("test-selective", "local", &format!("calls:{healthy}"))
        .await;

    assert_eq!(
        (
            queued_ids,
            pending,
            processed,
            limited.queued_ids.len(),
            targeted.queued_ids,
            healthy_calls,
            detail(&app, &healthy).await.summary.status,
        ),
        (
            sorted(&[&broken_a, &broken_b]),
            (ItemStatus::Pending, ItemStatus::Ready),
            6,
            1,
            vec![healthy.clone()],
            Some(json!(2)),
            ItemStatus::Ready,
        )
    );
}

#[tokio::test]
async fn bulk_reprocess_rejects_unknown_or_stageless_plugins() {
    let app = TestApp::builder()
        .plugin(selective_fail_plugin())
        .plugin(post_plugin())
        .build()
        .await;
    app.create_text("anything", &[]).await;

    let statuses = (
        app.post("/v1/items/reprocess", json!({ "plugin_id": "missing" }))
            .await
            .status,
        app.post("/v1/items/reprocess", json!({ "plugin_id": "auth-none" }))
            .await
            .status,
        app.post("/v1/items/reprocess", json!({ "collection_id": "nope" }))
            .await
            .status,
    );

    assert_eq!(
        statuses,
        (
            StatusCode::NOT_FOUND,
            StatusCode::BAD_REQUEST,
            StatusCode::NOT_FOUND
        )
    );
}
