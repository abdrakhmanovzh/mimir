use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mimir_protocol::{Actor, ItemDetail, JobStage, PluginInfo};
use mlua::chunk::{ChunkMode, Compiler};
use mlua::serde::{DeserializeOptions, SerializeOptions};
use mlua::{Function, Lua, LuaOptions, LuaSerdeExt, StdLib, Table, Value as LuaValue, VmState};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::bindings::{
    HookScope, build_base64_table, build_blobs_table, build_html_table, build_http_table,
    build_image_table, build_items_table, build_json_table, build_plugins_table,
};
use crate::client_ui::{
    ClientCommand, ClientCommandsContext, ClientPreviewOutput, PluginCommand, PluginPreview,
    validate_commands,
};
use crate::error::{PluginError, PluginResult};
use crate::host::{
    AuthRequest, DefaultHostBridge, EnrichmentOutput, HookContext, HostBridge, IngestDraft,
    ItemUpdatedContext, PluginActionContext,
};
use crate::manifest::{
    ConfigFieldType, EmbeddedPlugin, HookName, LoadedManifest, MANIFEST_FILENAME, Permission,
    PluginTarget,
};

const DEFAULT_MEMORY_LIMIT: usize = 32 * 1024 * 1024;
const DEFAULT_SYNC_TIMEOUT: Duration = Duration::from_millis(200);
const DEFAULT_ASYNC_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_ACTION_TIMEOUT: Duration = Duration::from_secs(90);
const DEFAULT_HTTP_MAX_RESPONSE_BYTES: usize = 10 * 1024 * 1024;
const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_HTTP_MAX_REDIRECTS: usize = 5;

pub(crate) const fn lua_serialize_options() -> SerializeOptions {
    SerializeOptions::new().serialize_none_to_null(false)
}

const fn lua_deserialize_options(hook: HookName) -> DeserializeOptions {
    let is_client_ui = matches!(hook, HookName::UiCommands | HookName::UiPreview);
    DeserializeOptions::new().encode_empty_tables_as_array(is_client_ui)
}

#[derive(Debug, Error)]
pub(crate) enum HostTrap {
    #[error("plugin execution timed out")]
    Timeout,
    #[error("permission denied: {}", .0.as_str())]
    PermissionDenied(Permission),
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub embedded_plugins: Vec<EmbeddedPlugin>,
    pub plugin_dirs: Vec<PathBuf>,
    pub enabled: Option<Vec<String>>,
    pub target: PluginTarget,
    pub plugin_configs: BTreeMap<String, Map<String, Value>>,
    pub sync_timeout: Duration,
    pub async_timeout: Duration,
    pub action_timeout: Duration,
    pub memory_limit_bytes: usize,
    pub http_max_response_bytes: usize,
    pub http_timeout: Duration,
    pub http_max_redirects: usize,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            embedded_plugins: Vec::new(),
            plugin_dirs: Vec::new(),
            enabled: None,
            target: PluginTarget::Server,
            plugin_configs: BTreeMap::new(),
            sync_timeout: DEFAULT_SYNC_TIMEOUT,
            async_timeout: DEFAULT_ASYNC_TIMEOUT,
            action_timeout: DEFAULT_ACTION_TIMEOUT,
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT,
            http_max_response_bytes: DEFAULT_HTTP_MAX_RESPONSE_BYTES,
            http_timeout: DEFAULT_HTTP_TIMEOUT,
            http_max_redirects: DEFAULT_HTTP_MAX_REDIRECTS,
        }
    }
}

#[derive(Clone)]
struct LoadedPlugin {
    loaded: LoadedManifest,
    bytecode: Arc<Vec<u8>>,
    config: Arc<Value>,
    enabled: bool,
}

#[derive(Clone)]
pub(crate) struct PluginEngine {
    config: Arc<RuntimeConfig>,
    host: Arc<dyn HostBridge>,
    plugins: Arc<HashMap<String, LoadedPlugin>>,
}

pub struct PluginRegistry {
    engine: PluginEngine,
    ordered_enabled: Vec<String>,
}

impl PluginRegistry {
    pub fn load(config: RuntimeConfig, host: Arc<dyn HostBridge>) -> PluginResult<Self> {
        let (registry, failures) = Self::load_available(config, host);
        match failures.into_iter().next() {
            Some((_, err)) => Err(err),
            None => Ok(registry),
        }
    }

    #[must_use]
    pub fn load_available(
        config: RuntimeConfig,
        host: Arc<dyn HostBridge>,
    ) -> (Self, Vec<(String, PluginError)>) {
        let (discovered, mut failures) = discover_manifests(&config);
        let engine = PluginEngine::without_plugins(config, host);

        let enabled_filter: Option<HashSet<&str>> = engine
            .config
            .enabled
            .as_ref()
            .map(|list| list.iter().map(String::as_str).collect());

        let mut plugins = HashMap::with_capacity(discovered.len());
        for (id, loaded) in discovered {
            let is_enabled = enabled_filter
                .as_ref()
                .is_none_or(|set| set.contains(id.as_str()));

            let plugin = if is_enabled {
                match prepare_plugin(loaded, &engine) {
                    Ok(plugin) => plugin,
                    Err(err) => {
                        failures.push((id, err));
                        continue;
                    }
                }
            } else {
                LoadedPlugin {
                    loaded,
                    bytecode: Arc::default(),
                    config: Arc::new(Value::Object(Map::new())),
                    enabled: false,
                }
            };

            plugins.insert(id, plugin);
        }
        failures.sort_by(|a, b| a.0.cmp(&b.0));

        let mut enabled_entries: Vec<(i32, String)> = plugins
            .values()
            .filter(|plugin| plugin.enabled)
            .map(|plugin| {
                let manifest = &plugin.loaded.manifest;
                (manifest.priority, manifest.id.clone())
            })
            .collect();
        enabled_entries.sort();
        let ordered_enabled = enabled_entries.into_iter().map(|(_, id)| id).collect();

        let registry = Self {
            engine: PluginEngine {
                plugins: Arc::new(plugins),
                ..engine
            },
            ordered_enabled,
        };
        (registry, failures)
    }

    pub fn reload(&mut self) -> PluginResult<()> {
        *self = self.reloaded()?;
        Ok(())
    }

    pub fn reloaded(&self) -> PluginResult<Self> {
        Self::load(
            RuntimeConfig::clone(&self.engine.config),
            Arc::clone(&self.engine.host),
        )
    }

    pub fn reload_with(
        &self,
        enabled: Option<Vec<String>>,
        plugin_configs: BTreeMap<String, Map<String, Value>>,
    ) -> PluginResult<Self> {
        let config = RuntimeConfig {
            enabled,
            plugin_configs,
            ..RuntimeConfig::clone(&self.engine.config)
        };
        Self::load(config, Arc::clone(&self.engine.host))
    }

    #[must_use]
    pub fn runtime_config(&self) -> &RuntimeConfig {
        &self.engine.config
    }

    #[must_use]
    pub fn list_plugins(&self) -> Vec<PluginInfo> {
        let mut list: Vec<PluginInfo> = self
            .engine
            .plugins
            .values()
            .map(|p| self.info_of(p))
            .collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }

    #[must_use]
    pub fn plugin_info(&self, id: &str) -> Option<PluginInfo> {
        self.engine.plugins.get(id).map(|p| self.info_of(p))
    }

    pub fn validate_config(&self, id: &str, overrides: &Map<String, Value>) -> PluginResult<()> {
        self.engine
            .plugins
            .get(id)
            .ok_or_else(|| PluginError::NotFound(id.to_string()))?
            .loaded
            .validate_overrides(overrides)
    }

    fn info_of(&self, plugin: &LoadedPlugin) -> PluginInfo {
        let config = match plugin.config.as_ref() {
            Value::Object(resolved) if plugin.enabled => resolved.clone(),
            _ => plugin.loaded.effective_config(
                self.engine
                    .config
                    .plugin_configs
                    .get(&plugin.loaded.manifest.id),
            ),
        };
        plugin.loaded.to_plugin_info(plugin.enabled, &config)
    }

    #[must_use]
    pub fn enabled_ids(&self) -> &[String] {
        &self.ordered_enabled
    }

    #[must_use]
    pub fn plugins_for_hook(&self, hook: HookName) -> Vec<String> {
        self.ordered_enabled
            .iter()
            .filter(|id| {
                self.engine
                    .plugins
                    .get(*id)
                    .is_some_and(|p| p.enabled && p.loaded.has_hook(hook))
            })
            .cloned()
            .collect()
    }

    pub async fn resolve_auth(
        &self,
        plugin_id: &str,
        request: &AuthRequest,
    ) -> PluginResult<Option<Actor>> {
        let plugin = self.engine.get_enabled_plugin(plugin_id)?;
        if !plugin.loaded.has_permission(Permission::AuthProvide) {
            return Err(PluginError::PermissionDenied {
                plugin: plugin_id.to_string(),
                permission: Permission::AuthProvide.as_str().to_string(),
            });
        }
        if !plugin.loaded.has_hook(HookName::AuthResolve) {
            return Err(PluginError::Manifest {
                plugin: plugin_id.to_string(),
                message: "plugin does not declare auth.resolve hook".to_string(),
            });
        }

        self.engine
            .invoke_hook(
                plugin,
                HookName::AuthResolve,
                HookScope {
                    owner_id: None,
                    item_id: None,
                    deadline: Instant::now() + self.engine.config.sync_timeout,
                    http_timeout: self.engine.config.http_timeout,
                    call_stack: &[],
                },
                request,
            )
            .await
    }

    pub async fn run_ingest_before(&self, mut draft: IngestDraft) -> PluginResult<IngestDraft> {
        let expected_owner = draft.owner_id.clone();

        for plugin_id in self.plugins_for_hook(HookName::ItemIngestBefore) {
            let plugin = self.engine.get_enabled_plugin(&plugin_id)?;
            let updated: Option<IngestDraft> = self
                .engine
                .invoke_hook(
                    plugin,
                    HookName::ItemIngestBefore,
                    HookScope {
                        owner_id: Some(&expected_owner),
                        item_id: None,
                        deadline: Instant::now() + self.engine.config.sync_timeout,
                        http_timeout: self.engine.config.http_timeout,
                        call_stack: &[],
                    },
                    &draft,
                )
                .await?;
            if let Some(next) = updated {
                if next.owner_id != expected_owner {
                    return Err(PluginError::InvalidOutput {
                        plugin: plugin_id,
                        hook: HookName::ItemIngestBefore.as_str().to_string(),
                        message: "plugin must not modify draft.owner_id".to_string(),
                    });
                }
                draft = next;
            }
        }
        Ok(draft)
    }

    pub async fn run_enrichment_hook(
        &self,
        plugin_id: &str,
        stage: JobStage,
        ctx: &HookContext,
    ) -> PluginResult<Option<EnrichmentOutput>> {
        let hook = match stage {
            JobStage::Extract => HookName::ItemExtract,
            JobStage::Classify => HookName::ItemClassify,
            JobStage::Post => HookName::ItemPost,
        };
        let plugin = self.engine.get_enabled_plugin(plugin_id)?;
        if !plugin.loaded.has_hook(hook) {
            return Ok(None);
        }

        self.engine
            .invoke_hook(
                plugin,
                hook,
                HookScope {
                    owner_id: Some(&ctx.item.owner_id),
                    item_id: Some(&ctx.item.id),
                    deadline: Instant::now() + self.engine.config.async_timeout,
                    http_timeout: self.engine.config.http_timeout,
                    call_stack: &[],
                },
                ctx,
            )
            .await
    }

    pub async fn run_action_hook(
        &self,
        plugin_id: &str,
        owner_id: &str,
        ctx: &PluginActionContext,
    ) -> PluginResult<Value> {
        let scope = HookScope {
            owner_id: Some(owner_id),
            item_id: None,
            deadline: Instant::now() + self.engine.config.action_timeout,
            http_timeout: self.engine.config.action_timeout,
            call_stack: &[],
        };
        self.engine.run_action(plugin_id, ctx, scope).await
    }

    pub async fn run_deleted_hooks(
        &self,
        item_id: &str,
        owner_id: &str,
    ) -> Vec<(String, PluginError)> {
        let payload = serde_json::json!({
            "item_id": item_id,
            "owner_id": owner_id,
        });
        let mut errors = Vec::new();

        for plugin_id in self.plugins_for_hook(HookName::ItemDeleted) {
            let Ok(plugin) = self.engine.get_enabled_plugin(&plugin_id) else {
                continue;
            };
            let res: PluginResult<Option<Value>> = self
                .engine
                .invoke_hook(
                    plugin,
                    HookName::ItemDeleted,
                    HookScope {
                        owner_id: Some(owner_id),
                        item_id: None,
                        deadline: Instant::now() + self.engine.config.async_timeout,
                        http_timeout: self.engine.config.http_timeout,
                        call_stack: &[],
                    },
                    &payload,
                )
                .await;
            if let Err(err) = res {
                errors.push((plugin_id, err));
            }
        }

        errors
    }

    pub async fn run_updated_hooks(&self, ctx: &ItemUpdatedContext) -> Vec<(String, PluginError)> {
        let mut errors = Vec::new();

        for plugin_id in self.plugins_for_hook(HookName::ItemUpdated) {
            let Ok(plugin) = self.engine.get_enabled_plugin(&plugin_id) else {
                continue;
            };
            let res: PluginResult<Option<Value>> = self
                .engine
                .invoke_hook(
                    plugin,
                    HookName::ItemUpdated,
                    HookScope {
                        owner_id: Some(&ctx.item.owner_id),
                        item_id: Some(&ctx.item.id),
                        deadline: Instant::now() + self.engine.config.async_timeout,
                        http_timeout: self.engine.config.http_timeout,
                        call_stack: &[],
                    },
                    ctx,
                )
                .await;
            if let Err(err) = res {
                errors.push((plugin_id, err));
            }
        }

        errors
    }

    pub async fn run_ui_commands(
        &self,
        ctx: &ClientCommandsContext,
    ) -> (Vec<PluginCommand>, Vec<(String, PluginError)>) {
        let mut commands = Vec::new();
        let mut errors = Vec::new();

        for plugin_id in self.plugins_for_hook(HookName::UiCommands) {
            match self.ui_commands_of(&plugin_id, ctx).await {
                Ok(provided) => {
                    commands.extend(provided.into_iter().map(|command| PluginCommand {
                        plugin_id: plugin_id.clone(),
                        command,
                    }));
                }
                Err(err) => errors.push((plugin_id, err)),
            }
        }

        (commands, errors)
    }

    pub async fn run_ui_preview(
        &self,
        item: &ItemDetail,
    ) -> (Option<PluginPreview>, Vec<(String, PluginError)>) {
        let mut errors = Vec::new();

        for plugin_id in self.plugins_for_hook(HookName::UiPreview) {
            let output: PluginResult<Option<ClientPreviewOutput>> = self
                .invoke_ui_hook(
                    &plugin_id,
                    HookName::UiPreview,
                    Permission::UiPreview,
                    Some(item),
                    item,
                )
                .await;
            match output {
                Ok(Some(preview)) if !preview.blocks.is_empty() => {
                    return (Some(PluginPreview { plugin_id, preview }), errors);
                }
                Ok(_) => {}
                Err(err) => errors.push((plugin_id, err)),
            }
        }

        (None, errors)
    }

    async fn ui_commands_of(
        &self,
        plugin_id: &str,
        ctx: &ClientCommandsContext,
    ) -> PluginResult<Vec<ClientCommand>> {
        let commands: Vec<ClientCommand> = self
            .invoke_ui_hook(
                plugin_id,
                HookName::UiCommands,
                Permission::UiCommands,
                ctx.selected_item.as_ref(),
                ctx,
            )
            .await?
            .unwrap_or_default();
        validate_commands(&commands).map_err(|message| PluginError::InvalidOutput {
            plugin: plugin_id.to_string(),
            hook: HookName::UiCommands.as_str().to_string(),
            message,
        })?;
        Ok(commands)
    }

    async fn invoke_ui_hook<A, R>(
        &self,
        plugin_id: &str,
        hook: HookName,
        permission: Permission,
        item: Option<&ItemDetail>,
        arg: &A,
    ) -> PluginResult<Option<R>>
    where
        A: Serialize + Sync,
        R: DeserializeOwned,
    {
        let plugin = self.engine.get_enabled_plugin(plugin_id)?;
        if !plugin.loaded.has_permission(permission) {
            return Err(PluginError::PermissionDenied {
                plugin: plugin_id.to_string(),
                permission: permission.as_str().to_string(),
            });
        }
        let scope = HookScope {
            owner_id: item.map(|item| item.summary.owner_id.as_str()),
            item_id: item.map(|item| item.summary.id.as_str()),
            deadline: Instant::now() + self.engine.config.sync_timeout,
            http_timeout: self.engine.config.http_timeout,
            call_stack: &[],
        };
        let output: Option<Value> = self.engine.invoke_hook(plugin, hook, scope, arg).await?;
        output
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| PluginError::InvalidOutput {
                plugin: plugin_id.to_string(),
                hook: hook.as_str().to_string(),
                message: e.to_string(),
            })
    }
}

impl PluginEngine {
    fn without_plugins(config: RuntimeConfig, host: Arc<dyn HostBridge>) -> Self {
        Self {
            config: Arc::new(config),
            host,
            plugins: Arc::default(),
        }
    }

    pub(crate) async fn run_nested_action(
        &self,
        plugin_id: &str,
        ctx: &PluginActionContext,
        caller: HookScope<'_>,
    ) -> PluginResult<Value> {
        let now = Instant::now();
        let deadline = caller.deadline.min(now + self.config.action_timeout);
        let scope = HookScope {
            item_id: None,
            deadline,
            http_timeout: deadline.saturating_duration_since(now),
            ..caller
        };
        self.run_action(plugin_id, ctx, scope).await
    }

    async fn run_action(
        &self,
        plugin_id: &str,
        ctx: &PluginActionContext,
        scope: HookScope<'_>,
    ) -> PluginResult<Value> {
        let plugin = self.get_enabled_plugin(plugin_id)?;
        if !plugin.loaded.has_hook(HookName::PluginAction) {
            return Err(PluginError::Manifest {
                plugin: plugin_id.to_string(),
                message: "plugin does not declare plugin.action hook".to_string(),
            });
        }
        let result: Option<Value> = self
            .invoke_hook(plugin, HookName::PluginAction, scope, ctx)
            .await?;
        Ok(result.unwrap_or_default())
    }

    fn get_enabled_plugin(&self, plugin_id: &str) -> PluginResult<&LoadedPlugin> {
        let Some(plugin) = self.plugins.get(plugin_id) else {
            return Err(PluginError::NotFound(plugin_id.to_string()));
        };
        if !plugin.enabled {
            return Err(PluginError::NotFound(format!("{plugin_id} (disabled)")));
        }
        Ok(plugin)
    }

    async fn invoke_hook<A, R>(
        &self,
        plugin: &LoadedPlugin,
        hook: HookName,
        scope: HookScope<'_>,
        arg: &A,
    ) -> PluginResult<Option<R>>
    where
        A: Serialize + Sync,
        R: DeserializeOwned,
    {
        let plugin_id = &plugin.loaded.manifest.id;
        let hook_name = hook.as_str();

        let lua = build_sandboxed_vm(plugin, self, scope)?;

        let hooks_table = load_hooks_table(&lua, plugin)?;
        let Some(func) = hooks_table
            .get::<Option<Function>>(hook_name)
            .map_err(|e| map_lua_err(plugin_id, hook_name, &e))?
        else {
            return Ok(None);
        };

        let lua_arg = lua
            .to_value_with(arg, lua_serialize_options())
            .map_err(|e| map_lua_err(plugin_id, hook_name, &e))?;

        let remaining = scope.deadline.saturating_duration_since(Instant::now());
        let raw_result = tokio::time::timeout(remaining, func.call_async::<LuaValue>(lua_arg))
            .await
            .map_err(|_| PluginError::Timeout {
                plugin: plugin_id.clone(),
                hook: hook_name.to_string(),
            })?
            .map_err(|e| map_lua_err(plugin_id, hook_name, &e))?;

        if matches!(raw_result, LuaValue::Nil) {
            return Ok(None);
        }

        let decoded: R = lua
            .from_value_with(raw_result, lua_deserialize_options(hook))
            .map_err(|e| PluginError::InvalidOutput {
                plugin: plugin_id.clone(),
                hook: hook_name.to_string(),
                message: e.to_string(),
            })?;

        Ok(Some(decoded))
    }
}

fn discover_manifests(
    config: &RuntimeConfig,
) -> (HashMap<String, LoadedManifest>, Vec<(String, PluginError)>) {
    let mut discovered = HashMap::new();
    let mut failures = Vec::new();
    let mut register = |origin: String, loaded: PluginResult<LoadedManifest>| match loaded {
        Ok(loaded) if target_matches(loaded.manifest.target, config.target) => {
            discovered.insert(loaded.manifest.id.clone(), loaded);
        }
        Ok(_) => {}
        Err(err) => failures.push((origin, err)),
    };

    for plugin in &config.embedded_plugins {
        register(
            "embedded".to_string(),
            LoadedManifest::from_embedded(plugin),
        );
    }
    for root in config.plugin_dirs.iter().filter(|root| root.is_dir()) {
        match discover_plugin_dirs(root) {
            Ok(dirs) => {
                for dir in dirs {
                    let origin = dir.file_name().unwrap_or(dir.as_os_str());
                    register(
                        origin.to_string_lossy().into_owned(),
                        LoadedManifest::load_from_dir(&dir),
                    );
                }
            }
            Err(err) => register(root.display().to_string(), Err(err)),
        }
    }

    (discovered, failures)
}

fn discover_plugin_dirs(root: &Path) -> PluginResult<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    let entries =
        std::fs::read_dir(root).map_err(|e| PluginError::Io(format!("{}: {e}", root.display())))?;

    for entry in entries {
        let entry = entry.map_err(|e| PluginError::Io(e.to_string()))?;
        let path = entry.path();
        if path.is_dir() && path.join(MANIFEST_FILENAME).is_file() {
            dirs.push(path);
        }
    }

    dirs.sort();
    Ok(dirs)
}

const fn target_matches(plugin_target: PluginTarget, host_target: PluginTarget) -> bool {
    matches!(
        (plugin_target, host_target),
        (PluginTarget::Both, _)
            | (_, PluginTarget::Both)
            | (PluginTarget::Server, PluginTarget::Server)
            | (PluginTarget::Client, PluginTarget::Client)
    )
}

fn prepare_plugin(loaded: LoadedManifest, engine: &PluginEngine) -> PluginResult<LoadedPlugin> {
    let overrides = engine.config.plugin_configs.get(&loaded.manifest.id);
    let resolved_config = loaded.resolve_config(overrides)?;
    prepare_with_config(loaded, resolved_config, engine).map(|(plugin, _)| plugin)
}

fn prepare_with_config(
    loaded: LoadedManifest,
    resolved_config: Value,
    engine: &PluginEngine,
) -> PluginResult<(LoadedPlugin, Vec<String>)> {
    let source = loaded.source.read()?;
    let bytecode = compile_source(&loaded.manifest.id, &source)?;
    let plugin = LoadedPlugin {
        loaded,
        bytecode: Arc::new(bytecode),
        config: Arc::new(resolved_config),
        enabled: true,
    };
    let functions = verify_plugin_loads(&plugin, engine)?;
    Ok((plugin, functions))
}

fn compile_source(plugin_id: &str, source: &str) -> PluginResult<Vec<u8>> {
    if source.bytes().next().is_some_and(|b| b < b'\t') {
        return Err(PluginError::Manifest {
            plugin: plugin_id.to_string(),
            message: "entry script must be Luau source text, not precompiled bytecode".to_string(),
        });
    }
    Compiler::new()
        .compile(source)
        .map_err(|e| map_lua_err(plugin_id, "init", &e))
}

fn verify_plugin_loads(plugin: &LoadedPlugin, engine: &PluginEngine) -> PluginResult<Vec<String>> {
    let scope = HookScope {
        owner_id: None,
        item_id: None,
        deadline: Instant::now() + engine.config.sync_timeout,
        http_timeout: engine.config.http_timeout,
        call_stack: &[],
    };
    let lua = build_sandboxed_vm(plugin, engine, scope)?;
    let table = load_hooks_table(&lua, plugin)?;
    let mut functions = Vec::new();
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (key, value) = pair.map_err(|e| map_lua_err(&plugin.loaded.manifest.id, "init", &e))?;
        if let (LuaValue::String(name), LuaValue::Function(_)) = (key, value) {
            functions.push(name.to_string_lossy());
        }
    }
    Ok(functions)
}

pub fn check_plugin_dir(dir: &Path) -> PluginResult<PluginInfo> {
    let loaded = LoadedManifest::load_from_dir(dir)?;
    let plugin_id = loaded.manifest.id.clone();
    let placeholders: Map<String, Value> = loaded
        .manifest
        .config_schema
        .iter()
        .filter(|(_, spec)| spec.required && spec.default.is_none())
        .map(|(key, spec)| (key.clone(), placeholder_value(spec.field_type)))
        .collect();
    let resolved = loaded.resolve_config(Some(&placeholders))?;
    let engine =
        PluginEngine::without_plugins(RuntimeConfig::default(), Arc::new(DefaultHostBridge));
    let (plugin, functions) = prepare_with_config(loaded, resolved, &engine)?;
    for hook in &plugin.loaded.manifest.hooks {
        if !functions.iter().any(|name| name == hook.as_str()) {
            return Err(PluginError::Manifest {
                plugin: plugin_id,
                message: format!(
                    "declared hook `{}` is not returned by entry script",
                    hook.as_str()
                ),
            });
        }
    }
    let effective = plugin.loaded.effective_config(None);
    Ok(plugin.loaded.to_plugin_info(true, &effective))
}

fn placeholder_value(field_type: ConfigFieldType) -> Value {
    match field_type {
        ConfigFieldType::String => Value::String(String::new()),
        ConfigFieldType::Number => Value::from(0),
        ConfigFieldType::Boolean => Value::Bool(false),
        ConfigFieldType::StringArray => Value::Array(Vec::new()),
        ConfigFieldType::Object => Value::Object(Map::new()),
    }
}

fn load_hooks_table(lua: &Lua, plugin: &LoadedPlugin) -> PluginResult<Table> {
    let plugin_id = &plugin.loaded.manifest.id;
    let value: LuaValue = lua
        .load(plugin.bytecode.as_slice())
        .set_name(plugin.loaded.manifest.entry.as_str())
        .set_mode(ChunkMode::Binary)
        .eval()
        .map_err(|e| map_lua_err(plugin_id, "init", &e))?;

    match value {
        LuaValue::Table(table) => Ok(table),
        _ => Err(PluginError::InvalidOutput {
            plugin: plugin_id.clone(),
            hook: "init".to_string(),
            message: "plugin entrypoint must return a table of hook functions".to_string(),
        }),
    }
}

fn build_sandboxed_vm(
    plugin: &LoadedPlugin,
    engine: &PluginEngine,
    scope: HookScope<'_>,
) -> PluginResult<Lua> {
    let plugin_id = &plugin.loaded.manifest.id;
    build_sandboxed_vm_inner(plugin, engine, scope).map_err(|e| PluginError::Runtime {
        plugin: plugin_id.clone(),
        message: e.to_string(),
    })
}

fn build_sandboxed_vm_inner(
    plugin: &LoadedPlugin,
    engine: &PluginEngine,
    scope: HookScope<'_>,
) -> mlua::Result<Lua> {
    let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::default())?;
    lua.set_memory_limit(engine.config.memory_limit_bytes)?;

    let deadline = scope.deadline;
    lua.set_interrupt(move |_| {
        if Instant::now() >= deadline {
            Err(mlua::Error::external(HostTrap::Timeout))
        } else {
            Ok(VmState::Continue)
        }
    });

    let mimir_table = build_mimir_global(&lua, plugin, engine, scope)?;
    let globals = lua.globals();
    globals.set("require", LuaValue::Nil)?;
    globals.set("mimir", mimir_table)?;
    lua.sandbox(true)?;

    Ok(lua)
}

fn build_mimir_global(
    lua: &Lua,
    plugin: &LoadedPlugin,
    engine: &PluginEngine,
    scope: HookScope<'_>,
) -> mlua::Result<Table> {
    let plugin_id = plugin.loaded.manifest.id.as_str();
    let host = &engine.host;
    let mimir = lua.create_table()?;

    mimir.set("plugin_id", plugin_id)?;
    mimir.set(
        "config",
        lua.to_value_with(plugin.config.as_ref(), lua_serialize_options())?,
    )?;
    mimir.set("log", build_log_table(lua, plugin_id, host)?)?;
    mimir.set("crypto", build_crypto_table(lua)?)?;
    mimir.set(
        "env",
        build_env_table(lua, plugin.loaded.has_permission(Permission::EnvRead), host)?,
    )?;
    mimir.set(
        "kv",
        build_kv_table(
            lua,
            plugin_id,
            scope.owner_id,
            plugin.loaded.has_permission(Permission::Kv),
            host,
        )?,
    )?;
    mimir.set(
        "http",
        build_http_table(lua, &plugin.loaded, host, &engine.config, scope)?,
    )?;
    mimir.set("json", build_json_table(lua)?)?;
    mimir.set("base64", build_base64_table(lua)?)?;
    mimir.set("html", build_html_table(lua)?)?;
    mimir.set("image", build_image_table(lua)?)?;
    mimir.set(
        "blobs",
        build_blobs_table(lua, &plugin.loaded, host, scope)?,
    )?;
    mimir.set(
        "items",
        build_items_table(lua, &plugin.loaded, host, scope)?,
    )?;
    mimir.set(
        "plugins",
        build_plugins_table(lua, &plugin.loaded, engine, scope)?,
    )?;

    Ok(mimir)
}

fn build_log_table(lua: &Lua, plugin_id: &str, host: &Arc<dyn HostBridge>) -> mlua::Result<Table> {
    let table = lua.create_table()?;

    for level in ["debug", "info", "warn", "error"] {
        let host_clone = Arc::clone(host);
        let pid = plugin_id.to_string();
        let func = lua.create_function(move |_, msg: String| {
            host_clone.log(&pid, level, &msg);
            Ok(())
        })?;
        table.set(level, func)?;
    }

    Ok(table)
}

fn build_crypto_table(lua: &Lua) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let eq_fn = lua.create_function(|_, (a, b): (String, String)| {
        let equal = a.as_bytes().ct_eq(b.as_bytes());
        Ok(bool::from(equal))
    })?;
    table.set("constant_time_eq", eq_fn)?;
    Ok(table)
}

fn build_env_table(lua: &Lua, allowed: bool, host: &Arc<dyn HostBridge>) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let host_clone = Arc::clone(host);
    let get_fn = lua.create_function(move |_, name: String| {
        if !allowed {
            return Err(mlua::Error::external(HostTrap::PermissionDenied(
                Permission::EnvRead,
            )));
        }
        Ok(host_clone.env_var(&name))
    })?;
    table.set("get", get_fn)?;
    Ok(table)
}

fn build_kv_table(
    lua: &Lua,
    plugin_id: &str,
    owner_id: Option<&str>,
    allowed: bool,
    host: &Arc<dyn HostBridge>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let bound_plugin: Arc<str> = Arc::from(plugin_id);
    let bound_owner: Option<Arc<str>> = owner_id.map(Arc::from);

    let pid_get = Arc::clone(&bound_plugin);
    let owner_get = bound_owner.clone();
    let host_get = Arc::clone(host);
    let get_fn = lua.create_async_function(move |lua, key: String| {
        let pid = Arc::clone(&pid_get);
        let owner = owner_get.clone();
        let host = Arc::clone(&host_get);
        async move {
            if !allowed {
                return Err(mlua::Error::external(HostTrap::PermissionDenied(
                    Permission::Kv,
                )));
            }
            let Some(owner) = owner else {
                return Err(mlua::Error::RuntimeError(
                    "kv requires an authenticated owner scope".to_string(),
                ));
            };
            let value = host
                .kv_get(&pid, &owner, &key)
                .await
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            value.map_or_else(
                || Ok(LuaValue::Nil),
                |v| lua.to_value_with(&v, lua_serialize_options()),
            )
        }
    })?;

    let pid_set = Arc::clone(&bound_plugin);
    let owner_set = bound_owner.clone();
    let host_set = Arc::clone(host);
    let set_fn = lua.create_async_function(move |lua, (key, val): (String, LuaValue)| {
        let pid = Arc::clone(&pid_set);
        let owner = owner_set.clone();
        let host = Arc::clone(&host_set);
        async move {
            if !allowed {
                return Err(mlua::Error::external(HostTrap::PermissionDenied(
                    Permission::Kv,
                )));
            }
            let Some(owner) = owner else {
                return Err(mlua::Error::RuntimeError(
                    "kv requires an authenticated owner scope".to_string(),
                ));
            };
            let json: Value = lua.from_value(val)?;
            host.kv_set(&pid, &owner, &key, json)
                .await
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            Ok(())
        }
    })?;

    let pid_del = bound_plugin;
    let owner_del = bound_owner;
    let host_del = Arc::clone(host);
    let del_fn = lua.create_async_function(move |_, key: String| {
        let pid = Arc::clone(&pid_del);
        let owner = owner_del.clone();
        let host = Arc::clone(&host_del);
        async move {
            if !allowed {
                return Err(mlua::Error::external(HostTrap::PermissionDenied(
                    Permission::Kv,
                )));
            }
            let Some(owner) = owner else {
                return Err(mlua::Error::RuntimeError(
                    "kv requires an authenticated owner scope".to_string(),
                ));
            };
            host.kv_delete(&pid, &owner, &key)
                .await
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            Ok(())
        }
    })?;

    table.set("get", get_fn)?;
    table.set("set", set_fn)?;
    table.set("delete", del_fn)?;

    Ok(table)
}

fn find_host_trap(err: &mlua::Error) -> Option<&HostTrap> {
    let mut current = err;
    loop {
        match current {
            mlua::Error::CallbackError { cause, .. } => current = cause,
            mlua::Error::ExternalError(arc) => return arc.downcast_ref::<HostTrap>(),
            _ => return None,
        }
    }
}

fn map_lua_err(plugin_id: &str, hook: &str, err: &mlua::Error) -> PluginError {
    if let Some(trap) = find_host_trap(err) {
        return match trap {
            HostTrap::Timeout => PluginError::Timeout {
                plugin: plugin_id.to_string(),
                hook: hook.to_string(),
            },
            HostTrap::PermissionDenied(perm) => PluginError::PermissionDenied {
                plugin: plugin_id.to_string(),
                permission: perm.as_str().to_string(),
            },
        };
    }

    PluginError::Runtime {
        plugin: plugin_id.to_string(),
        message: err.to_string(),
    }
}
