use std::fs;
use std::sync::Arc;

use image::{GenericImageView, ImageFormat};
use mimir_cli::edit::{Details, add_tags, preview_tags, remove_tag};
use mimir_client_sdk::{ClientConfig, MimirClient, UploadFile};
use mimir_desktop::files::{attached, opened_path};
use mimir_desktop::recall::{Loadable, RecallCommand, RecallState, Tone};
use mimir_platform::ClipboardContent;
use mimir_protocol::{
    BlobSummary, ItemStatus, ItemSummary, PatchField, UpdateItemRequest, UpdatePluginRequest,
};
use mimir_testkit::{LiveServer, encoded_image};
use serde_json::{Map, Value, json};

use crate::common::{
    FakeClipboard, select, start_recall, start_recall_with, wait_for, wait_for_toast,
};

const GARDENER: &str = "taxonomy-gardener";

#[tokio::test]
async fn copy_writes_text_or_a_png_image_to_the_clipboard() {
    let server = LiveServer::start().await;
    let text = server.create_text("  indented snippet\n").await;
    let png = server.create_image(120).await.summary.id;
    let webp = encoded_image(60, ImageFormat::WebP);
    let webp = server.upload(UploadFile::new("image/webp", webp)).await;
    let broken = UploadFile::new("image/png", b"not an image".as_slice());
    let broken = server.upload(broken).await;
    let clipboard = Arc::new(FakeClipboard::default());
    let recall = start_recall_with(&server.client, Arc::clone(&clipboard));

    select(&recall, &text).await;
    recall.send(RecallCommand::Copy);
    wait_for_toast(&recall, "Copied text").await;
    assert_eq!(
        clipboard.content(),
        Some(ClipboardContent::Text("  indented snippet\n".into()))
    );

    select(&recall, &png).await;
    recall.send(RecallCommand::Copy);
    wait_for_toast(&recall, "Copied image").await;
    let original = encoded_image(120, ImageFormat::Png);
    assert_eq!(
        clipboard.content(),
        Some(ClipboardContent::ImagePng(original.into()))
    );

    recall.send(RecallCommand::OpenUrl);
    let refused = wait_for_toast(&recall, "no link").await;
    assert_eq!(refused.toast.unwrap().tone, Tone::Warning);

    select(&recall, &webp.summary.id).await;
    recall.send(RecallCommand::Copy);
    wait_for_toast(&recall, "Copied image").await;
    let Some(ClipboardContent::ImagePng(converted)) = clipboard.content() else {
        panic!("expected an image, got {:?}", clipboard.content());
    };
    let converted = image::load_from_memory_with_format(&converted, ImageFormat::Png).unwrap();
    assert_eq!(converted.get_pixel(0, 0).0, [60, 0, 0, 255]);

    select(&recall, &broken.summary.id).await;
    recall.send(RecallCommand::Copy);
    let failed = wait_for_toast(&recall, "cannot be copied").await;
    assert_eq!(failed.toast.unwrap().tone, Tone::Error);
}

#[tokio::test]
async fn detail_edits_send_only_what_changed_and_clearing_restores_the_plugin_title() {
    let server = LiveServer::start().await;
    let id = server.create_text("editable").await;
    let enriched = server.enrich(&id, "Plugin title", &[]).await;
    let recall = start_recall(&server.client);
    select(&recall, &id).await;

    let edit = async |title: &str, note: &str| {
        let item = recall.state().selected_item().unwrap().clone();
        let edited = Details {
            title: title.to_string(),
            note: note.to_string(),
        };
        let request = Details::from(&item).changes_to(&edited).unwrap();
        recall
            .update_item(id.clone(), request.clone())
            .await
            .unwrap();
        let shown = recall.state().detail.ready().unwrap().summary.clone();
        let stored = server.client.get_item(&id).await.unwrap().summary;
        assert_eq!(shown.user_title, stored.user_title);
        assert_eq!(shown.user_note, stored.user_note);
        (request, stored)
    };

    let unchanged = Details::from(&enriched);
    assert_eq!(unchanged.changes_to(&unchanged), None);

    let (request, annotated) = edit("", "remember\nthis").await;
    assert_eq!(request.user_title, PatchField::Missing);
    assert_eq!(annotated.user_note.as_deref(), Some("remember\nthis"));

    let (request, renamed) = edit(" Mine ", "remember\nthis").await;
    assert_eq!(request.user_note, PatchField::Missing);
    assert_eq!(renamed.resolved_title.as_deref(), Some("Mine"));
    assert_eq!(renamed.user_note, annotated.user_note);

    let (request, cleared) = edit("", "  ").await;
    assert_eq!(request.user_title, PatchField::Null);
    assert_eq!(request.user_note, PatchField::Null);
    assert_eq!(cleared.resolved_title.as_deref(), Some("Plugin title"));
    assert_eq!(cleared.user_note, None);
}

#[tokio::test]
async fn automatic_tags_can_be_accepted_suppressed_and_added_back() {
    let server = LiveServer::start().await;
    let id = server.create_text("tagged by a plugin").await;
    let plugin_tags = ["machine learning", "web"];
    server.enrich(&id, "Plugin title", &plugin_tags).await;
    let recall = start_recall(&server.client);
    select(&recall, &id).await;

    let item = || recall.state().selected_item().unwrap().clone();
    let apply = async |request: Option<UpdateItemRequest>| {
        let request = request.unwrap();
        let mut expected = item();
        preview_tags(&mut expected, &request);
        recall.update_item(id.clone(), request).await.unwrap();
        let updated = item();
        let names = |item: &ItemSummary| -> Vec<(String, bool)> {
            let tags = item.resolved_tags.iter().cloned();
            tags.map(|tag| (tag.clone(), !item.user_tags.contains(&tag)))
                .collect()
        };
        (names(&expected), names(&updated))
    };
    let tag = |name: &str, is_auto: bool| (name.to_string(), is_auto);
    let names = |tags: &[&str]| -> Vec<String> { tags.iter().map(|t| (*t).to_string()).collect() };

    let (expected, accepted) = apply(add_tags(&item(), &names(&["web"]))).await;
    assert_eq!(accepted, expected);
    assert_eq!(accepted, [tag("web", false), tag("machine learning", true)]);
    assert_eq!(add_tags(&item(), &names(&["web"])), None);

    let (expected, suppressed) = apply(remove_tag(&item(), "machine learning")).await;
    assert_eq!(suppressed, expected);
    assert_eq!(suppressed, [tag("web", false)]);
    assert_eq!(item().removed_tags, ["machine learning"]);
    assert_eq!(remove_tag(&item(), "machine learning"), None);

    let (expected, removed) = apply(remove_tag(&item(), "web")).await;
    assert_eq!(removed, expected);
    assert_eq!(removed, []);

    let reclassified = server.enrich(&id, "Newer title", &plugin_tags).await;
    assert_eq!(reclassified.resolved_tags, [""; 0]);

    let (expected, restored) = apply(add_tags(&item(), &names(&["gpui", "web"]))).await;
    assert_eq!(restored, expected);
    assert_eq!(restored, [tag("gpui", false), tag("web", false)]);
    assert_eq!(item().removed_tags, ["machine learning"]);
}

#[tokio::test]
async fn edits_sent_together_are_applied_in_order() {
    let server = LiveServer::start().await;
    let id = server.create_text("busy").await;
    let recall = start_recall(&server.client);
    select(&recall, &id).await;

    let notes: Vec<String> = (0..20).map(|index| format!("note {index}")).collect();
    let saves = notes.iter().map(|note| {
        let request = UpdateItemRequest {
            user_note: PatchField::Value(note.clone()),
            ..UpdateItemRequest::default()
        };
        recall.update_item(id.clone(), request)
    });
    for saved in saves.collect::<Vec<_>>() {
        saved.await.unwrap();
    }
    let stored = server.client.get_item(&id).await.unwrap().summary;
    assert_eq!(stored.user_note.as_ref(), notes.last());
}

#[tokio::test]
async fn attached_files_are_listed_and_saved_to_disk() {
    let server = LiveServer::start().await;
    let image = server.create_image(10).await;
    assert_eq!(attached(&image), Vec::<&BlobSummary>::new());

    let upload = UploadFile::new("text/plain", b"hello".as_slice()).with_filename("../notes.txt");
    let detail = server.upload(upload).await;
    let files = attached(&detail);
    let [blob] = files[..] else {
        panic!("expected one file, got {files:?}");
    };

    let recall = start_recall(&server.client);
    let dir = tempfile::tempdir().unwrap();
    let path = opened_path(dir.path(), blob);
    assert!(path.starts_with(dir.path()));
    assert_eq!(path.parent().unwrap().parent(), Some(dir.path()));
    let save = |blob_id: &str| {
        recall.save_blob(detail.summary.id.clone(), blob_id.to_string(), path.clone())
    };
    save(&blob.id).await.unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"hello");
    assert!(save("missing").await.is_err());
}

#[tokio::test]
async fn trash_restores_items_and_purges_only_after_a_second_press() {
    let server = LiveServer::start().await;
    let kept = server.create_text("kept").await;
    let purged = server.create_text("purged").await;
    let restored = server.create_text("restored").await;
    for id in [&purged, &restored] {
        server.client.delete_item(id).await.unwrap();
    }
    let recall = start_recall(&server.client);
    let holds = |ids: &[&String]| {
        let ids: Vec<String> = ids.iter().copied().cloned().collect();
        move |state: &RecallState| {
            let items = state.trash.items.ready();
            items.is_some_and(|items| {
                items.len() == ids.len() && items.iter().all(|item| ids.contains(&item.id))
            })
        }
    };

    recall.send(RecallCommand::LoadTrash);
    wait_for(&recall, holds(&[&purged, &restored])).await;

    recall.send(RecallCommand::Restore(restored.clone()));
    wait_for_toast(&recall, "Item restored").await;
    wait_for(&recall, holds(&[&purged])).await;
    wait_for(&recall, |state| {
        state.items.iter().any(|item| item.id == restored)
    })
    .await;

    let is_armed = |state: &RecallState| state.trash.pending_purge.is_some();
    recall.send(RecallCommand::Purge(purged.clone()));
    wait_for(&recall, is_armed).await;
    recall.send(RecallCommand::CancelDelete);
    wait_for(&recall, |state| !is_armed(state)).await;
    server.client.get_item(&purged).await.unwrap_err();
    assert!(holds(&[&purged])(&recall.state()));

    recall.send(RecallCommand::Purge(purged.clone()));
    recall.send(RecallCommand::Purge(purged.clone()));
    wait_for_toast(&recall, "deleted forever").await;
    wait_for(&recall, holds(&[])).await;
    let gone = server.client.restore_item(&purged).await.unwrap_err();
    assert!(gone.is_not_found());

    server.client.delete_item(&kept).await.unwrap();
    wait_for(&recall, holds(&[&kept])).await;
    server.client.restore_item(&kept).await.unwrap();
    wait_for(&recall, holds(&[])).await;

    for id in [&kept, &restored] {
        server.client.delete_item(id).await.unwrap();
    }
    wait_for(&recall, holds(&[&kept, &restored])).await;
    let is_emptying = |state: &RecallState| state.trash.pending_empty;
    recall.send(RecallCommand::Purge(kept.clone()));
    wait_for(&recall, is_armed).await;
    recall.send(RecallCommand::EmptyTrash);
    let emptying = wait_for(&recall, is_emptying).await;
    assert_eq!(emptying.trash.pending_purge, None);
    recall.send(RecallCommand::CancelDelete);
    wait_for(&recall, |state| !is_emptying(state)).await;
    assert!(holds(&[&kept, &restored])(&recall.state()));
    server.client.get_item(&kept).await.unwrap_err();

    recall.send(RecallCommand::EmptyTrash);
    recall.send(RecallCommand::EmptyTrash);
    wait_for_toast(&recall, "Emptied trash (2 item(s))").await;
    let emptied = wait_for(&recall, holds(&[])).await;
    assert!(!emptied.trash.pending_empty);
    for id in [&kept, &restored] {
        let gone = server.client.restore_item(id).await.unwrap_err();
        assert!(gone.is_not_found());
    }
    assert_eq!(server.client.facets().await.unwrap().trash, 0);
}

#[tokio::test]
async fn plugin_updates_apply_live_and_replace_the_listed_plugin() {
    let server = LiveServer::start().await;
    let recall = start_recall(&server.client);
    recall.send(RecallCommand::LoadPlugins);
    wait_for(&recall, |state| state.plugins.ready().is_some()).await;
    let listed = |state: &RecallState| {
        state
            .plugins
            .ready()
            .and_then(|plugins| plugins.iter().find(|plugin| plugin.id == GARDENER))
            .cloned()
    };
    assert!(!listed(&recall.state()).unwrap().enabled);

    let config: Map<String, Value> = [
        ("model".to_string(), json!("thinker")),
        ("api_key".to_string(), json!("sk-live")),
    ]
    .into_iter()
    .collect();
    let enable = UpdatePluginRequest {
        enabled: Some(true),
        config: Some(config),
    };
    let enabled = recall
        .update_plugin(GARDENER.to_string(), enable)
        .await
        .unwrap();
    assert_eq!(
        (
            enabled.enabled,
            enabled.config["model"].clone(),
            enabled.configured_secrets.clone()
        ),
        (true, json!("thinker"), vec!["api_key".to_string()])
    );
    assert!(!format!("{enabled:?}").contains("sk-live"));
    wait_for(&recall, |state| listed(state).as_ref() == Some(&enabled)).await;
    let health = server.client.health().await.unwrap();
    assert!(health.plugins.contains(&GARDENER.to_string()));

    let disable = UpdatePluginRequest {
        enabled: Some(false),
        config: None,
    };
    let disabled = recall
        .update_plugin(GARDENER.to_string(), disable.clone())
        .await
        .unwrap();
    assert_eq!(
        (
            disabled.enabled,
            disabled.config["model"].clone(),
            disabled.configured_secrets.clone()
        ),
        (false, json!("thinker"), vec!["api_key".to_string()])
    );
    let fetched = recall.fetch_plugins().await.unwrap();
    assert_eq!(
        fetched.iter().find(|plugin| plugin.id == GARDENER),
        Some(&disabled)
    );
    assert_eq!(listed(&recall.state()), Some(disabled));

    let missing = recall
        .update_plugin("ghost".to_string(), disable.clone())
        .await
        .unwrap_err();
    assert!(missing.to_string().contains("not installed"), "{missing}");
    let auth = recall
        .update_plugin("auth-none".to_string(), disable)
        .await
        .unwrap_err();
    assert!(auth.to_string().contains("auth plugin"), "{auth}");
}

#[tokio::test]
async fn plugins_load_from_the_server_and_reload_in_place() {
    let server = LiveServer::start_with_token("s3cret").await;
    let intruder = ClientConfig::new(&server.url).with_bearer("wrong");
    let rejected = start_recall(&MimirClient::new(intruder).unwrap());
    rejected.send(RecallCommand::LoadPlugins);
    wait_for(
        &rejected,
        |state| matches!(&state.plugins, Loadable::Failed(error) if !error.is_empty()),
    )
    .await;

    let recall = start_recall(&server.client);
    assert_eq!(recall.state().plugins, Loadable::Empty);
    recall.send(RecallCommand::LoadPlugins);
    let loaded = wait_for(&recall, |state| state.plugins.ready().is_some()).await;
    let first = Arc::clone(loaded.plugins.ready().unwrap());
    assert_eq!(*first, server.client.list_plugins().await.unwrap());
    assert!(
        first
            .iter()
            .any(|plugin| plugin.id == "auth-token" && plugin.enabled)
    );

    recall.send(RecallCommand::LoadPlugins);
    let reloaded = wait_for(&recall, |state| {
        state
            .plugins
            .ready()
            .is_some_and(|plugins| !Arc::ptr_eq(plugins, &first))
    })
    .await;
    assert_eq!(
        reloaded.plugins.ready().unwrap().as_slice(),
        first.as_slice()
    );
}

#[tokio::test]
async fn reprocess_queues_the_selected_item() {
    let server = LiveServer::start().await;
    let id = server.create_text("again").await;
    let recall = start_recall(&server.client);
    select(&recall, &id).await;
    let before = recall.state().selected_item().unwrap().updated_at;

    recall.send(RecallCommand::Reprocess);
    wait_for_toast(&recall, "Reprocessing queued").await;
    wait_for(&recall, |state| {
        state
            .selected_item()
            .is_some_and(|item| item.updated_at > before && item.status == ItemStatus::Ready)
    })
    .await;
}

#[tokio::test]
async fn delete_needs_a_second_press_on_the_same_item() {
    let server = LiveServer::start().await;
    let older = server.create_text("older").await;
    let newer = server.create_text("newer").await;
    let recall = start_recall(&server.client);
    select(&recall, &newer).await;
    let armed = |id: &str| {
        let id = id.to_string();
        move |state: &RecallState| state.pending_delete.as_ref() == Some(&id)
    };

    recall.send(RecallCommand::Delete);
    wait_for(&recall, armed(&newer)).await;
    recall.send(RecallCommand::CancelDelete);
    wait_for(&recall, |state| state.pending_delete.is_none()).await;

    recall.send(RecallCommand::Delete);
    recall.send(RecallCommand::SelectNext);
    recall.send(RecallCommand::Delete);
    wait_for(&recall, armed(&older)).await;
    assert_eq!(recall.state().items.len(), 2);

    recall.send(RecallCommand::Delete);
    let deleted = wait_for_toast(&recall, "Item deleted").await;
    assert_eq!(deleted.pending_delete, None);
    assert_eq!(deleted.selected_item().unwrap().id, newer);
    let remaining = server.client.list_items(&<_>::default()).await.unwrap();
    assert_eq!(remaining.items.len(), 1);

    recall.send(RecallCommand::Delete);
    recall.send(RecallCommand::Delete);
    let emptied = wait_for(&recall, |state| state.items.is_empty()).await;
    assert_eq!(emptied.detail, Loadable::Empty);
}
