mod bindings;
pub mod client_ui;
pub mod error;
pub mod host;
pub mod html;
pub mod http;
pub mod image_ops;
pub mod manifest;
pub mod runtime;
pub mod sdk;

pub use client_ui::{
    ClientCommand, ClientCommandAction, ClientCommandsContext, ClientPreviewOutput, PluginCommand,
    PluginPreview, PreviewBlock, PreviewKeyValue, PreviewTone,
};
pub use error::{PluginError, PluginResult};
pub use host::{
    AuthRequest, BlobData, BlobWriteRequest, DEFAULT_ITEMS_SEARCH_LIMIT, DefaultHostBridge,
    EnrichmentOutput, HookContext, HostBridge, HttpPolicy, HttpRequest, HttpResponse, IngestDraft,
    ItemCreateRequest, ItemUpdateRequest, ItemUpdatedContext, ItemUpdatedPrevious,
    ItemsSearchRequest, MAX_ITEMS_SEARCH_LIMIT, PluginActionContext,
};
pub use html::HtmlExtract;
pub use image_ops::{ImageInfo, ThumbnailFormat, ThumbnailOptions, ThumbnailResult};
pub use manifest::{
    ConfigFieldSpec, ConfigFieldType, EmbeddedPlugin, HookName, LoadedManifest, MANIFEST_FILENAME,
    Permission, PluginManifest, PluginSource, PluginTarget, is_secret_config_key,
};
pub use runtime::{PluginRegistry, RuntimeConfig, check_plugin_dir};
pub use sdk::generate_luau_sdk;
