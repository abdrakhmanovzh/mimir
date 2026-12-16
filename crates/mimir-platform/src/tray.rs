use tokio::sync::mpsc;

use crate::error::PlatformResult;

#[cfg_attr(target_os = "linux", path = "tray/linux.rs")]
#[cfg_attr(not(target_os = "linux"), path = "tray/unsupported.rs")]
mod backend;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    Toggle,
    Capture,
    CaptureScreenshot,
    Quit,
}

#[derive(Debug)]
pub struct TrayHandle {
    events: mpsc::UnboundedReceiver<TrayEvent>,
    _service: backend::TrayService,
}

impl TrayHandle {
    pub async fn spawn() -> PlatformResult<Self> {
        let (sender, events) = mpsc::unbounded_channel();
        let service = backend::TrayService::spawn(sender).await?;
        Ok(Self {
            events,
            _service: service,
        })
    }

    pub async fn next_event(&mut self) -> Option<TrayEvent> {
        self.events.recv().await
    }
}
