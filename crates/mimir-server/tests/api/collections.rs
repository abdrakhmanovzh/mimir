use crate::common::{TestApp, detail, filing_plugin, id_of, multi_user_auth};
use axum::http::StatusCode;
use mimir_protocol::{
    CollectionKind, CollectionSummary, ItemStatus, ItemSummary, Page, Visibility,
};
use serde_json::json;

async fn create_collection(app: &TestApp, body: serde_json::Value) -> CollectionSummary {
    let response = app.post("/v1/collections", body).await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    response.json()
}

fn item_texts(page: &Page<ItemSummary>) -> Vec<String> {
    let mut texts: Vec<String> = page
        .items
        .iter()
        .filter_map(|i| i.raw_text.clone())
        .collect();
    texts.sort();
    texts
}

#[tokio::test]
async fn create_list_update_and_delete_collection() {
    let app = TestApp::new().await;

    let created = create_collection(
        &app,
        json!({ "name": "  Reading list  ", "kind": "manual" }),
    )
    .await;
    let listed: Vec<CollectionSummary> = app.get("/v1/collections").await.json();
    let renamed: CollectionSummary = app
        .patch(
            &format!("/v1/collections/{}", created.id),
            json!({ "name": "Later", "visibility": "public" }),
        )
        .await
        .json();
    let deleted = app
        .delete(&format!("/v1/collections/{}", created.id))
        .await
        .status;
    let deleted_again = app
        .delete(&format!("/v1/collections/{}", created.id))
        .await
        .status;
    let after: Vec<CollectionSummary> = app.get("/v1/collections").await.json();

    assert_eq!(
        (
            created.name.as_str(),
            created.kind,
            listed.len(),
            renamed.name.as_str(),
            renamed.visibility,
            deleted,
            deleted_again,
            after.len(),
        ),
        (
            "Reading list",
            CollectionKind::Manual,
            1,
            "Later",
            Visibility::Public,
            StatusCode::NO_CONTENT,
            StatusCode::NOT_FOUND,
            0,
        )
    );
}

#[tokio::test]
async fn create_rejects_blank_name_and_invalid_query_combinations() {
    let app = TestApp::new().await;

    let blank = app
        .post(
            "/v1/collections",
            json!({ "name": "   ", "kind": "manual" }),
        )
        .await
        .status;
    let smart_without_query = app
        .post(
            "/v1/collections",
            json!({ "name": "Smart", "kind": "smart", "query": " " }),
        )
        .await
        .status;
    let manual_with_query = app
        .post(
            "/v1/collections",
            json!({ "name": "Manual", "kind": "manual", "query": "tag:x" }),
        )
        .await
        .status;

    assert_eq!(
        (blank, smart_without_query, manual_with_query),
        (
            StatusCode::BAD_REQUEST,
            StatusCode::BAD_REQUEST,
            StatusCode::BAD_REQUEST
        )
    );
}

#[tokio::test]
async fn update_validates_name_and_smart_query() {
    let app = TestApp::new().await;
    let smart = create_collection(
        &app,
        json!({ "name": "Rust", "kind": "smart", "query": "tag:rust" }),
    )
    .await;
    let path = format!("/v1/collections/{}", smart.id);

    let blank_name = app.patch(&path, json!({ "name": "" })).await.status;
    let null_query = app.patch(&path, json!({ "query": null })).await.status;
    let new_query: CollectionSummary = app.patch(&path, json!({ "query": "tag:go" })).await.json();
    let missing = app
        .patch("/v1/collections/missing", json!({ "name": "x" }))
        .await
        .status;

    assert_eq!(
        (blank_name, null_query, new_query.query.as_deref(), missing),
        (
            StatusCode::BAD_REQUEST,
            StatusCode::BAD_REQUEST,
            Some("tag:go"),
            StatusCode::NOT_FOUND
        )
    );
}

#[tokio::test]
async fn manual_membership_add_remove_filters_search() {
    let app = TestApp::new().await;
    let first = app.create_text("first manual", &[]).await;
    let _second = app.create_text("second manual", &[]).await;
    let collection = create_collection(&app, json!({ "name": "Picks", "kind": "manual" })).await;
    let members_path = format!("/v1/collections/{}/items", collection.id);
    let first_id = first["id"].as_str().unwrap();

    let added = app
        .post(&members_path, json!({ "item_id": first_id }))
        .await
        .status;
    let added_again = app
        .post(&members_path, json!({ "item_id": first_id }))
        .await
        .status;
    let scoped: Page<ItemSummary> = app
        .get(&format!("/v1/items?collection={}", collection.id))
        .await
        .json();
    let removed = app
        .delete(&format!("{members_path}/{first_id}"))
        .await
        .status;
    let removed_again = app
        .delete(&format!("{members_path}/{first_id}"))
        .await
        .status;
    let empty: Page<ItemSummary> = app
        .get(&format!("/v1/items?collection={}", collection.id))
        .await
        .json();

    assert_eq!(
        (
            added,
            added_again,
            item_texts(&scoped),
            removed,
            removed_again,
            empty.items.len(),
        ),
        (
            StatusCode::NO_CONTENT,
            StatusCode::NO_CONTENT,
            vec!["first manual".to_string()],
            StatusCode::NO_CONTENT,
            StatusCode::NOT_FOUND,
            0,
        )
    );
}

#[tokio::test]
async fn membership_errors_map_to_http_statuses() {
    let app = TestApp::new().await;
    let item = app.create_text("member", &[]).await;
    let item_id = item["id"].as_str().unwrap();
    let smart = create_collection(
        &app,
        json!({ "name": "Smart", "kind": "smart", "query": "member" }),
    )
    .await;
    let manual = create_collection(&app, json!({ "name": "Manual", "kind": "manual" })).await;

    let smart_add = app
        .post(
            &format!("/v1/collections/{}/items", smart.id),
            json!({ "item_id": item_id }),
        )
        .await
        .status;
    let missing_item = app
        .post(
            &format!("/v1/collections/{}/items", manual.id),
            json!({ "item_id": "missing" }),
        )
        .await
        .status;
    let missing_collection = app
        .post(
            "/v1/collections/missing/items",
            json!({ "item_id": item_id }),
        )
        .await
        .status;

    assert_eq!(
        (smart_add, missing_item, missing_collection),
        (
            StatusCode::BAD_REQUEST,
            StatusCode::NOT_FOUND,
            StatusCode::NOT_FOUND
        )
    );
}

#[tokio::test]
async fn smart_collection_applies_saved_query() {
    let app = TestApp::new().await;
    app.create_text("rust async runtime", &["rust"]).await;
    app.create_text("rust archived", &["rust", "archive"]).await;
    app.create_text("python notebook", &["python"]).await;
    let smart = create_collection(
        &app,
        json!({ "name": "Active Rust", "kind": "smart", "query": "tag:rust -tag:archive" }),
    )
    .await;

    let page: Page<ItemSummary> = app
        .get(&format!("/v1/items?collection={}", smart.id))
        .await
        .json();
    let narrowed: Page<ItemSummary> = app
        .get(&format!("/v1/items?collection={}&q=python", smart.id))
        .await
        .json();

    assert_eq!(
        (item_texts(&page), narrowed.items.len()),
        (vec!["rust async runtime".to_string()], 0)
    );
}

#[tokio::test]
async fn collections_are_isolated_between_owners() {
    let app = TestApp::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .build()
        .await;
    let alice = app.as_user("alice");
    let bob = app.as_user("bob");
    let collection = create_collection(&alice, json!({ "name": "Mine", "kind": "manual" })).await;

    let listed: Vec<CollectionSummary> = bob.get("/v1/collections").await.json();
    let deleted = bob
        .delete(&format!("/v1/collections/{}", collection.id))
        .await
        .status;

    assert_eq!((listed.len(), deleted), (0, StatusCode::NOT_FOUND));
}

#[tokio::test]
async fn plugins_file_items_only_into_the_owners_manual_collections() {
    let app = TestApp::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .plugin(filing_plugin())
        .build()
        .await;
    let alice = app.as_user("alice");
    let bob = app.as_user("bob");
    let manual = create_collection(&alice, json!({ "name": "List", "kind": "manual" })).await;
    let smart = create_collection(
        &alice,
        json!({ "name": "Smart", "kind": "smart", "query": "kind:none" }),
    )
    .await;
    let foreign = create_collection(&bob, json!({ "name": "Bob", "kind": "manual" })).await;

    let requested = [
        manual.id.as_str(),
        &manual.id,
        &smart.id,
        &foreign.id,
        "missing",
    ]
    .join(" ");
    let id = id_of(&alice.create_text(&requested, &[]).await);
    app.run_jobs().await;

    let item = detail(&alice, &id).await;
    assert_eq!(item.summary.status, ItemStatus::Ready);
    assert_eq!(
        item.enrichments[0].data["names"],
        json!(["List:manual", "Smart:smart"])
    );
    for (user, collection, expected) in [
        (&alice, &manual, vec![requested.clone()]),
        (&alice, &smart, vec![]),
        (&bob, &foreign, vec![]),
    ] {
        let page: Page<ItemSummary> = user
            .get(&format!("/v1/items?collection={}", collection.id))
            .await
            .json();
        assert_eq!(item_texts(&page), expected, "{}", collection.name);
    }
}
