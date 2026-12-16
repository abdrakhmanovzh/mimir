pub mod clipboard;
pub mod error;
pub mod ipc;
pub mod opener;
pub mod paths;
pub mod profile;
pub mod screenshot;
pub mod server;
pub mod tray;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod command;

pub use clipboard::{Clipboard, ClipboardContent, SystemClipboard};
pub use error::{PlatformError, PlatformResult};
pub use ipc::{IpcCommand, IpcResponse, IpcServer, Responder, send_command};
pub use opener::open_url;
pub use profile::{
    DesktopConfig, DesktopPluginsConfig, LocalServerConfig, ProfileConfig, RemoteAuth,
    RemoteProfileConfig,
};
pub use screenshot::{ScreenshotCapturer, SystemScreenshot};
pub use server::ManagedServer;
pub use tray::{TrayEvent, TrayHandle};
