use std::time::Duration;

use crate::common::{
    Part, TestApp, classify_plugin, detail, extract_plugin, failing_plugin, flaky_plugin, id_of,
    ingest_plugin, post_plugin, preview_plugin, sample_png,
};
use axum::http::{StatusCode, header};
use mimir_protocol::{BlobRole, ItemDetail, ItemStatus, ItemSummary, JobStage, Page, ServerEvent};
use mimir_server::{WorkerSettings, run_startup_recovery, spawn_worker};
use serde_json::json;
use tokio::sync::broadcast::Receiver;

async fn full_pipeline_app() -> TestApp {
    TestApp::builder()
        .plugin(extract_plugin())
        .plugin(classify_plugin())
        .plugin(post_plugin())
        .build()
        .await
}

async fn counter(app: &TestApp, plugin: &str) -> f64 {
    app.kv(plugin, "local", "calls")
        .await
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

fn drain_events(rx: &mut Receiver<mimir_server::ScopedEvent>) -> Vec<ServerEvent> {
    let mut out = Vec::new();
    while let Ok(scoped) = rx.try_recv() {
        out.push(scoped.event);
    }
    out
}

async fn upload_png(app: &TestApp, width: u32, height: u32) -> String {
    let png = sample_png(width, height);
    let response = app
        .multipart(
            "/v1/items",
            &[Part::File {
                name: "file",
                filename: "shot.png",
                content_type: "image/png",
                bytes: &png,
            }],
        )
        .await;
    assert_eq!(response.status, StatusCode::CREATED);
    id_of(&response.value())
}

#[tokio::test]
async fn ingest_before_hook_normalizes_draft() {
    let app = TestApp::builder().plugin(ingest_plugin()).build().await;

    let response = app
        .post(
            "/v1/items",
            json!({ "source_url": "https://example.com/a?utm_source=feed", "user_tags": ["Mine"] }),
        )
        .await;
    let created: ItemDetail = response.json();

    assert_eq!(
        (
            response.status,
            created.summary.source_url.as_deref(),
            created.summary.user_tags,
            created.summary.status,
        ),
        (
            StatusCode::CREATED,
            Some("https://example.com/a"),
            vec!["mine".to_string(), "ingested".to_string()],
            ItemStatus::Ready,
        )
    );
}

#[tokio::test]
async fn ingest_before_hook_error_rejects_capture() {
    let app = TestApp::builder().plugin(ingest_plugin()).build().await;

    let response = app
        .post("/v1/items", json!({ "raw_text": "reject me" }))
        .await;
    let page: Page<ItemSummary> = app.get("/v1/items").await.json();

    assert_eq!(
        (
            response.status,
            response.value()["code"].as_str(),
            page.items.len()
        ),
        (StatusCode::BAD_REQUEST, Some("ingest_rejected"), 0)
    );
}

#[tokio::test]
async fn capture_with_enrichment_plugins_starts_pending() {
    let app = full_pipeline_app().await;

    let created = app.create_text("pending capture", &[]).await;

    assert_eq!(created["status"], json!("pending"));
}

#[tokio::test]
async fn pipeline_runs_extract_classify_post_in_order() {
    let app = full_pipeline_app().await;
    let mut events = app.state.events.subscribe();
    let created = app.create_text("gpui renderer", &["Mine"]).await;
    let id = id_of(&created);

    let processed = app.run_jobs().await;
    let item = detail(&app, &id).await;
    let mut stages: Vec<(String, JobStage)> = item
        .enrichments
        .iter()
        .map(|e| (e.plugin_id.clone(), e.stage))
        .collect();
    stages.sort_by(|a, b| a.0.cmp(&b.0));
    let last_post = app.kv("test-post", "local", "last_post").await;

    assert_eq!(
        (
            processed,
            item.summary.status,
            item.summary.resolved_kind.as_str(),
            item.summary.resolved_title.as_deref(),
            item.summary.resolved_summary.as_deref(),
            item.summary.resolved_category.as_deref(),
            item.summary.resolved_tags.clone(),
            stages,
            last_post,
        ),
        (
            3,
            ItemStatus::Ready,
            "article",
            Some("Extracted gpui renderer"),
            Some("zanzibar quokka gpui renderer"),
            Some("research"),
            vec![
                "mine".to_string(),
                "classified".to_string(),
                "extracted".to_string()
            ],
            vec![
                ("test-classify".to_string(), JobStage::Classify),
                ("test-extract".to_string(), JobStage::Extract),
            ],
            Some(json!({ "item_id": id, "kind": "article" })),
        )
    );

    let statuses: Vec<ItemStatus> = drain_events(&mut events)
        .into_iter()
        .filter_map(|e| match e {
            ServerEvent::ItemCreated { status, .. } | ServerEvent::ItemUpdated { status, .. } => {
                Some(status)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        (statuses.first(), statuses.last()),
        (Some(&ItemStatus::Pending), Some(&ItemStatus::Ready))
    );
}

#[tokio::test]
async fn extracted_text_is_full_text_searchable() {
    let app = full_pipeline_app().await;
    let created = app.create_text("needle haystack", &[]).await;
    app.create_text("other", &[]).await;

    let before: Page<ItemSummary> = app.get("/v1/items?q=quokka").await.json();
    app.run_jobs().await;
    let after: Page<ItemSummary> = app.get("/v1/items?q=quokka%20needle").await.json();
    let by_kind: Page<ItemSummary> = app.get("/v1/items?kind=article").await.json();
    let by_auto_tag: Page<ItemSummary> = app.get("/v1/items?tag=classified").await.json();

    assert_eq!(
        (
            before.items.len(),
            after.items.iter().map(|i| i.id.clone()).collect::<Vec<_>>(),
            by_kind.items.len(),
            by_auto_tag.items.len(),
        ),
        (0, vec![id_of(&created)], 2, 2)
    );
}

#[tokio::test]
async fn full_reprocess_reruns_every_stage() {
    let app = full_pipeline_app().await;
    let created = app.create_text("reprocess all", &[]).await;
    let id = id_of(&created);
    app.run_jobs().await;

    let response = app
        .post(&format!("/v1/items/{id}/reprocess"), json!({}))
        .await;
    let summary: ItemSummary = response.json();
    let cleared = detail(&app, &id).await;
    let processed = app.run_jobs().await;
    let item = detail(&app, &id).await;

    assert_eq!(
        (
            response.status,
            summary.status,
            summary.resolved_kind.as_str(),
            cleared.enrichments.len(),
            processed,
            item.summary.status,
            item.enrichments.len(),
            counter(&app, "test-extract").await,
            counter(&app, "test-classify").await,
        ),
        (
            StatusCode::ACCEPTED,
            ItemStatus::Pending,
            "unknown",
            0,
            3,
            ItemStatus::Ready,
            2,
            2.0,
            2.0,
        )
    );
}

#[tokio::test]
async fn reprocess_accepts_empty_body() {
    let app = full_pipeline_app().await;
    let created = app.create_text("empty body", &[]).await;
    let id = id_of(&created);
    app.run_jobs().await;

    let response = app
        .request(
            axum::http::Method::POST,
            &format!("/v1/items/{id}/reprocess"),
            None,
        )
        .await;

    assert_eq!(response.status, StatusCode::ACCEPTED);
}

#[tokio::test]
async fn targeted_reprocess_only_reruns_selected_plugin() {
    let app = full_pipeline_app().await;
    let created = app.create_text("targeted", &[]).await;
    let id = id_of(&created);
    app.run_jobs().await;
    let before = detail(&app, &id).await;
    let extract_before = before
        .enrichments
        .iter()
        .find(|e| e.plugin_id == "test-extract")
        .cloned()
        .unwrap();

    let response = app
        .post(
            &format!("/v1/items/{id}/reprocess"),
            json!({ "plugin_id": "test-classify" }),
        )
        .await;
    let interim = detail(&app, &id).await;
    let processed = app.run_jobs().await;
    let after = detail(&app, &id).await;
    let extract_after = after
        .enrichments
        .iter()
        .find(|e| e.plugin_id == "test-extract")
        .cloned()
        .unwrap();

    assert_eq!(
        (
            response.status,
            interim.enrichments.len(),
            interim.summary.resolved_kind.as_str(),
            processed,
            after.summary.status,
            after.summary.resolved_kind.as_str(),
            extract_after == extract_before,
            counter(&app, "test-extract").await,
            counter(&app, "test-classify").await,
        ),
        (
            StatusCode::ACCEPTED,
            1,
            "webpage",
            1,
            ItemStatus::Ready,
            "article",
            true,
            1.0,
            2.0,
        )
    );
}

#[tokio::test]
async fn reprocess_rejects_unknown_item_and_disabled_plugin() {
    let app = full_pipeline_app().await;
    let created = app.create_text("reject reprocess", &[]).await;
    let id = id_of(&created);

    let unknown_item = app
        .post("/v1/items/missing/reprocess", json!({}))
        .await
        .status;
    let unknown_plugin = app
        .post(
            &format!("/v1/items/{id}/reprocess"),
            json!({ "plugin_id": "classifier-system1" }),
        )
        .await
        .status;
    let non_pipeline = app
        .post(
            &format!("/v1/items/{id}/reprocess"),
            json!({ "plugin_id": "auth-none" }),
        )
        .await
        .status;
    let malformed = app
        .post(
            &format!("/v1/items/{id}/reprocess"),
            json!({ "plugin_id": 7 }),
        )
        .await
        .status;

    assert_eq!(
        (unknown_item, unknown_plugin, non_pipeline, malformed),
        (
            StatusCode::NOT_FOUND,
            StatusCode::NOT_FOUND,
            StatusCode::BAD_REQUEST,
            StatusCode::BAD_REQUEST
        )
    );
}

#[tokio::test]
async fn reprocess_without_enrichment_plugins_marks_ready() {
    let app = TestApp::new().await;
    let created = app.create_text("no plugins", &[]).await;

    let response = app
        .post(
            &format!("/v1/items/{}/reprocess", id_of(&created)),
            json!({}),
        )
        .await;
    let summary: ItemSummary = response.json();

    assert_eq!(
        (response.status, summary.status),
        (StatusCode::ACCEPTED, ItemStatus::Ready)
    );
}

#[tokio::test]
async fn failing_plugin_retries_then_emits_job_failed() {
    let app = TestApp::builder().plugin(failing_plugin()).build().await;
    let mut events = app.state.events.subscribe();
    let created = app.create_text("doomed", &[]).await;
    let id = id_of(&created);

    let processed = app.run_jobs().await;
    let item = detail(&app, &id).await;
    let failures: Vec<(Option<String>, bool)> = drain_events(&mut events)
        .into_iter()
        .filter_map(|e| match e {
            ServerEvent::JobFailed {
                item_id,
                plugin_id,
                error,
            } if item_id == id => Some((plugin_id, error.contains("upstream exploded"))),
            _ => None,
        })
        .collect();

    assert_eq!(
        (
            processed,
            counter(&app, "test-fail").await,
            item.summary.status,
            item.enrichments[0]
                .error
                .as_deref()
                .is_some_and(|e| e.contains("upstream exploded")),
            failures,
        ),
        (
            3,
            3.0,
            ItemStatus::Failed,
            true,
            vec![(Some("test-fail".to_string()), true)],
        )
    );
}

#[tokio::test]
async fn failed_attempt_is_delayed_by_backoff() {
    let app = TestApp::builder()
        .plugin(failing_plugin())
        .worker(WorkerSettings {
            poll_interval_ms: 50,
            base_backoff_ms: 60_000,
            max_attempts: 3,
            ..WorkerSettings::default()
        })
        .build()
        .await;
    let created = app.create_text("backoff", &[]).await;

    let first = app.run_jobs().await;
    let second = app.run_jobs().await;
    let item = detail(&app, &id_of(&created)).await;

    assert_eq!(
        (
            first,
            second,
            counter(&app, "test-fail").await,
            item.summary.status
        ),
        (1, 0, 1.0, ItemStatus::Processing)
    );
}

#[tokio::test]
async fn retry_skips_plugins_that_already_succeeded() {
    let app = TestApp::builder()
        .plugin(extract_plugin())
        .plugin(flaky_plugin())
        .build()
        .await;
    let created = app.create_text("flaky", &[]).await;
    let id = id_of(&created);

    let processed = app.run_jobs().await;
    let item = detail(&app, &id).await;

    assert_eq!(
        (
            processed,
            counter(&app, "test-extract").await,
            counter(&app, "test-flaky").await,
            item.summary.status,
            item.enrichments.iter().all(|e| e.error.is_none()),
            item.summary.resolved_category.as_deref(),
        ),
        (2, 1.0, 2.0, ItemStatus::Ready, true, Some("recovered"))
    );
}

#[tokio::test]
async fn terminal_failure_still_advances_to_later_stages() {
    let app = TestApp::builder()
        .plugin(failing_plugin())
        .plugin(classify_plugin())
        .worker(WorkerSettings {
            poll_interval_ms: 50,
            base_backoff_ms: 0,
            max_attempts: 1,
            ..WorkerSettings::default()
        })
        .build()
        .await;
    let created = app.create_text("partial", &[]).await;
    let id = id_of(&created);

    let processed = app.run_jobs().await;
    let item = detail(&app, &id).await;

    assert_eq!(
        (
            processed,
            item.summary.status,
            item.summary.resolved_kind.as_str()
        ),
        (2, ItemStatus::Failed, "article")
    );
}

#[tokio::test]
async fn delete_invokes_item_deleted_hooks() {
    let app = TestApp::builder().plugin(post_plugin()).build().await;
    let created = app.create_text("delete hook", &[]).await;
    let id = id_of(&created);

    let status = app.delete(&format!("/v1/items/{id}")).await.status;
    let key = format!("deleted:{id}");
    let mut flagged = None;
    for _ in 0..100 {
        flagged = app.kv("test-post", "local", &key).await;
        if flagged.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert_eq!(
        (status, flagged),
        (StatusCode::NO_CONTENT, Some(json!(true)))
    );
}

#[tokio::test]
async fn deleted_item_jobs_are_not_processed() {
    let app = full_pipeline_app().await;
    let created = app.create_text("gone before work", &[]).await;

    app.delete(&format!("/v1/items/{}", id_of(&created))).await;
    let processed = app.run_jobs().await;

    assert_eq!((processed, counter(&app, "test-extract").await), (0, 0.0));
}

#[tokio::test]
async fn startup_recovery_requeues_jobs_stuck_running() {
    let app = TestApp::builder().plugin(extract_plugin()).build().await;
    let created = app.create_text("interrupted", &[]).await;
    let id = id_of(&created);
    let stuck = app.state.jobs.claim_next(i64::MAX).await.unwrap();
    assert!(stuck.is_some());
    assert_eq!(app.run_jobs().await, 0);

    let restarted = TestApp::builder()
        .plugin(extract_plugin())
        .reuse_storage(&app)
        .build()
        .await;
    let requeued = run_startup_recovery(&restarted.state).await.unwrap();
    let processed = restarted.run_jobs().await;
    let item = detail(&restarted, &id).await;

    assert_eq!(
        (requeued, processed, item.summary.status),
        (1, 1, ItemStatus::Ready)
    );
}

#[tokio::test]
async fn spawned_worker_processes_jobs_and_stops_on_shutdown() {
    let app = TestApp::builder()
        .plugin(extract_plugin())
        .worker(WorkerSettings {
            poll_interval_ms: 60_000,
            base_backoff_ms: 0,
            max_attempts: 3,
            ..WorkerSettings::default()
        })
        .build()
        .await;
    let handle = spawn_worker(app.state.clone(), app.state.shutdown_receiver());
    let created = app.create_text("background", &[]).await;
    let id = id_of(&created);

    let mut status = ItemStatus::Pending;
    for _ in 0..200 {
        status = detail(&app, &id).await.summary.status;
        if status == ItemStatus::Ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    app.state.begin_shutdown();
    let stopped = tokio::time::timeout(Duration::from_secs(5), handle).await;

    assert_eq!(
        (status, stopped.is_ok_and(|joined| joined.is_ok())),
        (ItemStatus::Ready, true)
    );
}

#[tokio::test]
async fn extract_plugin_generates_downloadable_preview_from_uploaded_png() {
    let app = TestApp::builder().plugin(preview_plugin()).build().await;
    let id = upload_png(&app, 320, 160).await;

    app.run_jobs().await;
    let item = detail(&app, &id).await;
    let preview_id = item.summary.preview_blob_id.clone().unwrap();
    let download = app.get(&format!("/v1/blobs/{preview_id}")).await;
    let decoded = image::load_from_memory(&download.body).unwrap();

    assert_eq!(
        (
            item.summary.status,
            item.enrichments[0].data.clone(),
            download.status,
            download.header(header::CONTENT_TYPE),
            (decoded.width(), decoded.height()),
        ),
        (
            ItemStatus::Ready,
            json!({ "width": 320, "height": 160, "preview": preview_id }),
            StatusCode::OK,
            Some("image/webp"),
            (64, 32),
        )
    );
}

#[tokio::test]
async fn preview_generation_keeps_the_original_blob() {
    let app = TestApp::builder().plugin(preview_plugin()).build().await;
    let id = upload_png(&app, 320, 160).await;

    app.run_jobs().await;
    let mut blobs: Vec<(&str, Option<u32>, Option<u32>)> = Vec::new();
    let item = detail(&app, &id).await;
    for blob in &item.blobs {
        blobs.push((blob.role.as_str(), blob.width, blob.height));
    }
    blobs.sort_unstable();
    let listed: Page<ItemSummary> = app.get("/v1/items").await.json();
    let listed_dims: Vec<(Option<u32>, Option<u32>)> = listed
        .items
        .iter()
        .map(|summary| (summary.preview_width, summary.preview_height))
        .collect();

    assert_eq!(
        (
            blobs,
            (item.summary.preview_width, item.summary.preview_height),
            listed_dims,
        ),
        (
            vec![
                (BlobRole::Original.as_str(), None, None),
                (BlobRole::Preview.as_str(), Some(64), Some(32)),
            ],
            (Some(64), Some(32)),
            vec![(Some(64), Some(32))],
        )
    );
}
