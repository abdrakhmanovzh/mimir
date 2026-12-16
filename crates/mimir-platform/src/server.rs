use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use reqwest::{Client, StatusCode};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

use crate::error::{PlatformError, PlatformResult};
use crate::profile::LocalServerConfig;

const HEALTH_PATH: &str = "/v1/health";
const HEALTH_CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const HEALTH_REQUEST_TIMEOUT: Duration = Duration::from_secs(1);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);
const OUTPUT_TAIL_LINES: usize = 20;

#[derive(Debug)]
pub struct ManagedServer {
    base_url: String,
    child: Option<Child>,
}

impl ManagedServer {
    pub async fn ensure_running(config: &LocalServerConfig) -> PlatformResult<Self> {
        let base_url = config.base_url();
        let probe = HealthProbe::new(&base_url)?;
        if probe.is_healthy().await {
            return Ok(Self {
                base_url,
                child: None,
            });
        }

        let child = spawn_until_healthy(config, &probe).await?;
        Ok(Self { base_url, child })
    }

    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    #[must_use]
    pub const fn is_owned(&self) -> bool {
        self.child.is_some()
    }

    pub async fn wait_exited(&mut self) -> Option<io::Result<ExitStatus>> {
        let child = self.child.as_mut()?;
        let status = child.wait().await;
        self.child = None;
        Some(status)
    }

    pub async fn shutdown(mut self) -> PlatformResult<()> {
        match self.child.take() {
            Some(mut child) => terminate(&mut child)
                .await
                .map_err(PlatformError::io("failed to stop mimir-server")),
            None => Ok(()),
        }
    }
}

struct HealthProbe {
    client: Client,
    url: String,
}

impl HealthProbe {
    fn new(base_url: &str) -> PlatformResult<Self> {
        let client = Client::builder()
            .no_proxy()
            .connect_timeout(HEALTH_CONNECT_TIMEOUT)
            .timeout(HEALTH_REQUEST_TIMEOUT)
            .build()
            .map_err(|err| {
                PlatformError::ServerStartup(format!("failed to build health client: {err}"))
            })?;
        Ok(Self {
            client,
            url: format!("{base_url}{HEALTH_PATH}"),
        })
    }

    async fn is_healthy(&self) -> bool {
        self.client
            .get(&self.url)
            .send()
            .await
            .is_ok_and(|response| response.status() == StatusCode::OK)
    }
}

async fn spawn_until_healthy(
    config: &LocalServerConfig,
    probe: &HealthProbe,
) -> PlatformResult<Option<Child>> {
    let program = resolve_server_bin(config);
    let mut child = server_command(&program, config).spawn().map_err(|err| {
        PlatformError::ServerStartup(format!("could not run {}: {err}", program.display()))
    })?;
    let stderr_tail = child.stderr.take().map(forward_output);
    child.stdout.take().map(forward_output);

    let deadline = Instant::now() + config.startup_timeout();
    loop {
        let exited = child
            .try_wait()
            .map_err(PlatformError::io("failed to inspect mimir-server"))?;
        let healthy = probe.is_healthy().await;
        match (exited, healthy) {
            (None, true) => return Ok(Some(child)),
            (Some(_), true) => return Ok(None),
            (Some(status), false) => {
                return Err(PlatformError::ServerStartup(format!(
                    "{} exited early ({status}){}",
                    program.display(),
                    collect_tail(stderr_tail).await
                )));
            }
            (None, false) => {}
        }
        if Instant::now() >= deadline {
            child.kill().await.map_err(PlatformError::io(
                "failed to stop unresponsive mimir-server",
            ))?;
            return Err(PlatformError::ServerStartup(format!(
                "{} was not healthy within {:?}{}",
                probe.url,
                config.startup_timeout(),
                collect_tail(stderr_tail).await
            )));
        }
        sleep(POLL_INTERVAL).await;
    }
}

fn resolve_server_bin(config: &LocalServerConfig) -> PathBuf {
    let name = format!("mimir-server{}", std::env::consts::EXE_SUFFIX);
    config
        .server_bin
        .clone()
        .or_else(|| {
            let sibling = std::env::current_exe().ok()?.with_file_name(&name);
            sibling.is_file().then_some(sibling)
        })
        .unwrap_or_else(|| name.into())
}

fn server_command(program: &Path, config: &LocalServerConfig) -> Command {
    let mut command = Command::new(program);
    command.arg("--bind").arg(config.bind.to_string());
    if let Some(data_dir) = &config.data_dir {
        command.arg("--data-dir").arg(data_dir);
    }
    let config_path = config.server_config_path();
    if config.config_path.is_some() || config_path.is_file() {
        command.arg("--config").arg(config_path);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

fn forward_output<R>(output: R) -> JoinHandle<VecDeque<String>>
where
    R: AsyncRead + Send + Unpin + 'static,
{
    tokio::spawn(async move {
        let mut reader = BufReader::new(output);
        let mut tail = VecDeque::with_capacity(OUTPUT_TAIL_LINES);
        let mut line = Vec::new();
        while matches!(reader.read_until(b'\n', &mut line).await, Ok(read) if read > 0) {
            let text = String::from_utf8_lossy(&line).trim_end().to_string();
            line.clear();
            tracing::debug!(target: "mimir_server", "{text}");
            if tail.len() == OUTPUT_TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(text);
        }
        tail
    })
}

async fn collect_tail(output: Option<JoinHandle<VecDeque<String>>>) -> String {
    let Some(output) = output else {
        return String::new();
    };
    match timeout(OUTPUT_DRAIN_TIMEOUT, output).await {
        Ok(Ok(tail)) if !tail.is_empty() => {
            format!(": {}", Vec::from(tail).join("\n"))
        }
        _ => String::new(),
    }
}

async fn terminate(child: &mut Child) -> io::Result<()> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    request_exit(child)?;
    if let Ok(exited) = timeout(SHUTDOWN_GRACE, child.wait()).await {
        return exited.map(|_| ());
    }
    tracing::warn!("mimir-server ignored the shutdown request, killing it");
    child.kill().await
}

#[cfg(unix)]
fn request_exit(child: &mut Child) -> io::Result<()> {
    let pid = child
        .id()
        .and_then(|pid| i32::try_from(pid).ok())
        .and_then(rustix::process::Pid::from_raw);
    match pid {
        Some(pid) => Ok(rustix::process::kill_process(
            pid,
            rustix::process::Signal::TERM,
        )?),
        None => child.start_kill(),
    }
}

#[cfg(not(unix))]
fn request_exit(child: &mut Child) -> io::Result<()> {
    child.start_kill()
}
