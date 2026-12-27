use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use mimir_platform::Clipboard;
use mimir_plugin_rt::PluginPreview;
use mimir_protocol::{
    CollectionSummary, ItemDetail, ItemSummary, PluginInfo, UpdateItemRequest, UpdatePluginRequest,
    VaultFacets,
};
use tokio::sync::{mpsc, oneshot, watch};

use crate::picture::Picture;
use crate::plugins::ClientPlugins;
use mimir_cli::capture::Capture;
use mimir_cli::error::{MimirError, MimirResult};
use mimir_cli::garden::GardenProposal;

mod actions;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub tone: Tone,
    pub message: String,
    shown_at: Instant,
}

impl Toast {
    #[must_use]
    pub fn new(tone: Tone, message: impl Into<String>) -> Self {
        Self {
            tone,
            message: message.into(),
            shown_at: Instant::now(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrashState {
    pub items: Loadable<Arc<Vec<ItemSummary>>>,
    pub pending_purge: Option<String>,
    pub pending_empty: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecallState {
    pub session: u64,
    pub profile: String,
    pub query: String,
    pub collections: Arc<Vec<CollectionSummary>>,
    pub active_collection: Option<String>,
    pub active_kind: Option<String>,
    pub active_tag: Option<String>,
    pub results_query: Option<String>,
    pub results_collection: Option<String>,
    pub results_kind: Option<String>,
    pub results_tag: Option<String>,
    pub items: Arc<Vec<ItemSummary>>,
    pub next_cursor: Option<String>,
    pub searching: bool,
    pub search_error: Option<String>,
    pub selected: Option<usize>,
    pub detail: Loadable<Arc<ItemDetail>>,
    pub preview: Loadable<Arc<Picture>>,
    pub custom_preview: Option<Arc<PluginPreview>>,
    pub facets: VaultFacets,
    pub thumbnails: Arc<HashMap<String, Arc<Picture>>>,
    pub connection: ConnectionStatus,
    pub pending_delete: Option<String>,
    pub trash: TrashState,
    pub plugins: Loadable<Arc<Vec<PluginInfo>>>,
    pub toast: Option<Toast>,
}

impl RecallState {
    #[must_use]
    pub fn is_showing_current_results(&self) -> bool {
        self.results_query.as_ref() == Some(&self.query)
            && self.results_collection == self.active_collection
            && self.results_kind == self.active_kind
            && self.results_tag == self.active_tag
    }

    #[must_use]
    pub const fn has_rail_filter(&self) -> bool {
        self.active_collection.is_some() || self.active_kind.is_some() || self.active_tag.is_some()
    }

    #[must_use]
    pub fn selected_item(&self) -> Option<&ItemSummary> {
        self.selected.and_then(|index| self.items.get(index))
    }

    #[must_use]
    pub fn thumbnail(&self, item: &ItemSummary) -> Option<&Arc<Picture>> {
        let blob_id = item.preview_blob_id.as_ref()?;
        self.thumbnails.get(blob_id)
    }

    #[must_use]
    pub fn selected_detail(&self) -> Option<&Arc<ItemDetail>> {
        let selected = self.selected_item()?;
        self.detail
            .ready()
            .filter(|detail| detail.summary.id == selected.id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecallCommand {
    SetQuery(String),
    SetCollection(Option<String>),
    SetKind(Option<String>),
    SetTag(Option<String>),
    ClearFilters,
    NextCollection,
    PreviousCollection,
    SelectNext,
    SelectPrevious,
    Select(String),
    LoadMore,
    Refresh,
    Copy,
    OpenUrl,
    Reprocess,
    Delete,
    CancelDelete,
    LoadTrash,
    Restore(String),
    Purge(String),
    EmptyTrash,
    LoadPlugins,
}

type Reply<T = ()> = oneshot::Sender<MimirResult<T>>;

#[derive(Debug)]
enum Message {
    Command(RecallCommand),
    Capture {
        capture: Capture,
        reply: Reply,
    },
    Update {
        item_id: String,
        request: UpdateItemRequest,
        reply: Reply,
    },
    SaveBlob {
        item_id: String,
        blob_id: String,
        path: PathBuf,
        reply: Reply,
    },
    Garden(GardenRequest),
    Plugins(PluginRequest),
}

#[derive(Debug)]
enum PluginRequest {
    Fetch {
        reply: Reply<Arc<Vec<PluginInfo>>>,
    },
    Update {
        plugin_id: String,
        request: UpdatePluginRequest,
        reply: Reply<PluginInfo>,
    },
}

#[derive(Debug)]
enum GardenRequest {
    Propose {
        reply: Reply<GardenProposal>,
    },
    CreateCollections {
        names: Vec<String>,
        reply: Reply<usize>,
    },
    Reprocess {
        item_ids: Vec<String>,
        reply: Reply<usize>,
    },
}

#[derive(Debug, Clone)]
pub struct RecallHandle {
    messages: mpsc::UnboundedSender<Message>,
    state: watch::Receiver<RecallState>,
}

impl RecallHandle {
    pub fn send(&self, command: RecallCommand) {
        self.post(Message::Command(command));
    }

    pub fn capture(
        &self,
        capture: Capture,
    ) -> impl Future<Output = MimirResult<()>> + Send + use<> {
        let (reply, outcome) = oneshot::channel();
        self.post(Message::Capture { capture, reply });
        confirmed(outcome)
    }

    pub fn update_item(
        &self,
        item_id: String,
        request: UpdateItemRequest,
    ) -> impl Future<Output = MimirResult<()>> + Send + use<> {
        let (reply, outcome) = oneshot::channel();
        self.post(Message::Update {
            item_id,
            request,
            reply,
        });
        confirmed(outcome)
    }

    pub fn save_blob(
        &self,
        item_id: String,
        blob_id: String,
        path: PathBuf,
    ) -> impl Future<Output = MimirResult<()>> + Send + use<> {
        let (reply, outcome) = oneshot::channel();
        self.post(Message::SaveBlob {
            item_id,
            blob_id,
            path,
            reply,
        });
        confirmed(outcome)
    }

    pub fn garden_propose(
        &self,
    ) -> impl Future<Output = MimirResult<GardenProposal>> + Send + use<> {
        let (reply, outcome) = oneshot::channel();
        self.post(Message::Garden(GardenRequest::Propose { reply }));
        confirmed(outcome)
    }

    pub fn fetch_plugins(
        &self,
    ) -> impl Future<Output = MimirResult<Arc<Vec<PluginInfo>>>> + Send + use<> {
        let (reply, outcome) = oneshot::channel();
        self.post(Message::Plugins(PluginRequest::Fetch { reply }));
        confirmed(outcome)
    }

    pub fn update_plugin(
        &self,
        plugin_id: String,
        request: UpdatePluginRequest,
    ) -> impl Future<Output = MimirResult<PluginInfo>> + Send + use<> {
        let (reply, outcome) = oneshot::channel();
        self.post(Message::Plugins(PluginRequest::Update {
            plugin_id,
            request,
            reply,
        }));
        confirmed(outcome)
    }

    pub fn garden_apply_collections(
        &self,
        names: Vec<String>,
    ) -> impl Future<Output = MimirResult<usize>> + Send + use<> {
        let (reply, outcome) = oneshot::channel();
        self.post(Message::Garden(GardenRequest::CreateCollections {
            names,
            reply,
        }));
        confirmed(outcome)
    }

    pub fn reprocess_items(
        &self,
        item_ids: Vec<String>,
    ) -> impl Future<Output = MimirResult<usize>> + Send + use<> {
        let (reply, outcome) = oneshot::channel();
        self.post(Message::Garden(GardenRequest::Reprocess {
            item_ids,
            reply,
        }));
        confirmed(outcome)
    }

    #[must_use]
    pub fn state(&self) -> RecallState {
        self.state.borrow().clone()
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<RecallState> {
        self.state.clone()
    }

    fn post(&self, message: Message) {
        if self.messages.send(message).is_err() {
            tracing::debug!("recall controller already stopped");
        }
    }
}

async fn confirmed<T>(outcome: oneshot::Receiver<MimirResult<T>>) -> MimirResult<T> {
    outcome.await.unwrap_or(Err(MimirError::Interrupted))
}

#[must_use]
pub fn recall(
    clipboard: Arc<dyn Clipboard>,
    plugins: ClientPlugins,
) -> (RecallHandle, RecallDriver) {
    let (messages, inbox) = mpsc::unbounded_channel();
    let (publisher, state) = watch::channel(RecallState::default());
    (
        RecallHandle { messages, state },
        RecallDriver::new(inbox, publisher, clipboard, plugins),
    )
}
