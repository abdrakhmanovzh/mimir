use mimir_core::{
    CollectionStore, CoreError, DeleteMode, EnrichmentInput, ItemPatch, ItemStore, JobStore,
    NewBlob, NewCollection, NewItem, NewJob, PluginKvStore, new_id,
};
use mimir_protocol::{
    BlobRole, CollectionKind, ItemStatus, JobStage, JobStatus, PatchField, SearchQuery, Visibility,
    parse_search_query,
};
use mimir_storage::SqliteStorage;
use serde_json::json;

fn item(owner_id: &str, url: Option<&str>, text: Option<&str>, tags: &[&str], ts: i64) -> NewItem {
    NewItem {
        id: new_id(),
        owner_id: owner_id.to_string(),
        source_url: url.map(str::to_string),
        raw_text: text.map(str::to_string),
        user_note: None,
        user_tags: tags.iter().map(|t| (*t).to_string()).collect(),
        visibility: Visibility::Private,
        created_at: ts,
    }
}

#[tokio::test]
async fn create_and_get_item_round_trips_normalized_user_tags() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item(
            "local",
            Some("https://example.com/post"),
            None,
            &[" Rust ", "rust"],
            1_000,
        ))
        .await
        .unwrap();

    let detail = db.get_item("local", &created.id).await.unwrap().unwrap();

    assert_eq!(detail.summary.user_tags, vec!["rust"]);
}

#[tokio::test]
async fn soft_delete_hides_item_from_get_and_search() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item("local", None, Some("ephemeral note"), &[], 1_000))
        .await
        .unwrap();

    let deleted = db
        .delete_item("local", &created.id, DeleteMode::Soft, 2_000)
        .await
        .unwrap();
    assert!(deleted);

    let found = db.get_item("local", &created.id).await.unwrap();
    assert_eq!(found, None);

    let page = db
        .search("local", parse_search_query("ephemeral"))
        .await
        .unwrap();
    assert_eq!(page.items, []);
}

#[tokio::test]
async fn enrichment_recompute_updates_resolved_fields_and_fts_index() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item(
            "local",
            Some("https://blog.rust-lang.org/post"),
            None,
            &["Research"],
            1_000,
        ))
        .await
        .unwrap();

    db.upsert_enrichment(EnrichmentInput {
        item_id: created.id.clone(),
        plugin_id: "extractor-web".into(),
        stage: JobStage::Extract,
        detected_kind: Some("webpage".into()),
        title: Some("Async Traits in Rust".into()),
        summary: None,
        extracted_text: Some("Detailed guide to zero-cost futures".into()),
        category: None,
        auto_tags: vec!["Web".into()],
        confidence: Some(0.7),
        data: json!({ "word_count": 420 }),
        error: None,
        updated_at: 1_100,
    })
    .await
    .unwrap();

    db.upsert_enrichment(EnrichmentInput {
        item_id: created.id.clone(),
        plugin_id: "classifier-system1".into(),
        stage: JobStage::Classify,
        detected_kind: Some("article".into()),
        title: None,
        summary: Some("Explains async trait design".into()),
        extracted_text: None,
        category: Some("engineering".into()),
        auto_tags: vec!["rust".into()],
        confidence: Some(0.95),
        data: json!({}),
        error: None,
        updated_at: 1_200,
    })
    .await
    .unwrap();

    let resolved = db
        .recompute_resolved(
            &created.id,
            &["classifier-system1".into(), "extractor-web".into()],
            1_300,
        )
        .await
        .unwrap();

    assert_eq!(resolved.resolved_kind, "article");
    assert_eq!(
        resolved.resolved_title.as_deref(),
        Some("Async Traits in Rust")
    );
    assert_eq!(resolved.resolved_category.as_deref(), Some("engineering"));
    assert_eq!(resolved.resolved_tags, vec!["research", "rust", "web"]);

    let page = db
        .search(
            "local",
            parse_search_query("kind:article tag:rust domain:rust-lang.org futures"),
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, created.id);
}

#[tokio::test]
async fn search_supports_has_blob_and_negated_tag_filters() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let with_blob = db
        .create_item(item("local", None, Some("screenshot"), &["ui"], 1_000))
        .await
        .unwrap();
    let without_blob = db
        .create_item(item("local", None, Some("plain"), &["archive"], 2_000))
        .await
        .unwrap();

    db.create_blob_meta(NewBlob {
        id: new_id(),
        owner_id: "local".into(),
        item_id: with_blob.id.clone(),
        role: BlobRole::Original,
        mime_type: "image/png".into(),
        byte_size: 128,
        sha256: "deadbeef".into(),
        filename: Some("shot.png".into()),
        width: Some(800),
        height: Some(600),
        storage_key: "de/ad/deadbeef".into(),
        created_at: 1_000,
    })
    .await
    .unwrap();

    let page = db
        .search("local", parse_search_query("has:blob -tag:archive"))
        .await
        .unwrap();

    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, with_blob.id);
    assert_ne!(page.items[0].id, without_blob.id);
}

#[tokio::test]
async fn search_cursor_pagination_walks_all_items_without_overlap() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let i1 = db
        .create_item(item("local", None, Some("a"), &[], 1_000))
        .await
        .unwrap();
    let i2 = db
        .create_item(item("local", None, Some("b"), &[], 2_000))
        .await
        .unwrap();
    let i3 = db
        .create_item(item("local", None, Some("c"), &[], 3_000))
        .await
        .unwrap();

    let first = db
        .search(
            "local",
            SearchQuery {
                limit: Some(2),
                ..SearchQuery::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        first
            .items
            .iter()
            .map(|x| x.id.as_str())
            .collect::<Vec<_>>(),
        vec![i3.id.as_str(), i2.id.as_str()]
    );
    assert!(first.next_cursor.is_some());

    let second = db
        .search(
            "local",
            SearchQuery {
                cursor: first.next_cursor,
                limit: Some(2),
                ..SearchQuery::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        second
            .items
            .iter()
            .map(|x| x.id.as_str())
            .collect::<Vec<_>>(),
        vec![i1.id.as_str()]
    );
    assert_eq!(second.next_cursor, None);
}

#[tokio::test]
async fn manual_and_smart_collections_filter_search_results() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let rust_item = db
        .create_item(item("local", None, Some("gpui guide"), &["rust"], 1_000))
        .await
        .unwrap();
    let design_item = db
        .create_item(item(
            "local",
            None,
            Some("color palette"),
            &["design"],
            2_000,
        ))
        .await
        .unwrap();

    let manual = db
        .create_collection(NewCollection {
            id: new_id(),
            owner_id: "local".into(),
            name: "Pinned".into(),
            kind: CollectionKind::Manual,
            query: None,
            visibility: Visibility::Private,
            created_at: 1_000,
        })
        .await
        .unwrap();
    db.add_item_to_collection("local", &manual.id, &design_item.id, 2_100)
        .await
        .unwrap();

    let smart = db
        .create_collection(NewCollection {
            id: new_id(),
            owner_id: "local".into(),
            name: "Rust Notes".into(),
            kind: CollectionKind::Smart,
            query: Some("tag:rust".into()),
            visibility: Visibility::Private,
            created_at: 1_000,
        })
        .await
        .unwrap();

    let manual_page = db
        .search(
            "local",
            SearchQuery {
                collection_id: Some(manual.id.clone()),
                ..SearchQuery::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(manual_page.items.len(), 1);
    assert_eq!(manual_page.items[0].id, design_item.id);

    let smart_page = db
        .search(
            "local",
            SearchQuery {
                collection_id: Some(smart.id.clone()),
                ..SearchQuery::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(smart_page.items.len(), 1);
    assert_eq!(smart_page.items[0].id, rust_item.id);

    let err = db
        .add_item_to_collection("local", &smart.id, &rust_item.id, 3_000)
        .await
        .unwrap_err();
    assert!(matches!(err, CoreError::InvalidInput(_)));
}

#[tokio::test]
async fn job_store_claims_retries_and_completes_jobs() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item("local", None, Some("work"), &[], 1_000))
        .await
        .unwrap();

    let job_id = db
        .enqueue(NewJob {
            id: new_id(),
            owner_id: "local".into(),
            item_id: created.id,
            stage: JobStage::Extract,
            plugin_id: Some("extractor-web".into()),
            max_attempts: 3,
            run_after: 1_000,
            created_at: 1_000,
        })
        .await
        .unwrap();

    assert!(db.claim_next(999).await.unwrap().is_none());

    let claimed = db.claim_next(1_000).await.unwrap().unwrap();
    assert_eq!(claimed.id, job_id);
    assert_eq!(claimed.status, JobStatus::Running);
    assert_eq!(claimed.attempts, 1);

    db.fail(&job_id, "transient error", Some(2_000), 1_050)
        .await
        .unwrap();
    assert!(db.claim_next(1_500).await.unwrap().is_none());

    let retried = db.claim_next(2_000).await.unwrap().unwrap();
    assert_eq!(retried.attempts, 2);
    assert_eq!(retried.last_error.as_deref(), Some("transient error"));

    db.complete(&job_id, 2_100).await.unwrap();
    assert!(db.claim_next(5_000).await.unwrap().is_none());
}

#[tokio::test]
async fn plugin_kv_isolates_values_by_plugin_and_owner() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();

    db.set("plugin-a", "alice", "cursor", json!({ "n": 1 }), 1_000)
        .await
        .unwrap();
    db.set("plugin-b", "alice", "cursor", json!({ "n": 2 }), 1_000)
        .await
        .unwrap();

    assert_eq!(
        db.get("plugin-a", "alice", "cursor").await.unwrap(),
        Some(json!({ "n": 1 }))
    );
    assert_eq!(db.get("plugin-a", "bob", "cursor").await.unwrap(), None);

    db.delete("plugin-a", "alice", "cursor").await.unwrap();
    assert_eq!(db.get("plugin-a", "alice", "cursor").await.unwrap(), None);
}

#[tokio::test]
async fn update_item_updates_status_and_note() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item("local", None, Some("raw"), &[], 1_000))
        .await
        .unwrap();

    let updated = db
        .update_item(
            "local",
            &created.id,
            ItemPatch {
                user_note: PatchField::Value("important finding".into()),
                status: Some(ItemStatus::Ready),
                updated_at: 1_500,
                ..ItemPatch::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.status, ItemStatus::Ready);
    assert_eq!(updated.user_note.as_deref(), Some("important finding"));

    let cleared = db
        .update_item(
            "local",
            &created.id,
            ItemPatch {
                user_note: PatchField::Null,
                updated_at: 1_600,
                ..ItemPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(cleared.user_note, None);

    let found = db
        .search("local", parse_search_query("important"))
        .await
        .unwrap();
    assert_eq!(found.items, []);
}

#[tokio::test]
async fn search_rejects_malformed_cursor_and_invalid_date_filter() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();

    let bad_cursor = db
        .search(
            "local",
            SearchQuery {
                cursor: Some("not-a-cursor".into()),
                ..SearchQuery::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(bad_cursor, CoreError::InvalidInput(_)));

    let bad_date = db
        .search("local", parse_search_query("after:not-a-date"))
        .await
        .unwrap_err();
    assert!(matches!(bad_date, CoreError::InvalidInput(_)));
}

#[tokio::test]
async fn hard_delete_cascades_blobs_and_enrichments() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item("local", Some("https://example.com"), None, &[], 1_000))
        .await
        .unwrap();

    let blob_id = new_id();
    db.create_blob_meta(NewBlob {
        id: blob_id.clone(),
        owner_id: "local".into(),
        item_id: created.id.clone(),
        role: BlobRole::Original,
        mime_type: "image/png".into(),
        byte_size: 16,
        sha256: "abcdef01".into(),
        filename: None,
        width: None,
        height: None,
        storage_key: "ab/cd/abcdef01".into(),
        created_at: 1_000,
    })
    .await
    .unwrap();

    let deleted = db
        .delete_item("local", &created.id, DeleteMode::Hard, 2_000)
        .await
        .unwrap();
    assert!(deleted);
    assert!(db.get_blob_meta("local", &blob_id).await.unwrap().is_none());
}

#[tokio::test]
async fn domain_filter_escapes_sql_like_wildcards() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    db.create_item(item(
        "local",
        Some("https://fooXbar.com/page"),
        None,
        &[],
        1_000,
    ))
    .await
    .unwrap();
    let exact = db
        .create_item(item(
            "local",
            Some("https://foo_bar.com/page"),
            None,
            &[],
            2_000,
        ))
        .await
        .unwrap();

    let page = db
        .search("local", parse_search_query("domain:foo_bar.com"))
        .await
        .unwrap();

    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, exact.id);
}

#[tokio::test]
async fn domain_filter_matches_ports_and_queries_but_not_paths() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let with_port = db
        .create_item(item(
            "local",
            Some("https://github.com:443/repo"),
            None,
            &[],
            1_000,
        ))
        .await
        .unwrap();
    let with_query = db
        .create_item(item(
            "local",
            Some("https://github.com?q=rust"),
            None,
            &[],
            2_000,
        ))
        .await
        .unwrap();
    db.create_item(item(
        "local",
        Some("https://notes.example/archive/x.github.com/post"),
        None,
        &[],
        3_000,
    ))
    .await
    .unwrap();

    let page = db
        .search("local", parse_search_query("domain:github.com"))
        .await
        .unwrap();

    let ids: Vec<&str> = page.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec![with_query.id.as_str(), with_port.id.as_str()]);
}

#[tokio::test]
async fn multi_stage_plugin_preserves_extract_and_classify_enrichments() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item("local", Some("https://example.com"), None, &[], 1_000))
        .await
        .unwrap();

    db.upsert_enrichment(EnrichmentInput {
        item_id: created.id.clone(),
        plugin_id: "combo-plugin".into(),
        stage: JobStage::Extract,
        detected_kind: None,
        title: Some("Combo Title".into()),
        summary: None,
        extracted_text: Some("body text".into()),
        category: None,
        auto_tags: vec![],
        confidence: None,
        data: json!({}),
        error: None,
        updated_at: 1_100,
    })
    .await
    .unwrap();

    db.upsert_enrichment(EnrichmentInput {
        item_id: created.id.clone(),
        plugin_id: "combo-plugin".into(),
        stage: JobStage::Classify,
        detected_kind: Some("article".into()),
        title: None,
        summary: Some("short summary".into()),
        extracted_text: None,
        category: Some("tech".into()),
        auto_tags: vec!["rust".into()],
        confidence: Some(0.9),
        data: json!({}),
        error: None,
        updated_at: 1_200,
    })
    .await
    .unwrap();

    let detail = db.get_item("local", &created.id).await.unwrap().unwrap();
    assert_eq!(detail.enrichments.len(), 2);

    let resolved = db
        .recompute_resolved(&created.id, &["combo-plugin".into()], 1_300)
        .await
        .unwrap();
    assert_eq!(resolved.resolved_kind, "article");
    assert_eq!(resolved.resolved_title.as_deref(), Some("Combo Title"));
}

#[tokio::test]
async fn soft_delete_hides_blobs_and_cancels_queued_jobs() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item("local", None, Some("temp"), &[], 1_000))
        .await
        .unwrap();

    let blob_id = new_id();
    db.create_blob_meta(NewBlob {
        id: blob_id.clone(),
        owner_id: "local".into(),
        item_id: created.id.clone(),
        role: BlobRole::Original,
        mime_type: "image/png".into(),
        byte_size: 8,
        sha256: "12345678".into(),
        filename: None,
        width: None,
        height: None,
        storage_key: "12/34/12345678".into(),
        created_at: 1_000,
    })
    .await
    .unwrap();

    db.enqueue(NewJob {
        id: new_id(),
        owner_id: "local".into(),
        item_id: created.id.clone(),
        stage: JobStage::Extract,
        plugin_id: None,
        max_attempts: 3,
        run_after: 1_000,
        created_at: 1_000,
    })
    .await
    .unwrap();

    db.delete_item("local", &created.id, DeleteMode::Soft, 2_000)
        .await
        .unwrap();

    assert!(db.get_blob_meta("local", &blob_id).await.unwrap().is_none());
    assert!(db.claim_next(3_000).await.unwrap().is_none());
}

fn job(item_id: &str, stage: JobStage, plugin_id: Option<&str>, run_after: i64) -> NewJob {
    NewJob {
        id: new_id(),
        owner_id: "local".into(),
        item_id: item_id.to_string(),
        stage,
        plugin_id: plugin_id.map(str::to_string),
        max_attempts: 3,
        run_after,
        created_at: run_after,
    }
}

#[tokio::test]
async fn requeue_stuck_running_resets_running_jobs_to_queued() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item("local", None, Some("stuck"), &[], 1_000))
        .await
        .unwrap();

    let job_id = db
        .enqueue(job(&created.id, JobStage::Extract, None, 1_000))
        .await
        .unwrap();
    let claimed = db.claim_next(1_000).await.unwrap().unwrap();
    assert_eq!(claimed.id, job_id);
    assert!(db.claim_next(1_000).await.unwrap().is_none());

    let requeued = db.requeue_stuck_running(2_000).await.unwrap();
    assert_eq!(requeued, 1);

    let reclaimed = db.claim_next(2_000).await.unwrap().unwrap();
    assert_eq!((reclaimed.id, reclaimed.attempts), (job_id, 2));
}

#[tokio::test]
async fn requeue_stuck_running_ignores_queued_and_completed_jobs() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item("local", None, Some("idle"), &[], 1_000))
        .await
        .unwrap();

    let done_id = db
        .enqueue(job(&created.id, JobStage::Extract, None, 1_000))
        .await
        .unwrap();
    db.claim_next(1_000).await.unwrap().unwrap();
    db.complete(&done_id, 1_100).await.unwrap();
    db.enqueue(job(&created.id, JobStage::Classify, None, 5_000))
        .await
        .unwrap();

    assert_eq!(db.requeue_stuck_running(2_000).await.unwrap(), 0);
}

#[tokio::test]
async fn cancel_queued_for_item_filters_by_plugin_id() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item("local", None, Some("cancel"), &[], 1_000))
        .await
        .unwrap();

    db.enqueue(job(&created.id, JobStage::Extract, Some("alpha"), 1_000))
        .await
        .unwrap();
    let beta_id = db
        .enqueue(job(&created.id, JobStage::Extract, Some("beta"), 1_000))
        .await
        .unwrap();

    let cancelled = db
        .cancel_queued_for_item(&created.id, Some("alpha"))
        .await
        .unwrap();
    assert_eq!(cancelled, 1);

    let remaining = db.claim_next(1_000).await.unwrap().unwrap();
    assert_eq!(remaining.id, beta_id);
}

#[tokio::test]
async fn cancel_queued_for_item_without_plugin_removes_only_queued_jobs() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let created = db
        .create_item(item("local", None, Some("cancel all"), &[], 1_000))
        .await
        .unwrap();
    let other = db
        .create_item(item("local", None, Some("other"), &[], 1_000))
        .await
        .unwrap();

    let running_id = db
        .enqueue(job(&created.id, JobStage::Extract, None, 1_000))
        .await
        .unwrap();
    db.claim_next(1_000).await.unwrap().unwrap();
    db.enqueue(job(&created.id, JobStage::Classify, Some("alpha"), 1_000))
        .await
        .unwrap();
    db.enqueue(job(&created.id, JobStage::Post, None, 1_000))
        .await
        .unwrap();
    let other_id = db
        .enqueue(job(&other.id, JobStage::Extract, None, 1_000))
        .await
        .unwrap();

    let cancelled = db.cancel_queued_for_item(&created.id, None).await.unwrap();
    assert_eq!(cancelled, 2);

    db.requeue_stuck_running(1_500).await.unwrap();
    let mut claimed = Vec::new();
    while let Some(next) = db.claim_next(2_000).await.unwrap() {
        claimed.push(next.id);
    }
    claimed.sort();
    let mut expected = vec![running_id, other_id];
    expected.sort();
    assert_eq!(claimed, expected);
}

#[tokio::test]
async fn concurrent_wal_write_transactions_do_not_hit_busy_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("concurrent.db");
    let url = format!("sqlite://{}", db_path.display());
    let db = SqliteStorage::connect(&url).await.unwrap();

    let mut ids = Vec::new();
    for i in 0..8 {
        let created = db
            .create_item(item(
                "local",
                None,
                Some(&format!("seed {i}")),
                &[],
                1_000 + i,
            ))
            .await
            .unwrap();
        ids.push(created.id);
    }

    let mut tasks = tokio::task::JoinSet::new();
    for (idx, item_id) in ids.into_iter().enumerate() {
        let db = db.clone();
        tasks.spawn(async move {
            let base = i64::try_from(idx).unwrap() * 100;
            for step in 0..10 {
                let ts = 2_000 + base + step;
                db.update_item(
                    "local",
                    &item_id,
                    ItemPatch {
                        user_note: PatchField::Value(format!("note {idx}-{step}")),
                        updated_at: ts,
                        ..ItemPatch::default()
                    },
                )
                .await
                .unwrap();
                db.recompute_resolved(&item_id, &[], ts + 1).await.unwrap();
            }
        });
    }

    while let Some(result) = tasks.join_next().await {
        result.unwrap();
    }
}
