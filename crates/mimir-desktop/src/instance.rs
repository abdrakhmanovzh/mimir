use std::path::Path;
use std::time::Duration;

use mimir_platform::{IpcCommand, IpcResponse, PlatformError, send_command};

use crate::cli::Action;
use crate::error::{DesktopError, DesktopResult};

const WAKE_TIMEOUT: Duration = Duration::from_secs(2);
const RELOAD_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    Delivered,
    NothingRunning,
    LaunchRequired,
}

pub async fn wake(socket: &Path, action: Action) -> DesktopResult<Wake> {
    match send_command(socket, ipc_command(action), WAKE_TIMEOUT).await {
        Ok(IpcResponse::Ok) => Ok(Wake::Delivered),
        Ok(IpcResponse::Error { message }) => Err(DesktopError::Rejected(message)),
        Err(PlatformError::NotRunning { .. }) => Ok(match action {
            Action::Hide | Action::Quit => Wake::NothingRunning,
            _ => Wake::LaunchRequired,
        }),
        Err(err) => Err(err.into()),
    }
}

pub async fn reload_profiles(socket: &Path) -> DesktopResult<Wake> {
    match send_command(socket, IpcCommand::ReloadProfiles, RELOAD_TIMEOUT).await {
        Ok(IpcResponse::Ok) => Ok(Wake::Delivered),
        Ok(IpcResponse::Error { message }) => Err(DesktopError::Rejected(message)),
        Err(PlatformError::NotRunning { .. }) => Ok(Wake::NothingRunning),
        Err(err) => Err(err.into()),
    }
}

const fn ipc_command(action: Action) -> IpcCommand {
    match action {
        Action::Start => IpcCommand::Ping,
        Action::Toggle => IpcCommand::Toggle,
        Action::Show => IpcCommand::Show,
        Action::Hide => IpcCommand::Hide,
        Action::Capture => IpcCommand::Capture,
        Action::CaptureWithNote => IpcCommand::CaptureWithNote,
        Action::CaptureScreenshot => IpcCommand::CaptureScreenshot,
        Action::CaptureScreenshotWithNote => IpcCommand::CaptureScreenshotWithNote,
        Action::Quit => IpcCommand::Quit,
    }
}
