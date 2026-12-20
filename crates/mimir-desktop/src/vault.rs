use mimir_client_sdk::{ClientError, ClientResult, ListItemsParams, MimirClient};
use mimir_protocol::{
    BlobSummary, CollectionKind, CollectionSummary, CreateCollectionRequest, EnrichmentRecord,
    ItemDetail, ItemSummary, PluginInfo, UpdateCollectionRequest, Visibility,
};
use serde::Serialize;

use crate::cli::{CollectionCommand, ItemCommand, TrashCommand, VaultCommand, VaultOptions};
use crate::connection::ServerConnection;
use crate::error::{DesktopError, DesktopResult};
use crate::presentation::{
    byte_size, clamp_text, domain, present, single_line, tags, title, truncate_chars,
};
use crate::profile::ProfileStore;

const MAX_CELL_CHARS: usize = 80;
const LABEL_WIDTH: usize = 16;
const INDENT: &str = "  ";
const TRASH_PAGE_SIZE: u32 = 200;

pub async fn run_vault_command(options: VaultOptions) -> DesktopResult<String> {
    let VaultOptions {
        command,
        config,
        profile,
    } = options;
    let store = ProfileStore::load(config, profile)?;
    let connection = ServerConnection::open(store.resolve(store.active())?).await?;
    let outcome = run(connection.client(), command).await;
    connection.close().await;
    outcome
}

async fn run(client: &MimirClient, command: VaultCommand) -> DesktopResult<String> {
    match command {
        VaultCommand::Collection(command) => run_collection_command(client, command).await,
        VaultCommand::Item(command) => run_item_command(client, command).await,
        VaultCommand::Trash(command) => run_trash_command(client, command).await,
        VaultCommand::Plugins => Ok(plugin_table(&client.list_plugins().await?)),
    }
}

async fn run_collection_command(
    client: &MimirClient,
    command: CollectionCommand,
) -> DesktopResult<String> {
    Ok(match command {
        CollectionCommand::List => collection_table(&client.list_collections().await?),
        CollectionCommand::Create { name, query } => {
            let kind = if query.is_some() {
                CollectionKind::Smart
            } else {
                CollectionKind::Manual
            };
            let request = CreateCollectionRequest {
                name,
                kind,
                query,
                visibility: Visibility::default(),
            };
            let created = client.create_collection(&request).await?;
            format!(
                "Created {} collection {} ({})",
                created.kind.as_str(),
                created.name,
                created.id
            )
        }
        CollectionCommand::Rename { collection, name } => {
            let collection = find_collection(client, &collection).await?;
            let request = UpdateCollectionRequest {
                name: Some(name),
                ..UpdateCollectionRequest::default()
            };
            let renamed = client.update_collection(&collection.id, &request).await?;
            format!("Renamed {} to {}", collection.name, renamed.name)
        }
        CollectionCommand::Delete(collection) => {
            let collection = find_collection(client, &collection).await?;
            client.delete_collection(&collection.id).await?;
            format!("Deleted {}; its items are still saved", collection.name)
        }
        CollectionCommand::Add {
            collection,
            item_id,
        } => {
            let collection = find_manual_collection(client, &collection).await?;
            client
                .add_item_to_collection(&collection.id, &item_id)
                .await?;
            format!("Added {item_id} to {}", collection.name)
        }
        CollectionCommand::Remove {
            collection,
            item_id,
        } => {
            let collection = find_manual_collection(client, &collection).await?;
            client
                .remove_item_from_collection(&collection.id, &item_id)
                .await?;
            format!("Removed {item_id} from {}", collection.name)
        }
    })
}

async fn find_collection(
    client: &MimirClient,
    name_or_id: &str,
) -> DesktopResult<CollectionSummary> {
    let mut collections = client.list_collections().await?;
    if let Some(index) = collections.iter().position(|found| found.id == name_or_id) {
        return Ok(collections.swap_remove(index));
    }
    let name = name_or_id.trim().to_lowercase();
    collections.retain(|found| found.name.to_lowercase() == name);
    match collections.len() {
        0 => Err(DesktopError::Rejected(format!(
            "no collection has the name or ID {name_or_id:?}; run `mimir collection list` to see them"
        ))),
        1 => Ok(collections.swap_remove(0)),
        count => {
            let ids: Vec<_> = collections.iter().map(|found| found.id.as_str()).collect();
            Err(DesktopError::Rejected(format!(
                "{count} collections are named {name_or_id:?}; use one of these IDs instead: {}",
                ids.join(", ")
            )))
        }
    }
}

async fn find_manual_collection(
    client: &MimirClient,
    name_or_id: &str,
) -> DesktopResult<CollectionSummary> {
    let collection = find_collection(client, name_or_id).await?;
    match collection.kind {
        CollectionKind::Manual => Ok(collection),
        CollectionKind::Smart => Err(DesktopError::Rejected(format!(
            "{:?} is a smart collection, so its query {:?} decides which items it contains",
            collection.name,
            collection.query.unwrap_or_default()
        ))),
    }
}

async fn run_item_command(client: &MimirClient, command: ItemCommand) -> DesktopResult<String> {
    match command {
        ItemCommand::List {
            query,
            collection,
            limit,
            json,
        } => {
            let is_filtered = query.is_some() || collection.is_some();
            let mut params = ListItemsParams::new().with_limit(limit);
            if let Some(query) = query {
                params = params.with_query(query);
            }
            if let Some(collection) = collection {
                params = params.with_collection(find_collection(client, &collection).await?.id);
            }
            let items = client.list_items(&params).await?.items;
            if json {
                to_json(&items)
            } else {
                Ok(item_table(&items, is_filtered))
            }
        }
        ItemCommand::Show { id, json } => {
            let detail = client
                .get_item(&id)
                .await
                .map_err(|err| item_error(err, &id))?;
            if json {
                to_json(&detail)
            } else {
                Ok(item_report(&detail))
            }
        }
        ItemCommand::Reprocess {
            id,
            plugin_id,
            json,
        } => {
            if let Some(plugin_id) = &plugin_id {
                ensure_enabled(client, plugin_id).await?;
            }
            let item = client
                .reprocess_item(&id, plugin_id.as_deref())
                .await
                .map_err(|err| item_error(err, &id))?;
            match (json, plugin_id) {
                (true, _) => to_json(&item),
                (false, Some(plugin_id)) => {
                    Ok(format!("Queued {id} for reprocessing by {plugin_id}"))
                }
                (false, None) => Ok(format!("Queued {id} for reprocessing")),
            }
        }
        ItemCommand::Delete(id) => {
            client
                .delete_item(&id)
                .await
                .map_err(|err| item_error(err, &id))?;
            Ok(format!(
                "Moved {id} to trash; run `mimir trash restore {id}` to undo"
            ))
        }
    }
}

async fn ensure_enabled(client: &MimirClient, plugin_id: &str) -> DesktopResult<()> {
    let plugins = client.list_plugins().await?;
    if plugins
        .iter()
        .any(|plugin| plugin.enabled && plugin.id == plugin_id)
    {
        return Ok(());
    }
    Err(DesktopError::Rejected(format!(
        "plugin {plugin_id} is not enabled on this server; run `mimir plugins` to see them"
    )))
}

fn item_error(err: ClientError, id: &str) -> DesktopError {
    if err.is_not_found() {
        DesktopError::Rejected(format!(
            "item {id} was not found; run `mimir item list` to see items"
        ))
    } else {
        err.into()
    }
}

fn to_json(value: &impl Serialize) -> DesktopResult<String> {
    Ok(serde_json::to_string_pretty(value)?)
}

async fn run_trash_command(client: &MimirClient, command: TrashCommand) -> DesktopResult<String> {
    match command {
        TrashCommand::List => Ok(trash_table(&deleted_items(client).await?)),
        TrashCommand::Restore(id) => match client.restore_item(&id).await {
            Ok(item) => Ok(format!("Restored {}", cell(&title(&item)))),
            Err(err) if err.is_not_found() => Err(not_in_trash(&id)),
            Err(err) => Err(err.into()),
        },
        TrashCommand::Purge(id) => {
            let purged = purge_item(client, &id).await?;
            let item = purged.ok_or_else(|| not_in_trash(&id))?;
            Ok(format!("Permanently deleted {}", cell(&title(&item))))
        }
    }
}

fn not_in_trash(id: &str) -> DesktopError {
    DesktopError::Rejected(format!(
        "item {id} is not in the trash; run `mimir trash list` to see what is"
    ))
}

pub(crate) async fn purge_item(
    client: &MimirClient,
    id: &str,
) -> ClientResult<Option<ItemSummary>> {
    let mut deleted = deleted_items(client).await?;
    let Some(index) = deleted.iter().position(|item| item.id == id) else {
        return Ok(None);
    };
    client.hard_delete_item(id).await?;
    Ok(Some(deleted.swap_remove(index)))
}

pub(crate) async fn deleted_items(client: &MimirClient) -> ClientResult<Vec<ItemSummary>> {
    let mut params = ListItemsParams::new()
        .with_deleted(true)
        .with_limit(TRASH_PAGE_SIZE);
    let mut items = Vec::new();
    loop {
        let page = client.list_items(&params).await?;
        items.extend(page.items);
        let Some(cursor) = page.next_cursor else {
            return Ok(items);
        };
        params = params.with_cursor(cursor);
    }
}

fn collection_table(collections: &[CollectionSummary]) -> String {
    if collections.is_empty() {
        return "No collections yet".to_string();
    }
    table(collections.iter().map(|collection| {
        [
            cell(&collection.id),
            cell(collection.kind.as_str()),
            cell(&collection.name),
            cell(collection.query.as_deref().unwrap_or_default()),
        ]
    }))
}

fn trash_table(items: &[ItemSummary]) -> String {
    if items.is_empty() {
        return "The trash is empty".to_string();
    }
    table(items.iter().map(|item| {
        let title = cell(&title(item));
        let source = [&item.source_url, &item.raw_text, &item.user_note]
            .into_iter()
            .find_map(|text| present(text.as_deref()))
            .map(cell)
            .filter(|source| *source != title)
            .unwrap_or_default();
        [cell(&item.id), cell(&item.resolved_kind), title, source]
    }))
}

fn item_table(items: &[ItemSummary], is_filtered: bool) -> String {
    if items.is_empty() {
        let empty = if is_filtered {
            "No matching items"
        } else {
            "Your vault is empty"
        };
        return empty.to_string();
    }
    table(items.iter().map(|item| {
        let labels = hashtags(tags(item).iter().map(|tag| tag.name));
        let context = if labels.is_empty() {
            domain(item).unwrap_or_default()
        } else {
            labels
        };
        [
            cell(&item.id),
            cell(&item.resolved_kind),
            cell(item.status.as_str()),
            cell(&title(item)),
            cell(&context),
        ]
    }))
}

fn item_report(detail: &ItemDetail) -> String {
    let item = &detail.summary;
    let (auto, chosen): (Vec<_>, Vec<_>) = tags(item).into_iter().partition(|tag| tag.is_auto);
    let category = present(item.user_category.as_deref()).or(item.resolved_category.as_deref());
    let mut lines = Vec::new();
    for (label, value) in [
        ("ID", Some(item.id.clone())),
        ("Status", Some(item.status.as_str().to_string())),
        ("Kind", Some(item.resolved_kind.clone())),
        ("Category", category.map(str::to_string)),
        ("Title", Some(title(item))),
        ("URL", item.source_url.clone()),
        ("Tags", Some(hashtags(chosen.iter().map(|tag| tag.name)))),
        ("Auto tags", Some(hashtags(auto.iter().map(|tag| tag.name)))),
        ("Removed tags", Some(hashtags(item.removed_tags.iter()))),
        ("Note", item.user_note.clone()),
        ("Summary", item.resolved_summary.clone()),
        ("Raw text", item.raw_text.clone()),
    ] {
        field(&mut lines, "", label, value.as_deref());
    }
    if !detail.blobs.is_empty() {
        lines.extend([String::new(), "Blobs".to_string()]);
        lines.extend(
            blob_table(&detail.blobs)
                .lines()
                .map(|row| format!("{INDENT}{row}")),
        );
    }
    if !detail.enrichments.is_empty() {
        lines.extend([String::new(), "Enrichments".to_string()]);
        for enrichment in &detail.enrichments {
            enrichment_report(&mut lines, enrichment);
        }
    }
    lines.join("\n")
}

fn blob_table(blobs: &[BlobSummary]) -> String {
    table(blobs.iter().map(|blob| {
        let dimensions = blob
            .width
            .zip(blob.height)
            .map_or_else(String::new, |(width, height)| format!("{width}x{height}"));
        let size = usize::try_from(blob.byte_size).unwrap_or(usize::MAX);
        [
            cell(&blob.id),
            cell(blob.role.as_str()),
            cell(&blob.mime_type),
            dimensions,
            byte_size(size),
            cell(blob.filename.as_deref().unwrap_or_default()),
        ]
    }))
}

fn enrichment_report(lines: &mut Vec<String>, enrichment: &EnrichmentRecord) {
    lines.push(format!(
        "{INDENT}{} ({})",
        cell(&enrichment.plugin_id),
        enrichment.stage.as_str()
    ));
    let indent = INDENT.repeat(2);
    let extracted = enrichment.extracted_text.clone().map(|mut text| {
        clamp_text(&mut text);
        text
    });
    for (label, value) in [
        ("Kind", enrichment.detected_kind.clone()),
        ("Title", enrichment.title.clone()),
        ("Category", enrichment.category.clone()),
        ("Auto tags", Some(hashtags(enrichment.auto_tags.iter()))),
        (
            "Confidence",
            enrichment.confidence.map(|value| format!("{value:.2}")),
        ),
        ("Error", enrichment.error.clone()),
        ("Extracted text", extracted),
    ] {
        field(lines, &indent, label, value.as_deref());
    }
}

fn field(lines: &mut Vec<String>, indent: &str, label: &str, value: Option<&str>) {
    let Some(value) = present(value) else {
        return;
    };
    for (index, line) in value.lines().enumerate() {
        let label = if index == 0 { label } else { "" };
        let line = printable(line);
        let row = format!("{indent}{label:<LABEL_WIDTH$}{line}");
        lines.push(row.trim_end().to_string());
    }
}

fn printable(line: &str) -> String {
    line.chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect()
}

fn hashtags(names: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let names: Vec<_> = names
        .into_iter()
        .map(|name| format!("#{}", name.as_ref()))
        .collect();
    names.join(" ")
}

fn plugin_table(plugins: &[PluginInfo]) -> String {
    if plugins.is_empty() {
        return "The server has no plugins".to_string();
    }
    table(plugins.iter().map(|plugin| {
        let state = if plugin.enabled {
            "enabled"
        } else {
            "disabled"
        };
        [
            cell(&plugin.id),
            state.to_string(),
            cell(&plugin.version),
            format!("hooks: {}", listed(&plugin.hooks)),
            format!("permissions: {}", listed(&plugin.permissions)),
        ]
    }))
}

fn listed(names: &[String]) -> String {
    if names.is_empty() {
        "none".to_string()
    } else {
        names.join(", ")
    }
}

fn cell(text: &str) -> String {
    let mut text = single_line(text);
    text.retain(|c| !c.is_control());
    truncate_chars(&mut text, MAX_CELL_CHARS);
    text
}

fn table<const COLUMNS: usize>(rows: impl Iterator<Item = [String; COLUMNS]>) -> String {
    let rows: Vec<_> = rows.collect();
    let widths: [usize; COLUMNS] = std::array::from_fn(|column| {
        rows.iter()
            .map(|row| row[column].chars().count())
            .max()
            .unwrap_or_default()
    });
    let lines: Vec<_> = rows
        .iter()
        .map(|row| {
            let cells: Vec<_> = row
                .iter()
                .zip(widths)
                .map(|(cell, width)| format!("{cell:<width$}"))
                .collect();
            cells.join("  ").trim_end().to_string()
        })
        .collect();
    lines.join("\n")
}
