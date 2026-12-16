use std::fmt;
use std::future::Future;
use std::io;
use std::path::Path;
use std::sync::Arc;

use sinus_platform::{Clipboard, IpcCommand, IpcResponse, IpcServer, ScreenshotCapturer};
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::capture::CaptureDraft;
use crate::error::{DesktopError, DesktopResult};
use crate::profile::ProfileStore;
use crate::recall::RecallDriver;

mod session;
mod switcher;

pub use switcher::{ProfileSwitcher, SwitchOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCommand {
    Toggle,
    Show,
    Hide,
    Capture,
    CaptureScreenshot,
    Quit,
}

impl From<IpcCommand> for WindowCommand {
    fn from(command: IpcCommand) -> Self {
        match command {
            IpcCommand::Toggle => Self::Toggle,
            IpcCommand::Show => Self::Show,
            IpcCommand::Hide => Self::Hide,
            IpcCommand::Capture => Self::Capture,
            IpcCommand::CaptureScreenshot => Self::CaptureScreenshot,
            IpcCommand::Quit => Self::Quit,
        }
    }
}

#[derive(Debug)]
pub struct WindowRequest {
    pub command: WindowCommand,
    reply: Option<oneshot::Sender<Result<(), String>>>,
}

impl WindowRequest {
    pub fn complete(self, outcome: Result<(), String>) {
        if let Some(reply) = self.reply
            && reply.send(outcome).is_err()
        {
            tracing::debug!(command = ?self.command, "requester left before the reply");
        }
    }
}

#[derive(Debug, Clone)]
pub struct WindowRequests(mpsc::UnboundedSender<WindowRequest>);

impl WindowRequests {
    #[must_use]
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<WindowRequest>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self(sender), receiver)
    }

    pub fn send(&self, command: WindowCommand) {
        let request = WindowRequest {
            command,
            reply: None,
        };
        if self.0.send(request).is_err() {
            tracing::debug!(?command, "launcher already stopped");
        }
    }

    async fn request(&self, command: WindowCommand) -> Result<(), String> {
        let (reply, outcome) = oneshot::channel();
        let request = WindowRequest {
            command,
            reply: Some(reply),
        };
        let stopped = || "the launcher is shutting down".to_string();
        self.0.send(request).map_err(|_| stopped())?;
        outcome.await.map_err(|_| stopped())?
    }
}

#[derive(Clone)]
pub struct CaptureSources {
    runtime: Handle,
    clipboard: Arc<dyn Clipboard>,
    screenshots: Arc<dyn ScreenshotCapturer>,
}

impl fmt::Debug for CaptureSources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CaptureSources").finish_non_exhaustive()
    }
}

impl CaptureSources {
    #[must_use]
    pub fn stage_clipboard(&self) -> JoinHandle<DesktopResult<Option<CaptureDraft>>> {
        let clipboard = Arc::clone(&self.clipboard);
        self.runtime.spawn(async move {
            CaptureDraft::from_clipboard(clipboard.as_ref())
                .await
                .map(Some)
        })
    }

    #[must_use]
    pub fn stage_screenshot(&self) -> JoinHandle<DesktopResult<Option<CaptureDraft>>> {
        let screenshots = Arc::clone(&self.screenshots);
        self.runtime
            .spawn(async move { CaptureDraft::from_screenshot(screenshots.as_ref()).await })
    }
}

#[derive(Debug)]
pub struct Services {
    runtime: Runtime,
    profiles: ProfileSwitcher,
    shutdown: ShutdownHandle,
    supervisor: JoinHandle<()>,
}

#[derive(Debug, Clone)]
pub struct ShutdownHandle {
    requested: watch::Sender<bool>,
    finished: watch::Receiver<bool>,
}

impl ShutdownHandle {
    pub fn begin(&self) {
        self.requested.send_replace(true);
    }

    pub async fn finish(mut self) {
        self.begin();
        if self.finished.wait_for(|done| *done).await.is_err() {
            tracing::error!("background services stopped unexpectedly");
        }
    }
}

impl Services {
    pub fn start(
        socket: &Path,
        profiles: ProfileStore,
        mut recall: RecallDriver,
        window: WindowRequests,
    ) -> DesktopResult<Self> {
        let target = profiles.resolve(profiles.active())?;
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(DesktopError::Runtime)?;
        let ipc = runtime.block_on(IpcServer::bind(socket))?;

        recall.reset(profiles.active());
        let (switcher, switch_requests) = ProfileSwitcher::channel(profiles.summaries());
        let (requested, stop) = watch::channel(false);
        let (finished_sender, finished) = watch::channel(false);
        let supervisor = runtime.spawn(async move {
            let signals = tokio::spawn(quit_on_signal(window.clone()));
            let recall = tokio::spawn(switcher::run_profiles(
                profiles,
                target,
                recall,
                switch_requests,
                stop.clone(),
            ));
            let drained = async {
                stopped(stop).await;
                if let Err(err) = recall.await {
                    tracing::error!(error = %err, "recall service failed");
                }
            };
            serve_ipc(ipc, window, drained).await;
            signals.abort();
            finished_sender.send_replace(true);
        });

        Ok(Self {
            runtime,
            profiles: switcher,
            shutdown: ShutdownHandle {
                requested,
                finished,
            },
            supervisor,
        })
    }

    #[must_use]
    pub fn shutdown_handle(&self) -> ShutdownHandle {
        self.shutdown.clone()
    }

    #[must_use]
    pub fn profiles(&self) -> ProfileSwitcher {
        self.profiles.clone()
    }

    #[must_use]
    pub fn capture_sources(
        &self,
        clipboard: Arc<dyn Clipboard>,
        screenshots: Arc<dyn ScreenshotCapturer>,
    ) -> CaptureSources {
        CaptureSources {
            runtime: self.runtime.handle().clone(),
            clipboard,
            screenshots,
        }
    }

    pub fn join(self) {
        self.shutdown.begin();
        if let Err(err) = self.runtime.block_on(self.supervisor) {
            tracing::error!(error = %err, "background services failed");
        }
    }
}

async fn stopped(mut stop: watch::Receiver<bool>) {
    if stop.wait_for(|requested| *requested).await.is_err() {
        tracing::debug!("shutdown handle dropped");
    }
}

async fn serve_ipc(ipc: IpcServer, window: WindowRequests, stop: impl Future<Output = ()>) {
    let handler = move |command: IpcCommand| {
        let window = window.clone();
        async move {
            match window.request(command.into()).await {
                Ok(()) => IpcResponse::Ok,
                Err(message) => IpcResponse::Error { message },
            }
        }
    };
    ipc.serve(handler, stop).await;
}

async fn quit_on_signal(window: WindowRequests) {
    match termination_signal().await {
        Ok(()) => window.send(WindowCommand::Quit),
        Err(err) => tracing::error!(error = %err, "failed to listen for termination signals"),
    }
}

#[cfg(unix)]
async fn termination_signal() -> io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
    }
    Ok(())
}

#[cfg(not(unix))]
async fn termination_signal() -> io::Result<()> {
    tokio::signal::ctrl_c().await
}
