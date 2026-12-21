use mimir_client_sdk::MimirClient;
use mimir_platform::ManagedServer;

use crate::error::DesktopResult;
use crate::profile::ServerTarget;

pub struct ServerConnection {
    client: MimirClient,
    server: Option<ManagedServer>,
}

impl ServerConnection {
    pub async fn open(target: ServerTarget) -> DesktopResult<Self> {
        Ok(match target {
            ServerTarget::Remote(client) => Self {
                client,
                server: None,
            },
            ServerTarget::Managed(config) => {
                let server = ManagedServer::ensure_running(&config).await?;
                Self {
                    client: MimirClient::from_url(server.base_url())?,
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

    pub async fn close(self) {
        if let Some(server) = self.server
            && let Err(err) = server.shutdown().await
        {
            tracing::warn!("failed to stop the local server: {err}");
        }
    }
}
