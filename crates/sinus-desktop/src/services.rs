use std::future::Future;
use std::io;
use std::path::Path;
use std::pin::pin;

use std::time::Duration;

use sinus_client_sdk::SinusClient;
use sinus_platform::{IpcCommand, IpcResponse, IpcServer, LocalServerConfig, ManagedServer};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};

use crate::error::{DesktopError, DesktopResult};
use crate::profile::ServerTarget;
use crate::recall::{ConnectionStatus, RecallDriver, reconnect_delay};

const HEALTHY_UPTIME_RESET: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCommand {
    Toggle,
    Show,
    Hide,
    Quit,
}

impl WindowCommand {
    const fn from_ipc(command: IpcCommand) -> Option<Self> {
        match command {
            IpcCommand::Toggle => Some(Self::Toggle),
            IpcCommand::Show => Some(Self::Show),
            IpcCommand::Hide => Some(Self::Hide),
            IpcCommand::Quit => Some(Self::Quit),
            IpcCommand::Capture | IpcCommand::CaptureScreenshot => None,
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

#[derive(Debug)]
pub struct Services {
    runtime: Runtime,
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
        target: ServerTarget,
        recall: RecallDriver,
        window: WindowRequests,
    ) -> DesktopResult<Self> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(DesktopError::Runtime)?;
        let ipc = runtime.block_on(IpcServer::bind(socket))?;

        let (requested, stop) = watch::channel(false);
        let (finished_sender, finished) = watch::channel(false);
        let supervisor = runtime.spawn(async move {
            let signals = tokio::spawn(quit_on_signal(window.clone()));
            let recall = tokio::spawn(run_recall(target, recall, stop.clone()));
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
    let handler = move |command| {
        let window = window.clone();
        async move {
            let outcome = match WindowCommand::from_ipc(command) {
                Some(command) => window.request(command).await,
                None => Err("capture is not supported by this launcher yet".to_string()),
            };
            match outcome {
                Ok(()) => IpcResponse::Ok,
                Err(message) => IpcResponse::Error { message },
            }
        }
    };
    ipc.serve(handler, stop).await;
}

async fn run_recall(target: ServerTarget, recall: RecallDriver, stop: watch::Receiver<bool>) {
    match target {
        ServerTarget::Remote(client) => {
            until_stopped(stopped(stop), recall.run(client)).await;
        }
        ServerTarget::Managed(config) => {
            let mut stop_start = pin!(stopped(stop.clone()));
            let Some((client, server)) =
                until_stopped(stop_start.as_mut(), start_server(&config, &recall)).await
            else {
                return;
            };
            let recall_task = tokio::spawn(recall.run(client));
            supervise_managed_server(config, server, stop).await;
            recall_task.abort();
            if let Err(err) = recall_task.await
                && !err.is_cancelled()
            {
                tracing::error!(error = %err, "recall driver failed");
            }
        }
    }
}

async fn supervise_managed_server(
    config: LocalServerConfig,
    mut server: ManagedServer,
    stop: watch::Receiver<bool>,
) {
    let mut stop = pin!(stopped(stop));
    let mut started_at = Instant::now();
    let mut restarts = 0usize;

    loop {
        if !server.is_owned() {
            stop.await;
            return;
        }

        let exited = tokio::select! {
            () = stop.as_mut() => {
                if let Err(err) = server.shutdown().await {
                    tracing::error!(error = %err, "failed to stop the managed server");
                }
                return;
            }
            exited = server.wait_exited() => exited,
        };

        let Some(status) = exited else {
            continue;
        };
        tracing::warn!(
            ?status,
            "managed sinus-server exited unexpectedly, restarting"
        );

        if started_at.elapsed() >= HEALTHY_UPTIME_RESET {
            restarts = 0;
        }
        if until_stopped(stop.as_mut(), sleep(reconnect_delay(restarts)))
            .await
            .is_none()
        {
            return;
        }
        restarts += 1;

        let Some(restarted) = until_stopped(stop.as_mut(), restart_server(&config)).await else {
            return;
        };
        server = restarted;
        started_at = Instant::now();
    }
}

async fn restart_server(config: &LocalServerConfig) -> ManagedServer {
    let mut failures = 0usize;
    loop {
        match ManagedServer::ensure_running(config).await {
            Ok(server) => return server,
            Err(err) => {
                tracing::error!(error = %err, "failed to restart managed sinus-server");
                sleep(reconnect_delay(failures)).await;
                failures += 1;
            }
        }
    }
}

async fn until_stopped<T>(
    stop: impl Future<Output = ()>,
    work: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        () = stop => None,
        output = work => Some(output),
    }
}

async fn start_server(
    config: &LocalServerConfig,
    recall: &RecallDriver,
) -> (SinusClient, ManagedServer) {
    let mut failures = 0;
    loop {
        let message = match connect_to_server(config).await {
            Ok(connected) => return connected,
            Err(err) => err.to_string(),
        };
        tracing::error!("{message}");
        recall.report_connection(ConnectionStatus::Error(message));
        sleep(reconnect_delay(failures)).await;
        failures += 1;
    }
}

async fn connect_to_server(
    config: &LocalServerConfig,
) -> DesktopResult<(SinusClient, ManagedServer)> {
    let server = ManagedServer::ensure_running(config).await?;
    let client = SinusClient::from_url(server.base_url())?;
    Ok((client, server))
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
