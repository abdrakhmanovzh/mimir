use std::future::Future;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mimir_platform::{IpcCommand, IpcResponse, IpcServer, PlatformResult};
use tokio::runtime::{Builder, Handle, Runtime};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::capture::CaptureDraft;
use crate::palette::PaletteDriver;
use crate::platform::{RuneTray, TrayCommand};
use crate::recall::{RecallDriver, RecallHandle};
use mimir_cli::error::{MimirError, MimirResult};
use mimir_cli::profile::ProfileStore;

const BLOCKING_TASK_GRACE: Duration = Duration::from_secs(1);

mod instant;
mod session;
mod switcher;

use instant::InstantCapturer;
pub use instant::{CaptureDevices, InstantCapture};
pub use switcher::{ProfileSwitcher, SaveOutcome, SwitchOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCommand {
    Toggle,
    Show,
    Hide,
    Capture,
    CaptureScreenshot,
    Quit,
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

#[derive(Debug, Clone)]
pub struct CaptureSources {
    runtime: Handle,
    devices: CaptureDevices,
}

impl CaptureSources {
    #[must_use]
    pub fn stage_clipboard(&self) -> JoinHandle<MimirResult<Option<CaptureDraft>>> {
        let clipboard = Arc::clone(&self.devices.clipboard);
        self.runtime.spawn(async move {
            CaptureDraft::from_clipboard(clipboard.as_ref())
                .await
                .map(Some)
        })
    }

    #[must_use]
    pub fn stage_screenshot(&self) -> JoinHandle<MimirResult<Option<CaptureDraft>>> {
        let screenshots = Arc::clone(&self.devices.screenshots);
        self.runtime
            .spawn(async move { CaptureDraft::from_screenshot(screenshots.as_ref()).await })
    }
}

#[derive(Debug)]
pub struct Services {
    runtime: Runtime,
    profiles: ProfileSwitcher,
    devices: CaptureDevices,
    instant: InstantCapturer,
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
        recall: (RecallHandle, RecallDriver),
        palette: PaletteDriver,
        window: WindowRequests,
        devices: CaptureDevices,
    ) -> MimirResult<Self> {
        Self::start_with_tray(socket, profiles, recall, palette, window, devices, true)
    }

    pub fn start_without_tray(
        socket: &Path,
        profiles: ProfileStore,
        recall: (RecallHandle, RecallDriver),
        palette: PaletteDriver,
        window: WindowRequests,
        devices: CaptureDevices,
    ) -> MimirResult<Self> {
        Self::start_with_tray(socket, profiles, recall, palette, window, devices, false)
    }

    fn start_with_tray(
        socket: &Path,
        profiles: ProfileStore,
        (recall_handle, mut recall): (RecallHandle, RecallDriver),
        palette: PaletteDriver,
        window: WindowRequests,
        devices: CaptureDevices,
        enable_tray: bool,
    ) -> MimirResult<Self> {
        profiles.require(profiles.active())?;
        let target = profiles.resolve(profiles.active());
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(MimirError::Runtime)?;
        let ipc = runtime.block_on(IpcServer::bind(socket))?;

        recall.reset(profiles.active());
        let (switcher, profile_driver) =
            ProfileSwitcher::channel(profiles, runtime.handle().clone());
        let (requested, stop) = watch::channel(false);
        let (finished_sender, finished) = watch::channel(false);
        let instant = InstantCapturer::new(devices.clone(), recall_handle);
        let router = CommandRouter {
            window: window.clone(),
            profiles: switcher.clone(),
            instant: instant.clone(),
        };
        let tray = enable_tray.then(|| start_tray(runtime.handle()));
        let supervisor = runtime.spawn(async move {
            let signals = tokio::spawn(quit_on_signal(window));
            let tray =
                tray.map(|tray| tokio::spawn(serve_tray(tray, router.clone(), stop.clone())));
            let palette = tokio::spawn(palette.run());
            let recall = tokio::spawn(profile_driver.run(target, recall, stop.clone()));
            let drained = async {
                stopped(stop).await;
                if let Err(err) = recall.await {
                    tracing::error!(error = %err, "recall service failed");
                }
            };
            serve_ipc(ipc, router, drained).await;
            signals.abort();
            palette.abort();
            if let Some(tray) = tray
                && let Err(err) = tray.await
            {
                tracing::error!(error = %err, "system tray failed");
            }
            finished_sender.send_replace(true);
        });

        Ok(Self {
            runtime,
            profiles: switcher,
            devices,
            instant,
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
    pub fn runtime(&self) -> Handle {
        self.runtime.handle().clone()
    }

    #[must_use]
    pub fn capture_sources(&self) -> CaptureSources {
        CaptureSources {
            runtime: self.runtime.handle().clone(),
            devices: self.devices.clone(),
        }
    }

    pub fn save_instantly(&self, source: InstantCapture) {
        self.runtime.spawn(self.instant.clone().run(source));
    }

    pub fn join(self) {
        self.shutdown.begin();
        if let Err(err) = self.runtime.block_on(self.supervisor) {
            tracing::error!(error = %err, "background services failed");
        }
        self.runtime.shutdown_timeout(BLOCKING_TASK_GRACE);
    }
}

async fn stopped(mut stop: watch::Receiver<bool>) {
    if stop.wait_for(|requested| *requested).await.is_err() {
        tracing::debug!("shutdown handle dropped");
    }
}

#[derive(Debug, Clone)]
struct CommandRouter {
    window: WindowRequests,
    profiles: ProfileSwitcher,
    instant: InstantCapturer,
}

impl CommandRouter {
    async fn run(&self, command: IpcCommand) -> Result<(), String> {
        let command = match command {
            IpcCommand::Ping => return Ok(()),
            IpcCommand::Capture => {
                tokio::spawn(self.instant.clone().run(InstantCapture::Clipboard));
                return Ok(());
            }
            IpcCommand::CaptureScreenshot => {
                tokio::spawn(self.instant.clone().run(InstantCapture::Screenshot));
                return Ok(());
            }
            IpcCommand::ReloadProfiles => {
                let reloaded = self.profiles.reload().await;
                return reloaded.map(drop).map_err(|err| err.to_string());
            }
            IpcCommand::Toggle => WindowCommand::Toggle,
            IpcCommand::Show => WindowCommand::Show,
            IpcCommand::Hide => WindowCommand::Hide,
            IpcCommand::CaptureWithNote => WindowCommand::Capture,
            IpcCommand::CaptureScreenshotWithNote => WindowCommand::CaptureScreenshot,
            IpcCommand::Quit => WindowCommand::Quit,
        };
        self.window.request(command).await
    }
}

async fn serve_ipc(ipc: IpcServer, router: CommandRouter, stop: impl Future<Output = ()>) {
    let handler = move |command: IpcCommand| {
        let router = router.clone();
        async move {
            match router.run(command).await {
                Ok(()) => IpcResponse::Ok,
                Err(message) => IpcResponse::Error { message },
            }
        }
    };
    ipc.serve(handler, stop).await;
}

fn start_tray(runtime: &Handle) -> JoinHandle<PlatformResult<RuneTray>> {
    if cfg!(target_os = "macos") {
        let tray = RuneTray::new();
        runtime.spawn(async move { tray })
    } else {
        runtime.spawn_blocking(RuneTray::new)
    }
}

async fn serve_tray(
    tray: JoinHandle<PlatformResult<RuneTray>>,
    router: CommandRouter,
    stop: watch::Receiver<bool>,
) {
    tokio::select! {
        () = stopped(stop) => {}
        () = forward_tray_commands(tray, router) => {}
    }
}

async fn forward_tray_commands(tray: JoinHandle<PlatformResult<RuneTray>>, router: CommandRouter) {
    let mut tray = match tray.await {
        Ok(Ok(tray)) => tray,
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "running without a system tray icon");
            return;
        }
        Err(err) => {
            tracing::error!(error = %err, "system tray failed to start");
            return;
        }
    };
    while let Some(picked) = tray.next_command().await {
        let command = match picked {
            TrayCommand::Toggle => IpcCommand::Toggle,
            TrayCommand::Capture => IpcCommand::Capture,
            TrayCommand::CaptureScreenshot => IpcCommand::CaptureScreenshot,
            TrayCommand::Quit => IpcCommand::Quit,
        };
        if let Err(err) = router.run(command).await {
            tracing::warn!(error = %err, ?picked, "tray command failed");
        }
    }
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
