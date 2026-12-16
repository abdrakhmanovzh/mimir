use mimir_client_sdk::ListItemsParams;
use mimir_client_sdk::protocol::{
    CollectionKind, CreateCollectionRequest, PatchField, UpdateCollectionRequest, Visibility,
};

use crate::common::{LiveServer, create_text, tagged_item};

fn manual(name: &str) -> CreateCollectionRequest {
    CreateCollectionRequest {
        name: name.to_string(),
        kind: CollectionKind::Manual,
        query: None,
        visibility: Visibility::Private,
    }
}

fn smart(name: &str, query: &str) -> CreateCollectionRequest {
    CreateCollectionRequest {
        name: name.to_string(),
        kind: CollectionKind::Smart,
        query: Some(query.to_string()),
        visibility: Visibility::Private,
    }
}

#[tokio::test]
async fn create_collection_returns_manual_collection() {
    let server = LiveServer::start().await;

    let created = server
        .client()
        .create_collection(&manual("Reading"))
        .await
        .unwrap();

    assert_eq!(
        (created.name.as_str(), created.kind, created.query),
        ("Reading", CollectionKind::Manual, None)
    );
}

#[tokio::test]
async fn list_collections_returns_created_collections() {
    let server = LiveServer::start().await;
    let client = server.client();
    let reading = client.create_collection(&manual("Reading")).await.unwrap();
    let rusty = client
        .create_collection(&smart("Rusty", "tag:rust"))
        .await
        .unwrap();

    let mut ids: Vec<String> = client
        .list_collections()
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    ids.sort();

    let mut expected = vec![reading.id, rusty.id];
    expected.sort();
    assert_eq!(ids, expected);
}

#[tokio::test]
async fn create_collection_rejects_smart_collection_without_query() {
    let server = LiveServer::start().await;
    let request = CreateCollectionRequest {
        query: None,
        ..smart("Broken", "unused")
    };

    let err = server
        .client()
        .create_collection(&request)
        .await
        .unwrap_err();

    assert!(err.is_bad_request(), "unexpected: {err:?}");
}

#[tokio::test]
async fn update_collection_renames_and_keeps_missing_query() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = client
        .create_collection(&smart("Rusty", "tag:rust"))
        .await
        .unwrap();

    let updated = client
        .update_collection(
            &created.id,
            &UpdateCollectionRequest {
                name: Some("Rust things".to_string()),
                ..UpdateCollectionRequest::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(
        (updated.name.as_str(), updated.query.as_deref()),
        ("Rust things", Some("tag:rust"))
    );
}

#[tokio::test]
async fn update_collection_replaces_smart_query_value() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = client
        .create_collection(&smart("Rusty", "tag:rust"))
        .await
        .unwrap();

    let updated = client
        .update_collection(
            &created.id,
            &UpdateCollectionRequest {
                query: PatchField::Value("tag:gpui".to_string()),
                ..UpdateCollectionRequest::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.query.as_deref(), Some("tag:gpui"));
}

#[tokio::test]
async fn update_collection_rejects_null_query_for_smart_collection() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = client
        .create_collection(&smart("Rusty", "tag:rust"))
        .await
        .unwrap();

    let err = client
        .update_collection(
            &created.id,
            &UpdateCollectionRequest {
                query: PatchField::Null,
                ..UpdateCollectionRequest::default()
            },
        )
        .await
        .unwrap_err();

    assert!(err.is_bad_request(), "unexpected: {err:?}");
}

#[tokio::test]
async fn delete_collection_removes_it_from_listing() {
    let server = LiveServer::start().await;
    let client = server.client();
    let created = client.create_collection(&manual("Temp")).await.unwrap();

    client.delete_collection(&created.id).await.unwrap();

    assert_eq!(client.list_collections().await.unwrap(), Vec::new());
}

#[tokio::test]
async fn delete_collection_returns_not_found_for_unknown_id() {
    let server = LiveServer::start().await;

    let err = server
        .client()
        .delete_collection("missing")
        .await
        .unwrap_err();

    assert!(err.is_not_found(), "unexpected: {err:?}");
}

#[tokio::test]
async fn list_items_filters_by_manual_collection_membership() {
    let server = LiveServer::start().await;
    let client = server.client();
    let collection = client.create_collection(&manual("Picked")).await.unwrap();
    let member = create_text(&client, "member").await;
    create_text(&client, "outsider").await;

    client
        .add_item_to_collection(&collection.id, &member.summary.id)
        .await
        .unwrap();
    let page = client
        .list_items(&ListItemsParams::new().with_collection(&collection.id))
        .await
        .unwrap();

    assert_eq!(
        page.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec![member.summary.id.as_str()]
    );
}

#[tokio::test]
async fn remove_item_from_collection_drops_membership() {
    let server = LiveServer::start().await;
    let client = server.client();
    let collection = client.create_collection(&manual("Picked")).await.unwrap();
    let member = create_text(&client, "member").await;
    client
        .add_item_to_collection(&collection.id, &member.summary.id)
        .await
        .unwrap();

    client
        .remove_item_from_collection(&collection.id, &member.summary.id)
        .await
        .unwrap();
    let page = client
        .list_items(&ListItemsParams::new().with_collection(&collection.id))
        .await
        .unwrap();

    assert!(page.items.is_empty(), "items: {:?}", page.items);
}

#[tokio::test]
async fn remove_item_from_collection_returns_not_found_for_non_member() {
    let server = LiveServer::start().await;
    let client = server.client();
    let collection = client.create_collection(&manual("Picked")).await.unwrap();
    let outsider = create_text(&client, "outsider").await;

    let err = client
        .remove_item_from_collection(&collection.id, &outsider.summary.id)
        .await
        .unwrap_err();

    assert!(err.is_not_found(), "unexpected: {err:?}");
}

#[tokio::test]
async fn list_items_filters_by_smart_collection_query() {
    let server = LiveServer::start().await;
    let client = server.client();
    let collection = client
        .create_collection(&smart("Rusty", "tag:rust"))
        .await
        .unwrap();
    let rusty = client
        .create_item(&tagged_item("borrowck", &["rust"]))
        .await
        .unwrap();
    create_text(&client, "untagged").await;

    let page = client
        .list_items(&ListItemsParams::new().with_collection(&collection.id))
        .await
        .unwrap();

    assert_eq!(
        page.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec![rusty.summary.id.as_str()]
    );
}
