use std::sync::Arc;

use gpui::Image;
use sinus_protocol::{ItemDetail, ItemSummary};
use tokio::sync::{mpsc, watch};

pub mod blob_cache;
mod controller;
mod live;

pub use controller::RecallDriver;
pub use live::reconnect_delay;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ConnectionStatus {
    #[default]
    Connecting,
    Connected,
    Reconnecting,
    Error(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Loadable<T> {
    #[default]
    Empty,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Loadable<T> {
    pub const fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecallState {
    pub query: String,
    pub results_query: Option<String>,
    pub items: Arc<Vec<ItemSummary>>,
    pub next_cursor: Option<String>,
    pub searching: bool,
    pub search_error: Option<String>,
    pub selected: Option<usize>,
    pub detail: Loadable<Arc<ItemDetail>>,
    pub preview: Loadable<Arc<Image>>,
    pub connection: ConnectionStatus,
}

impl RecallState {
    #[must_use]
    pub fn selected_item(&self) -> Option<&ItemSummary> {
        self.selected.and_then(|index| self.items.get(index))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecallCommand {
    SetQuery(String),
    SelectNext,
    SelectPrevious,
    Select(String),
    LoadMore,
    Refresh,
}

#[derive(Debug, Clone)]
pub struct RecallHandle {
    commands: mpsc::UnboundedSender<RecallCommand>,
    state: watch::Receiver<RecallState>,
}

impl RecallHandle {
    pub fn send(&self, command: RecallCommand) {
        if self.commands.send(command).is_err() {
            tracing::debug!("recall controller already stopped");
        }
    }

    #[must_use]
    pub fn state(&self) -> RecallState {
        self.state.borrow().clone()
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<RecallState> {
        self.state.clone()
    }
}

#[must_use]
pub fn recall() -> (RecallHandle, RecallDriver) {
    let (commands, inbox) = mpsc::unbounded_channel();
    let (publisher, state) = watch::channel(RecallState::default());
    (
        RecallHandle { commands, state },
        RecallDriver::new(inbox, publisher),
    )
}
