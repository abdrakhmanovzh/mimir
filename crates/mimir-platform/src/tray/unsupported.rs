use std::future::{Ready, ready};

use tokio::sync::mpsc::UnboundedSender;

use super::TrayEvent;
use crate::error::{PlatformError, PlatformResult};

#[derive(Debug)]
pub struct TrayService;

impl TrayService {
    pub fn spawn(_: UnboundedSender<TrayEvent>) -> Ready<PlatformResult<Self>> {
        ready(Err(PlatformError::Unsupported(
            "the system tray is not available on this platform".into(),
        )))
    }
}
