use std::time::Duration;

use mimir_client_sdk::{ClientError, EventStream, MimirClient};
use mimir_protocol::ServerEvent;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::mpsc::error::SendError;
use tokio::time::sleep;

use super::ConnectionStatus;

const RECONNECT_DELAYS: [Duration; 4] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
];

#[derive(Debug)]
pub enum LiveUpdate {
    Connection(ConnectionStatus),
    Event(ServerEvent),
}

#[must_use]
pub fn reconnect_delay(failures: usize) -> Duration {
    RECONNECT_DELAYS[failures.min(RECONNECT_DELAYS.len() - 1)]
}

pub async fn follow_events(
    client: MimirClient,
    updates: UnboundedSender<LiveUpdate>,
) -> Result<(), SendError<LiveUpdate>> {
    let mut failures = 0;
    loop {
        let status = match client.subscribe_events().await {
            Ok(stream) => {
                failures = 0;
                updates.send(LiveUpdate::Connection(ConnectionStatus::Connected))?;
                forward_events(stream, &updates).await?;
                ConnectionStatus::Reconnecting
            }
            Err(err) => {
                tracing::debug!(error = %err, "failed to subscribe to server events");
                match err {
                    ClientError::Http(_) => ConnectionStatus::Reconnecting,
                    rejected => ConnectionStatus::Error(rejected.to_string()),
                }
            }
        };
        updates.send(LiveUpdate::Connection(status))?;
        sleep(reconnect_delay(failures)).await;
        failures += 1;
    }
}

async fn forward_events(
    mut stream: EventStream,
    updates: &UnboundedSender<LiveUpdate>,
) -> Result<(), SendError<LiveUpdate>> {
    while let Some(next) = stream.next_event().await {
        match next {
            Ok(event) => updates.send(LiveUpdate::Event(event))?,
            Err(err) => tracing::warn!(error = %err, "skipped a server event"),
        }
    }
    Ok(())
}
