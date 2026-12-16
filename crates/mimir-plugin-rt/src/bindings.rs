use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mimir_protocol::BlobRole;
use mlua::serde::DeserializeOptions;
use mlua::{Lua, LuaSerdeExt, LuaString, Table, Value as LuaValue};
use serde_json::Value;

use crate::ai::{AiImage, AiPolicy, AiStructuredRequest, SchemaSpec};
use crate::error::PluginError;
use crate::host::{BlobWriteRequest, HostBridge, HttpPolicy, HttpRequest};
use crate::html;
use crate::image_ops::{
    self, DEFAULT_THUMBNAIL_DIMENSION, MAX_THUMBNAIL_DIMENSION, ThumbnailFormat, ThumbnailOptions,
};
use crate::manifest::{LoadedManifest, Permission};
use crate::runtime::{HostTrap, RuntimeConfig, lua_serialize_options};

#[derive(Debug, Clone, Copy)]
pub struct HookScope<'a> {
    pub owner_id: Option<&'a str>,
    pub item_id: Option<&'a str>,
    pub deadline: Instant,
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

const MAX_AI_IMAGES: usize = 4;
const MAX_AI_IMAGE_BYTES: usize = 8 * 1024 * 1024;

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
    deadline: Instant,
) -> mlua::Result<Table> {
    let binding = Arc::new(HttpBinding {
        access: Access::of(manifest, Permission::Network),
        host: Arc::clone(host),
        policy: HttpPolicy {
            allowed_hosts: manifest.manifest.allowed_hosts.clone(),
            max_redirects: config.http_max_redirects,
            allow_private_ips: config.allow_private_ips,
        },
        max_timeout: config.http_timeout,
        max_bytes: config.http_max_response_bytes,
        deadline,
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

struct AiBinding {
    access: Access,
    host: Arc<dyn HostBridge>,
    policy: AiPolicy,
    max_timeout: Duration,
    deadline: Instant,
}

impl AiBinding {
    async fn structured(&self, lua: &Lua, options: &Table) -> mlua::Result<LuaValue> {
        self.access.ensure()?;
        let request = AiStructuredRequest {
            base_url: options.get("base_url")?,
            model: options.get("model")?,
            api_key: self.resolve_api_key(options)?,
            system: options.get("system")?,
            prompt: options.get("prompt")?,
            images: ai_images(options.get("images")?)?,
            schema: schema_spec(lua, options.get("schema")?)?,
            temperature: options.get("temperature")?,
            max_tokens: options.get("max_tokens")?,
            timeout: clamped_timeout(Some(options), self.max_timeout, self.deadline)?,
        };
        let output = self
            .host
            .ai_structured(request, &self.policy)
            .await
            .map_err(|e| host_error(&e))?;
        lua.to_value_with(&output, lua_serialize_options())
    }

    fn resolve_api_key(&self, options: &Table) -> mlua::Result<Option<String>> {
        let env_name = options.get::<Option<String>>("api_key_env")?;
        let env_name = env_name.as_deref().map_or_default(str::trim);
        if env_name.is_empty() {
            let api_key = options.get::<Option<String>>("api_key")?;
            return Ok(api_key
                .map(|key| key.trim().to_string())
                .filter(|key| !key.is_empty()));
        }
        let secret = self.host.env_var(env_name).unwrap_or_default();
        let secret = secret.trim();
        if secret.is_empty() {
            return Err(mlua::Error::RuntimeError(format!(
                "missing api key in environment variable {env_name}"
            )));
        }
        Ok(Some(secret.to_string()))
    }
}

fn ai_images(images: Option<Table>) -> mlua::Result<Vec<AiImage>> {
    let Some(images) = images else {
        return Ok(Vec::new());
    };
    if images.raw_len() > MAX_AI_IMAGES {
        return Err(invalid_images(format!(
            "at most {MAX_AI_IMAGES} images are allowed"
        )));
    }
    images
        .sequence_values::<Table>()
        .map(|image| ai_image(&image?))
        .collect()
}

fn ai_image(image: &Table) -> mlua::Result<AiImage> {
    let mime_type: String = image.get("mime_type")?;
    if !is_image_mime(&mime_type) {
        return Err(invalid_images(format!(
            "mime_type must be an image type, got `{mime_type}`"
        )));
    }
    let data: LuaString = image.get("data")?;
    let data = data.as_bytes();
    if data.is_empty() {
        return Err(invalid_images("data must not be empty"));
    }
    if data.len() > MAX_AI_IMAGE_BYTES {
        return Err(invalid_images(format!(
            "data exceeds {MAX_AI_IMAGE_BYTES} bytes"
        )));
    }
    Ok(AiImage {
        mime_type,
        data: data.to_vec(),
    })
}

fn is_image_mime(mime_type: &str) -> bool {
    mime_type.strip_prefix("image/").is_some_and(|subtype| {
        !subtype.is_empty()
            && subtype
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
    })
}

fn invalid_images(message: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::RuntimeError(format!("invalid images: {message}"))
}

fn schema_spec(lua: &Lua, schema: LuaValue) -> mlua::Result<SchemaSpec> {
    let options = DeserializeOptions::new().detect_mixed_tables(true);
    let raw: Value = lua
        .from_value_with(schema, options)
        .map_err(|e| mlua::Error::RuntimeError(format!("invalid schema: {e}")))?;
    SchemaSpec::parse(&raw).map_err(|e| host_error(&e))
}

pub fn build_ai_table(
    lua: &Lua,
    manifest: &LoadedManifest,
    host: &Arc<dyn HostBridge>,
    config: &RuntimeConfig,
    deadline: Instant,
) -> mlua::Result<Table> {
    let binding = Arc::new(AiBinding {
        access: Access::of(manifest, Permission::AiCall),
        host: Arc::clone(host),
        policy: AiPolicy {
            allowed_hosts: manifest.manifest.allowed_hosts.clone(),
            max_response_bytes: config.http_max_response_bytes,
        },
        max_timeout: config.async_timeout,
        deadline,
    });
    let table = lua.create_table()?;
    let structured_fn = lua.create_async_function(move |lua, options: Table| {
        let binding = Arc::clone(&binding);
        async move { binding.structured(&lua, &options).await }
    })?;
    table.set("structured", structured_fn)?;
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
