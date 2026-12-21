use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use mimir_platform::DesktopPluginsConfig;
use mimir_platform::paths::default_config_dir;
use mimir_plugin_rt::{
    BlobData, BlobWriteRequest, ClientCommandsContext, HookName, HostBridge, ItemCreateRequest,
    ItemUpdateRequest, ItemsSearchRequest, PluginCommand, PluginError, PluginPreview,
    PluginRegistry, PluginResult, PluginTarget, PreviewBlock, RuntimeConfig,
};
use mimir_protocol::{BlobSummary, ItemDetail, ItemSummary, Page};
use tokio::runtime::Handle;
use tokio::sync::Mutex;
use tokio::task::spawn_blocking;

use mimir_cli::presentation::clamp_text;

const PLUGINS_DIR: &str = "plugins";
const MAX_PREVIEW_BLOCKS: usize = 100;

#[derive(Debug, Clone, Copy, Default)]
pub struct ClientHostBridge;

#[async_trait]
impl HostBridge for ClientHostBridge {
    async fn kv_get(&self, _: &str, _: &str, _: &str) -> PluginResult<Option<serde_json::Value>> {
        Err(server_only("mimir.kv"))
    }

    async fn kv_set(&self, _: &str, _: &str, _: &str, _: serde_json::Value) -> PluginResult<()> {
        Err(server_only("mimir.kv"))
    }

    async fn kv_delete(&self, _: &str, _: &str, _: &str) -> PluginResult<()> {
        Err(server_only("mimir.kv"))
    }

    async fn blob_read(&self, _: &str, _: &str) -> PluginResult<Option<BlobData>> {
        Err(server_only("mimir.blobs"))
    }

    async fn blob_write(&self, _: &str, _: BlobWriteRequest) -> PluginResult<BlobSummary> {
        Err(server_only("mimir.blobs"))
    }

    async fn items_search(
        &self,
        _: &str,
        _: ItemsSearchRequest,
    ) -> PluginResult<Page<ItemSummary>> {
        Err(server_only("mimir.items"))
    }

    async fn items_get(&self, _: &str, _: &str) -> PluginResult<Option<ItemDetail>> {
        Err(server_only("mimir.items"))
    }

    async fn items_create(&self, _: &str, _: ItemCreateRequest) -> PluginResult<ItemSummary> {
        Err(server_only("mimir.items"))
    }

    async fn items_update(
        &self,
        _: &str,
        _: &str,
        _: ItemUpdateRequest,
    ) -> PluginResult<ItemSummary> {
        Err(server_only("mimir.items"))
    }

    async fn items_reprocess(
        &self,
        _: &str,
        _: &str,
        _: Option<String>,
    ) -> PluginResult<ItemSummary> {
        Err(server_only("mimir.items"))
    }
}

fn server_only(api: &str) -> PluginError {
    PluginError::Host(format!("{api} is only available to server plugins"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientPluginStatus {
    pub id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub hooks: Vec<String>,
    pub permissions: Vec<String>,
    pub error: Option<String>,
}

#[derive(Clone, Default)]
pub struct ClientPlugins {
    registry: Option<Arc<PluginRegistry>>,
    unavailable: Vec<String>,
    failures: Vec<(String, String)>,
    command_lane: Arc<Mutex<()>>,
    preview_lane: Arc<Mutex<()>>,
}

impl fmt::Debug for ClientPlugins {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientPlugins")
            .field("unavailable", &self.unavailable)
            .finish_non_exhaustive()
    }
}

impl ClientPlugins {
    #[must_use]
    pub fn load(config: &DesktopPluginsConfig) -> Self {
        let plugin_dirs = if config.dirs.is_empty() {
            vec![default_config_dir().join(PLUGINS_DIR)]
        } else {
            config.dirs.clone()
        };
        let runtime = RuntimeConfig {
            plugin_dirs,
            enabled: config.enabled.clone(),
            target: PluginTarget::Client,
            plugin_configs: config.config.clone(),
            ..RuntimeConfig::default()
        };
        let (registry, failures) =
            PluginRegistry::load_available(runtime, Arc::new(ClientHostBridge));
        for (plugin, err) in &failures {
            tracing::error!(plugin, error = %err, "client plugin failed to load");
        }
        let mut failures: Vec<(String, String)> = failures
            .into_iter()
            .map(|(plugin, err)| (plugin, err.to_string()))
            .collect();

        let unavailable: Vec<String> = match &config.enabled {
            None => failures.iter().map(|(plugin, _)| plugin.clone()).collect(),
            Some(enabled) => enabled
                .iter()
                .filter(|id| !registry.enabled_ids().contains(id))
                .cloned()
                .collect(),
        };
        for plugin in &unavailable {
            if !failures.iter().any(|(failed, _)| failed == plugin) {
                failures.push((plugin.clone(), "the plugin is not installed".to_string()));
            }
        }
        Self {
            registry: Some(Arc::new(registry)),
            unavailable,
            failures,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn statuses(&self) -> Vec<ClientPluginStatus> {
        let loaded = self
            .registry
            .iter()
            .flat_map(|registry| registry.list_plugins())
            .map(|plugin| ClientPluginStatus {
                id: plugin.id,
                name: plugin.name,
                version: plugin.version,
                enabled: plugin.enabled,
                hooks: plugin.hooks,
                permissions: plugin.permissions,
                error: None,
            });
        let failed = self.failures.iter().map(|(id, error)| ClientPluginStatus {
            id: id.clone(),
            name: id.clone(),
            version: String::new(),
            enabled: false,
            hooks: Vec::new(),
            permissions: Vec::new(),
            error: Some(error.clone()),
        });
        let mut statuses: Vec<_> = loaded.chain(failed).collect();
        statuses.sort_by(|left, right| left.id.cmp(&right.id));
        statuses
    }

    #[must_use]
    pub fn startup_warning(&self) -> Option<String> {
        match self.unavailable.as_slice() {
            [] => None,
            [plugin] => Some(format!("Client plugin {plugin} could not be loaded")),
            plugins => Some(format!(
                "{} client plugins could not be loaded: {}",
                plugins.len(),
                plugins.join(", ")
            )),
        }
    }

    #[must_use]
    pub fn provides(&self, hook: HookName) -> bool {
        self.registry
            .as_ref()
            .is_some_and(|registry| !registry.plugins_for_hook(hook).is_empty())
    }

    pub async fn commands(
        &self,
        query: String,
        selected_item: Option<Arc<ItemDetail>>,
    ) -> Vec<PluginCommand> {
        self.evaluate(
            &self.command_lane,
            HookName::UiCommands,
            async move |registry| {
                let context = ClientCommandsContext {
                    query,
                    selected_item: selected_item.map(Arc::unwrap_or_clone),
                };
                registry.run_ui_commands(&context).await
            },
        )
        .await
    }

    pub async fn preview(&self, item: Arc<ItemDetail>) -> Option<PluginPreview> {
        let mut preview = self
            .evaluate(
                &self.preview_lane,
                HookName::UiPreview,
                async move |registry| registry.run_ui_preview(&item).await,
            )
            .await?;
        preview.preview.blocks.truncate(MAX_PREVIEW_BLOCKS);
        preview.preview.blocks.iter_mut().for_each(clamp_block);
        Some(preview)
    }

    async fn evaluate<T>(
        &self,
        lane: &Arc<Mutex<()>>,
        hook: HookName,
        work: impl AsyncFnOnce(Arc<PluginRegistry>) -> (T, Vec<(String, PluginError)>) + Send + 'static,
    ) -> T
    where
        T: Default + Send + 'static,
    {
        let Some(registry) = self.registry.clone() else {
            return T::default();
        };
        let turn = Arc::clone(lane).lock_owned().await;
        let evaluated = spawn_blocking(move || {
            let outcome = Handle::current().block_on(work(registry));
            drop(turn);
            outcome
        });
        match evaluated.await {
            Ok((output, errors)) => {
                for (plugin, err) in errors {
                    tracing::warn!(plugin, hook = hook.as_str(), error = %err, "client plugin failed");
                }
                output
            }
            Err(err) => {
                tracing::error!(hook = hook.as_str(), error = %err, "client plugin task failed");
                T::default()
            }
        }
    }
}

fn clamp_block(block: &mut PreviewBlock) {
    match block {
        PreviewBlock::Heading { text }
        | PreviewBlock::Text { text }
        | PreviewBlock::Code { text, .. }
        | PreviewBlock::Badge { label: text, .. } => clamp_text(text),
        PreviewBlock::KeyValue { pairs } => {
            pairs.truncate(MAX_PREVIEW_BLOCKS);
            for pair in pairs {
                clamp_text(&mut pair.key);
                clamp_text(&mut pair.value);
            }
        }
        PreviewBlock::Divider => {}
    }
}
