use mimir_client_sdk::protocol::{
    CreateItemRequest, ItemStatus, PatchField, UpdateItemRequest, Visibility,
};
use mimir_client_sdk::{ClientError, ListItemsParams};

use crate::common::{LiveServer, create_text, tagged_item};

#[tokio::test]
async fn create_item_returns_ready_item_without_pipeline_plugins() {
    let server = LiveServer::start().await;

    let created = create_text(&server.client(), "hello sdk").await;

    assert_eq!(
        (created.summary.raw_text.as_deref(), created.summary.status),
        (Some("hello sdk"), ItemStatus::Ready)
    );
}

#[tokio::test]
async fn create_item_rejects_empty_capture_with_bad_request() {
    let server = LiveServer::start().await;

    let err = server
        .client()
        .create_item(&CreateItemRequest::default())
        .await
        .unwrap_err();

    assert!(
        matches!(err, ClientError::Api { status: 400, ref code, .. } if code == "bad_request"),
        "unexpected: {err:?}"
    );
}

#[tokio::test]
async fn get_item_round_trips_created_item() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = client
        .create_item(&CreateItemRequest {
            source_url: Some("https://example.com/article".to_string()),
            user_note: Some("read later".to_string()),
            visibility: Visibility::Private,
            ..CreateItemRequest::default()
        })
        .await
        .unwrap();

    let fetched = client.get_item(&created.summary.id).await.unwrap();

    assert_eq!(fetched, created);
}

#[tokio::test]
async fn get_item_returns_not_found_for_unknown_id() {
    let server = LiveServer::start().await;

    let err = server.client().get_item("missing").await.unwrap_err();

    assert!(err.is_not_found(), "unexpected: {err:?}");
}

#[tokio::test]
async fn get_item_percent_encodes_reserved_characters_in_ids() {
    let server = LiveServer::start().await;

    let err = server.client().get_item("a/b?c#d e").await.unwrap_err();

    assert!(
        matches!(err, ClientError::Api { status: 404, ref message, .. } if message == "item a/b?c#d e"),
        "unexpected: {err:?}"
    );
}

#[tokio::test]
async fn get_item_rejects_dot_segment_ids_locally() {
    let server = LiveServer::start().await;

    let err = server.client().get_item("..").await.unwrap_err();

    assert!(
        matches!(err, ClientError::InvalidPathSegment(_)),
        "unexpected: {err:?}"
    );
}

#[tokio::test]
async fn list_items_filters_by_free_text_query() {
    let server = LiveServer::start().await;
    let client = server.client();
    let wanted = create_text(&client, "zebra crossing notes").await;
    create_text(&client, "unrelated text").await;

    let page = client
        .list_items(&ListItemsParams::new().with_query("zebra"))
        .await
        .unwrap();

    assert_eq!(
        page.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec![wanted.summary.id.as_str()]
    );
}

#[tokio::test]
async fn list_items_filters_by_kind() {
    let server = LiveServer::start().await;
    let client = server.client();
    create_text(&client, "plain").await;

    let page = client
        .list_items(&ListItemsParams::new().with_kind("screenshot"))
        .await
        .unwrap();

    assert!(page.items.is_empty(), "items: {:?}", page.items);
}

#[tokio::test]
async fn list_items_requires_every_requested_tag() {
    let server = LiveServer::start().await;
    let client = server.client();
    let both = client
        .create_item(&tagged_item("both", &["rust", "gpui"]))
        .await
        .unwrap();
    client
        .create_item(&tagged_item("only rust", &["rust"]))
        .await
        .unwrap();

    let page = client
        .list_items(&ListItemsParams::new().with_tags(["rust", "gpui"]))
        .await
        .unwrap();

    assert_eq!(
        page.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec![both.summary.id.as_str()]
    );
}

#[tokio::test]
async fn list_items_paginates_with_cursor() {
    let server = LiveServer::start().await;
    let client = server.client();
    for text in ["one", "two", "three"] {
        create_text(&client, text).await;
    }
    let first = client
        .list_items(&ListItemsParams::new().with_limit(2))
        .await
        .unwrap();
    let cursor = first.next_cursor.clone().unwrap();

    let second = client
        .list_items(&ListItemsParams::new().with_limit(2).with_cursor(cursor))
        .await
        .unwrap();

    assert_eq!(
        (first.items.len(), second.items.len(), second.next_cursor),
        (2, 1, None)
    );
}

#[tokio::test]
async fn update_item_sets_note_value() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = create_text(&client, "note me").await;

    let updated = client
        .update_item(
            &created.summary.id,
            &UpdateItemRequest {
                user_note: PatchField::Value("fresh note".to_string()),
                ..UpdateItemRequest::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.user_note.as_deref(), Some("fresh note"));
}

#[tokio::test]
async fn update_item_clears_note_with_null() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = client
        .create_item(&CreateItemRequest {
            raw_text: Some("noted".to_string()),
            user_note: Some("old note".to_string()),
            ..CreateItemRequest::default()
        })
        .await
        .unwrap();

    let updated = client
        .update_item(
            &created.summary.id,
            &UpdateItemRequest {
                user_note: PatchField::Null,
                ..UpdateItemRequest::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.user_note, None);
}

#[tokio::test]
async fn update_item_keeps_note_when_missing() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = client
        .create_item(&CreateItemRequest {
            raw_text: Some("noted".to_string()),
            user_note: Some("keep me".to_string()),
            ..CreateItemRequest::default()
        })
        .await
        .unwrap();

    let updated = client
        .update_item(
            &created.summary.id,
            &UpdateItemRequest {
                user_tags: Some(vec!["new".to_string()]),
                ..UpdateItemRequest::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(
        (updated.user_note.as_deref(), updated.user_tags),
        (Some("keep me"), vec!["new".to_string()])
    );
}

#[tokio::test]
async fn delete_item_hides_item_from_get() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = create_text(&client, "soft delete").await;

    client.delete_item(&created.summary.id).await.unwrap();
    let err = client.get_item(&created.summary.id).await.unwrap_err();

    assert!(err.is_not_found(), "unexpected: {err:?}");
}

#[tokio::test]
async fn delete_item_twice_returns_not_found() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = create_text(&client, "soft delete twice").await;
    client.delete_item(&created.summary.id).await.unwrap();

    let err = client.delete_item(&created.summary.id).await.unwrap_err();

    assert!(err.is_not_found(), "unexpected: {err:?}");
}

#[tokio::test]
async fn hard_delete_item_purges_soft_deleted_item() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = create_text(&client, "purge me").await;
    client.delete_item(&created.summary.id).await.unwrap();

    let purged = client.hard_delete_item(&created.summary.id).await;

    assert!(purged.is_ok(), "unexpected: {purged:?}");
}

#[tokio::test]
async fn hard_delete_item_returns_not_found_after_purge() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = create_text(&client, "purge twice").await;
    client.hard_delete_item(&created.summary.id).await.unwrap();

    let err = client
        .hard_delete_item(&created.summary.id)
        .await
        .unwrap_err();

    assert!(err.is_not_found(), "unexpected: {err:?}");
}

#[tokio::test]
async fn deleted_items_are_listed_and_restored() {
    let server = LiveServer::start().await;
    let client = server.client();
    let id = create_text(&client, "bring me back").await.summary.id;
    let listed = async |deleted: bool| {
        let params = ListItemsParams::new().with_deleted(deleted);
        let page = client.list_items(&params).await.unwrap();
        page.items
            .into_iter()
            .map(|item| item.id)
            .collect::<Vec<_>>()
    };

    client.delete_item(&id).await.unwrap();
    assert_eq!(
        (listed(false).await, listed(true).await),
        (vec![], vec![id.clone()])
    );

    let restored = client.restore_item(&id).await.unwrap();
    assert_eq!(restored.id, id);
    assert_eq!(
        (listed(false).await, listed(true).await),
        (vec![id.clone()], vec![])
    );
    assert!(client.restore_item(&id).await.unwrap_err().is_not_found());
}

#[tokio::test]
async fn create_item_returns_the_existing_item_for_a_known_url() {
    let server = LiveServer::start().await;
    let client = server.client();
    let link = |tag: &str| CreateItemRequest {
        source_url: Some("https://example.com/twice".to_string()),
        user_tags: vec![tag.to_string()],
        ..CreateItemRequest::default()
    };

    let first = client.create_item(&link("one")).await.unwrap();
    let second = client.create_item(&link("two")).await.unwrap();
    let third = client
        .create_item_with_files(&link("three"), Vec::new())
        .await
        .unwrap();

    assert_eq!(second.summary.id, first.summary.id);
    assert_eq!(third.summary.id, first.summary.id);
    assert_eq!(third.summary.user_tags, ["one", "two", "three"]);
}
