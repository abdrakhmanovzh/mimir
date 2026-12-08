use sinus_client_sdk::ListItemsParams;
use sinus_client_sdk::protocol::ItemStatus;

use crate::common::{LiveServer, classify_plugin, create_text, extract_plugin, wait_until_settled};

async fn pipeline_server() -> LiveServer {
    LiveServer::builder()
        .plugin(extract_plugin())
        .plugin(classify_plugin())
        .start()
        .await
}

#[tokio::test]
async fn create_item_is_enriched_by_live_worker() {
    let server = pipeline_server().await;
    let client = server.client();
    let mut events = client.subscribe_events().await.unwrap();
    let created = create_text(&client, "enrich me").await;
    wait_until_settled(&mut events, &created.summary.id).await;

    let detail = client.get_item(&created.summary.id).await.unwrap();

    assert_eq!(
        (
            detail.summary.status,
            detail.summary.resolved_kind.as_str(),
            detail.enrichments.len()
        ),
        (ItemStatus::Ready, "article", 2)
    );
}

#[tokio::test]
async fn list_items_filters_by_resolved_kind() {
    let server = pipeline_server().await;
    let client = server.client();
    let mut events = client.subscribe_events().await.unwrap();
    let created = create_text(&client, "classified").await;
    wait_until_settled(&mut events, &created.summary.id).await;

    let page = client
        .list_items(&ListItemsParams::new().with_kind("article"))
        .await
        .unwrap();

    assert_eq!(
        page.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec![created.summary.id.as_str()]
    );
}

#[tokio::test]
async fn reprocess_item_returns_pending_summary() {
    let server = pipeline_server().await;
    let client = server.client();
    let mut events = client.subscribe_events().await.unwrap();
    let created = create_text(&client, "again").await;
    wait_until_settled(&mut events, &created.summary.id).await;

    let summary = client
        .reprocess_item(&created.summary.id, None)
        .await
        .unwrap();

    assert_eq!(summary.status, ItemStatus::Pending);
}

#[tokio::test]
async fn full_reprocess_reruns_every_stage() {
    let server = pipeline_server().await;
    let client = server.client();
    let mut events = client.subscribe_events().await.unwrap();
    let created = create_text(&client, "all stages").await;
    let id = created.summary.id;
    wait_until_settled(&mut events, &id).await;

    client.reprocess_item(&id, None).await.unwrap();
    wait_until_settled(&mut events, &id).await;

    assert_eq!(
        (
            server.plugin_calls("test-extract", "local").await,
            server.plugin_calls("test-classify", "local").await,
        ),
        (2.0, 2.0)
    );
}

#[tokio::test]
async fn targeted_reprocess_only_reruns_selected_plugin() {
    let server = pipeline_server().await;
    let client = server.client();
    let mut events = client.subscribe_events().await.unwrap();
    let created = create_text(&client, "targeted").await;
    let id = created.summary.id;
    wait_until_settled(&mut events, &id).await;

    client
        .reprocess_item(&id, Some("test-classify"))
        .await
        .unwrap();
    wait_until_settled(&mut events, &id).await;

    assert_eq!(
        (
            server.plugin_calls("test-extract", "local").await,
            server.plugin_calls("test-classify", "local").await,
        ),
        (1.0, 2.0)
    );
}

#[tokio::test]
async fn reprocess_item_rejects_unknown_plugin() {
    let server = pipeline_server().await;
    let client = server.client();
    let created = create_text(&client, "unknown plugin").await;

    let err = client
        .reprocess_item(&created.summary.id, Some("not-installed"))
        .await
        .unwrap_err();

    assert!(err.is_not_found(), "unexpected: {err:?}");
}
