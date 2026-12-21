use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

use mimir_core::{BlobStore, CollectionStore, ItemStore, JobStore, PluginKvStore};
use mimir_plugin_rt::{HookName, Permission, PluginRegistry};
use mimir_storage::SqliteStorage;
use thiserror::Error;
use tokio::sync::{Mutex, Notify, watch};

use crate::config::{DEFAULT_MAX_UPLOAD_BYTES, WorkerSettings};
use crate::events::EventBus;
use crate::host::HostLink;
use crate::item_writer::ItemWriter;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StartupError {
    #[error("auth plugin `{0}` is not installed in any configured plugin directory")]
    AuthPluginMissing(String),
    #[error("auth plugin `{0}` is installed but not enabled in [plugins].enabled")]
    AuthPluginDisabled(String),
    #[error("auth plugin `{plugin}` must declare the `{requirement}` {kind}")]
    AuthPluginInvalid {
        plugin: String,
        kind: &'static str,
        requirement: &'static str,
    },
}

#[derive(Clone)]
pub struct Stores {
    pub items: Arc<dyn ItemStore>,
    pub blobs: Arc<dyn BlobStore>,
    pub collections: Arc<dyn CollectionStore>,
    pub jobs: Arc<dyn JobStore>,
    pub kv: Arc<dyn PluginKvStore>,
    pub host_link: HostLink,
}

impl Stores {
    #[must_use]
    pub fn from_sqlite(db: &Arc<SqliteStorage>, blobs: Arc<dyn BlobStore>) -> Self {
        Self {
            items: Arc::clone(db) as Arc<dyn ItemStore>,
            blobs,
            collections: Arc::clone(db) as Arc<dyn CollectionStore>,
            jobs: Arc::clone(db) as Arc<dyn JobStore>,
            kv: Arc::clone(db) as Arc<dyn PluginKvStore>,
            host_link: HostLink::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppSettings {
    pub auth_plugin: String,
    pub max_upload_bytes: usize,
    pub worker: WorkerSettings,
    pub config_path: Option<PathBuf>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            auth_plugin: "auth-none".to_string(),
            max_upload_bytes: DEFAULT_MAX_UPLOAD_BYTES,
            worker: WorkerSettings::default(),
            config_path: None,
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub items: Arc<dyn ItemStore>,
    pub blobs: Arc<dyn BlobStore>,
    pub collections: Arc<dyn CollectionStore>,
    pub jobs: Arc<dyn JobStore>,
    pub kv: Arc<dyn PluginKvStore>,
    pub registry: Arc<RwLock<Arc<PluginRegistry>>>,
    pub events: EventBus,
    pub worker_notify: Arc<Notify>,
    pub auth_plugin: Arc<str>,
    pub max_upload_bytes: usize,
    pub worker: WorkerSettings,
    pub config_path: Option<Arc<PathBuf>>,
    pub plugin_lock: Arc<Mutex<()>>,
    shutdown: Arc<watch::Sender<bool>>,
}

impl AppState {
    pub fn new(
        stores: Stores,
        registry: PluginRegistry,
        settings: AppSettings,
    ) -> Result<Self, StartupError> {
        validate_auth_plugin(&registry, &settings.auth_plugin)?;
        let (shutdown, _) = watch::channel(false);

        let state = Self {
            items: stores.items,
            blobs: stores.blobs,
            collections: stores.collections,
            jobs: stores.jobs,
            kv: stores.kv,
            registry: Arc::new(RwLock::new(Arc::new(registry))),
            events: EventBus::default(),
            worker_notify: Arc::new(Notify::new()),
            auth_plugin: Arc::from(settings.auth_plugin),
            max_upload_bytes: settings.max_upload_bytes,
            worker: settings.worker,
            config_path: settings.config_path.map(Arc::new),
            plugin_lock: Arc::new(Mutex::new(())),
            shutdown: Arc::new(shutdown),
        };
        stores
            .host_link
            .attach(state.item_writer(), &state.registry);
        Ok(state)
    }

    #[must_use]
    pub fn item_writer(&self) -> ItemWriter {
        ItemWriter {
            items: Arc::clone(&self.items),
            jobs: Arc::clone(&self.jobs),
            events: self.events.clone(),
            worker_notify: Arc::clone(&self.worker_notify),
            max_attempts: self.worker.max_attempts,
        }
    }

    #[must_use]
    pub fn registry(&self) -> Arc<PluginRegistry> {
        let guard = self.registry.read().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&guard)
    }

    pub fn replace_registry(&self, registry: PluginRegistry) -> Result<(), StartupError> {
        validate_auth_plugin(&registry, &self.auth_plugin)?;
        let mut guard = self
            .registry
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = Arc::new(registry);
        Ok(())
    }

    #[must_use]
    pub fn shutdown_receiver(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    pub fn begin_shutdown(&self) {
        self.shutdown.send_replace(true);
        self.worker_notify.notify_one();
    }
}

pub fn validate_auth_plugin(
    registry: &PluginRegistry,
    plugin_id: &str,
) -> Result<(), StartupError> {
    let Some(info) = registry
        .list_plugins()
        .into_iter()
        .find(|p| p.id == plugin_id)
    else {
        return Err(StartupError::AuthPluginMissing(plugin_id.to_string()));
    };

    if !info.enabled {
        return Err(StartupError::AuthPluginDisabled(plugin_id.to_string()));
    }

    let resolve = HookName::AuthResolve.as_str();
    if !info.hooks.iter().any(|h| h == resolve) {
        return Err(StartupError::AuthPluginInvalid {
            plugin: plugin_id.to_string(),
            kind: "hook",
            requirement: resolve,
        });
    }

    let provide = Permission::AuthProvide.as_str();
    if !info.permissions.iter().any(|p| p == provide) {
        return Err(StartupError::AuthPluginInvalid {
            plugin: plugin_id.to_string(),
            kind: "permission",
            requirement: provide,
        });
    }

    Ok(())
}
