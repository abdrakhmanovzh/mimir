use std::fmt::Display;
use std::fs;
use std::io::{BufRead, Write};
use std::path::PathBuf;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mimir_client_sdk::{BlobResponse, ListItemsParams, MimirClient};
use mimir_protocol::{
    BulkReprocessRequest, CollectionKind, CreateCollectionRequest, CreateItemRequest, PatchField,
    UpdateCollectionRequest, UpdatePluginRequest, Visibility,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::capture::{CaptureDraft, non_blank, parse_tags};
use crate::cli::{ItemEdit, McpOptions};
use crate::connection::ServerConnection;
use crate::error::{DesktopError, DesktopResult};
use crate::profile::ProfileStore;
use crate::vault::{blob_filename, edit_item, find_collection, find_manual_collection, pick_blob};

const JSONRPC_VERSION: &str = "2.0";
const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";
const PROTOCOL_VERSIONS: [&str; 4] = [
    LATEST_PROTOCOL_VERSION,
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];
const SERVER_NAME: &str = "mimir";
const SERVER_TITLE: &str = "Mimir vault";
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const DEFAULT_SEARCH_LIMIT: u32 = 20;
const MAX_LIMIT: u32 = 200;
const MAX_INLINE_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_INLINE_TEXT_BYTES: usize = 256 * 1024;
const INLINE_IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];
const INSTRUCTIONS: &str = "Mimir is a personal vault of saved links, notes, and files that plugins extract, classify, and tag. \
Search with search_items: free text plus filters that combine with AND, such as kind:article, tag:rust, category:dev, domain:github.com, \
status:failed (or pending, processing, ready), is:untagged, has:note, has:blob, after:2025-01-01, and before:2025-12-31. \
Prefix any filter with - to negate it, e.g. -tag:archive. Pass collection to search inside a collection, and use list_facets to see the kinds, categories, and tags in use. \
Deleting is two-step: delete_item moves an item to the trash, where search_items with deleted=true finds it and restore_item brings it back; \
empty_trash, or delete_item with hard=true, removes items permanently. \
Use get_item to see the blobs of an item and get_blob to read one: images come back inline, small text inline, and anything else needs save_to.";

pub async fn run_mcp_command(options: McpOptions) -> DesktopResult<()> {
    let McpOptions { config, profile } = options;
    let store = ProfileStore::load(config, profile)?;
    let connection = ServerConnection::open(store.resolve(store.active())?).await?;
    let outcome = serve_stdio(
        connection.client(),
        std::io::stdin().lock(),
        std::io::stdout().lock(),
    )
    .await;
    connection.close().await;
    outcome
}

pub async fn serve_stdio<R: BufRead, W: Write>(
    client: &MimirClient,
    input: R,
    mut output: W,
) -> DesktopResult<()> {
    for line in input.lines() {
        let line = line.map_err(DesktopError::Mcp)?;
        if line.trim().is_empty() {
            continue;
        }
        let Some(response) = respond(client, &line).await else {
            continue;
        };
        let mut encoded = serde_json::to_string(&response)?;
        encoded.push('\n');
        output
            .write_all(encoded.as_bytes())
            .and_then(|()| output.flush())
            .map_err(DesktopError::Mcp)?;
    }
    Ok(())
}

struct RpcError {
    code: i64,
    message: String,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

async fn respond(client: &MimirClient, line: &str) -> Option<Value> {
    let message: Value = match serde_json::from_str(line) {
        Ok(message) => message,
        Err(err) => {
            let error = RpcError::new(PARSE_ERROR, format!("parse error: {err}"));
            return Some(failure(Value::Null, error));
        }
    };
    let Some(request) = message.as_object() else {
        let error = RpcError::new(INVALID_REQUEST, "expected a JSON-RPC request object");
        return Some(failure(Value::Null, error));
    };
    let id = request.get("id").cloned();
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        let is_reply = request.contains_key("result") || request.contains_key("error");
        let error = RpcError::new(INVALID_REQUEST, "the request has no method");
        return id.filter(|_| !is_reply).map(|id| failure(id, error));
    };
    let id = id?;
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    Some(match handle(client, method, params).await {
        Ok(result) => envelope(id, "result", result),
        Err(error) => failure(id, error),
    })
}

fn failure(id: Value, error: RpcError) -> Value {
    let RpcError { code, message } = error;
    let mut body = Map::new();
    body.insert("code".to_string(), Value::from(code));
    body.insert("message".to_string(), Value::String(message));
    envelope(id, "error", Value::Object(body))
}

fn envelope(id: Value, key: &str, body: Value) -> Value {
    let mut response = Map::new();
    response.insert("jsonrpc".to_string(), Value::from(JSONRPC_VERSION));
    response.insert("id".to_string(), id);
    response.insert(key.to_string(), body);
    Value::Object(response)
}

async fn handle(client: &MimirClient, method: &str, params: Value) -> Result<Value, RpcError> {
    match method {
        "initialize" => Ok(initialize(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => call(client, params).await,
        other => Err(RpcError::new(
            METHOD_NOT_FOUND,
            format!("method {other} is not supported"),
        )),
    }
}

fn initialize(params: &Value) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = PROTOCOL_VERSIONS
        .into_iter()
        .find(|supported| Some(*supported) == requested)
        .unwrap_or(LATEST_PROTOCOL_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": SERVER_NAME,
            "title": SERVER_TITLE,
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": INSTRUCTIONS,
    })
}

#[derive(Deserialize)]
struct ToolCall {
    name: String,
    #[serde(default)]
    arguments: Value,
}

async fn call(client: &MimirClient, params: Value) -> Result<Value, RpcError> {
    let ToolCall { name, arguments } = serde_json::from_value(params).map_err(|err| {
        RpcError::new(INVALID_PARAMS, format!("invalid tools/call params: {err}"))
    })?;
    if !tools().iter().any(|tool| tool["name"] == name.as_str()) {
        return Err(RpcError::new(
            INVALID_PARAMS,
            format!("unknown tool {name}; call tools/list to see the tools"),
        ));
    }
    let arguments = if arguments.is_null() {
        Value::Object(Map::new())
    } else {
        arguments
    };
    let outcome = run_tool(client, &name, arguments)
        .await
        .and_then(Reply::into_result);
    Ok(outcome.unwrap_or_else(|message| {
        json!({
            "content": [{ "type": "text", "text": message }],
            "isError": true,
        })
    }))
}

enum Reply {
    Json(Value),
    Listed(&'static str, Value),
    Blocks {
        content: Vec<Value>,
        structured: Value,
    },
}

impl Reply {
    fn into_result(self) -> Result<Value, String> {
        let (content, structured) = match self {
            Self::Json(value) => {
                let text = text_block(&value)?;
                let structured = match value {
                    Value::Object(object) => Value::Object(object),
                    other => json!({ "result": other }),
                };
                (vec![text], structured)
            }
            Self::Listed(key, value) => {
                let text = text_block(&value)?;
                let mut structured = Map::new();
                structured.insert(key.to_string(), value);
                (vec![text], Value::Object(structured))
            }
            Self::Blocks {
                content,
                structured,
            } => (content, structured),
        };
        Ok(json!({
            "content": content,
            "structuredContent": structured,
            "isError": false,
        }))
    }
}

fn text_block(value: &Value) -> Result<Value, String> {
    let text = serde_json::to_string_pretty(value).map_err(|err| err.to_string())?;
    Ok(json!({ "type": "text", "text": text }))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SearchArguments {
    query: Option<String>,
    collection: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
    deleted: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemArguments {
    item_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteArguments {
    item_id: String,
    #[serde(default)]
    hard: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlobArguments {
    item_id: String,
    #[serde(default)]
    blob_id: Option<String>,
    #[serde(default)]
    save_to: Option<PathBuf>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SaveArguments {
    source_url: Option<String>,
    raw_text: Option<String>,
    user_note: Option<String>,
    user_tags: Vec<String>,
    file_paths: Vec<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArguments {
    item_id: String,
    #[serde(default)]
    user_title: PatchField<String>,
    #[serde(default)]
    user_note: PatchField<String>,
    #[serde(default)]
    add_tags: Vec<String>,
    #[serde(default)]
    remove_tags: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ReprocessArguments {
    item_id: Option<String>,
    query: Option<String>,
    collection: Option<String>,
    plugin_id: Option<String>,
    limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArguments {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewCollectionArguments {
    name: String,
    #[serde(default)]
    query: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CollectionEditArguments {
    collection: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    query: PatchField<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CollectionArguments {
    collection: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MembershipArguments {
    collection: String,
    item_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PluginArguments {
    plugin_id: String,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    config: Option<Map<String, Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionArguments {
    plugin_id: String,
    action: String,
    #[serde(default)]
    input: Value,
}

async fn run_tool(client: &MimirClient, name: &str, arguments: Value) -> Result<Reply, String> {
    match name {
        "search_items" => search_items(client, parse(name, arguments)?).await,
        "get_item" => {
            let ItemArguments { item_id } = parse(name, arguments)?;
            encode(client.get_item(&item_id).await)
        }
        "get_blob" => get_blob(client, parse(name, arguments)?).await,
        "save_item" => save_item(client, parse(name, arguments)?).await,
        "update_item" => update_item(client, parse(name, arguments)?).await,
        "delete_item" => delete_item(client, parse(name, arguments)?).await,
        "restore_item" => {
            let ItemArguments { item_id } = parse(name, arguments)?;
            encode(client.restore_item(&item_id).await)
        }
        "empty_trash" => {
            parse::<NoArguments>(name, arguments)?;
            encode(client.empty_trash().await)
        }
        "reprocess_items" => reprocess_items(client, parse(name, arguments)?).await,
        "list_facets" => {
            parse::<NoArguments>(name, arguments)?;
            encode(client.facets().await)
        }
        "list_collections" => {
            parse::<NoArguments>(name, arguments)?;
            listed("collections", client.list_collections().await)
        }
        "list_plugins" => {
            parse::<NoArguments>(name, arguments)?;
            listed("plugins", client.list_plugins().await)
        }
        "update_plugin" => update_plugin(client, parse(name, arguments)?).await,
        "run_plugin_action" => {
            let ActionArguments {
                plugin_id,
                action,
                input,
            } = parse(name, arguments)?;
            encode(client.run_plugin_action(&plugin_id, &action, &input).await)
        }
        collection_tool => run_collection_tool(client, collection_tool, arguments).await,
    }
}

async fn run_collection_tool(
    client: &MimirClient,
    name: &str,
    arguments: Value,
) -> Result<Reply, String> {
    match name {
        "create_collection" => create_collection(client, parse(name, arguments)?).await,
        "update_collection" => update_collection(client, parse(name, arguments)?).await,
        "delete_collection" => {
            let CollectionArguments { collection } = parse(name, arguments)?;
            let found = find_collection(client, &collection)
                .await
                .map_err(|err| err.to_string())?;
            client
                .delete_collection(&found.id)
                .await
                .map_err(|err| err.to_string())?;
            Ok(Reply::Json(json!({
                "collection_id": found.id,
                "name": found.name,
                "deleted": true,
            })))
        }
        "add_to_collection" => change_membership(client, parse(name, arguments)?, true).await,
        "remove_from_collection" => change_membership(client, parse(name, arguments)?, false).await,
        other => Err(format!("unknown tool {other}")),
    }
}

fn parse<T: DeserializeOwned>(tool: &str, arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(|err| format!("invalid arguments for {tool}: {err}"))
}

fn to_value<T: Serialize, E: Display>(outcome: Result<T, E>) -> Result<Value, String> {
    let value = outcome.map_err(|err| err.to_string())?;
    serde_json::to_value(value).map_err(|err| err.to_string())
}

fn encode<T: Serialize, E: Display>(outcome: Result<T, E>) -> Result<Reply, String> {
    to_value(outcome).map(Reply::Json)
}

fn listed<T: Serialize, E: Display>(
    key: &'static str,
    outcome: Result<T, E>,
) -> Result<Reply, String> {
    to_value(outcome).map(|value| Reply::Listed(key, value))
}

async fn search_items(client: &MimirClient, arguments: SearchArguments) -> Result<Reply, String> {
    let SearchArguments {
        query,
        collection,
        limit,
        cursor,
        deleted,
    } = arguments;
    let limit = limit.unwrap_or(DEFAULT_SEARCH_LIMIT).clamp(1, MAX_LIMIT);
    let mut params = ListItemsParams::new().with_limit(limit);
    if let Some(query) = query.as_deref().and_then(non_blank) {
        params = params.with_query(query);
    }
    if let Some(cursor) = cursor {
        params = params.with_cursor(cursor);
    }
    if let Some(deleted) = deleted {
        params = params.with_deleted(deleted);
    }
    if let Some(collection) = collection {
        let found = find_collection(client, &collection)
            .await
            .map_err(|err| err.to_string())?;
        params = params.with_collection(found.id);
    }
    encode(client.list_items(&params).await)
}

async fn get_blob(client: &MimirClient, arguments: BlobArguments) -> Result<Reply, String> {
    let BlobArguments {
        item_id,
        blob_id,
        save_to,
    } = arguments;
    let detail = client
        .get_item(&item_id)
        .await
        .map_err(|err| err.to_string())?;
    let blob = pick_blob(&detail.blobs, blob_id.as_deref()).ok_or_else(|| match &blob_id {
        Some(blob_id) => {
            format!("item {item_id} has no blob {blob_id}; call get_item to see its blobs")
        }
        None => format!("item {item_id} has no blobs"),
    })?;
    let BlobResponse::Found(download) = client
        .get_blob(&blob.id, None)
        .await
        .map_err(|err| err.to_string())?
    else {
        return Err(format!("the server did not send blob {}", blob.id));
    };
    let bytes = download.bytes;
    let mime_type = media_type(&blob.mime_type);
    let mut metadata = Map::new();
    metadata.insert("item_id".to_string(), Value::from(item_id.as_str()));
    metadata.insert("blob_id".to_string(), Value::from(blob.id.as_str()));
    metadata.insert("role".to_string(), Value::from(blob.role.as_str()));
    metadata.insert("mime_type".to_string(), Value::from(mime_type.as_str()));
    metadata.insert("byte_size".to_string(), Value::from(bytes.len()));
    metadata.insert("filename".to_string(), json!(blob.filename));

    if let Some(path) = save_to {
        let path = if path.is_dir() {
            path.join(blob_filename(blob))
        } else {
            path
        };
        fs::write(&path, &bytes)
            .map_err(|err| format!("{} could not be written: {err}", path.display()))?;
        metadata.insert(
            "saved_to".to_string(),
            Value::from(path.display().to_string()),
        );
        return Ok(Reply::Json(Value::Object(metadata)));
    }
    if INLINE_IMAGE_TYPES.contains(&mime_type.as_str()) {
        if bytes.len() > MAX_INLINE_IMAGE_BYTES {
            return Err(format!(
                "blob {} is {} bytes, more than the 8 MiB an image can be sent inline; pass save_to to write it to a file",
                blob.id,
                bytes.len()
            ));
        }
        metadata.insert("inline_image".to_string(), Value::Bool(true));
        let structured = Value::Object(metadata);
        let content = vec![
            text_block(&structured)?,
            json!({ "type": "image", "data": STANDARD.encode(&bytes), "mimeType": mime_type }),
        ];
        return Ok(Reply::Blocks {
            content,
            structured,
        });
    }
    if is_textual(&mime_type)
        && bytes.len() <= MAX_INLINE_TEXT_BYTES
        && let Ok(text) = std::str::from_utf8(&bytes)
    {
        metadata.insert("inline_text".to_string(), Value::Bool(true));
        return Ok(Reply::Blocks {
            content: vec![json!({ "type": "text", "text": text })],
            structured: Value::Object(metadata),
        });
    }
    metadata.insert(
        "hint".to_string(),
        Value::from("this blob cannot be shown inline; pass save_to with a file or folder path to download it"),
    );
    Ok(Reply::Json(Value::Object(metadata)))
}

fn media_type(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn is_textual(mime_type: &str) -> bool {
    mime_type.starts_with("text/")
        || mime_type.ends_with("+json")
        || mime_type.ends_with("+xml")
        || matches!(
            mime_type,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/yaml"
                | "application/x-yaml"
                | "application/toml"
                | "image/svg+xml"
        )
}

async fn save_item(client: &MimirClient, arguments: SaveArguments) -> Result<Reply, String> {
    let SaveArguments {
        source_url,
        raw_text,
        user_note,
        user_tags,
        file_paths,
    } = arguments;
    let request = CreateItemRequest {
        source_url: source_url.as_deref().and_then(non_blank),
        raw_text: raw_text.as_deref().and_then(non_blank).and(raw_text),
        user_note: user_note.as_deref().and_then(non_blank),
        user_tags: parse_tags(&user_tags.join(",")),
        ..CreateItemRequest::default()
    };
    if !file_paths.is_empty() {
        let draft = CaptureDraft::from_paths(&file_paths).map_err(|err| err.to_string())?;
        let CaptureDraft::Files { files, .. } = draft else {
            return Err("no files were given".to_string());
        };
        return encode(client.create_item_with_files(&request, files).await);
    }
    if request.source_url.is_none() && request.raw_text.is_none() {
        return Err(
            "pass source_url or raw_text, or file_paths to upload files, to save an item"
                .to_string(),
        );
    }
    encode(client.create_item(&request).await)
}

async fn update_item(client: &MimirClient, arguments: UpdateArguments) -> Result<Reply, String> {
    let UpdateArguments {
        item_id,
        user_title,
        user_note,
        add_tags,
        remove_tags,
    } = arguments;
    let edit = ItemEdit {
        title: cleared_when_blank(user_title),
        note: cleared_when_blank(user_note),
        add_tags: parse_tags(&add_tags.join(",")),
        remove_tags: parse_tags(&remove_tags.join(",")),
    };
    if edit.is_empty() {
        return Err(
            "nothing to change; pass user_title, user_note, add_tags, or remove_tags".to_string(),
        );
    }
    if let Some(tag) = edit
        .add_tags
        .iter()
        .find(|tag| edit.remove_tags.contains(tag))
    {
        return Err(format!("{tag} cannot be both added and removed"));
    }
    encode(edit_item(client, &item_id, edit).await)
}

fn cleared_when_blank(field: PatchField<String>) -> PatchField<String> {
    match field {
        PatchField::Value(text) => non_blank(&text).map_or(PatchField::Null, PatchField::Value),
        other => other,
    }
}

async fn delete_item(client: &MimirClient, arguments: DeleteArguments) -> Result<Reply, String> {
    let DeleteArguments { item_id, hard } = arguments;
    let deleted = if hard {
        client.hard_delete_item(&item_id).await
    } else {
        client.delete_item(&item_id).await
    };
    deleted.map_err(|err| err.to_string())?;
    Ok(Reply::Json(json!({
        "item_id": item_id,
        "deleted": true,
        "hard": hard,
        "in_trash": !hard,
    })))
}

async fn reprocess_items(
    client: &MimirClient,
    arguments: ReprocessArguments,
) -> Result<Reply, String> {
    let ReprocessArguments {
        item_id,
        query,
        collection,
        plugin_id,
        limit,
    } = arguments;
    let is_bulk = query.is_some() || collection.is_some();
    match item_id {
        Some(_) if is_bulk => {
            Err("pass either item_id or query and collection, not both".to_string())
        }
        Some(item_id) => encode(client.reprocess_item(&item_id, plugin_id.as_deref()).await),
        None if is_bulk => {
            let collection_id = match collection {
                Some(collection) => Some(
                    find_collection(client, &collection)
                        .await
                        .map_err(|err| err.to_string())?
                        .id,
                ),
                None => None,
            };
            let request = BulkReprocessRequest {
                q: query,
                collection_id,
                plugin_id,
                limit: limit.map(|limit| limit.clamp(1, MAX_LIMIT)),
            };
            encode(client.bulk_reprocess_items(&request).await)
        }
        None => Err(
            "pass item_id to reprocess one item, or query and/or collection to reprocess every match (\"\" matches every item)"
                .to_string(),
        ),
    }
}

async fn create_collection(
    client: &MimirClient,
    arguments: NewCollectionArguments,
) -> Result<Reply, String> {
    let NewCollectionArguments { name, query } = arguments;
    let name = non_blank(&name).ok_or("the collection needs a name")?;
    let query = query.as_deref().and_then(non_blank);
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
    encode(client.create_collection(&request).await)
}

async fn update_collection(
    client: &MimirClient,
    arguments: CollectionEditArguments,
) -> Result<Reply, String> {
    let CollectionEditArguments {
        collection,
        name,
        query,
    } = arguments;
    let name = name.as_deref().and_then(non_blank);
    let query = cleared_when_blank(query);
    if name.is_none() && query.is_missing() {
        return Err("nothing to change; pass name or query".to_string());
    }
    let found = find_collection(client, &collection)
        .await
        .map_err(|err| err.to_string())?;
    let request = UpdateCollectionRequest {
        name,
        query,
        visibility: None,
    };
    encode(client.update_collection(&found.id, &request).await)
}

async fn change_membership(
    client: &MimirClient,
    arguments: MembershipArguments,
    adds: bool,
) -> Result<Reply, String> {
    let MembershipArguments {
        collection,
        item_id,
    } = arguments;
    let found = find_manual_collection(client, &collection)
        .await
        .map_err(|err| err.to_string())?;
    let changed = if adds {
        client.add_item_to_collection(&found.id, &item_id).await
    } else {
        client
            .remove_item_from_collection(&found.id, &item_id)
            .await
    };
    changed.map_err(|err| err.to_string())?;
    Ok(Reply::Json(json!({
        "collection_id": found.id,
        "collection": found.name,
        "item_id": item_id,
        "member": adds,
    })))
}

async fn update_plugin(client: &MimirClient, arguments: PluginArguments) -> Result<Reply, String> {
    let PluginArguments {
        plugin_id,
        enabled,
        config,
    } = arguments;
    let config = config.filter(|config| !config.is_empty());
    if enabled.is_none() && config.is_none() {
        return Err("nothing to change; pass enabled or config".to_string());
    }
    let request = UpdatePluginRequest { enabled, config };
    encode(client.update_plugin(&plugin_id, &request).await)
}

#[derive(Clone, Copy)]
enum Effect {
    Read,
    Create,
    Change,
    External,
    Destroy,
}

struct Tool {
    name: &'static str,
    title: &'static str,
    effect: Effect,
    description: &'static str,
}

impl Tool {
    fn with(self, properties: Value, required: &[&str]) -> Value {
        let Self {
            name,
            title,
            effect,
            description,
        } = self;
        let (read_only, destructive, idempotent, open_world) = match effect {
            Effect::Read => (true, false, true, false),
            Effect::Create => (false, false, false, false),
            Effect::Change => (false, false, true, false),
            Effect::External => (false, false, false, true),
            Effect::Destroy => (false, true, true, false),
        };
        let mut schema = Map::new();
        schema.insert("type".to_string(), Value::from("object"));
        schema.insert("properties".to_string(), properties);
        schema.insert("required".to_string(), Value::from(required.to_vec()));
        schema.insert("additionalProperties".to_string(), Value::Bool(false));
        json!({
            "name": name,
            "title": title,
            "description": description,
            "inputSchema": schema,
            "annotations": {
                "title": title,
                "readOnlyHint": read_only,
                "destructiveHint": destructive,
                "idempotentHint": idempotent,
                "openWorldHint": open_world,
            },
        })
    }

    fn bare(self) -> Value {
        self.with(json!({}), &[])
    }
}

fn tools() -> Vec<Value> {
    let mut tools = item_tools();
    tools.extend(trash_tools());
    tools.extend(collection_tools());
    tools.extend(plugin_tools());
    tools
}

fn item_id() -> Value {
    json!({ "type": "string", "description": "The ID of the item" })
}

fn collection_ref() -> Value {
    json!({ "type": "string", "description": "The name or ID of the collection" })
}

fn item_tools() -> Vec<Value> {
    let tags = json!({ "type": "array", "items": { "type": "string" } });
    vec![
        Tool {
            name: "search_items",
            title: "Search items",
            effect: Effect::Read,
            description: "Search the vault, newest first. The query accepts free text and filters: kind:article, tag:rust, category:dev, domain:github.com, status:failed, is:untagged, has:note, has:blob, after:/before: dates, and -negation such as -tag:archive. Returns a page of items and a next_cursor for the following page.",
        }
        .with(
            json!({
                "query": { "type": "string", "description": "Free text and filters, e.g. tag:rust kind:article -status:failed" },
                "collection": { "type": "string", "description": "Only items in this collection, by name or ID" },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "description": "How many items to return, default 20" },
                "cursor": { "type": "string", "description": "The next_cursor of the previous page" },
                "deleted": { "type": "boolean", "description": "Search the trash instead" },
            }),
            &[],
        ),
        Tool {
            name: "get_item",
            title: "Get item",
            effect: Effect::Read,
            description: "Get one item with its blobs and the enrichments every plugin recorded for it.",
        }
        .with(json!({ "item_id": item_id() }), &["item_id"]),
        Tool {
            name: "get_blob",
            title: "Get blob",
            effect: Effect::Read,
            description: "Download a file of an item: the blob_id given, else the original, else the preview. Images come back as image content, small text files as text, and save_to writes the exact bytes to a local file or folder.",
        }
        .with(
            json!({
                "item_id": item_id(),
                "blob_id": { "type": "string", "description": "The blob to download, as listed by get_item" },
                "save_to": { "type": "string", "description": "A local file or folder path to write the blob to" },
            }),
            &["item_id"],
        ),
        Tool {
            name: "save_item",
            title: "Save item",
            effect: Effect::Create,
            description: "Save a link, a piece of text, or local files such as screenshots in the vault. Plugins then extract, classify, and tag it in the background.",
        }
        .with(
            json!({
                "source_url": { "type": "string", "description": "An http or https link to save" },
                "raw_text": { "type": "string", "description": "Text to save" },
                "user_note": { "type": "string", "description": "A note to keep with the item" },
                "user_tags": { "type": "array", "items": { "type": "string" }, "description": "Tags to add, e.g. [\"rust\", \"cli\"]" },
                "file_paths": { "type": "array", "items": { "type": "string" }, "description": "Local files to upload, up to 50 MiB in all" },
            }),
            &[],
        ),
        Tool {
            name: "update_item",
            title: "Update item",
            effect: Effect::Change,
            description: "Change the title, note, or tags of an item. Pass null as the title or note to clear it. Removing a tag also hides it when a plugin added it automatically.",
        }
        .with(
            json!({
                "item_id": item_id(),
                "user_title": { "type": ["string", "null"], "description": "The new title, or null to clear it" },
                "user_note": { "type": ["string", "null"], "description": "The new note, or null to clear it" },
                "add_tags": tags,
                "remove_tags": tags,
            }),
            &["item_id"],
        ),
        Tool {
            name: "delete_item",
            title: "Delete item",
            effect: Effect::Destroy,
            description: "Move an item to the trash, where restore_item can bring it back. Pass hard=true to delete it permanently right away.",
        }
        .with(
            json!({
                "item_id": item_id(),
                "hard": { "type": "boolean", "description": "Delete permanently instead of moving to the trash" },
            }),
            &["item_id"],
        ),
    ]
}

fn trash_tools() -> Vec<Value> {
    vec![
        Tool {
            name: "restore_item",
            title: "Restore item",
            effect: Effect::Change,
            description: "Put an item from the trash back in the vault.",
        }
        .with(json!({ "item_id": item_id() }), &["item_id"]),
        Tool {
            name: "empty_trash",
            title: "Empty trash",
            effect: Effect::Destroy,
            description: "Delete every item in the trash permanently. Returns how many were purged.",
        }
        .bare(),
        Tool {
            name: "reprocess_items",
            title: "Reprocess items",
            effect: Effect::External,
            description: "Run the plugins again on one item (item_id), or on every item matching a search (query, where \"\" matches every item) and/or in a collection, up to limit. Plugins may fetch links and call models.",
        }
        .with(
            json!({
                "item_id": item_id(),
                "query": { "type": "string", "description": "Reprocess the items matching this search" },
                "collection": { "type": "string", "description": "Reprocess the items of this collection, by name or ID" },
                "plugin_id": { "type": "string", "description": "Run only this plugin" },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_LIMIT },
            }),
            &[],
        ),
        Tool {
            name: "list_facets",
            title: "List facets",
            effect: Effect::Read,
            description: "Count the items in the vault and in the trash, and the items of every kind, category, and tag.",
        }
        .bare(),
    ]
}

fn collection_tools() -> Vec<Value> {
    let membership = json!({ "collection": collection_ref(), "item_id": item_id() });
    vec![
        Tool {
            name: "list_collections",
            title: "List collections",
            effect: Effect::Read,
            description: "List the manual and smart collections of the vault.",
        }
        .bare(),
        Tool {
            name: "create_collection",
            title: "Create collection",
            effect: Effect::Create,
            description: "Create a collection. Without a query it is manual and filled with add_to_collection; with a query it is smart and follows that search.",
        }
        .with(
            json!({
                "name": { "type": "string", "description": "The name of the collection" },
                "query": { "type": "string", "description": "A search for a smart collection, e.g. tag:rust" },
            }),
            &["name"],
        ),
        Tool {
            name: "update_collection",
            title: "Update collection",
            effect: Effect::Change,
            description: "Rename a collection or change the query of a smart collection.",
        }
        .with(
            json!({
                "collection": collection_ref(),
                "name": { "type": "string", "description": "The new name" },
                "query": { "type": ["string", "null"], "description": "The new search of a smart collection" },
            }),
            &["collection"],
        ),
        Tool {
            name: "delete_collection",
            title: "Delete collection",
            effect: Effect::Destroy,
            description: "Delete a collection. Its items stay in the vault.",
        }
        .with(json!({ "collection": collection_ref() }), &["collection"]),
        Tool {
            name: "add_to_collection",
            title: "Add to collection",
            effect: Effect::Change,
            description: "Add an item to a manual collection.",
        }
        .with(membership.clone(), &["collection", "item_id"]),
        Tool {
            name: "remove_from_collection",
            title: "Remove from collection",
            effect: Effect::Change,
            description: "Take an item out of a manual collection. The item stays in the vault.",
        }
        .with(membership, &["collection", "item_id"]),
    ]
}

fn plugin_tools() -> Vec<Value> {
    vec![
        Tool {
            name: "list_plugins",
            title: "List plugins",
            effect: Effect::Read,
            description: "List the plugins of the server with their hooks, permissions, settings, and config schema.",
        }
        .bare(),
        Tool {
            name: "update_plugin",
            title: "Update plugin",
            effect: Effect::Change,
            description: "Turn a plugin on or off and change its settings live. Settings follow the config_schema of list_plugins; null resets a setting to its default.",
        }
        .with(
            json!({
                "plugin_id": { "type": "string", "description": "The plugin to change" },
                "enabled": { "type": "boolean", "description": "Turn the plugin on or off" },
                "config": { "type": "object", "description": "Settings to change, e.g. {\"model\": \"gemini-2.5-flash\", \"api_key\": null}" },
            }),
            &["plugin_id"],
        ),
        Tool {
            name: "run_plugin_action",
            title: "Run plugin action",
            effect: Effect::External,
            description: "Run an action that a plugin provides, such as taxonomy-gardener's propose action. Actions may call external services and models.",
        }
        .with(
            json!({
                "plugin_id": { "type": "string", "description": "The plugin to run" },
                "action": { "type": "string", "description": "The action of the plugin, e.g. propose" },
                "input": { "description": "The input the action expects" },
            }),
            &["plugin_id", "action"],
        ),
    ]
}
