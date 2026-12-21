use std::future::Future;
use std::pin::pin;
use std::time::Duration;

use mimir_client_sdk::MimirClient;
use mimir_platform::{LocalServerConfig, ManagedServer};
use tokio::sync::watch;
use tokio::time::{Instant, sleep};

use super::stopped;
use crate::recall::{ConnectionStatus, RecallDriver, reconnect_delay};
use mimir_cli::error::MimirResult;
use mimir_cli::profile::ServerTarget;

const HEALTHY_UPTIME_RESET: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerOwnership {
    Own,
    Foreign,
}

pub async fn run_session(
    target: MimirResult<ServerTarget>,
    recall: &mut RecallDriver,
    stop: watch::Receiver<bool>,
) -> ServerOwnership {
    let mut ownership = ServerOwnership::Own;
    match target {
        Err(err) => recall.report_connection(ConnectionStatus::Error(err.to_string())),
        Ok(ServerTarget::Remote(client)) => {
            ownership = ServerOwnership::Foreign;
            until_stopped(stopped(stop.clone()), recall.run(client)).await;
        }
        Ok(ServerTarget::Managed(config)) => {
            let connected =
                until_stopped(stopped(stop.clone()), start_server(&config, recall)).await;
            if let Some((client, server)) = connected {
                (_, ownership) = tokio::join!(
                    until_stopped(stopped(stop.clone()), recall.run(client)),
                    supervise_managed_server(config, server, stop.clone()),
                );
            }
        }
    }
    stopped(stop).await;
    ownership
}

async fn supervise_managed_server(
    config: LocalServerConfig,
    mut server: ManagedServer,
    stop: watch::Receiver<bool>,
) -> ServerOwnership {
    let mut stop = pin!(stopped(stop));
    let mut started_at = Instant::now();
    let mut restarts = 0usize;

    loop {
        if !server.is_owned() {
            stop.await;
            return ServerOwnership::Foreign;
        }

        let exited = tokio::select! {
            () = stop.as_mut() => {
                if let Err(err) = server.shutdown().await {
                    tracing::error!(error = %err, "failed to stop the managed server");
                }
                return ServerOwnership::Own;
            }
            exited = server.wait_exited() => exited,
        };

        let Some(status) = exited else {
            continue;
        };
        tracing::warn!(
            ?status,
            "managed mimir-server exited unexpectedly, restarting"
        );

        if started_at.elapsed() >= HEALTHY_UPTIME_RESET {
            restarts = 0;
        }
        if until_stopped(stop.as_mut(), sleep(reconnect_delay(restarts)))
            .await
            .is_none()
        {
            return ServerOwnership::Own;
        }
        restarts += 1;

        let Some(restarted) = until_stopped(stop.as_mut(), restart_server(&config)).await else {
            return ServerOwnership::Own;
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
                tracing::error!(error = %err, "failed to restart managed mimir-server");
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
) -> (MimirClient, ManagedServer) {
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
) -> MimirResult<(MimirClient, ManagedServer)> {
    let server = ManagedServer::ensure_running(config).await?;
    let client = MimirClient::from_url(server.base_url())?;
    Ok((client, server))
}
