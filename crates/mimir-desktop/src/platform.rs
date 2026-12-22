mod clipboard;
mod notify;
mod tray;

pub use clipboard::RuneClipboard;
pub use notify::RuneNotifier;
pub(crate) use tray::{RuneTray, TrayCommand};

const APP_ID: &str = "mimir";
const APP_NAME: &str = "Mimir";
