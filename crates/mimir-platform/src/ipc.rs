use std::fs::{self, File, OpenOptions, TryLockError};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use crate::error::{PlatformError, PlatformResult};

#[cfg_attr(unix, path = "ipc/unix.rs")]
#[cfg_attr(not(unix), path = "ipc/tcp.rs")]
mod transport;

const MAX_FRAME_BYTES: u64 = 16 * 1024;
const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(2);
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum IpcCommand {
    Ping,
    Toggle,
    Show,
    Hide,
    Capture,
    CaptureWithNote,
    CaptureScreenshot,
    CaptureScreenshotWithNote,
    ReloadProfiles,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok,
    Error { message: String },
}

#[derive(Debug)]
pub struct Responder {
    stream: transport::Stream,
}

impl Responder {
    pub async fn respond(mut self, response: &IpcResponse) -> PlatformResult<()> {
        write_frame(&mut self.stream, response).await
    }
}

#[derive(Debug)]
pub struct IpcServer {
    listener: transport::Listener,
    path: PathBuf,
    _instance_lock: File,
}

impl IpcServer {
    pub async fn bind(path: &Path) -> PlatformResult<Self> {
        if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            transport::create_private_dir(parent).map_err(PlatformError::io(format!(
                "failed to create {}",
                parent.display()
            )))?;
        }

        let instance_lock = acquire_instance_lock(path)?;
        transport::clear_stale(path).await?;
        let listener = transport::listen(path)
            .await
            .map_err(PlatformError::io(format!(
                "failed to bind {}",
                path.display()
            )))?;

        Ok(Self {
            listener,
            path: path.to_path_buf(),
            _instance_lock: instance_lock,
        })
    }

    pub async fn accept_one(&self) -> PlatformResult<(IpcCommand, Responder)> {
        loop {
            let (stream, _) = self
                .listener
                .accept()
                .await
                .map_err(PlatformError::io("failed to accept ipc connection"))?;
            if let Some(request) = receive_command(stream).await {
                return Ok(request);
            }
        }
    }

    pub async fn serve<H, F>(&self, handler: H, shutdown: impl Future<Output = ()>)
    where
        H: Fn(IpcCommand) -> F + Send + Sync + 'static,
        F: Future<Output = IpcResponse> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let mut connections = JoinSet::new();
        tokio::pin!(shutdown);

        loop {
            tokio::select! {
                () = &mut shutdown => break,
                accepted = self.listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        connections.spawn(handle_connection(stream, Arc::clone(&handler)));
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "failed to accept ipc connection");
                        sleep(ACCEPT_RETRY_DELAY).await;
                    }
                },
                Some(finished) = connections.join_next() => log_handler_failure(finished),
            }
        }

        let drain = async {
            while let Some(finished) = connections.join_next().await {
                log_handler_failure(finished);
            }
        };
        if timeout(DRAIN_TIMEOUT, drain).await.is_err() {
            tracing::warn!("abandoning ipc connections still open at shutdown");
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_file(&self.path) {
            tracing::debug!(path = %self.path.display(), error = %err, "failed to remove ipc endpoint");
        }
    }
}

pub async fn send_command(
    path: &Path,
    cmd: IpcCommand,
    limit: Duration,
) -> PlatformResult<IpcResponse> {
    timeout(limit, exchange(path, cmd)).await.map_err(|_| {
        PlatformError::Ipc(format!(
            "no response from {} within {limit:?}",
            path.display()
        ))
    })?
}

async fn exchange(path: &Path, cmd: IpcCommand) -> PlatformResult<IpcResponse> {
    let mut stream = transport::connect(path).await.map_err(|err| {
        if matches!(
            err.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
        ) {
            PlatformError::NotRunning {
                path: path.to_path_buf(),
            }
        } else {
            PlatformError::Io {
                context: format!("failed to connect to {}", path.display()),
                source: err,
            }
        }
    })?;

    write_frame(&mut stream, &cmd).await?;
    let line = read_line(&mut stream).await?;
    if line.is_empty() {
        return Err(PlatformError::Ipc(
            "connection closed before a response was received".into(),
        ));
    }
    serde_json::from_slice(&line)
        .map_err(|err| PlatformError::Ipc(format!("invalid response: {err}")))
}

async fn handle_connection<H, F>(stream: transport::Stream, handler: Arc<H>)
where
    H: Fn(IpcCommand) -> F,
    F: Future<Output = IpcResponse>,
{
    let Some((command, responder)) = receive_command(stream).await else {
        return;
    };
    let response = handler(command).await;
    if let Err(err) = responder.respond(&response).await {
        tracing::debug!(error = %err, ?command, "ipc client left before the response was sent");
    }
}

async fn receive_command(mut stream: transport::Stream) -> Option<(IpcCommand, Responder)> {
    let line = match timeout(CLIENT_READ_TIMEOUT, read_line(&mut stream)).await {
        Ok(Ok(line)) if line.is_empty() => return None,
        Ok(Ok(line)) => line,
        Ok(Err(err)) => {
            tracing::debug!(error = %err, "failed to read ipc command");
            return None;
        }
        Err(_) => {
            tracing::debug!("ipc client sent no command in time");
            return None;
        }
    };

    let responder = Responder { stream };
    match serde_json::from_slice(&line) {
        Ok(command) => Some((command, responder)),
        Err(err) => {
            let response = IpcResponse::Error {
                message: format!("invalid command: {err}"),
            };
            if let Err(err) = responder.respond(&response).await {
                tracing::debug!(error = %err, "failed to reject invalid ipc command");
            }
            None
        }
    }
}

async fn read_line(stream: &mut transport::Stream) -> PlatformResult<Vec<u8>> {
    let mut line = Vec::new();
    BufReader::new(stream.take(MAX_FRAME_BYTES))
        .read_until(b'\n', &mut line)
        .await
        .map_err(PlatformError::io("failed to read ipc message"))?;
    Ok(line)
}

async fn write_frame(
    stream: &mut transport::Stream,
    message: &impl Serialize,
) -> PlatformResult<()> {
    let mut frame = serde_json::to_vec(message)
        .map_err(|err| PlatformError::Ipc(format!("failed to encode message: {err}")))?;
    frame.push(b'\n');
    stream
        .write_all(&frame)
        .await
        .map_err(PlatformError::io("failed to write ipc message"))
}

fn acquire_instance_lock(path: &Path) -> PlatformResult<File> {
    let mut lock_path = path.as_os_str().to_os_string();
    lock_path.push(".lock");
    let lock_path = PathBuf::from(lock_path);

    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(PlatformError::io(format!(
            "failed to open {}",
            lock_path.display()
        )))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(already_running()),
        Err(TryLockError::Error(source)) => Err(PlatformError::Io {
            context: format!("failed to lock {}", lock_path.display()),
            source,
        }),
    }
}

fn already_running() -> PlatformError {
    PlatformError::Ipc("another mimir instance is already running".into())
}

fn log_handler_failure(finished: Result<(), tokio::task::JoinError>) {
    if let Err(err) = finished {
        tracing::error!(error = %err, "ipc handler failed");
    }
}
