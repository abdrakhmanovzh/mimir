pub mod error;
pub mod host;
pub mod manifest;
pub mod runtime;
pub mod sdk;

pub use error::{PluginError, PluginResult};
pub use host::{
    AuthRequest, DefaultHostBridge, EnrichmentOutput, HookContext, HostBridge, IngestDraft,
};
pub use manifest::{
    ConfigFieldSpec, ConfigFieldType, HookName, LoadedManifest, MANIFEST_FILENAME, Permission,
    PluginManifest, PluginTarget,
};
pub use runtime::{PluginRegistry, RuntimeConfig};
pub use sdk::generate_luau_sdk;
