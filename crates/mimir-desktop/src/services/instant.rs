use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use mimir_platform::{Clipboard, Notifier, ScreenshotCapturer};
use tokio::sync::Mutex;
use tokio::task::AbortHandle;
use tokio::time::{sleep, timeout};

use super::{UNMAP_DELAY, WindowCommand, WindowRequests};
use crate::capture::{CaptureDraft, single_url};
use crate::error::{DesktopError, DesktopResult};
use crate::presentation::{single_line, truncate_chars};
use crate::recall::{ConnectionStatus, RecallHandle};

const RECONNECT_GRACE: Duration = Duration::from_secs(5);
const MAX_EXCERPT_CHARS: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstantCapture {
    Clipboard,
    Screenshot,
}

impl InstantCapture {
    #[must_use]
    pub const fn failure_title(self) -> &'static str {
        match self {
            Self::Clipboard => "Could not save the clipboard",
            Self::Screenshot => "Could not save the screenshot",
        }
    }
}

#[derive(Clone)]
pub struct CaptureDevices {
    pub clipboard: Arc<dyn Clipboard>,
    pub screenshots: Arc<dyn ScreenshotCapturer>,
    pub notifier: Arc<dyn Notifier>,
}

impl fmt::Debug for CaptureDevices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CaptureDevices").finish_non_exhaustive()
    }
}

struct Notice {
    title: String,
    body: String,
}

impl Notice {
    fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
        }
    }

    fn saved(source: InstantCapture, draft: &CaptureDraft) -> Self {
        match (source, draft) {
            (InstantCapture::Screenshot, _) => Self::new("Saved screenshot", ""),
            (InstantCapture::Clipboard, CaptureDraft::Files { .. }) => Self::new("Saved image", ""),
            (InstantCapture::Clipboard, CaptureDraft::Text(text)) => {
                let mut excerpt = single_line(text);
                truncate_chars(&mut excerpt, MAX_EXCERPT_CHARS);
                if single_url(text).is_some() {
                    Self::new(format!("Saved link: {excerpt}"), "")
                } else {
                    Self::new("Saved to Mimir", excerpt)
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct InstantCapturer {
    devices: CaptureDevices,
    recall: RecallHandle,
    window: WindowRequests,
    selection: Arc<Mutex<Option<AbortHandle>>>,
}

impl InstantCapturer {
    pub(super) fn new(
        devices: CaptureDevices,
        recall: RecallHandle,
        window: WindowRequests,
    ) -> Self {
        Self {
            devices,
            recall,
            window,
            selection: Arc::default(),
        }
    }

    pub(super) async fn run(self, source: InstantCapture) {
        let notice = match self.save(source).await {
            Ok(Some(notice)) => notice,
            Ok(None) => return,
            Err(err) => {
                tracing::warn!(error = %err, ?source, "instant capture failed");
                Notice::new(source.failure_title(), err.to_string())
            }
        };
        self.devices
            .notifier
            .notify(&notice.title, &notice.body)
            .await;
    }

    async fn save(&self, source: InstantCapture) -> DesktopResult<Option<Notice>> {
        let draft = match source {
            InstantCapture::Clipboard => {
                CaptureDraft::from_clipboard(self.devices.clipboard.as_ref()).await?
            }
            InstantCapture::Screenshot => match self.select_region().await? {
                Some(draft) => draft,
                None => return Ok(None),
            },
        };
        let saved = Notice::saved(source, &draft);
        let Some(capture) = draft.into_capture("", "") else {
            return Ok(Some(Notice::new(
                "Nothing to save",
                "The clipboard is empty",
            )));
        };
        self.wait_for_server().await?;
        self.recall.capture(capture).await?;
        Ok(Some(saved))
    }

    async fn select_region(&self) -> DesktopResult<Option<CaptureDraft>> {
        self.window
            .request(WindowCommand::Hide)
            .await
            .map_err(DesktopError::Rejected)?;
        sleep(UNMAP_DELAY).await;

        let selecting = {
            let mut current = self.selection.lock().await;
            if let Some(replaced) = current.take() {
                replaced.abort();
            }
            let screenshots = Arc::clone(&self.devices.screenshots);
            let selecting =
                tokio::spawn(
                    async move { CaptureDraft::from_screenshot(screenshots.as_ref()).await },
                );
            *current = Some(selecting.abort_handle());
            selecting
        };
        match selecting.await {
            Ok(draft) => draft,
            Err(err) if err.is_cancelled() => Ok(None),
            Err(err) => Err(DesktopError::Capture(format!("capture failed: {err}"))),
        }
    }

    async fn wait_for_server(&self) -> DesktopResult<()> {
        let mut states = self.recall.subscribe();
        let started = states
            .wait_for(|state| state.connection != ConnectionStatus::Connecting)
            .await;
        drop(started.map_err(|_| DesktopError::Interrupted)?);

        let settled = states.wait_for(|state| {
            matches!(
                state.connection,
                ConnectionStatus::Connected | ConnectionStatus::Error(_)
            )
        });
        match timeout(RECONNECT_GRACE, settled).await {
            Ok(Ok(state)) => match &state.connection {
                ConnectionStatus::Error(reason) => Err(DesktopError::Rejected(reason.clone())),
                _ => Ok(()),
            },
            Ok(Err(_)) => Err(DesktopError::Interrupted),
            Err(_) => Ok(()),
        }
    }
}
