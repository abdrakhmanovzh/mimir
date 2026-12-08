use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use sinus_core::PluginKvStore;
use sinus_plugin_rt::{HostBridge, PluginError, PluginResult};

use crate::time::now_ms;

pub struct ServerHostBridge {
    kv: Arc<dyn PluginKvStore>,
    env_overrides: HashMap<String, String>,
}

impl ServerHostBridge {
    #[must_use]
    pub fn new(kv: Arc<dyn PluginKvStore>) -> Self {
        Self {
            kv,
            env_overrides: HashMap::new(),
        }
    }

    #[must_use]
    pub fn with_env_overrides(mut self, overrides: HashMap<String, String>) -> Self {
        self.env_overrides = overrides;
        self
    }
}

#[async_trait]
impl HostBridge for ServerHostBridge {
    fn env_var(&self, name: &str) -> Option<String> {
        self.env_overrides
            .get(name)
            .cloned()
            .or_else(|| std::env::var(name).ok())
    }

    async fn kv_get(
        &self,
        plugin_id: &str,
        owner_id: &str,
        key: &str,
    ) -> PluginResult<Option<Value>> {
        self.kv
            .get(plugin_id, owner_id, key)
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn kv_set(
        &self,
        plugin_id: &str,
        owner_id: &str,
        key: &str,
        value: Value,
    ) -> PluginResult<()> {
        self.kv
            .set(plugin_id, owner_id, key, value, now_ms())
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }

    async fn kv_delete(&self, plugin_id: &str, owner_id: &str, key: &str) -> PluginResult<()> {
        self.kv
            .delete(plugin_id, owner_id, key)
            .await
            .map_err(|e| PluginError::Host(e.to_string()))
    }
}
