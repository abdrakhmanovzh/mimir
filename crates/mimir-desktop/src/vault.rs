use mimir_client_sdk::{ClientResult, ListItemsParams, MimirClient};
use mimir_protocol::{
    CollectionKind, CollectionSummary, CreateCollectionRequest, ItemSummary, PluginInfo,
    UpdateCollectionRequest, Visibility,
};

use crate::cli::{CollectionCommand, TrashCommand, VaultCommand, VaultOptions};
use crate::connection::ServerConnection;
use crate::error::{DesktopError, DesktopResult};
use crate::presentation::{present, single_line, title, truncate_chars};
use crate::profile::ProfileStore;

const MAX_CELL_CHARS: usize = 80;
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
