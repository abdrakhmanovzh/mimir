use std::sync::Arc;

use mimir_core::EnrichmentInput;
use mimir_desktop::recall::blob_cache::BlobCache;
use mimir_desktop::recall::{ConnectionStatus, Loadable, RecallCommand, RecallState};
use mimir_protocol::{JobStage, PatchField, UpdateItemRequest};
use mimir_testkit::LiveServer;
use serde_json::Value;

use crate::common::{select, start_recall, wait_for};

fn selected_id(state: &RecallState) -> Option<&str> {
    state.selected_item().map(|item| item.id.as_str())
}

#[tokio::test]
async fn latest_query_wins_and_every_page_is_reachable() {
    let server = LiveServer::start().await;
    for index in 0..60 {
        server.create_text(&format!("filler {index}")).await;
    }
    let wanted = server.create_text("zanzibar quokka").await;
    let recall = start_recall(&server.client);

    let first_page = wait_for(&recall, |state| !state.items.is_empty()).await;
    assert_eq!(first_page.items.len(), 50);
    assert_eq!(selected_id(&first_page), Some(wanted.as_str()));
    let all = wait_for(&recall, |state| {
        recall.send(RecallCommand::LoadMore);
        state.items.len() == 61
    })
    .await;
    assert_eq!(all.next_cursor, None);

    for query in ["f", "filler", "zanzibar"] {
        recall.send(RecallCommand::SetQuery(query.to_string()));
    }
    let mut updates = recall.subscribe();
    let mut result_queries = Vec::new();
    loop {
        let state = updates.borrow_and_update().clone();
        if result_queries.last() != Some(&state.results_query) {
            result_queries.push(state.results_query.clone());
        }
        if state.results_query.as_deref() == Some("zanzibar") {
            assert_eq!(state.items.len(), 1);
            assert_eq!(selected_id(&state), Some(wanted.as_str()));
            break;
        }
        updates.changed().await.unwrap();
    }
    assert_eq!(
        result_queries,
        [Some(String::new()), Some("zanzibar".to_string())]
    );

    recall.send(RecallCommand::SetQuery("quokka zanz".to_string()));
    let unfinished = wait_for(&recall, |state| {
        state.results_query.as_deref() == Some("quokka zanz")
    })
    .await;
    assert_eq!(selected_id(&unfinished), Some(wanted.as_str()));
}

#[tokio::test]
async fn live_events_refresh_results_and_detail_without_losing_the_selection() {
    let server = LiveServer::start().await;
    let oldest = server.create_text("oldest").await;
    let middle = server.create_text("middle").await;
    let newest = server.create_text("newest").await;
    let recall = start_recall(&server.client);
    wait_for(&recall, |state| {
        state.items.len() == 3 && state.connection == ConnectionStatus::Connected
    })
    .await;

    recall.send(RecallCommand::SelectNext);
    recall.send(RecallCommand::SelectNext);
    recall.send(RecallCommand::SelectNext);
    wait_for(&recall, |state| selected_id(state) == Some(&oldest)).await;
    recall.send(RecallCommand::SelectPrevious);
    wait_for(&recall, |state| {
        selected_id(state) == Some(&middle) && state.detail.ready().is_some()
    })
    .await;

    server.create_text("arrived live").await;
    let grown = wait_for(&recall, |state| state.items.len() == 4).await;
    assert_eq!(grown.selected, Some(2));
    assert_eq!(selected_id(&grown), Some(middle.as_str()));

    let note = UpdateItemRequest {
        user_note: PatchField::Value("edited elsewhere".to_string()),
        ..UpdateItemRequest::default()
    };
    server.client.update_item(&middle, &note).await.unwrap();
    wait_for(&recall, |state| {
        state
            .detail
            .ready()
            .is_some_and(|detail| detail.summary.user_note.as_deref() == Some("edited elsewhere"))
    })
    .await;

    for id in [&middle, &oldest] {
        server.client.delete_item(id).await.unwrap();
    }
    let shrunk = wait_for(&recall, |state| {
        state.items.len() == 2
            && state
                .detail
                .ready()
                .is_some_and(|detail| detail.summary.id == newest)
    })
    .await;
    assert_eq!(shrunk.selected, Some(1));
}

#[tokio::test]
async fn selected_image_is_loaded_for_preview() {
    let server = LiveServer::start().await;
    server.create_image(200).await;
    let recall = start_recall(&server.client);
    wait_for(&recall, |state| matches!(state.preview, Loadable::Ready(_))).await;

    server.create_text("no image here").await;
    wait_for(&recall, |state| state.items.len() == 2).await;
    recall.send(RecallCommand::SelectPrevious);
    wait_for(&recall, |state| {
        state.detail.ready().is_some() && state.preview == Loadable::Empty
    })
    .await;
}

#[tokio::test]
async fn facets_and_list_thumbnails_follow_the_vault() {
    let server = LiveServer::start().await;
    let image = server.create_image(40).await;
    let preview = image.blobs[0].id.clone();
    server.set_preview(&image.summary, &preview).await;
    let note = server.create_text("plain note").await;
    let recall = start_recall(&server.client);

    let loaded = wait_for(&recall, |state| {
        state.facets.total == 2 && state.items.len() == 2 && !state.thumbnails.is_empty()
    })
    .await;
    assert_eq!(loaded.thumbnails.len(), 1);
    let shown = loaded.items.iter().find(|item| item.id == image.summary.id);
    assert!(shown.is_some_and(|item| loaded.thumbnail(item).is_some()));
    assert!(loaded.thumbnails.contains_key(&preview));

    let live = server.create_text("arrived live").await;
    wait_for(&recall, |state| {
        state.facets.total == 3 && state.items.len() == 3
    })
    .await;

    for _ in 0..5 {
        recall.send(RecallCommand::SelectNext);
    }
    wait_for(&recall, |state| state.selected == Some(2)).await;
    for _ in 0..5 {
        recall.send(RecallCommand::SelectPrevious);
    }
    wait_for(&recall, |state| state.selected == Some(0)).await;
    recall.send(RecallCommand::SelectNext);
    wait_for(&recall, |state| state.selected == Some(1)).await;

    select(&recall, &note).await;
    recall.send(RecallCommand::Delete);
    recall.send(RecallCommand::Delete);
    wait_for(&recall, |state| {
        state.facets.total == 2 && state.facets.trash == 1 && state.items.len() == 2
    })
    .await;

    recall.send(RecallCommand::Restore(note.clone()));
    wait_for(&recall, |state| {
        state.facets.total == 3 && state.facets.trash == 0 && state.items.len() == 3
    })
    .await;

    for item_id in [&note, &live] {
        server
            .record_enrichment(EnrichmentInput {
                item_id: item_id.clone(),
                plugin_id: "classifier".to_string(),
                stage: JobStage::Classify,
                detected_kind: Some("note".to_string()),
                title: None,
                summary: None,
                extracted_text: None,
                category: None,
                auto_tags: Vec::new(),
                confidence: None,
                data: Value::Null,
                error: None,
                updated_at: 1,
            })
            .await;
    }
    let tag_update = UpdateItemRequest {
        user_tags: Some(vec!["design".to_string()]),
        ..UpdateItemRequest::default()
    };
    server.client.update_item(&note, &tag_update).await.unwrap();
    wait_for(&recall, |state| {
        state.facets.tags.iter().any(|tag| tag.name == "design")
            && state
                .facets
                .kinds
                .iter()
                .any(|kind| kind.name == "note" && kind.count == 2)
    })
    .await;

    recall.send(RecallCommand::SetKind(Some("note".to_string())));
    let by_kind = wait_for(&recall, |state| {
        state.results_kind.as_deref() == Some("note") && state.items.len() == 2
    })
    .await;
    assert_eq!(by_kind.query, "");

    recall.send(RecallCommand::SetTag(Some("design".to_string())));
    let combined = wait_for(&recall, |state| {
        state.results_tag.as_deref() == Some("design") && state.items.len() == 1
    })
    .await;
    assert_eq!(combined.query, "");
    assert_eq!(selected_id(&combined), Some(note.as_str()));

    recall.send(RecallCommand::ClearFilters);
    wait_for(&recall, |state| {
        state.results_kind.is_none() && state.results_tag.is_none() && state.items.len() == 3
    })
    .await;
}

#[tokio::test]
async fn blob_cache_revalidates_with_etags_and_evicts_the_least_recently_used() {
    let server = LiveServer::start().await;
    let mut blobs = Vec::new();
    for shade in [10, 20, 30] {
        let item = server.create_image(shade).await;
        blobs.push((item.summary.id, item.blobs[0].id.clone()));
    }
    let fetch = async |cache: &BlobCache, index: usize| {
        let (item_id, blob_id) = &blobs[index];
        cache.fetch(&server.client, item_id, blob_id).await.unwrap()
    };

    let probe = BlobCache::default();
    let first = fetch(&probe, 0).await;
    assert!(first.etag.is_some());
    assert!(Arc::ptr_eq(&first, &fetch(&probe, 0).await));

    let cache = BlobCache::with_capacity(probe.total_bytes() * 2 + probe.total_bytes() / 2);
    fetch(&cache, 0).await;
    fetch(&cache, 1).await;
    fetch(&cache, 0).await;
    fetch(&cache, 2).await;
    let is_cached = |index: usize| cache.get(&blobs[index].1).is_some();
    assert_eq!(
        [is_cached(0), is_cached(1), is_cached(2)],
        [true, false, true]
    );

    cache.invalidate_item(&blobs[0].0);
    cache.invalidate_item(&blobs[2].0);
    assert_eq!(cache.total_bytes(), 0);
    assert!(!is_cached(0));
}
