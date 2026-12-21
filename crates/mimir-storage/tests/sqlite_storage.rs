use mimir_core::{
    CollectionStore, CoreError, DeleteMode, DeleteOutcome, EnrichmentInput, ItemPatch, ItemStore,
    JobStore, NewBlob, NewCollection, NewItem, NewJob, PluginKvStore, new_id,
};
use mimir_protocol::{
    BlobRole, CollectionKind, ItemStatus, JobStage, JobStatus, PatchField, SearchQuery, Visibility,
    parse_search_query,
};
use mimir_storage::SqliteStorage;
use serde_json::json;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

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
    assert!(deleted.deleted);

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
    assert_eq!(
        deleted,
        DeleteOutcome {
            deleted: true,
            unreferenced_blob_keys: vec!["ab/cd/abcdef01".to_string()],
        }
    );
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

fn classification(item_id: &str, updated_at: i64) -> EnrichmentInput {
    EnrichmentInput {
        item_id: item_id.to_string(),
        plugin_id: "classifier".into(),
        stage: JobStage::Classify,
        detected_kind: Some("article".into()),
        title: Some("Plugin headline".into()),
        summary: None,
        extracted_text: Some("thylacine habitat".into()),
        category: Some("research".into()),
        auto_tags: vec!["rust".into(), "web".into()],
        confidence: None,
        data: json!({}),
        error: None,
        updated_at,
    }
}

#[tokio::test]
async fn user_overrides_beat_enrichments_and_survive_recompute() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let id = db
        .create_item(item("local", None, Some("raw"), &["mine"], 1_000))
        .await
        .unwrap()
        .id;
    db.upsert_enrichment(classification(&id, 1_100))
        .await
        .unwrap();
    db.recompute_resolved(&id, &[], 1_200).await.unwrap();

    let patched = db
        .update_item(
            "local",
            &id,
            ItemPatch {
                user_title: PatchField::Value("Handwritten name".into()),
                user_category: PatchField::Value("Design".into()),
                removed_tags: Some(vec![" WEB ".into()]),
                updated_at: 1_300,
                ..ItemPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(patched.resolved_title.as_deref(), Some("Handwritten name"));
    assert_eq!(patched.resolved_category.as_deref(), Some("design"));
    assert_eq!(patched.resolved_tags, ["mine", "rust"]);
    assert_eq!(patched.removed_tags, ["web"]);

    db.upsert_enrichment(classification(&id, 1_400))
        .await
        .unwrap();
    let recomputed = db.recompute_resolved(&id, &[], 1_300).await.unwrap();
    assert_eq!(recomputed, patched);
    let found = async |query: &str| {
        let page = db.search("local", parse_search_query(query)).await.unwrap();
        page.items.len()
    };
    assert_eq!(found("handwritten thylacine category:design").await, 1);
    assert_eq!(found("headline").await, 0);
    assert_eq!(found("web").await, 0);

    let reverted = db
        .update_item(
            "local",
            &id,
            ItemPatch {
                user_title: PatchField::Null,
                user_category: PatchField::Null,
                user_tags: Some(vec!["web".into()]),
                updated_at: 1_500,
                ..ItemPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(reverted.resolved_title.as_deref(), Some("Plugin headline"));
    assert_eq!(reverted.resolved_category.as_deref(), Some("research"));
    assert_eq!(reverted.resolved_tags, ["web", "rust"]);
    assert_eq!(reverted.removed_tags, Vec::<String>::new());
    assert_eq!(found("headline tag:web").await, 1);
    assert_eq!(found("handwritten").await, 0);
}

#[tokio::test]
async fn trash_is_paged_by_deletion_time_and_restore_reindexes_the_item() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let mut ids = Vec::new();
    for (text, created_at) in [("first", 1_000), ("second", 2_000), ("third", 3_000)] {
        let created = db
            .create_item(item("local", None, Some(text), &[], created_at))
            .await
            .unwrap();
        db.upsert_enrichment(classification(&created.id, created_at))
            .await
            .unwrap();
        ids.push(created.id);
    }
    for (id, deleted_at) in [(&ids[2], 4_000), (&ids[0], 5_000), (&ids[1], 6_000)] {
        db.delete_item("local", id, DeleteMode::Soft, deleted_at)
            .await
            .unwrap();
    }
    let trash = async |owner: &str, cursor: Option<String>| {
        let query = SearchQuery {
            deleted: true,
            limit: Some(2),
            cursor,
            ..SearchQuery::default()
        };
        let page = db.search(owner, query).await.unwrap();
        let ids: Vec<String> = page.items.into_iter().map(|item| item.id).collect();
        (ids, page.next_cursor)
    };

    let (newest, cursor) = trash("local", None).await;
    assert_eq!(newest, [ids[1].clone(), ids[0].clone()]);
    assert!(cursor.is_some());
    assert_eq!(trash("local", cursor).await, (vec![ids[2].clone()], None));
    assert_eq!(trash("other", None).await, (Vec::new(), None));

    assert_eq!(
        db.restore_item("other", &ids[0], 7_000).await.unwrap(),
        None
    );
    let restored = db.restore_item("local", &ids[0], 7_000).await.unwrap();
    assert_eq!(restored.map(|item| item.updated_at), Some(7_000));
    assert_eq!(
        db.restore_item("local", &ids[0], 8_000).await.unwrap(),
        None
    );

    let found = db
        .search("local", parse_search_query("first thylacine"))
        .await
        .unwrap();
    assert_eq!(found.items.len(), 1);
    assert_eq!(
        trash("local", None).await.0,
        [ids[1].clone(), ids[2].clone()]
    );
}

#[tokio::test]
async fn find_active_by_source_url_returns_the_latest_undeleted_item_of_the_owner() {
    let db = SqliteStorage::connect_in_memory().await.unwrap();
    let url = "https://example.com/a";
    let mut ids = Vec::new();
    for (owner, url, created_at) in [
        ("local", url, 1_000),
        ("local", url, 2_000),
        ("local", url, 3_000),
        ("other", url, 4_000),
        ("local", "https://example.com/a?b", 5_000),
    ] {
        let created = db
            .create_item(item(owner, Some(url), None, &[], created_at))
            .await
            .unwrap();
        ids.push(created.id);
    }
    db.delete_item("local", &ids[2], DeleteMode::Soft, 6_000)
        .await
        .unwrap();

    let found = db.find_active_by_source_url("local", url).await.unwrap();
    assert_eq!(found.map(|item| item.id), Some(ids[1].clone()));
    let unknown = db
        .find_active_by_source_url("local", "https://example.com")
        .await;
    assert_eq!(unknown.unwrap(), None);
}

#[tokio::test]
async fn databases_created_before_user_overrides_are_upgraded_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mimir.db");
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = SqlitePool::connect_with(options).await.unwrap();
    let mut migrator = sqlx::migrate!("./migrations");
    migrator.migrations.to_mut().truncate(1);
    migrator.run(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO items (id, owner_id, source_url, user_tags_json, created_at, updated_at)
         VALUES ('old', 'local', 'https://example.com', '[\"kept\"]', 1, 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let db = SqliteStorage::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    let upgraded = db.get_item("local", "old").await.unwrap().unwrap().summary;
    assert_eq!(upgraded.user_tags, ["kept"]);
    assert_eq!(
        (
            upgraded.user_title,
            upgraded.user_category,
            upgraded.removed_tags
        ),
        (None, None, Vec::new())
    );
}
