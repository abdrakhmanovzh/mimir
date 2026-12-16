use std::time::Duration;

use mimir_client_sdk::MimirClient;
use mimir_platform::{LocalServerConfig, ManagedServer};
use tokio::time::{Instant, sleep};

use crate::error::DesktopResult;
use crate::profile::ServerTarget;

const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(100);

pub struct ServerConnection {
    client: MimirClient,
    local: Option<LocalServerConfig>,
    server: Option<ManagedServer>,
}

impl ServerConnection {
    pub async fn open(target: ServerTarget) -> DesktopResult<Self> {
        Ok(match target {
            ServerTarget::Remote(client) => Self {
                client,
                local: None,
                server: None,
            },
            ServerTarget::Managed(config) => {
                let server = ManagedServer::ensure_running(&config).await?;
                Self {
                    client: MimirClient::from_url(server.base_url())?,
                    local: Some(config),
                    server: Some(server).filter(ManagedServer::is_owned),
                }
            }
        })
    }

    pub const fn client(&self) -> &MimirClient {
        &self.client
    }

    pub const fn owns_server(&self) -> bool {
        self.server.is_some()
    }

    pub fn local_startup_timeout(&self) -> Option<Duration> {
        self.local.as_ref().map(LocalServerConfig::startup_timeout)
    }

    pub async fn restart_owned_server(&mut self) -> DesktopResult<bool> {
        let (Some(config), Some(server)) = (&self.local, self.server.take()) else {
            return Ok(false);
        };
        server.shutdown().await?;
        self.server =
            Some(ManagedServer::ensure_running(config).await?).filter(ManagedServer::is_owned);
        Ok(true)
    }

    pub async fn wait_until_healthy(&self, timeout: Duration) -> DesktopResult<()> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.client.health().await {
                Ok(_) => return Ok(()),
                Err(err) if Instant::now() >= deadline => return Err(err.into()),
                Err(_) => sleep(HEALTH_POLL_INTERVAL).await,
            }
        }
    }

    pub async fn close(self) {
        if let Some(server) = self.server
            && let Err(err) = server.shutdown().await
        {
            tracing::warn!("failed to stop the local server: {err}");
        }
    }
}
