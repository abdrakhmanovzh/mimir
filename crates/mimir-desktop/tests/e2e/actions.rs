use std::sync::Arc;

use image::{GenericImageView, ImageFormat};
use mimir_client_sdk::UploadFile;
use mimir_desktop::capture::edit_request;
use mimir_desktop::recall::{Loadable, RecallCommand, Tone};
use mimir_platform::ClipboardContent;
use mimir_protocol::{ItemStatus, ItemSummary, PatchField};

use crate::common::{
    FakeClipboard, LiveServer, encoded_image, select, start_recall, start_recall_with, wait_for,
    wait_for_toast,
};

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
async fn edits_send_only_what_changed_and_can_clear_the_note() {
    let server = LiveServer::start().await;
    let id = server.create_text("editable").await;
    let recall = start_recall(&server.client);
    select(&recall, &id).await;

    let edit = async |note: &str, tags: &str| {
        let item = recall.state().selected_item().unwrap().clone();
        let request = edit_request(&item, "", note, tags).unwrap();
        recall
            .update_item(id.clone(), request.clone())
            .await
            .unwrap();
        let shown = recall.state().detail.ready().unwrap().summary.clone();
        let stored = server.client.get_item(&id).await.unwrap().summary;
        assert_eq!(shown.user_note, stored.user_note);
        assert_eq!(shown.user_tags, stored.user_tags);
        (request, stored)
    };

    let (_, annotated) = edit("remember\nthis", "Rust, gpui").await;
    assert_eq!(annotated.user_note.as_deref(), Some("remember\nthis"));
    assert_eq!(annotated.user_tags, ["rust", "gpui"]);

    let (request, retagged) = edit("remember\nthis", "wayland").await;
    assert_eq!(request.user_note, PatchField::Missing);
    assert_eq!(retagged.user_note, annotated.user_note);
    assert_eq!(retagged.user_tags, ["wayland"]);

    let (request, cleared) = edit("  ", "wayland").await;
    assert_eq!(request.user_note, PatchField::Null);
    assert_eq!(request.user_tags, None);
    assert_eq!(cleared.user_note, None);
    assert_eq!(edit_request(&cleared, "", "", "wayland"), None);
}

#[tokio::test]
async fn edits_can_rename_an_item_and_remove_or_restore_automatic_tags() {
    let server = LiveServer::start().await;
    let id = server.create_text("tagged by a plugin").await;
    let plugin_tags = ["machine learning", "web"];
    let enriched = server.enrich(&id, "Plugin title", &plugin_tags).await;
    let edit = async |item: &ItemSummary, title: &str, note: &str, tags: &str| {
        let request = edit_request(item, title, note, tags).unwrap();
        let updated = server.client.update_item(&id, &request).await.unwrap();
        (request, updated)
    };

    let shown = "machine learning, web";
    assert_eq!(edit_request(&enriched, "", "", shown), None);
    let (request, annotated) = edit(&enriched, "", "note", shown).await;
    assert_eq!((request.user_tags, request.removed_tags), (None, None));

    let (request, renamed) = edit(&annotated, " Mine ", "note", "machine learning, gpui").await;
    assert_eq!(request.user_note, PatchField::Missing);
    assert_eq!(request.user_title, PatchField::Value("Mine".into()));
    assert_eq!(request.user_tags, Some(vec!["gpui".into()]));
    assert_eq!(request.removed_tags, Some(vec!["web".into()]));
    assert_eq!(renamed.resolved_title.as_deref(), Some("Mine"));
    assert_eq!(renamed.resolved_tags, ["gpui", "machine learning"]);

    let reclassified = server.enrich(&id, "Newer title", &plugin_tags).await;
    assert_eq!(reclassified.resolved_title, renamed.resolved_title);
    assert_eq!(reclassified.resolved_tags, renamed.resolved_tags);

    let retyped = "gpui, machine learning, Web";
    let (request, restored) = edit(&reclassified, "", "note", retyped).await;
    assert_eq!(request.user_title, PatchField::Null);
    assert_eq!(request.removed_tags, Some(Vec::new()));
    assert_eq!(restored.resolved_title.as_deref(), Some("Newer title"));
    assert_eq!(restored.user_tags, ["gpui", "web"]);
    assert_eq!(restored.resolved_tags, ["gpui", "web", "machine learning"]);

    let (_, removed_again) = edit(&restored, "", "note", "gpui, machine learning").await;
    assert_eq!(removed_again.resolved_tags, ["gpui", "machine learning"]);
    assert_eq!(removed_again.removed_tags, ["web"]);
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
        move |state: &mimir_desktop::recall::RecallState| state.pending_delete.as_ref() == Some(&id)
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
