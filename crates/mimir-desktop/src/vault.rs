use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use mimir_client_sdk::{BlobResponse, ClientError, ClientResult, ListItemsParams, MimirClient};
use mimir_protocol::{
    BlobRole, BlobSummary, BulkReprocessRequest, CollectionKind, CollectionSummary,
    CreateCollectionRequest, CreateItemRequest, EnrichmentRecord, FacetCount, ItemDetail,
    ItemSummary, PluginConfigFieldType, PluginInfo, UpdateCollectionRequest, UpdateItemRequest,
    UpdatePluginRequest, VaultFacets, Visibility,
};
use serde::Serialize;
use serde_json::{Map, Number, Value, json};

use crate::capture::{CaptureDraft, non_blank, single_url};
use crate::cli::{
    CollectionCommand, ItemCommand, ItemDraft, ItemEdit, ItemText, PluginsCommand, TrashCommand,
    VaultCommand, VaultOptions,
};
use crate::connection::ServerConnection;
use crate::edit::retag;
use crate::error::{DesktopError, DesktopResult};
use crate::presentation::{
    byte_size, clamp_text, domain, present, single_line, tags, title, truncate_chars,
};
use crate::profile::ProfileStore;

const MAX_CELL_CHARS: usize = 80;
const LABEL_WIDTH: usize = 16;
const INDENT: &str = "  ";
const TRASH_PAGE_SIZE: u32 = 200;

pub async fn run_vault_command(
    options: VaultOptions,
    input: &mut impl BufRead,
) -> DesktopResult<String> {
    let VaultOptions {
        command,
        config,
        profile,
        json,
    } = options;
    let store = ProfileStore::load(config, profile)?;
    let connection = ServerConnection::open(store.resolve(store.active())?).await?;
    let outcome = run(connection.client(), command, json, input).await;
    connection.close().await;
    outcome
}

async fn run(
    client: &MimirClient,
    command: VaultCommand,
    json: bool,
    input: &mut impl BufRead,
) -> DesktopResult<String> {
    match command {
        VaultCommand::Collection(command) => run_collection_command(client, command, json).await,
        VaultCommand::Item(command) => run_item_command(client, command, json, input).await,
        VaultCommand::Trash(command) => run_trash_command(client, command, json).await,
        VaultCommand::Plugins(command) => run_plugins_command(client, command, json).await,
        VaultCommand::Facets => report(json, &client.facets().await?, facets_report),
    }
}

fn report<T: Serialize>(
    json: bool,
    value: &T,
    human: impl FnOnce(&T) -> String,
) -> DesktopResult<String> {
    if json {
        to_json(value)
    } else {
        Ok(human(value))
    }
}

async fn run_collection_command(
    client: &MimirClient,
    command: CollectionCommand,
    json: bool,
) -> DesktopResult<String> {
    match command {
        CollectionCommand::List => report(json, &client.list_collections().await?, |collections| {
            collection_table(collections)
        }),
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
            report(json, &created, |created| {
                format!(
                    "Created {} collection {} ({})",
                    created.kind.as_str(),
                    created.name,
                    created.id
                )
            })
        }
        CollectionCommand::Rename { collection, name } => {
            let collection = find_collection(client, &collection).await?;
            let request = UpdateCollectionRequest {
                name: Some(name),
                ..UpdateCollectionRequest::default()
            };
            let renamed = client.update_collection(&collection.id, &request).await?;
            report(json, &renamed, |renamed| {
                format!("Renamed {} to {}", collection.name, renamed.name)
            })
        }
        CollectionCommand::Delete(collection) => {
            let collection = find_collection(client, &collection).await?;
            client.delete_collection(&collection.id).await?;
            Ok(format!(
                "Deleted {}; its items are still saved",
                collection.name
            ))
        }
        CollectionCommand::Add {
            collection,
            item_id,
        } => {
            let collection = find_manual_collection(client, &collection).await?;
            client
                .add_item_to_collection(&collection.id, &item_id)
                .await?;
            Ok(format!("Added {item_id} to {}", collection.name))
        }
        CollectionCommand::Remove {
            collection,
            item_id,
        } => {
            let collection = find_manual_collection(client, &collection).await?;
            client
                .remove_item_from_collection(&collection.id, &item_id)
                .await?;
            Ok(format!("Removed {item_id} from {}", collection.name))
        }
    }
}

pub(crate) async fn find_collection(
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

pub(crate) async fn find_manual_collection(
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

async fn run_item_command(
    client: &MimirClient,
    command: ItemCommand,
    json: bool,
    input: &mut impl BufRead,
) -> DesktopResult<String> {
    match command {
        ItemCommand::List {
            query,
            collection,
            limit,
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
            report(json, &items, |items| item_table(items, is_filtered))
        }
        ItemCommand::Show(id) => {
            let detail = client
                .get_item(&id)
                .await
                .map_err(|err| item_error(err, &id))?;
            report(json, &detail, item_report)
        }
        ItemCommand::Add(draft) => {
            let detail = add_item(client, draft, input).await?;
            report(json, &detail, |detail| {
                format!(
                    "Saved {} ({})",
                    detail.summary.id,
                    cell(&title(&detail.summary))
                )
            })
        }
        ItemCommand::Edit { id, edit } => {
            let item = edit_item(client, &id, edit)
                .await
                .map_err(|err| item_error(err, &id))?;
            report(json, &item, |item| format!("Updated {}", item.id))
        }
        ItemCommand::Blob { id, blob_id, out } => {
            download_blob(client, &id, blob_id.as_deref(), out).await
        }
        ItemCommand::Reprocess { id, plugin_id } => {
            if let Some(plugin_id) = &plugin_id {
                ensure_enabled(client, plugin_id).await?;
            }
            let item = client
                .reprocess_item(&id, plugin_id.as_deref())
                .await
                .map_err(|err| item_error(err, &id))?;
            report(json, &item, |_| match plugin_id {
                Some(plugin_id) => format!("Queued {id} for reprocessing by {plugin_id}"),
                None => format!("Queued {id} for reprocessing"),
            })
        }
        ItemCommand::ReprocessMany {
            query,
            collection,
            limit,
            plugin_id,
        } => {
            if let Some(plugin_id) = &plugin_id {
                ensure_enabled(client, plugin_id).await?;
            }
            let collection_id = match collection {
                Some(collection) => Some(find_collection(client, &collection).await?.id),
                None => None,
            };
            let request = BulkReprocessRequest {
                q: query,
                collection_id,
                plugin_id,
                limit,
            };
            let queued = client.bulk_reprocess_items(&request).await?;
            report(json, &queued, |queued| {
                format!(
                    "Queued {} item(s) for reprocessing",
                    queued.queued_ids.len()
                )
            })
        }
        ItemCommand::Delete { id, hard } => delete_item(client, &id, hard, json).await,
    }
}

async fn delete_item(
    client: &MimirClient,
    id: &str,
    hard: bool,
    json: bool,
) -> DesktopResult<String> {
    let deleted = if hard {
        client.hard_delete_item(id).await
    } else {
        client.delete_item(id).await
    };
    deleted.map_err(|err| item_error(err, id))?;
    let deleted = json!({ "item_id": id, "deleted": true, "hard": hard });
    report(json, &deleted, |_| {
        if hard {
            format!("Permanently deleted {id}")
        } else {
            format!("Moved {id} to trash; run `mimir trash restore {id}` to undo")
        }
    })
}

async fn add_item(
    client: &MimirClient,
    draft: ItemDraft,
    input: &mut impl BufRead,
) -> DesktopResult<ItemDetail> {
    let ItemDraft {
        mut url,
        text,
        files,
        note,
        tags,
    } = draft;
    let text = match text {
        Some(ItemText::Given(text)) => Some(text),
        Some(ItemText::Stdin) => {
            let mut text = String::new();
            input
                .read_to_string(&mut text)
                .map_err(DesktopError::Input)?;
            match single_url(&text) {
                Some(found) if url.is_none() => {
                    url = Some(found.to_string());
                    None
                }
                _ => Some(text),
            }
        }
        None => None,
    };
    let request = CreateItemRequest {
        source_url: url,
        raw_text: text.as_deref().and_then(non_blank).and(text),
        user_note: note.as_deref().and_then(non_blank),
        user_tags: tags,
        ..CreateItemRequest::default()
    };
    if files.is_empty() {
        if request.source_url.is_none() && request.raw_text.is_none() {
            return Err(DesktopError::Rejected(
                "there is nothing to save; the text is empty".to_string(),
            ));
        }
        return Ok(client.create_item(&request).await?);
    }
    let CaptureDraft::Files { files, .. } = CaptureDraft::from_paths(&files)? else {
        return Err(DesktopError::Capture("no files were given".to_string()));
    };
    Ok(client.create_item_with_files(&request, files).await?)
}

pub(crate) async fn edit_item(
    client: &MimirClient,
    id: &str,
    edit: ItemEdit,
) -> ClientResult<ItemSummary> {
    let ItemEdit {
        title,
        note,
        add_tags,
        remove_tags,
    } = edit;
    let current = if add_tags.is_empty() && remove_tags.is_empty() {
        None
    } else {
        Some(client.get_item(id).await?.summary)
    };
    let mut request = current
        .as_ref()
        .and_then(|item| retag(item, &add_tags, &remove_tags))
        .unwrap_or_default();
    request.user_title = title;
    request.user_note = note;
    match current {
        Some(item) if request == UpdateItemRequest::default() => Ok(item),
        _ => client.update_item(id, &request).await,
    }
}

async fn download_blob(
    client: &MimirClient,
    item_id: &str,
    blob_id: Option<&str>,
    out: Option<PathBuf>,
) -> DesktopResult<String> {
    let detail = client
        .get_item(item_id)
        .await
        .map_err(|err| item_error(err, item_id))?;
    let blob = pick_blob(&detail.blobs, blob_id).ok_or_else(|| {
        DesktopError::Rejected(match blob_id {
            Some(blob_id) => format!(
                "item {item_id} has no blob {blob_id}; run `mimir item show {item_id}` to see its blobs"
            ),
            None => format!("item {item_id} has no files to download"),
        })
    })?;
    let BlobResponse::Found(download) = client.get_blob(&blob.id, None).await? else {
        return Err(DesktopError::Rejected(format!(
            "the server did not send blob {}",
            blob.id
        )));
    };
    let name = blob_filename(blob);
    let path = match out {
        Some(out) if out.is_dir() => out.join(name),
        Some(out) => out,
        None => PathBuf::from(name),
    };
    fs::write(&path, &download.bytes).map_err(|source| DesktopError::WriteFile {
        path: path.clone(),
        source,
    })?;
    Ok(format!(
        "Saved {} ({})",
        path.display(),
        byte_size(download.bytes.len())
    ))
}

pub(crate) fn pick_blob<'a>(
    blobs: &'a [BlobSummary],
    blob_id: Option<&str>,
) -> Option<&'a BlobSummary> {
    if let Some(blob_id) = blob_id {
        return blobs.iter().find(|blob| blob.id == blob_id);
    }
    let with_role = |role| blobs.iter().find(|blob| blob.role == role);
    with_role(BlobRole::Original)
        .or_else(|| with_role(BlobRole::Preview))
        .or_else(|| blobs.first())
}

pub(crate) fn blob_filename(blob: &BlobSummary) -> String {
    let name: String = blob
        .filename
        .as_deref()
        .and_then(|name| Path::new(name).file_name())
        .map_or_else(String::new, |name| {
            name.to_string_lossy()
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                        c
                    } else {
                        '_'
                    }
                })
                .collect()
        });
    let name = name.trim();
    if name.is_empty() || name.chars().all(|c| c == '.') {
        blob.id.clone()
    } else {
        name.to_string()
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

pub(crate) fn to_json(value: &impl Serialize) -> DesktopResult<String> {
    Ok(serde_json::to_string_pretty(value)?)
}

async fn run_trash_command(
    client: &MimirClient,
    command: TrashCommand,
    json: bool,
) -> DesktopResult<String> {
    match command {
        TrashCommand::List => report(json, &deleted_items(client).await?, |items| {
            trash_table(items)
        }),
        TrashCommand::Restore(id) => match client.restore_item(&id).await {
            Ok(item) => report(json, &item, |item| {
                format!("Restored {}", cell(&title(item)))
            }),
            Err(err) if err.is_not_found() => Err(not_in_trash(&id)),
            Err(err) => Err(err.into()),
        },
        TrashCommand::Purge(id) => {
            let purged = purge_item(client, &id).await?;
            let item = purged.ok_or_else(|| not_in_trash(&id))?;
            report(json, &item, |item| {
                format!("Permanently deleted {}", cell(&title(item)))
            })
        }
        TrashCommand::Empty => report(json, &client.empty_trash().await?, |emptied| match emptied
            .purged
        {
            0 => "The trash is already empty".to_string(),
            purged => format!("Permanently deleted {purged} item(s)"),
        }),
    }
}

async fn run_plugins_command(
    client: &MimirClient,
    command: PluginsCommand,
    json: bool,
) -> DesktopResult<String> {
    let (id, request) = match command {
        PluginsCommand::List => {
            return report(json, &client.list_plugins().await?, |plugins| {
                plugin_table(plugins)
            });
        }
        PluginsCommand::Run { id, action, input } => {
            let response = client.run_plugin_action(&id, &action, &input).await?;
            return if json {
                to_json(&response)
            } else {
                to_json(&response.result)
            };
        }
        PluginsCommand::Enable(id) => (id, toggle(true)),
        PluginsCommand::Disable(id) => (id, toggle(false)),
        PluginsCommand::Set { id, values, unset } => {
            let plugins = client.list_plugins().await?;
            let plugin = plugins
                .iter()
                .find(|plugin| plugin.id == id)
                .ok_or_else(|| unknown_plugin(&id))?;
            let config = plugin_config(plugin, &values, &unset).map_err(DesktopError::Rejected)?;
            let request = UpdatePluginRequest {
                enabled: None,
                config: Some(config),
            };
            (id, request)
        }
    };
    let updated = client.update_plugin(&id, &request).await.map_err(|err| {
        if err.is_not_found() {
            unknown_plugin(&id)
        } else {
            err.into()
        }
    })?;
    report(json, &updated, |plugin| match request.enabled {
        Some(true) => format!("Enabled {}", plugin.id),
        Some(false) => format!("Disabled {}", plugin.id),
        None => format!("Saved the settings of {}", plugin.id),
    })
}

const fn toggle(enabled: bool) -> UpdatePluginRequest {
    UpdatePluginRequest {
        enabled: Some(enabled),
        config: None,
    }
}

fn unknown_plugin(id: &str) -> DesktopError {
    DesktopError::Rejected(format!(
        "plugin {id} is not installed on this server; run `mimir plugins` to see them"
    ))
}

fn plugin_config(
    plugin: &PluginInfo,
    values: &[(String, String)],
    unset: &[String],
) -> Result<Map<String, Value>, String> {
    let field = |key: &str| {
        plugin.config_schema.get(key).ok_or_else(|| {
            let keys: Vec<_> = plugin.config_schema.keys().map(String::as_str).collect();
            if keys.is_empty() {
                format!("plugin {} has no settings", plugin.id)
            } else {
                format!(
                    "plugin {} has no setting {key:?}; it has {}",
                    plugin.id,
                    keys.join(", ")
                )
            }
        })
    };
    let mut config = Map::new();
    for (key, raw) in values {
        let value = config_value(field(key)?.field_type, raw)
            .map_err(|expected| format!("{key} needs {expected}, not {raw:?}"))?;
        config.insert(key.clone(), value);
    }
    for key in unset {
        field(key)?;
        config.insert(key.clone(), Value::Null);
    }
    Ok(config)
}

pub(crate) fn config_value(
    field_type: PluginConfigFieldType,
    raw: &str,
) -> Result<Value, &'static str> {
    match field_type {
        PluginConfigFieldType::String => Ok(Value::String(raw.to_string())),
        PluginConfigFieldType::Boolean => match raw.trim() {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err("true or false"),
        },
        PluginConfigFieldType::Number => {
            let raw = raw.trim();
            raw.parse::<i64>()
                .map(Number::from)
                .ok()
                .or_else(|| raw.parse::<f64>().ok().and_then(Number::from_f64))
                .map(Value::Number)
                .ok_or("a number, e.g. 0.8")
        }
        PluginConfigFieldType::StringArray => Ok(Value::Array(
            raw.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(|item| Value::String(item.to_string()))
                .collect(),
        )),
        PluginConfigFieldType::Object => match serde_json::from_str(raw) {
            Ok(Value::Object(object)) => Ok(Value::Object(object)),
            _ => Err("a JSON object, e.g. {\"rust\":\"Rust code\"}"),
        },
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

fn facets_report(facets: &VaultFacets) -> String {
    let mut lines = vec![
        format!("Total  {}", facets.total),
        format!("Trash  {}", facets.trash),
    ];
    for (label, counts, prefix) in [("Types", &facets.kinds, ""), ("Tags", &facets.tags, "#")] {
        if counts.is_empty() {
            continue;
        }
        lines.extend([String::new(), label.to_string()]);
        let rows = facet_table(counts, prefix);
        lines.extend(rows.lines().map(|row| format!("{INDENT}{row}")));
    }
    lines.join("\n")
}

fn facet_table(counts: &[FacetCount], prefix: &str) -> String {
    table(counts.iter().map(|facet| {
        [
            cell(&format!("{prefix}{}", facet.name)),
            facet.count.to_string(),
        ]
    }))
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plugin_settings_are_parsed_by_their_schema_type() {
        use PluginConfigFieldType::{Boolean, Number, Object, String, StringArray};
        let cases = [
            (String, " spaced = kept ", Some(json!(" spaced = kept "))),
            (Boolean, " true", Some(json!(true))),
            (Boolean, "false", Some(json!(false))),
            (Boolean, "yes", None),
            (Number, "42", Some(json!(42))),
            (Number, "-0.25", Some(json!(-0.25))),
            (Number, "1e3", Some(json!(1000.0))),
            (Number, "NaN", None),
            (Number, "", None),
            (StringArray, "rust, ai ,,", Some(json!(["rust", "ai"]))),
            (StringArray, "", Some(json!([]))),
            (Object, r#"{"a":1}"#, Some(json!({ "a": 1 }))),
            (Object, "[1]", None),
            (Object, "{", None),
        ];
        for (field_type, raw, expected) in cases {
            assert_eq!(
                config_value(field_type, raw).ok(),
                expected,
                "{field_type:?} {raw:?}"
            );
        }
    }
}
