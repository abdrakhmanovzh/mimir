use sinus_protocol::ServerEvent;
use tokio::sync::broadcast;

pub const DEFAULT_EVENT_CAPACITY: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedEvent {
    pub owner_id: String,
    pub event: ServerEvent,
}

#[derive(Debug, Clone)]
pub struct EventBus {
    sender: broadcast::Sender<ScopedEvent>,
}

impl EventBus {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity.max(1));
        Self { sender }
    }

    pub fn publish(&self, owner_id: &str, event: ServerEvent) {
        let _ = self.sender.send(ScopedEvent {
            owner_id: owner_id.to_string(),
            event,
        });
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<ScopedEvent> {
        self.sender.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(DEFAULT_EVENT_CAPACITY)
    }
}
