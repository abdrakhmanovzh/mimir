use std::convert::Infallible;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_stream::Stream;
use tokio_stream::wrappers::ReceiverStream;

use crate::auth::AuthenticatedActor;
use crate::events::ScopedEvent;
use crate::state::AppState;

const CLIENT_BUFFER: usize = 64;
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);

pub async fn stream(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let receiver = state.events.subscribe();
    let shutdown = state.shutdown_receiver();
    let (sender, outbound) = mpsc::channel(CLIENT_BUFFER);

    tokio::spawn(forward_events(actor.id, receiver, shutdown, sender));

    Sse::new(ReceiverStream::new(outbound)).keep_alive(
        KeepAlive::new()
            .interval(KEEP_ALIVE_INTERVAL)
            .text("keep-alive"),
    )
}

async fn forward_events(
    owner_id: String,
    mut receiver: broadcast::Receiver<ScopedEvent>,
    mut shutdown: watch::Receiver<bool>,
    sender: mpsc::Sender<Result<Event, Infallible>>,
) {
    if *shutdown.borrow() {
        return;
    }

    loop {
        tokio::select! {
            () = sender.closed() => break,
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            incoming = receiver.recv() => match incoming {
                Ok(scoped) if scoped.owner_id == owner_id => {
                    let Some(event) = encode(&scoped) else {
                        continue;
                    };
                    if sender.send(Ok(event)).await.is_err() {
                        break;
                    }
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(owner = %owner_id, skipped, "sse subscriber lagged");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
        }
    }
}

fn encode(scoped: &ScopedEvent) -> Option<Event> {
    match Event::default()
        .event(scoped.event.event_name())
        .json_data(&scoped.event)
    {
        Ok(event) => Some(event),
        Err(err) => {
            tracing::error!(error = %err, "failed to encode sse event");
            None
        }
    }
}
