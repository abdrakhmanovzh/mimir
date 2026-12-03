use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, LuaOptions, LuaSerdeExt, StdLib, Table, Value as LuaValue, VmState};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use sinus_protocol::{Actor, JobStage, PluginInfo};
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::error::{PluginError, PluginResult};
use crate::host::{AuthRequest, EnrichmentOutput, HookContext, HostBridge, IngestDraft};
use crate::manifest::{HookName, LoadedManifest, MANIFEST_FILENAME, Permission, PluginTarget};

const DEFAULT_MEMORY_LIMIT: usize = 32 * 1024 * 1024;
const DEFAULT_SYNC_TIMEOUT: Duration = Duration::from_millis(200);
const DEFAULT_ASYNC_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Error)]
enum HostTrap {
    #[error("plugin execution timed out")]
    Timeout,
    #[error("permission denied: {}", .0.as_str())]
    PermissionDenied(Permission),
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub plugin_dirs: Vec<PathBuf>,
    pub enabled: Option<Vec<String>>,
    pub target: PluginTarget,
    pub plugin_configs: BTreeMap<String, Map<String, Value>>,
    pub sync_timeout: Duration,
    pub async_timeout: Duration,
    pub memory_limit_bytes: usize,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            plugin_dirs: Vec::new(),
            enabled: None,
            target: PluginTarget::Server,
            plugin_configs: BTreeMap::new(),
            sync_timeout: DEFAULT_SYNC_TIMEOUT,
            async_timeout: DEFAULT_ASYNC_TIMEOUT,
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT,
        }
    }
}

#[derive(Clone)]
struct LoadedPlugin {
    loaded: LoadedManifest,
    source: Arc<String>,
    config: Arc<Value>,
    enabled: bool,
}

pub struct PluginRegistry {
    config: RuntimeConfig,
    host: Arc<dyn HostBridge>,
    plugins: HashMap<String, LoadedPlugin>,
    ordered_enabled: Vec<String>,
}

impl PluginRegistry {
    pub fn load(config: RuntimeConfig, host: Arc<dyn HostBridge>) -> PluginResult<Self> {
        let mut discovered: HashMap<String, LoadedManifest> = HashMap::new();

        for dir in &config.plugin_dirs {
            if !dir.is_dir() {
                continue;
            }
            for plugin_dir in discover_plugin_dirs(dir)? {
                let loaded = LoadedManifest::load_from_dir(&plugin_dir)?;
                if !target_matches(loaded.manifest.target, config.target) {
                    continue;
                }
                discovered.insert(loaded.manifest.id.clone(), loaded);
            }
        }

        let enabled_filter: Option<HashSet<&str>> = config
            .enabled
            .as_ref()
            .map(|list| list.iter().map(String::as_str).collect());

        let mut plugins = HashMap::with_capacity(discovered.len());
        let mut enabled_entries: Vec<(i32, String)> = Vec::new();

        for (id, loaded) in discovered {
            let is_enabled = enabled_filter
                .as_ref()
                .is_none_or(|set| set.contains(id.as_str()));

            let overrides = config.plugin_configs.get(&id);
            let resolved_config = loaded.resolve_config(overrides)?;
            let source = std::fs::read_to_string(&loaded.entry_path)
                .map_err(|e| PluginError::Io(format!("{}: {e}", loaded.entry_path.display())))?;

            let plugin = LoadedPlugin {
                loaded,
                source: Arc::new(source),
                config: Arc::new(resolved_config),
                enabled: is_enabled,
            };

            if is_enabled {
                verify_plugin_loads(
                    &plugin,
                    &host,
                    config.memory_limit_bytes,
                    config.sync_timeout,
                )?;
                enabled_entries.push((plugin.loaded.manifest.priority, id.clone()));
            }

            plugins.insert(id, plugin);
        }

        enabled_entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let ordered_enabled = enabled_entries.into_iter().map(|(_, id)| id).collect();

        Ok(Self {
            config,
            host,
            plugins,
            ordered_enabled,
        })
    }

    pub fn reload(&mut self) -> PluginResult<()> {
        let fresh = Self::load(self.config.clone(), Arc::clone(&self.host))?;
        self.plugins = fresh.plugins;
        self.ordered_enabled = fresh.ordered_enabled;
        Ok(())
    }

    #[must_use]
    pub fn list_plugins(&self) -> Vec<PluginInfo> {
        let mut list: Vec<PluginInfo> = self
            .plugins
            .values()
            .map(|p| p.loaded.to_plugin_info(p.enabled))
            .collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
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
                self.plugins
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
        let plugin = self.get_enabled_plugin(plugin_id)?;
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

        self.invoke_hook(
            plugin,
            HookName::AuthResolve,
            request,
            self.config.sync_timeout,
        )
        .await
    }

    pub async fn run_ingest_before(&self, mut draft: IngestDraft) -> PluginResult<IngestDraft> {
        let expected_owner = draft.owner_id.clone();

        for plugin_id in self.plugins_for_hook(HookName::ItemIngestBefore) {
            let plugin = self.get_enabled_plugin(&plugin_id)?;
            let updated: Option<IngestDraft> = self
                .invoke_hook(
                    plugin,
                    HookName::ItemIngestBefore,
                    &draft,
                    self.config.sync_timeout,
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
        let plugin = self.get_enabled_plugin(plugin_id)?;
        if !plugin.loaded.has_hook(hook) {
            return Ok(None);
        }

        self.invoke_hook(plugin, hook, ctx, self.config.async_timeout)
            .await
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
            let Ok(plugin) = self.get_enabled_plugin(&plugin_id) else {
                continue;
            };
            let res: PluginResult<Option<Value>> = self
                .invoke_hook(
                    plugin,
                    HookName::ItemDeleted,
                    &payload,
                    self.config.async_timeout,
                )
                .await;
            if let Err(err) = res {
                errors.push((plugin_id, err));
            }
        }

        errors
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
        arg: &A,
        timeout: Duration,
    ) -> PluginResult<Option<R>>
    where
        A: Serialize + Sync,
        R: DeserializeOwned,
    {
        let plugin_id = &plugin.loaded.manifest.id;
        let hook_name = hook.as_str();
        let deadline = Instant::now() + timeout;

        let lua = build_sandboxed_vm(
            plugin,
            &self.host,
            self.config.memory_limit_bytes,
            deadline,
        )?;

        let hooks_table = load_hooks_table(&lua, plugin)?;
        let Some(func) = hooks_table
            .get::<Option<Function>>(hook_name)
            .map_err(|e| map_lua_err(plugin_id, hook_name, &e))?
        else {
            return Ok(None);
        };

        let lua_arg = lua
            .to_value(arg)
            .map_err(|e| map_lua_err(plugin_id, hook_name, &e))?;

        let raw_result = tokio::time::timeout(timeout, func.call_async::<LuaValue>(lua_arg))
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
            .from_value(raw_result)
            .map_err(|e| PluginError::InvalidOutput {
                plugin: plugin_id.clone(),
                hook: hook_name.to_string(),
                message: e.to_string(),
            })?;

        Ok(Some(decoded))
    }
}

fn discover_plugin_dirs(root: &Path) -> PluginResult<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    let entries = std::fs::read_dir(root)
        .map_err(|e| PluginError::Io(format!("{}: {e}", root.display())))?;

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

fn verify_plugin_loads(
    plugin: &LoadedPlugin,
    host: &Arc<dyn HostBridge>,
    memory_limit: usize,
    timeout: Duration,
) -> PluginResult<()> {
    let deadline = Instant::now() + timeout;
    let lua = build_sandboxed_vm(plugin, host, memory_limit, deadline)?;
    let _ = load_hooks_table(&lua, plugin)?;
    Ok(())
}

fn load_hooks_table(lua: &Lua, plugin: &LoadedPlugin) -> PluginResult<Table> {
    let plugin_id = &plugin.loaded.manifest.id;
    let value: LuaValue = lua
        .load(plugin.source.as_str())
        .set_name(plugin.loaded.manifest.entry.as_str())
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
    host: &Arc<dyn HostBridge>,
    memory_limit: usize,
    deadline: Instant,
) -> PluginResult<Lua> {
    let plugin_id = &plugin.loaded.manifest.id;
    build_sandboxed_vm_inner(plugin, host, memory_limit, deadline).map_err(|e| {
        PluginError::Runtime {
            plugin: plugin_id.clone(),
            message: e.to_string(),
        }
    })
}

fn build_sandboxed_vm_inner(
    plugin: &LoadedPlugin,
    host: &Arc<dyn HostBridge>,
    memory_limit: usize,
    deadline: Instant,
) -> mlua::Result<Lua> {
    let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::default())?;
    lua.set_memory_limit(memory_limit)?;

    lua.set_interrupt(move |_| {
        if Instant::now() >= deadline {
            Err(mlua::Error::external(HostTrap::Timeout))
        } else {
            Ok(VmState::Continue)
        }
    });

    let sinus_table = build_sinus_global(&lua, plugin, host)?;
    lua.globals().set("sinus", sinus_table)?;
    lua.sandbox(true)?;

    Ok(lua)
}

fn build_sinus_global(
    lua: &Lua,
    plugin: &LoadedPlugin,
    host: &Arc<dyn HostBridge>,
) -> mlua::Result<Table> {
    let plugin_id = plugin.loaded.manifest.id.as_str();
    let sinus = lua.create_table()?;

    sinus.set("plugin_id", plugin_id)?;
    sinus.set("config", lua.to_value(plugin.config.as_ref())?)?;
    sinus.set("log", build_log_table(lua, plugin_id, host)?)?;
    sinus.set("crypto", build_crypto_table(lua)?)?;
    sinus.set(
        "env",
        build_env_table(lua, plugin.loaded.has_permission(Permission::EnvRead), host)?,
    )?;
    sinus.set(
        "kv",
        build_kv_table(
            lua,
            plugin_id,
            plugin.loaded.has_permission(Permission::Kv),
            host,
        )?,
    )?;

    Ok(sinus)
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

fn build_env_table(
    lua: &Lua,
    allowed: bool,
    host: &Arc<dyn HostBridge>,
) -> mlua::Result<Table> {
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
    allowed: bool,
    host: &Arc<dyn HostBridge>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;

    let pid_get = plugin_id.to_string();
    let host_get = Arc::clone(host);
    let get_fn = lua.create_async_function(move |lua, (owner_id, key): (String, String)| {
        let pid = pid_get.clone();
        let host = Arc::clone(&host_get);
        async move {
            if !allowed {
                return Err(mlua::Error::external(HostTrap::PermissionDenied(
                    Permission::Kv,
                )));
            }
            let value = host
                .kv_get(&pid, &owner_id, &key)
                .await
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
            value.map_or_else(|| Ok(LuaValue::Nil), |v| lua.to_value(&v))
        }
    })?;

    let pid_set = plugin_id.to_string();
    let host_set = Arc::clone(host);
    let set_fn =
        lua.create_async_function(move |lua, (owner_id, key, val): (String, String, LuaValue)| {
            let pid = pid_set.clone();
            let host = Arc::clone(&host_set);
            async move {
                if !allowed {
                    return Err(mlua::Error::external(HostTrap::PermissionDenied(
                        Permission::Kv,
                    )));
                }
                let json: Value = lua.from_value(val)?;
                host.kv_set(&pid, &owner_id, &key, json)
                    .await
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                Ok(())
            }
        })?;

    let pid_del = plugin_id.to_string();
    let host_del = Arc::clone(host);
    let del_fn = lua.create_async_function(move |_, (owner_id, key): (String, String)| {
        let pid = pid_del.clone();
        let host = Arc::clone(&host_del);
        async move {
            if !allowed {
                return Err(mlua::Error::external(HostTrap::PermissionDenied(
                    Permission::Kv,
                )));
            }
            host.kv_delete(&pid, &owner_id, &key)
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
