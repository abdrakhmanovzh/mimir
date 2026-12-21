#[cfg(feature = "desktop")]
pub mod clipboard;
pub mod error;
mod http_url;
pub mod ipc;
#[cfg(feature = "desktop")]
pub mod notify;
#[cfg(feature = "desktop")]
pub mod opener;
pub mod paths;
pub mod profile;
#[cfg(feature = "desktop")]
pub mod screenshot;
pub mod server;
pub mod server_config;
#[cfg(feature = "desktop")]
pub mod tray;

#[cfg(all(feature = "desktop", any(target_os = "linux", target_os = "macos")))]
mod command;

#[cfg(feature = "desktop")]
pub use clipboard::{Clipboard, ClipboardContent, SystemClipboard};
pub use error::{PlatformError, PlatformResult};
pub use ipc::{IpcCommand, IpcResponse, IpcServer, Responder, send_command};
#[cfg(feature = "desktop")]
pub use notify::{Notifier, SystemNotifier};
#[cfg(feature = "desktop")]
pub use opener::{open_file, open_url, opened_files_dir};
pub use profile::{
    DesktopConfig, DesktopPluginsConfig, LocalServerConfig, ProfileConfig, RemoteAuth,
    RemoteProfileConfig,
};
#[cfg(feature = "desktop")]
pub use screenshot::{ScreenshotCapturer, SystemScreenshot};
pub use server::ManagedServer;
pub use server_config::{
    AiClassifierSettings, DEFAULT_AI_BASE_URL, DEFAULT_AI_MODEL, DEFAULT_AI_PROTOCOL,
    DEFAULT_AI_TAG_THRESHOLD, DEFAULT_AI_TAGS, DEFAULT_GARDENER_BASE_URL,
    DEFAULT_GARDENER_MAX_ITEMS, DEFAULT_GARDENER_MODEL, GardenerSettings, MAX_GARDENER_ITEMS,
    TagDescription, default_server_config_path, load_ai_settings, load_gardener_settings,
    normalize_labels, save_ai_settings, save_gardener_settings, server_restart_fingerprint,
};
#[cfg(feature = "desktop")]
pub use tray::{TrayEvent, TrayHandle};
