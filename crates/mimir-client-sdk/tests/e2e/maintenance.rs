use mimir_client_sdk::ListItemsParams;
use mimir_client_sdk::protocol::{BulkReprocessRequest, ItemStatus};

use crate::common::{LiveServer, create_text, failing_plugin, wait_until_settled};

#[tokio::test]
async fn bulk_reprocess_items_requeues_failed_items() {
    let server = LiveServer::builder().plugin(failing_plugin()).start().await;
    let client = server.client();
    let mut events = client.subscribe_events().await.unwrap();
    let created = create_text(&client, "doomed").await;
    wait_until_settled(&mut events, &created.summary.id).await;

    let response = client
        .bulk_reprocess_items(&BulkReprocessRequest {
            q: Some("status:failed".to_string()),
            ..BulkReprocessRequest::default()
        })
        .await
        .unwrap();
    wait_until_settled(&mut events, &created.summary.id).await;
    let settled = client.get_item(&created.summary.id).await.unwrap();
    let unknown = client
        .bulk_reprocess_items(&BulkReprocessRequest {
            plugin_id: Some("not-installed".to_string()),
            ..BulkReprocessRequest::default()
        })
        .await
        .unwrap_err();

    assert_eq!(
        (
            response.queued_ids,
            settled.summary.status,
            unknown.is_not_found()
        ),
        (vec![created.summary.id], ItemStatus::Failed, true)
    );
}

#[tokio::test]
async fn empty_trash_purges_trashed_items_only() {
    let server = LiveServer::start().await;
    let client = server.client();
    let kept = create_text(&client, "keep").await;
    let trashed = create_text(&client, "trash").await;
    client.delete_item(&trashed.summary.id).await.unwrap();

    let first = client.empty_trash().await.unwrap();
    let trash = client
        .list_items(&ListItemsParams::new().with_deleted(true))
        .await
        .unwrap();
    let restore = client.restore_item(&trashed.summary.id).await.unwrap_err();
    let second = client.empty_trash().await.unwrap();

    assert_eq!(
        (
            first.purged,
            trash.items.len(),
            restore.is_not_found(),
            client.get_item(&kept.summary.id).await.is_ok(),
            second.purged,
        ),
        (1, 0, true, true, 0)
    );
}
