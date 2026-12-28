use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mimir_protocol::{BlobRole, PatchField, Visibility};
use mlua::{Lua, LuaSerdeExt, LuaString, Table, Value as LuaValue};
use serde_json::Value;

use crate::error::PluginError;
use crate::host::{
    BlobWriteRequest, DEFAULT_ITEMS_SEARCH_LIMIT, HostBridge, HttpPolicy, HttpRequest,
    ItemCreateRequest, ItemUpdateRequest, ItemsSearchRequest, MAX_ITEMS_SEARCH_LIMIT,
    PluginActionContext,
};
use crate::html;
use crate::image_ops::{
    self, DEFAULT_THUMBNAIL_DIMENSION, MAX_THUMBNAIL_DIMENSION, ThumbnailFormat, ThumbnailOptions,
};
use crate::manifest::{LoadedManifest, Permission};
use crate::runtime::{HostTrap, PluginEngine, RuntimeConfig, lua_serialize_options};

const MAX_PLUGIN_ACTION_DEPTH: usize = 4;

#[derive(Debug, Clone, Copy)]
pub struct HookScope<'a> {
    pub owner_id: Option<&'a str>,
    pub item_id: Option<&'a str>,
    pub deadline: Instant,
    pub http_timeout: Duration,
    pub call_stack: &'a [String],
}

#[derive(Debug, Clone, Copy)]
enum Access {
    Granted,
    Denied(Permission),
}

impl Access {
    fn of(manifest: &LoadedManifest, permission: Permission) -> Self {
        if manifest.has_permission(permission) {
            Self::Granted
        } else {
            Self::Denied(permission)
        }
    }

    fn ensure(self) -> mlua::Result<()> {
        match self {
            Self::Granted => Ok(()),
            Self::Denied(permission) => Err(mlua::Error::external(HostTrap::PermissionDenied(
                permission,
            ))),
        }
    }
}

struct HttpBinding {
    access: Access,
    host: Arc<dyn HostBridge>,
    policy: HttpPolicy,
    max_timeout: Duration,
    max_bytes: usize,
    deadline: Instant,
}

impl HttpBinding {
    async fn send(
        &self,
        lua: &Lua,
        method: String,
        url: String,
        options: Option<&Table>,
    ) -> mlua::Result<Table> {
        self.access.ensure()?;
        let timeout = clamped_timeout(options, self.max_timeout, self.deadline)?;
        let max_bytes = optional_field::<usize>(options, "max_bytes")?
            .map_or(self.max_bytes, |requested| requested.min(self.max_bytes));
        let request = HttpRequest {
            method,
            url,
            headers: optional_field::<BTreeMap<String, String>>(options, "headers")?
                .unwrap_or_default(),
            body: optional_field::<LuaString>(options, "body")?
                .map(|body| body.as_bytes().to_vec()),
            timeout,
            max_bytes,
            follow_redirects: optional_field(options, "follow_redirects")?,
        };

        let response = self
            .host
            .http_request(request, &self.policy)
            .await
            .map_err(|e| host_error(&e))?;

        let table = lua.create_table()?;
        table.set("status", response.status)?;
        table.set("url", response.url)?;
        table.set("headers", response.headers)?;
        table.set("body", lua.create_string(&response.body)?)?;
        Ok(table)
    }
}

pub fn build_http_table(
    lua: &Lua,
    manifest: &LoadedManifest,
    host: &Arc<dyn HostBridge>,
    config: &RuntimeConfig,
    scope: HookScope<'_>,
) -> mlua::Result<Table> {
    let is_local_allowed = manifest.has_permission(Permission::NetworkLocal);
    let access = if is_local_allowed {
        Access::Granted
    } else {
        Access::of(manifest, Permission::Network)
    };
    let binding = Arc::new(HttpBinding {
        access,
        host: Arc::clone(host),
        policy: HttpPolicy {
            allowed_hosts: manifest.manifest.allowed_hosts.clone(),
            max_redirects: config.http_max_redirects,
            allow_private_ips: is_local_allowed,
        },
        max_timeout: scope.http_timeout,
        max_bytes: config.http_max_response_bytes,
        deadline: scope.deadline,
    });
    let table = lua.create_table()?;

    for (name, method) in [("get", "GET"), ("head", "HEAD")] {
        let binding = Arc::clone(&binding);
        let func =
            lua.create_async_function(move |lua, (url, options): (String, Option<Table>)| {
                let binding = Arc::clone(&binding);
                async move {
                    binding
                        .send(&lua, method.to_string(), url, options.as_ref())
                        .await
                }
            })?;
        table.set(name, func)?;
    }

    let request_fn = lua.create_async_function(move |lua, options: Table| {
        let binding = Arc::clone(&binding);
        async move {
            let method = options
                .get::<Option<String>>("method")?
                .unwrap_or_else(|| "GET".to_string());
            let url = options.get::<String>("url")?;
            binding.send(&lua, method, url, Some(&options)).await
        }
    })?;
    table.set("request", request_fn)?;

    Ok(table)
}

pub fn build_json_table(lua: &Lua) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let encode_fn = lua.create_function(|lua, value: LuaValue| {
        let mut value: Value = lua
            .from_value(value)
            .map_err(|e| mlua::Error::RuntimeError(format!("cannot encode as json: {e}")))?;
        value.sort_all_objects();
        Ok(value.to_string())
    })?;
    let decode_fn = lua.create_function(|lua, text: LuaString| {
        let value: Value = serde_json::from_slice(&text.as_bytes())
            .map_err(|e| mlua::Error::RuntimeError(format!("invalid json: {e}")))?;
        lua.to_value_with(&value, lua_serialize_options())
    })?;
    table.set("encode", encode_fn)?;
    table.set("decode", decode_fn)?;
    Ok(table)
}

pub fn build_base64_table(lua: &Lua) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let encode_fn =
        lua.create_function(|_, bytes: LuaString| Ok(STANDARD.encode(bytes.as_bytes())))?;
    let decode_fn = lua.create_function(|lua, text: LuaString| {
        let bytes = STANDARD
            .decode(text.as_bytes())
            .map_err(|e| mlua::Error::RuntimeError(format!("invalid base64: {e}")))?;
        lua.create_string(&bytes)
    })?;
    table.set("encode", encode_fn)?;
    table.set("decode", decode_fn)?;
    Ok(table)
}

pub fn build_html_table(lua: &Lua) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let extract_fn = lua.create_async_function(
        |lua, (source, base_url): (LuaString, Option<String>)| async move {
            let source = source.to_string_lossy();
            let extracted =
                run_blocking(move || html::extract(&source, base_url.as_deref())).await?;
            lua.to_value_with(&extracted, lua_serialize_options())
        },
    )?;
    table.set("extract", extract_fn)?;
    Ok(table)
}

pub fn build_image_table(lua: &Lua) -> mlua::Result<Table> {
    let table = lua.create_table()?;

    let inspect_fn = lua.create_async_function(|lua, source: LuaString| async move {
        let bytes = source.as_bytes().to_vec();
        let info = run_blocking(move || image_ops::inspect(&bytes)).await?;
        lua.to_value_with(&info, lua_serialize_options())
    })?;

    let thumbnail_fn = lua.create_async_function(
        |lua, (source, options): (LuaString, Option<Table>)| async move {
            let options = thumbnail_options(options.as_ref())?;
            let bytes = source.as_bytes().to_vec();
            let thumbnail = run_blocking(move || image_ops::thumbnail(&bytes, options)).await?;

            let result = lua.create_table()?;
            result.set("format", thumbnail.info.format)?;
            result.set("mime_type", thumbnail.info.mime_type)?;
            result.set("width", thumbnail.info.width)?;
            result.set("height", thumbnail.info.height)?;
            result.set("bytes", lua.create_string(&thumbnail.bytes)?)?;
            Ok(result)
        },
    )?;

    table.set("inspect", inspect_fn)?;
    table.set("thumbnail", thumbnail_fn)?;
    Ok(table)
}

fn thumbnail_options(options: Option<&Table>) -> mlua::Result<ThumbnailOptions> {
    let format = match optional_field::<String>(options, "format")? {
        Some(raw) => ThumbnailFormat::parse(&raw).ok_or_else(|| {
            mlua::Error::RuntimeError(format!("unsupported thumbnail format: {raw}"))
        })?,
        None => ThumbnailFormat::default(),
    };
    Ok(ThumbnailOptions {
        max_width: thumbnail_dimension(options, "max_width")?,
        max_height: thumbnail_dimension(options, "max_height")?,
        format,
    })
}

fn thumbnail_dimension(options: Option<&Table>, field: &str) -> mlua::Result<u32> {
    let requested = optional_field::<i64>(options, field)?
        .unwrap_or_else(|| i64::from(DEFAULT_THUMBNAIL_DIMENSION))
        .clamp(1, i64::from(MAX_THUMBNAIL_DIMENSION));
    Ok(u32::try_from(requested).unwrap_or(MAX_THUMBNAIL_DIMENSION))
}

pub fn build_blobs_table(
    lua: &Lua,
    manifest: &LoadedManifest,
    host: &Arc<dyn HostBridge>,
    scope: HookScope<'_>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let owner_id: Option<Arc<str>> = scope.owner_id.map(Arc::from);
    let item_id: Option<Arc<str>> = scope.item_id.map(Arc::from);

    let read_access = Access::of(manifest, Permission::BlobsRead);
    let read_host = Arc::clone(host);
    let read_owner = owner_id.clone();
    let read_fn = lua.create_async_function(move |lua, blob_id: String| {
        let host = Arc::clone(&read_host);
        let owner_id = read_owner.clone();
        async move {
            read_access.ensure()?;
            let owner_id = require_scope(owner_id, "blobs.read requires an owner scope")?;
            let Some(blob) = host
                .blob_read(&owner_id, &blob_id)
                .await
                .map_err(|e| host_error(&e))?
            else {
                return Ok(LuaValue::Nil);
            };
            let value = lua.to_value_with(&blob.summary, lua_serialize_options())?;
            if let LuaValue::Table(table) = &value {
                table.set("bytes", lua.create_string(&blob.bytes)?)?;
            }
            Ok(value)
        }
    })?;

    let write_access = Access::of(manifest, Permission::BlobsWrite);
    let write_host = Arc::clone(host);
    let write_fn = lua.create_async_function(move |lua, options: Table| {
        let host = Arc::clone(&write_host);
        let owner_id = owner_id.clone();
        let item_id = item_id.clone();
        async move {
            write_access.ensure()?;
            let owner_id = require_scope(owner_id, "blobs.write requires an owner scope")?;
            let item_id = require_scope(item_id, "blobs.write requires an item scope")?;
            let request = blob_write_request(&item_id, &options)?;
            let summary = host
                .blob_write(&owner_id, request)
                .await
                .map_err(|e| host_error(&e))?;
            lua.to_value_with(&summary, lua_serialize_options())
        }
    })?;

    table.set("read", read_fn)?;
    table.set("write", write_fn)?;
    Ok(table)
}

pub fn build_items_table(
    lua: &Lua,
    manifest: &LoadedManifest,
    host: &Arc<dyn HostBridge>,
    scope: HookScope<'_>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let access = Access::of(manifest, Permission::ItemsRead);
    let owner_id: Option<Arc<str>> = scope.owner_id.map(Arc::from);

    let search_host = Arc::clone(host);
    let search_owner = owner_id.clone();
    let search_fn = lua.create_async_function(move |lua, options: Option<Table>| {
        let host = Arc::clone(&search_host);
        let owner_id = search_owner.clone();
        async move {
            access.ensure()?;
            let owner_id = require_scope(owner_id, "items.search requires an owner scope")?;
            let request = items_search_request(options.as_ref())?;
            let page = host
                .items_search(&owner_id, request)
                .await
                .map_err(|e| host_error(&e))?;
            lua.to_value_with(&page, lua_serialize_options())
        }
    })?;

    let get_host = Arc::clone(host);
    let get_owner = owner_id.clone();
    let get_fn = lua.create_async_function(move |lua, item_id: String| {
        let host = Arc::clone(&get_host);
        let owner_id = get_owner.clone();
        async move {
            access.ensure()?;
            let owner_id = require_scope(owner_id, "items.get requires an owner scope")?;
            let item = host
                .items_get(&owner_id, &item_id)
                .await
                .map_err(|e| host_error(&e))?;
            item.map_or(Ok(LuaValue::Nil), |item| {
                lua.to_value_with(&item, lua_serialize_options())
            })
        }
    })?;

    let write_access = Access::of(manifest, Permission::ItemsWrite);

    let create_host = Arc::clone(host);
    let create_owner = owner_id.clone();
    let create_fn = lua.create_async_function(move |lua, options: Table| {
        let host = Arc::clone(&create_host);
        let owner_id = create_owner.clone();
        async move {
            write_access.ensure()?;
            let owner_id = require_scope(owner_id, "items.create requires an owner scope")?;
            let request = item_create_request(&options)?;
            let summary = host
                .items_create(&owner_id, request)
                .await
                .map_err(|e| host_error(&e))?;
            lua.to_value_with(&summary, lua_serialize_options())
        }
    })?;

    let update_host = Arc::clone(host);
    let update_owner = owner_id.clone();
    let update_fn = lua.create_async_function(move |lua, (item_id, patch): (String, Table)| {
        let host = Arc::clone(&update_host);
        let owner_id = update_owner.clone();
        async move {
            write_access.ensure()?;
            let owner_id = require_scope(owner_id, "items.update requires an owner scope")?;
            let request = item_update_request(&patch)?;
            let summary = host
                .items_update(&owner_id, &item_id, request)
                .await
                .map_err(|e| host_error(&e))?;
            lua.to_value_with(&summary, lua_serialize_options())
        }
    })?;

    let reprocess_host = Arc::clone(host);
    let reprocess_fn =
        lua.create_async_function(move |lua, (item_id, plugin_id): (String, Option<String>)| {
            let host = Arc::clone(&reprocess_host);
            let owner_id = owner_id.clone();
            async move {
                write_access.ensure()?;
                let owner_id = require_scope(owner_id, "items.reprocess requires an owner scope")?;
                let plugin_id = plugin_id.filter(|id| !id.trim().is_empty());
                let summary = host
                    .items_reprocess(&owner_id, &item_id, plugin_id)
                    .await
                    .map_err(|e| host_error(&e))?;
                lua.to_value_with(&summary, lua_serialize_options())
            }
        })?;

    table.set("search", search_fn)?;
    table.set("get", get_fn)?;
    table.set("create", create_fn)?;
    table.set("update", update_fn)?;
    table.set("reprocess", reprocess_fn)?;
    Ok(table)
}

pub fn build_plugins_table(
    lua: &Lua,
    manifest: &LoadedManifest,
    engine: &PluginEngine,
    scope: HookScope<'_>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let access = Access::of(manifest, Permission::PluginsCall);
    let engine = engine.clone();
    let owner_id: Option<Arc<str>> = scope.owner_id.map(Arc::from);
    let call_stack: Arc<[String]> = scope
        .call_stack
        .iter()
        .chain([&manifest.manifest.id])
        .cloned()
        .collect();
    let (deadline, http_timeout) = (scope.deadline, scope.http_timeout);

    let action_fn = lua.create_async_function(
        move |lua, (plugin_id, action, input): (String, String, LuaValue)| {
            let engine = engine.clone();
            let owner_id = owner_id.clone();
            let call_stack = Arc::clone(&call_stack);
            async move {
                access.ensure()?;
                let owner_id = require_scope(owner_id, "plugins.action requires an owner scope")?;
                validate_plugin_call(&call_stack, &plugin_id, &action)?;
                let input: Option<Value> = lua.from_value(input)?;
                let ctx = PluginActionContext {
                    action,
                    input: input.unwrap_or_default(),
                    collections: Vec::new(),
                };
                let caller = HookScope {
                    owner_id: Some(&owner_id),
                    item_id: None,
                    deadline,
                    http_timeout,
                    call_stack: &call_stack,
                };
                match engine.run_nested_action(&plugin_id, &ctx, caller).await {
                    Ok(Value::Null) => Ok(LuaValue::Nil),
                    Ok(result) => lua.to_value_with(&result, lua_serialize_options()),
                    Err(PluginError::Timeout { .. }) if Instant::now() >= deadline => {
                        Err(mlua::Error::external(HostTrap::Timeout))
                    }
                    Err(err) => Err(host_error(&err)),
                }
            }
        },
    )?;
    table.set("action", action_fn)?;
    Ok(table)
}

fn validate_plugin_call(call_stack: &[String], plugin_id: &str, action: &str) -> mlua::Result<()> {
    let reject = |message: String| Err(mlua::Error::RuntimeError(message));
    if plugin_id.trim().is_empty() || action.trim().is_empty() {
        return reject("plugins.action requires a plugin id and an action".to_string());
    }
    if call_stack.iter().any(|caller| caller == plugin_id) {
        return reject(format!(
            "plugin call cycle: {} -> {plugin_id}",
            call_stack.join(" -> ")
        ));
    }
    if call_stack.len() >= MAX_PLUGIN_ACTION_DEPTH {
        return reject(format!(
            "plugin calls are limited to {MAX_PLUGIN_ACTION_DEPTH} plugins: {} -> {plugin_id}",
            call_stack.join(" -> ")
        ));
    }
    Ok(())
}

fn item_create_request(options: &Table) -> mlua::Result<ItemCreateRequest> {
    let source_url = optional_text(options, "source_url")?;
    let raw_text = optional_text(options, "raw_text")?;
    if source_url.is_none() && raw_text.is_none() {
        return Err(mlua::Error::RuntimeError(
            "items.create requires source_url or raw_text".to_string(),
        ));
    }
    let visibility = match optional_text(options, "visibility")? {
        Some(raw) => Visibility::parse(raw.trim())
            .ok_or_else(|| mlua::Error::RuntimeError(format!("invalid visibility: {raw}")))?,
        None => Visibility::default(),
    };
    Ok(ItemCreateRequest {
        source_url,
        raw_text,
        user_note: optional_text(options, "user_note")?,
        user_tags: optional_strings(options, "user_tags")?.unwrap_or_default(),
        visibility,
    })
}

fn item_update_request(patch: &Table) -> mlua::Result<ItemUpdateRequest> {
    Ok(ItemUpdateRequest {
        user_note: patch_text(patch, "user_note")?,
        user_title: patch_text(patch, "user_title")?,
        user_category: patch_text(patch, "user_category")?,
        user_tags: optional_strings(patch, "user_tags")?,
        removed_tags: optional_strings(patch, "removed_tags")?,
    })
}

fn optional_text(table: &Table, field: &str) -> mlua::Result<Option<String>> {
    match table.get::<LuaValue>(field)? {
        LuaValue::String(text) => {
            let text = text.to_str()?.to_string();
            Ok((!text.trim().is_empty()).then_some(text))
        }
        value if is_absent(&value) => Ok(None),
        other => Err(field_type_error(field, "a string", &other)),
    }
}

fn patch_text(table: &Table, field: &str) -> mlua::Result<PatchField<String>> {
    match table.get::<LuaValue>(field)? {
        LuaValue::Nil => Ok(PatchField::Missing),
        LuaValue::String(text) => {
            let text = text.to_str()?.to_string();
            if text.trim().is_empty() {
                Ok(PatchField::Null)
            } else {
                Ok(PatchField::Value(text))
            }
        }
        value if is_absent(&value) => Ok(PatchField::Null),
        other => Err(field_type_error(field, "a string or null", &other)),
    }
}

fn optional_strings(table: &Table, field: &str) -> mlua::Result<Option<Vec<String>>> {
    match table.get::<LuaValue>(field)? {
        value if is_absent(&value) => Ok(None),
        LuaValue::Table(list) => list
            .sequence_values::<String>()
            .collect::<mlua::Result<Vec<String>>>()
            .map(Some),
        other => Err(field_type_error(field, "a list of strings", &other)),
    }
}

fn is_absent(value: &LuaValue) -> bool {
    matches!(value, LuaValue::Nil) || *value == LuaValue::NULL
}

fn field_type_error(field: &str, expected: &str, value: &LuaValue) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "{field} must be {expected}, got {}",
        value.type_name()
    ))
}

fn items_search_request(options: Option<&Table>) -> mlua::Result<ItemsSearchRequest> {
    let limit = optional_field::<i64>(options, "limit")?
        .unwrap_or_else(|| i64::from(DEFAULT_ITEMS_SEARCH_LIMIT))
        .clamp(1, i64::from(MAX_ITEMS_SEARCH_LIMIT));
    Ok(ItemsSearchRequest {
        query: optional_field(options, "q")?.unwrap_or_default(),
        limit: u32::try_from(limit).unwrap_or(MAX_ITEMS_SEARCH_LIMIT),
        cursor: optional_field(options, "cursor")?,
    })
}

fn require_scope(scope: Option<Arc<str>>, message: &str) -> mlua::Result<Arc<str>> {
    scope.ok_or_else(|| mlua::Error::RuntimeError(message.to_string()))
}

fn blob_write_request(item_id: &str, options: &Table) -> mlua::Result<BlobWriteRequest> {
    Ok(BlobWriteRequest {
        item_id: item_id.to_string(),
        role: derived_blob_role(options.get::<Option<String>>("role")?)?,
        mime_type: options.get("mime_type")?,
        bytes: options.get::<LuaString>("bytes")?.as_bytes().to_vec(),
        filename: options.get("filename")?,
        width: options.get("width")?,
        height: options.get("height")?,
    })
}

fn derived_blob_role(raw: Option<String>) -> mlua::Result<BlobRole> {
    let Some(raw) = raw else {
        return Ok(BlobRole::Preview);
    };
    match BlobRole::parse(&raw) {
        Some(BlobRole::Original) => Err(mlua::Error::RuntimeError(
            "plugins must not write blobs with role original".to_string(),
        )),
        Some(role) => Ok(role),
        None => Err(mlua::Error::RuntimeError(format!(
            "unknown blob role: {raw}"
        ))),
    }
}

fn clamped_timeout(
    options: Option<&Table>,
    max_timeout: Duration,
    deadline: Instant,
) -> mlua::Result<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(mlua::Error::external(HostTrap::Timeout));
    }
    Ok(optional_field::<u64>(options, "timeout_ms")?
        .map_or(max_timeout, Duration::from_millis)
        .min(max_timeout)
        .min(remaining))
}

fn optional_field<T: mlua::FromLua>(
    options: Option<&Table>,
    field: &str,
) -> mlua::Result<Option<T>> {
    options.map_or(Ok(None), |table| table.get(field))
}

async fn run_blocking<T, F>(work: F) -> mlua::Result<T>
where
    F: FnOnce() -> Result<T, PluginError> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| mlua::Error::RuntimeError(format!("native transform aborted: {err}")))?
        .map_err(|e| host_error(&e))
}

fn host_error(err: &PluginError) -> mlua::Error {
    mlua::Error::RuntimeError(err.to_string())
}
