use mimir_client_sdk::protocol::{ItemStatus, PatchField, ServerEvent, UpdateItemRequest};

use crate::common::{
    EVENT_TIMEOUT, LiveServer, create_text, failing_plugin, multi_user_auth, next_event,
    wait_for_event,
};

async fn multi_user_server() -> LiveServer {
    LiveServer::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .start()
        .await
}

#[tokio::test]
async fn subscribe_events_receives_item_created() {
    let server = LiveServer::start().await;
    let client = server.client();
    let mut events = client.subscribe_events().await.unwrap();

    let created = create_text(&client, "fresh").await;

    assert_eq!(
        next_event(&mut events).await,
        ServerEvent::ItemCreated {
            item_id: created.summary.id,
            status: ItemStatus::Ready,
        }
    );
}

#[tokio::test]
async fn subscribe_events_receives_item_updated() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = create_text(&client, "to update").await;
    let mut events = client.subscribe_events().await.unwrap();

    client
        .update_item(
            &created.summary.id,
            &UpdateItemRequest {
                user_note: PatchField::Value("changed".to_string()),
                ..UpdateItemRequest::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(
        next_event(&mut events).await,
        ServerEvent::ItemUpdated {
            item_id: created.summary.id,
            status: ItemStatus::Ready,
        }
    );
}

#[tokio::test]
async fn subscribe_events_receives_item_deleted() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = create_text(&client, "to delete").await;
    let mut events = client.subscribe_events().await.unwrap();

    client.delete_item(&created.summary.id).await.unwrap();

    assert_eq!(
        next_event(&mut events).await,
        ServerEvent::ItemDeleted {
            item_id: created.summary.id,
        }
    );
}

#[tokio::test]
async fn subscribe_events_receives_job_failed_from_failing_plugin() {
    let server = LiveServer::builder().plugin(failing_plugin()).start().await;
    let client = server.client();
    let mut events = client.subscribe_events().await.unwrap();

    let created = create_text(&client, "doomed").await;
    let failed = wait_for_event(&mut events, |event| {
        matches!(event, ServerEvent::JobFailed { .. })
    })
    .await;

    assert!(
        matches!(
            &failed,
            ServerEvent::JobFailed { item_id, plugin_id: Some(plugin), error }
                if *item_id == created.summary.id
                    && plugin == "test-fail"
                    && error.contains("upstream exploded")
        ),
        "unexpected: {failed:?}"
    );
}

#[tokio::test]
async fn subscribe_events_is_scoped_to_authenticated_owner() {
    let server = multi_user_server().await;
    let alice = server.client_as("alice");
    let bob = server.client_as("bob");
    let mut alice_events = alice.subscribe_events().await.unwrap();

    create_text(&bob, "bob private").await;
    let alice_item = create_text(&alice, "alice private").await;

    assert_eq!(
        next_event(&mut alice_events).await,
        ServerEvent::ItemCreated {
            item_id: alice_item.summary.id,
            status: ItemStatus::Ready,
        }
    );
}

#[tokio::test]
async fn subscribe_events_requires_authentication() {
    let server = multi_user_server().await;

    let err = server.client().subscribe_events().await.unwrap_err();

    assert!(err.is_unauthorized(), "unexpected: {err:?}");
}

#[tokio::test]
async fn subscribe_events_ends_cleanly_on_server_shutdown() {
    let mut server = LiveServer::start().await;
    let mut events = server.client().subscribe_events().await.unwrap();

    server.shutdown().await;
    let ended = tokio::time::timeout(EVENT_TIMEOUT, events.next_event())
        .await
        .unwrap();

    assert!(ended.is_none(), "unexpected: {ended:?}");
}
