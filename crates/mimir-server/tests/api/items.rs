use crate::common::{
    Part, TestApp, classify_plugin, detail, extract_plugin, id_of, ingest_plugin, multi_user_auth,
};
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use mimir_protocol::{ErrorResponse, ItemDetail, ItemStatus, ItemSummary, Page, Visibility};
use serde_json::{Value, json};

fn item_path(id: &str) -> String {
    format!("/v1/items/{id}")
}

fn ids(page: &Page<ItemSummary>) -> Vec<String> {
    page.items.iter().map(|i| i.id.clone()).collect()
}

#[tokio::test]
async fn json_capture_without_plugins_is_immediately_ready() {
    let app = TestApp::new().await;

    let response = app
        .post(
            "/v1/items",
            json!({
                "source_url": "https://example.com/post",
                "user_note": "  read later ",
                "user_tags": ["Rust", "rust", "GPUI"],
                "visibility": "unlisted"
            }),
        )
        .await;
    let detail: ItemDetail = response.json();

    assert_eq!(
        (
            response.status,
            detail.summary.status,
            detail.summary.user_tags,
            detail.summary.visibility,
            detail.blobs.len(),
            detail.enrichments.len(),
        ),
        (
            StatusCode::CREATED,
            ItemStatus::Ready,
            vec!["rust".to_string(), "gpui".to_string()],
            Visibility::Unlisted,
            0,
            0,
        )
    );
}

#[tokio::test]
async fn empty_capture_is_rejected() {
    let app = TestApp::new().await;

    let response = app
        .post(
            "/v1/items",
            json!({ "raw_text": "   ", "user_note": "note" }),
        )
        .await;
    let error: ErrorResponse = response.json();

    assert_eq!(
        (response.status, error.code.as_str()),
        (StatusCode::BAD_REQUEST, "bad_request")
    );
}

#[tokio::test]
async fn empty_multipart_capture_is_rejected() {
    let app = TestApp::new().await;

    let response = app
        .multipart("/v1/items", &[Part::Text("user_note", "only a note")])
        .await;

    assert_eq!(response.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn invalid_source_url_is_rejected() {
    let app = TestApp::new().await;

    let response = app
        .post("/v1/items", json!({ "source_url": "not a url" }))
        .await;

    assert_eq!(response.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn multipart_capture_stores_files_and_metadata() {
    let app = TestApp::new().await;

    let response = app
        .multipart(
            "/v1/items",
            &[
                Part::Text(
                    "metadata",
                    r#"{"user_note":"from metadata","user_tags":["meta"]}"#,
                ),
                Part::Text("raw_text", "screenshot of shader bug"),
                Part::Text("user_tags", "Single"),
                Part::Text("user_tags", r#"["array-a","array-b"]"#),
                Part::Text("visibility", "public"),
                Part::File {
                    name: "file",
                    filename: "shot.png",
                    content_type: "image/png",
                    bytes: b"\x89PNG fake image bytes",
                },
                Part::File {
                    name: "attachment",
                    filename: "notes.txt",
                    content_type: "text/plain",
                    bytes: b"plain attachment",
                },
            ],
        )
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    let detail: ItemDetail = response.json();

    let blobs: Vec<(Option<String>, String, u64)> = detail
        .blobs
        .iter()
        .map(|b| (b.filename.clone(), b.mime_type.clone(), b.byte_size))
        .collect();
    assert_eq!(
        (
            detail.summary.raw_text.as_deref(),
            detail.summary.user_note.as_deref(),
            detail.summary.user_tags.clone(),
            detail.summary.visibility,
            blobs,
        ),
        (
            Some("screenshot of shader bug"),
            Some("from metadata"),
            vec![
                "meta".to_string(),
                "single".to_string(),
                "array-a".to_string(),
                "array-b".to_string()
            ],
            Visibility::Public,
            vec![
                (Some("shot.png".to_string()), "image/png".to_string(), 21),
                (Some("notes.txt".to_string()), "text/plain".to_string(), 16),
            ],
        )
    );
}

#[tokio::test]
async fn multipart_file_only_capture_is_accepted() {
    let app = TestApp::new().await;

    let response = app
        .multipart(
            "/v1/items",
            &[Part::File {
                name: "file",
                filename: "data.bin",
                content_type: "application/octet-stream",
                bytes: &[1, 2, 3, 4],
            }],
        )
        .await;

    assert_eq!(response.status, StatusCode::CREATED);
}

#[tokio::test]
async fn multipart_rejects_unknown_text_fields() {
    let app = TestApp::new().await;

    let response = app
        .multipart(
            "/v1/items",
            &[Part::Text("raw_text", "hi"), Part::Text("bogus", "x")],
        )
        .await;

    assert_eq!(response.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn multipart_upload_over_limit_returns_413() {
    let app = TestApp::builder().max_upload_bytes(1024).build().await;
    let big = vec![7_u8; 4096];

    let response = app
        .multipart(
            "/v1/items",
            &[Part::File {
                name: "file",
                filename: "big.bin",
                content_type: "application/octet-stream",
                bytes: &big,
            }],
        )
        .await;

    assert_eq!(response.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn identical_uploads_share_one_storage_object() {
    let app = TestApp::new().await;
    let file = Part::File {
        name: "file",
        filename: "same.png",
        content_type: "image/png",
        bytes: b"identical bytes",
    };

    let first: ItemDetail = app.multipart("/v1/items", &[file]).await.json();
    let file = Part::File {
        name: "file",
        filename: "copy.png",
        content_type: "image/png",
        bytes: b"identical bytes",
    };
    let second: ItemDetail = app.multipart("/v1/items", &[file]).await.json();

    let sha = first.blobs[0].sha256.clone();
    let blob_files: Vec<_> = walk_files(&app.dir.path().join("blobs"));
    assert_eq!(
        (
            second.blobs[0].sha256 == sha,
            first.blobs[0].id != second.blobs[0].id,
            blob_files.len(),
            blob_files[0].ends_with(&sha),
        ),
        (true, true, 1, true)
    );
}

fn walk_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

async fn upload_png(app: &TestApp) -> ItemDetail {
    let response = app
        .multipart(
            "/v1/items",
            &[Part::File {
                name: "file",
                filename: "r\u{e9}sum\u{e9} (final).png",
                content_type: "image/png",
                bytes: b"png-bytes-for-download",
            }],
        )
        .await;
    assert_eq!(response.status, StatusCode::CREATED);
    response.json()
}

#[tokio::test]
async fn blob_download_returns_bytes_and_cache_headers() {
    let app = TestApp::new().await;
    let detail = upload_png(&app).await;
    let blob = &detail.blobs[0];

    let response = app.get(&format!("/v1/blobs/{}", blob.id)).await;

    assert_eq!(
        (
            response.status,
            response.body.as_ref(),
            response.header(header::CONTENT_TYPE),
            response.header(header::ETAG).map(str::to_string),
            response.header(header::CACHE_CONTROL),
            response.header(header::CONTENT_DISPOSITION),
            response.header(header::X_CONTENT_TYPE_OPTIONS),
        ),
        (
            StatusCode::OK,
            b"png-bytes-for-download".as_slice(),
            Some("image/png"),
            Some(format!("\"{}\"", blob.sha256)),
            Some("private, max-age=31536000, immutable"),
            Some("inline; filename=\"r_sum_ (final).png\""),
            Some("nosniff"),
        )
    );
}

#[tokio::test]
async fn blob_download_query_switches_to_attachment_with_fallback_filename() {
    let app = TestApp::new().await;
    let named = upload_png(&app).await.blobs[0].id.clone();
    let unnamed: ItemDetail = app
        .multipart(
            "/v1/items",
            &[Part::File {
                name: "file",
                filename: "",
                content_type: "image/png",
                bytes: b"anonymous-bytes",
            }],
        )
        .await
        .json();
    let unnamed = unnamed.blobs[0].id.clone();

    let mut dispositions = Vec::new();
    for path in [
        format!("/v1/blobs/{named}?download=1"),
        format!("/v1/blobs/{named}?download=true"),
        format!("/v1/blobs/{named}?download=0"),
        format!("/v1/blobs/{named}?download=false"),
        format!("/v1/blobs/{unnamed}?download=1"),
        format!("/v1/blobs/{unnamed}"),
    ] {
        let response = app.get(&path).await;
        dispositions.push((
            response.status,
            response
                .header(header::CONTENT_DISPOSITION)
                .map(str::to_string),
        ));
    }
    let invalid = app
        .get(&format!("/v1/blobs/{named}?download=yes"))
        .await
        .status;

    let attachment = Some("attachment; filename=\"r_sum_ (final).png\"".to_string());
    let inline = Some("inline; filename=\"r_sum_ (final).png\"".to_string());
    assert_eq!(
        (dispositions, invalid),
        (
            vec![
                (StatusCode::OK, attachment.clone()),
                (StatusCode::OK, attachment),
                (StatusCode::OK, inline.clone()),
                (StatusCode::OK, inline),
                (
                    StatusCode::OK,
                    Some("attachment; filename=\"blob\"".to_string())
                ),
                (StatusCode::OK, None),
            ],
            StatusCode::BAD_REQUEST,
        )
    );
}

#[tokio::test]
async fn blob_download_honors_if_none_match() {
    let app = TestApp::new().await;
    let detail = upload_png(&app).await;
    let blob = &detail.blobs[0];
    let etag = format!("\"{}\"", blob.sha256);

    let response = app
        .with_header("if-none-match", &etag)
        .get(&format!("/v1/blobs/{}", blob.id))
        .await;

    assert_eq!(
        (
            response.status,
            response.body.is_empty(),
            response.header(header::ETAG),
            response.header(header::CACHE_CONTROL).is_some(),
        ),
        (StatusCode::NOT_MODIFIED, true, Some(etag.as_str()), true)
    );
}

#[tokio::test]
async fn blob_download_is_scoped_to_owner() {
    let app = TestApp::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .build()
        .await;
    let alice = app.as_user("alice");
    let bob = app.as_user("bob");
    let detail = upload_png(&alice).await;
    let path = format!("/v1/blobs/{}", detail.blobs[0].id);

    let owner = alice.get(&path).await.status;
    let other = bob.get(&path).await.status;

    assert_eq!((owner, other), (StatusCode::OK, StatusCode::NOT_FOUND));
}

#[tokio::test]
async fn blob_download_unknown_id_is_404() {
    let app = TestApp::new().await;

    assert_eq!(
        app.get("/v1/blobs/missing").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn get_item_returns_detail_and_404_for_unknown() {
    let app = TestApp::new().await;
    let created = app.create_text("detail me", &[]).await;
    let id = created["id"].as_str().unwrap();

    let found: ItemDetail = app.get(&item_path(id)).await.json();
    let missing = app.get(&item_path("nope")).await.status;

    assert_eq!(
        (found.summary.raw_text.as_deref(), missing),
        (Some("detail me"), StatusCode::NOT_FOUND)
    );
}

#[tokio::test]
async fn items_are_isolated_between_owners() {
    let app = TestApp::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .build()
        .await;
    let alice = app.as_user("alice");
    let bob = app.as_user("bob");
    let created = alice.create_text("alice secret", &[]).await;
    let id = created["id"].as_str().unwrap();

    let get = bob.get(&item_path(id)).await.status;
    let list: Page<ItemSummary> = bob.get("/v1/items").await.json();
    let delete = bob.delete(&item_path(id)).await.status;

    assert_eq!(
        (get, list.items.len(), delete),
        (StatusCode::NOT_FOUND, 0, StatusCode::NOT_FOUND)
    );
}

#[tokio::test]
async fn search_filters_by_free_text_kind_and_tags() {
    let app = TestApp::new().await;
    let rust = app
        .create_text("gpui shader bloom", &["rust", "graphics"])
        .await;
    let _go = app.create_text("goroutine scheduler", &["go"]).await;
    let both = app.create_text("rust shader notes", &["rust"]).await;

    let text: Page<ItemSummary> = app.get("/v1/items?q=shader").await.json();
    let tag: Page<ItemSummary> = app.get("/v1/items?tag=RUST&tag=graphics").await.json();
    let kind: Page<ItemSummary> = app.get("/v1/items?kind=Unknown&q=goroutine").await.json();
    let negated: Page<ItemSummary> = app.get("/v1/items?q=-tag%3Arust").await.json();

    let started: Page<ItemSummary> = app.get("/v1/items?q=shader%20blo*").await.json();
    let unfinished: Page<ItemSummary> = app.get("/v1/items?q=blo").await.json();
    assert_eq!(ids(&started), [rust["id"].as_str().unwrap()]);
    assert_eq!(unfinished.items.len(), 0);

    let mut text_ids = ids(&text);
    text_ids.sort();
    let mut expected_text = vec![
        rust["id"].as_str().unwrap().to_string(),
        both["id"].as_str().unwrap().to_string(),
    ];
    expected_text.sort();
    assert_eq!(
        (
            text_ids,
            ids(&tag),
            kind.items.len(),
            negated.items[0].raw_text.as_deref(),
            negated.items.len(),
        ),
        (
            expected_text,
            vec![rust["id"].as_str().unwrap().to_string()],
            1,
            Some("goroutine scheduler"),
            1,
        )
    );
}

#[tokio::test]
async fn search_paginates_with_cursor() {
    let app = TestApp::new().await;
    let mut created = Vec::new();
    for idx in 0..5 {
        let item = app.create_text(&format!("page item {idx}"), &[]).await;
        created.push(item["id"].as_str().unwrap().to_string());
    }

    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let path = cursor.as_ref().map_or_else(
            || "/v1/items?limit=2".to_string(),
            |c| format!("/v1/items?limit=2&cursor={c}"),
        );
        let page: Page<ItemSummary> = app.get(&path).await.json();
        pages += 1;
        seen.extend(ids(&page));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }

    seen.sort();
    created.sort();
    assert_eq!((pages, seen), (3, created));
}

#[tokio::test]
async fn search_rejects_bad_limit_and_cursor() {
    let app = TestApp::new().await;

    let limit = app.get("/v1/items?limit=abc").await.status;
    let cursor = app.get("/v1/items?cursor=garbage").await.status;

    assert_eq!(
        (limit, cursor),
        (StatusCode::BAD_REQUEST, StatusCode::BAD_REQUEST)
    );
}

#[tokio::test]
async fn search_unknown_collection_is_404() {
    let app = TestApp::new().await;

    assert_eq!(
        app.get("/v1/items?collection=missing").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn patch_distinguishes_missing_null_and_value() {
    let app = TestApp::new().await;
    let created = app
        .post(
            "/v1/items",
            json!({ "raw_text": "patch me", "user_note": "original", "user_tags": ["keep"] }),
        )
        .await
        .value();
    let path = item_path(created["id"].as_str().unwrap());

    let untouched: ItemSummary = app
        .patch(&path, json!({ "visibility": "public" }))
        .await
        .json();
    let updated: ItemSummary = app
        .patch(
            &path,
            json!({ "user_note": "changed", "user_tags": ["New", "new"] }),
        )
        .await
        .json();
    let cleared: ItemSummary = app.patch(&path, json!({ "user_note": null })).await.json();

    assert_eq!(
        (
            (untouched.user_note.as_deref(), untouched.visibility),
            (updated.user_note.as_deref(), updated.user_tags.clone()),
            (
                cleared.user_note.as_deref(),
                cleared.user_tags,
                cleared.visibility
            ),
        ),
        (
            (Some("original"), Visibility::Public),
            (Some("changed"), vec!["new".to_string()]),
            (None, vec!["new".to_string()], Visibility::Public),
        )
    );
}

#[tokio::test]
async fn patch_updated_tags_are_searchable() {
    let app = TestApp::new().await;
    let created = app.create_text("retag me", &["old"]).await;
    let path = item_path(created["id"].as_str().unwrap());

    app.patch(&path, json!({ "user_tags": ["fresh"] })).await;
    let page: Page<ItemSummary> = app.get("/v1/items?tag=fresh").await.json();

    assert_eq!(page.items.len(), 1);
}

#[tokio::test]
async fn patch_unknown_item_is_404() {
    let app = TestApp::new().await;

    let response = app
        .patch(&item_path("nope"), json!({ "user_note": "x" }))
        .await;

    assert_eq!(response.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn soft_delete_hides_item_and_second_delete_is_404() {
    let app = TestApp::new().await;
    let created = app.create_text("soft delete me", &[]).await;
    let path = item_path(created["id"].as_str().unwrap());

    let first = app.delete(&path).await.status;
    let get = app.get(&path).await.status;
    let second = app.delete(&path).await.status;
    let page: Page<ItemSummary> = app.get("/v1/items?q=soft").await.json();

    assert_eq!(
        (first, get, second, page.items.len()),
        (
            StatusCode::NO_CONTENT,
            StatusCode::NOT_FOUND,
            StatusCode::NOT_FOUND,
            0
        )
    );
}

#[tokio::test]
async fn hard_delete_removes_metadata_but_keeps_deduplicated_blob_file() {
    let app = TestApp::new().await;
    let file = |name| Part::File {
        name: "file",
        filename: name,
        content_type: "image/png",
        bytes: b"shared-bytes",
    };
    let first: ItemDetail = app.multipart("/v1/items", &[file("a.png")]).await.json();
    let second: ItemDetail = app.multipart("/v1/items", &[file("b.png")]).await.json();

    let deleted = app
        .delete(&format!("{}?hard=true", item_path(&first.summary.id)))
        .await
        .status;
    let first_blob = app
        .get(&format!("/v1/blobs/{}", first.blobs[0].id))
        .await
        .status;
    let second_blob = app.get(&format!("/v1/blobs/{}", second.blobs[0].id)).await;

    assert_eq!(
        (
            deleted,
            first_blob,
            second_blob.status,
            second_blob.body.as_ref()
        ),
        (
            StatusCode::NO_CONTENT,
            StatusCode::NOT_FOUND,
            StatusCode::OK,
            b"shared-bytes".as_slice()
        )
    );
}

#[tokio::test]
async fn delete_rejects_invalid_hard_flag() {
    let app = TestApp::new().await;
    let created = app.create_text("flag", &[]).await;

    let response = app
        .delete(&format!(
            "{}?hard=maybe",
            item_path(created["id"].as_str().unwrap())
        ))
        .await;

    assert_eq!(response.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn json_capture_with_wrong_content_type_is_rejected() {
    let app = TestApp::new().await;
    let request = Request::builder()
        .method(Method::POST)
        .uri("/v1/items")
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from("hello"))
        .unwrap();

    let response = app.send(request).await;
    let error: Value = response.value();

    assert_eq!(
        (response.status, error["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("bad_request"))
    );
}

#[tokio::test]
async fn patch_overrides_plugin_fields_until_they_are_cleared() {
    let app = TestApp::builder()
        .plugin(extract_plugin())
        .plugin(classify_plugin())
        .build()
        .await;
    let id = id_of(&app.create_text("quoll", &["mine"]).await);
    app.run_jobs().await;
    let path = item_path(&id);
    let edit = async |body: Value| -> ItemSummary {
        let response = app.patch(&path, body).await;
        assert_eq!(response.status, StatusCode::OK);
        response.json()
    };

    let overridden = edit(json!({
        "user_title": "  My quoll ",
        "user_category": " Animals ",
        "removed_tags": ["Classified"],
    }))
    .await;
    assert_eq!(overridden.user_title.as_deref(), Some("My quoll"));
    assert_eq!(overridden.resolved_title.as_deref(), Some("My quoll"));
    assert_eq!(overridden.resolved_category.as_deref(), Some("animals"));
    assert_eq!(overridden.resolved_tags, ["mine", "extracted"]);

    app.post(&format!("{path}/reprocess"), json!({})).await;
    app.run_jobs().await;
    let reprocessed = detail(&app, &id).await.summary;
    assert_eq!(reprocessed.resolved_title, overridden.resolved_title);
    assert_eq!(reprocessed.resolved_category, overridden.resolved_category);
    assert_eq!(reprocessed.resolved_tags, overridden.resolved_tags);

    let cleared = edit(json!({ "user_title": " ", "user_category": null })).await;
    assert_eq!((cleared.user_title, cleared.user_category), (None, None));
    assert_eq!(cleared.resolved_title.as_deref(), Some("Extracted quoll"));
    assert_eq!(cleared.resolved_category.as_deref(), Some("research"));
    assert_eq!(cleared.removed_tags, ["classified"]);

    let unsuppressed = edit(json!({ "removed_tags": [] })).await;
    assert_eq!(
        unsuppressed.resolved_tags,
        ["mine", "classified", "extracted"]
    );

    edit(json!({ "removed_tags": ["classified"] })).await;
    let retyped = edit(json!({ "user_tags": ["mine", "classified"] })).await;
    assert_eq!(retyped.removed_tags, Vec::<String>::new());
    assert_eq!(retyped.resolved_tags, ["mine", "classified", "extracted"]);
}

#[tokio::test]
async fn deleted_items_are_listed_in_the_trash_and_can_be_restored() {
    let app = TestApp::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .plugin(extract_plugin())
        .build()
        .await;
    let alice = app.as_user("alice");
    let bob = app.as_user("bob");
    let id = id_of(&alice.create_text("numbat", &[]).await);
    let list = async |path: &str| ids(&alice.get(path).await.json());
    let restore = format!("{}/restore", item_path(&id));
    let restore_as = async |user: &TestApp| user.request(Method::POST, &restore, None).await;

    assert_eq!(restore_as(&alice).await.status, StatusCode::NOT_FOUND);
    alice.delete(&item_path(&id)).await;
    assert_eq!(list("/v1/items").await, Vec::<String>::new());
    assert_eq!(list("/v1/items?deleted=false").await, Vec::<String>::new());
    assert_eq!(list("/v1/items?deleted=true").await, [id.as_str()]);
    let bobs: Page<ItemSummary> = bob.get("/v1/items?deleted=true").await.json();
    assert_eq!(bobs.items, []);
    let invalid = alice.get("/v1/items?deleted=maybe").await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);

    assert_eq!(restore_as(&bob).await.status, StatusCode::NOT_FOUND);
    let restored = restore_as(&alice).await;
    assert_eq!(restored.status, StatusCode::OK);
    assert_eq!(restored.json::<ItemSummary>().id, id);
    assert_eq!(list("/v1/items?q=numbat").await, [id.as_str()]);
    assert_eq!(list("/v1/items?deleted=true").await, Vec::<String>::new());

    assert_eq!(app.run_jobs().await, 1);
    let finished = detail(&alice, &id).await.summary;
    assert_eq!(finished.status, ItemStatus::Ready);
    assert_eq!(finished.resolved_title.as_deref(), Some("Extracted numbat"));
}

#[tokio::test]
async fn saving_a_known_url_again_merges_into_the_existing_item() {
    let app = TestApp::builder()
        .plugin(ingest_plugin())
        .plugin(extract_plugin())
        .build()
        .await;
    let url = "https://example.com/a";
    let save = async |body: Value| {
        let response = app.post("/v1/items", body).await;
        (response.status, response.json::<ItemDetail>())
    };

    let (status, first) = save(json!({ "source_url": url, "user_tags": ["one"] })).await;
    assert_eq!(status, StatusCode::CREATED);
    app.run_jobs().await;

    let again = json!({
        "source_url": format!("{url}?utm_source=feed"),
        "user_note": "why",
        "user_tags": ["Two", "one"],
    });
    for _ in 0..2 {
        let (status, merged) = save(again.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(merged.summary.id, first.summary.id);
        assert_eq!(merged.summary.user_note.as_deref(), Some("why"));
        assert_eq!(merged.summary.user_tags, ["one", "ingested", "two"]);
        assert_eq!(
            merged.summary.resolved_tags,
            ["one", "ingested", "two", "extracted"]
        );
        assert_eq!(merged.summary.status, ItemStatus::Ready);
        assert_eq!(merged.enrichments.len(), 1);
    }
    let (_, annotated) = save(json!({ "source_url": url, "user_note": "also" })).await;
    assert_eq!(annotated.summary.user_note.as_deref(), Some("why\n\nalso"));
    assert_eq!(app.run_jobs().await, 0);

    let file = Part::File {
        name: "file",
        filename: "page.png",
        content_type: "image/png",
        bytes: b"png",
    };
    let with_file = app
        .multipart("/v1/items", &[Part::Text("source_url", url), file])
        .await;
    assert_eq!(with_file.status, StatusCode::CREATED);

    for id in [&first.summary.id, &id_of(&with_file.value())] {
        app.delete(&item_path(id)).await;
    }
    let (status, _) = save(json!({ "source_url": url })).await;
    assert_eq!(status, StatusCode::CREATED);
}
