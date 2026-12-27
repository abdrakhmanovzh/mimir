use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::mem;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mimir_client_sdk::{ClientError, ClientResult, ListItemsParams, MimirClient};
use mimir_platform::{Clipboard, open_url};
use mimir_plugin_rt::{HookName, PluginPreview};
use mimir_protocol::{
    CollectionSummary, EmptyTrashResponse, ItemDetail, ItemSummary, Page, PluginInfo, ServerEvent,
    UpdateItemRequest, VaultFacets, search_terms,
};
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinError, JoinSet};
use tokio::time::{Instant, sleep_until};

use super::actions::{copy_primary, save_blob};
use super::blob_cache::{BlobCache, CachedBlob};
use super::live::{LiveUpdate, follow_events};
use super::{
    ConnectionStatus, GardenRequest, Loadable, Message, PluginRequest, RecallCommand, RecallState,
    Reply, Toast, Tone,
};
use crate::files::preview_blob_id;
use crate::plugins::ClientPlugins;
use mimir_cli::capture::Capture;
use mimir_cli::error::{MimirError, MimirResult};
use mimir_cli::filters::effective_query;
use mimir_cli::garden;
use mimir_cli::plugin_settings::missing_plugin;
use mimir_cli::vault::{deleted_items, purge_item};

const PAGE_SIZE: u32 = 50;
const PREFETCH_DISTANCE: usize = 10;
const NOT_IN_TRASH: &str = "This item is no longer in the trash";
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(60);
const KEPT_THUMBNAILS: usize = 100;
const THUMBNAIL_CONCURRENCY: usize = 6;

pub struct RecallDriver {
    messages: mpsc::UnboundedReceiver<Message>,
    state: watch::Sender<RecallState>,
    clipboard: Arc<dyn Clipboard>,
    plugins: ClientPlugins,
}

impl fmt::Debug for RecallDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecallDriver")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl RecallDriver {
    pub(super) const fn new(
        messages: mpsc::UnboundedReceiver<Message>,
        state: watch::Sender<RecallState>,
        clipboard: Arc<dyn Clipboard>,
        plugins: ClientPlugins,
    ) -> Self {
        Self {
            messages,
            state,
            clipboard,
            plugins,
        }
    }

    pub fn report_connection(&self, status: ConnectionStatus) {
        self.state.send_modify(|state| state.connection = status);
    }

    pub fn reset(&mut self, profile: &str) {
        while self.messages.try_recv().is_ok() {}
        self.state.send_modify(|state| {
            *state = RecallState {
                session: state.session + 1,
                profile: profile.to_string(),
                ..RecallState::default()
            };
        });
    }

    pub async fn run(&mut self, client: MimirClient) {
        let (live_sender, mut live) = mpsc::unbounded_channel();
        let mut subscription = JoinSet::new();
        subscription.spawn(follow_events(client.clone(), live_sender));

        let mut controller = Controller::new(
            client,
            self.state.clone(),
            Arc::clone(&self.clipboard),
            self.plugins.clone(),
        );
        controller.search();
        controller.load_collections();
        loop {
            let search_due = controller.search_due;
            tokio::select! {
                message = self.messages.recv() => match message {
                    Some(Message::Command(command)) => controller.handle(command),
                    Some(Message::Capture { capture, reply }) => controller.capture(capture, reply),
                    Some(Message::Update { item_id, request, reply }) => {
                        controller.update_item(PendingUpdate { item_id, request, reply });
                    }
                    Some(Message::SaveBlob { item_id, blob_id, path, reply }) => {
                        controller.save_blob(item_id, blob_id, path, reply);
                    }
                    Some(Message::Garden(request)) => controller.garden(request),
                    Some(Message::Plugins(request)) => controller.plugins_request(request),
                    None => break,
                },
                Some(update) = live.recv() => controller.apply_live(update),
                Some(finished) = controller.tasks.join_next() => controller.finish(finished),
                () = sleep_until(search_due.unwrap_or_else(Instant::now)), if search_due.is_some() => {
                    controller.search();
                }
            }
        }
    }
}

struct PendingUpdate {
    item_id: String,
    request: UpdateItemRequest,
    reply: Reply,
}

enum Outcome {
    Search {
        generation: u64,
        result: ClientResult<Page<ItemSummary>>,
    },
    NextPage {
        generation: u64,
        result: ClientResult<Page<ItemSummary>>,
    },
    Detail {
        serial: u64,
        result: ClientResult<Arc<ItemDetail>>,
    },
    Preview {
        blob_id: String,
        result: ClientResult<Arc<CachedBlob>>,
    },
    CustomPreview {
        serial: u64,
        preview: Option<PluginPreview>,
    },
    Thumbnail {
        blob_id: String,
        result: ClientResult<Arc<CachedBlob>>,
    },
    Collections(ClientResult<Vec<CollectionSummary>>),
    Facets(ClientResult<VaultFacets>),
    Captured {
        result: ClientResult<()>,
        reply: Reply,
    },
    Updated {
        result: ClientResult<Box<ItemSummary>>,
        reply: Reply,
    },
    Deleted {
        item_id: String,
        result: ClientResult<()>,
    },
    Trash(ClientResult<Vec<ItemSummary>>),
    Emptied(ClientResult<EmptyTrashResponse>),
    Plugins(ClientResult<Vec<PluginInfo>>),
    PluginsFetched {
        result: ClientResult<Vec<PluginInfo>>,
        reply: Reply<Arc<Vec<PluginInfo>>>,
    },
    PluginUpdated {
        plugin_id: String,
        result: ClientResult<Box<PluginInfo>>,
        reply: Reply<PluginInfo>,
    },
    Restored {
        item_id: String,
        result: ClientResult<()>,
    },
    Purged {
        item_id: String,
        result: ClientResult<bool>,
    },
    CollectionsCreated {
        result: ClientResult<usize>,
        reply: Reply<usize>,
    },
    Answered,
    Notify(MimirResult<&'static str>),
}

struct Controller {
    client: MimirClient,
    state: watch::Sender<RecallState>,
    clipboard: Arc<dyn Clipboard>,
    plugins: ClientPlugins,
    blobs: Arc<BlobCache>,
    tasks: JoinSet<Outcome>,
    generation: u64,
    search_due: Option<Instant>,
    search_task: Option<AbortHandle>,
    page_task: Option<AbortHandle>,
    detail_task: Option<AbortHandle>,
    detail_serial: u64,
    preview_task: Option<AbortHandle>,
    preview_blob: Option<String>,
    custom_preview_task: Option<AbortHandle>,
    custom_preview_serial: u64,
    collections_task: Option<AbortHandle>,
    facets_task: Option<AbortHandle>,
    has_stale_facets: bool,
    thumbnail_queue: VecDeque<(String, String)>,
    thumbnails_requested: HashSet<String>,
    thumbnails_in_flight: usize,
    copy_task: Option<AbortHandle>,
    trash_task: Option<AbortHandle>,
    plugins_task: Option<AbortHandle>,
    update_task: Option<AbortHandle>,
    pending_updates: VecDeque<PendingUpdate>,
}

impl Controller {
    fn new(
        client: MimirClient,
        state: watch::Sender<RecallState>,
        clipboard: Arc<dyn Clipboard>,
        plugins: ClientPlugins,
    ) -> Self {
        Self {
            client,
            state,
            clipboard,
            plugins,
            blobs: Arc::default(),
            tasks: JoinSet::new(),
            generation: 0,
            search_due: None,
            search_task: None,
            page_task: None,
            detail_task: None,
            detail_serial: 0,
            preview_task: None,
            preview_blob: None,
            custom_preview_task: None,
            custom_preview_serial: 0,
            collections_task: None,
            facets_task: None,
            has_stale_facets: true,
            thumbnail_queue: VecDeque::new(),
            thumbnails_requested: HashSet::new(),
            thumbnails_in_flight: 0,
            copy_task: None,
            trash_task: None,
            plugins_task: None,
            update_task: None,
            pending_updates: VecDeque::new(),
        }
    }

    fn handle(&mut self, command: RecallCommand) {
        match command {
            RecallCommand::SetQuery(query) => self.set_query(query),
            RecallCommand::SetCollection(id) => self.set_collection(id),
            RecallCommand::SetKind(kind) => self.set_kind(kind),
            RecallCommand::SetTag(tag) => self.set_tag(tag),
            RecallCommand::ClearFilters => self.clear_filters(),
            RecallCommand::NextCollection => self.cycle_collection(1),
            RecallCommand::PreviousCollection => {
                let last = self.state.borrow().collections.len();
                self.cycle_collection(last);
            }
            RecallCommand::SelectNext => {
                self.select(|state| Some(state.selected.map_or(0, |index| index + 1)));
            }
            RecallCommand::SelectPrevious => {
                self.select(|state| {
                    Some(state.selected.map_or(0, |index| index.saturating_sub(1)))
                });
            }
            RecallCommand::Select(id) => {
                self.select(|state| state.items.iter().position(|item| item.id == id));
            }
            RecallCommand::LoadMore => self.load_more(),
            RecallCommand::Refresh => self.refresh(),
            RecallCommand::Copy => self.copy_selected(),
            RecallCommand::OpenUrl => self.open_selected(),
            RecallCommand::Reprocess => self.reprocess_selected(),
            RecallCommand::Delete => self.delete_selected(),
            RecallCommand::CancelDelete => self.cancel_delete(),
            RecallCommand::LoadTrash => self.load_trash(),
            RecallCommand::Restore(id) => self.restore(id),
            RecallCommand::Purge(id) => self.purge(id),
            RecallCommand::EmptyTrash => self.empty_trash(),
            RecallCommand::LoadPlugins => self.load_plugins(),
        }
    }

    fn set_query(&mut self, query: String) {
        if self.state.borrow().query == query {
            return;
        }
        self.generation += 1;
        cancel(&mut self.search_task);
        cancel(&mut self.page_task);
        self.state.send_modify(|state| {
            state.query = query;
            state.searching = true;
            state.pending_delete = None;
        });
        self.search_due = Some(Instant::now() + SEARCH_DEBOUNCE);
    }

    fn set_collection(&mut self, id: Option<String>) {
        if self.state.borrow().active_collection == id {
            return;
        }
        cancel(&mut self.search_task);
        self.state.send_modify(|state| {
            state.active_collection = id;
            state.pending_delete = None;
        });
        self.search();
    }

    fn set_kind(&mut self, kind: Option<String>) {
        if self.state.borrow().active_kind == kind {
            return;
        }
        cancel(&mut self.search_task);
        self.state.send_modify(|state| {
            state.active_kind = kind;
            state.pending_delete = None;
        });
        self.search();
    }

    fn set_tag(&mut self, tag: Option<String>) {
        if self.state.borrow().active_tag == tag {
            return;
        }
        cancel(&mut self.search_task);
        self.state.send_modify(|state| {
            state.active_tag = tag;
            state.pending_delete = None;
        });
        self.search();
    }

    fn clear_filters(&mut self) {
        if !self.state.borrow().has_rail_filter() {
            return;
        }
        cancel(&mut self.search_task);
        self.state.send_modify(|state| {
            state.active_collection = None;
            state.active_kind = None;
            state.active_tag = None;
            state.pending_delete = None;
        });
        self.search();
    }

    fn cycle_collection(&mut self, steps: usize) {
        let target = {
            let state = self.state.borrow();
            let current = state.active_collection.as_ref().map_or(0, |active| {
                state
                    .collections
                    .iter()
                    .position(|collection| collection.id == *active)
                    .map_or(0, |index| index + 1)
            });
            let target = (current + steps) % (state.collections.len() + 1);
            target
                .checked_sub(1)
                .and_then(|index| state.collections.get(index))
                .map(|collection| collection.id.clone())
        };
        self.set_collection(target);
    }

    fn select(&mut self, target: impl FnOnce(&RecallState) -> Option<usize>) {
        let previous = self.selected_id();
        self.state.send_modify(|state| {
            state.pending_delete = None;
            let last = state.items.len().checked_sub(1);
            if let (Some(index), Some(last)) = (target(state), last) {
                state.selected = Some(index.min(last));
            }
        });
        self.sync_detail(previous.as_deref());

        let near_end = {
            let state = self.state.borrow();
            state
                .selected
                .is_some_and(|index| index + PREFETCH_DISTANCE >= state.items.len())
        };
        if near_end {
            self.load_more();
        }
    }

    fn refresh(&mut self) {
        self.schedule_refresh();
        self.load_collections();
        if let Some(item_id) = self.selected_id() {
            self.load_detail(item_id);
        }
        if self.shows_trash() {
            self.load_trash();
        }
    }

    fn shows_trash(&self) -> bool {
        self.state.borrow().trash.items != Loadable::Empty
    }

    fn load_trash(&mut self) {
        cancel(&mut self.trash_task);
        self.state.send_modify(|state| {
            if state.trash.items.ready().is_none() {
                state.trash.items = Loadable::Loading;
            }
        });
        let client = self.client.clone();
        self.trash_task = Some(
            self.tasks
                .spawn(async move { Outcome::Trash(deleted_items(&client).await) }),
        );
    }

    fn load_plugins(&mut self) {
        cancel(&mut self.plugins_task);
        self.state.send_modify(|state| {
            if state.plugins.ready().is_none() {
                state.plugins = Loadable::Loading;
            }
        });
        let client = self.client.clone();
        self.plugins_task = Some(
            self.tasks
                .spawn(async move { Outcome::Plugins(client.list_plugins().await) }),
        );
    }

    fn restore(&mut self, item_id: String) {
        self.cancel_delete();
        let client = self.client.clone();
        self.tasks.spawn(async move {
            let result = client.restore_item(&item_id).await.map(|_| ());
            Outcome::Restored { item_id, result }
        });
    }

    fn purge(&mut self, item_id: String) {
        let is_confirmed = self.state.borrow().trash.pending_purge.as_ref() == Some(&item_id);
        if !is_confirmed {
            self.state.send_modify(|state| {
                state.trash.pending_purge = Some(item_id);
                state.trash.pending_empty = false;
            });
            return;
        }
        self.cancel_delete();
        let client = self.client.clone();
        self.tasks.spawn(async move {
            let result = purge_item(&client, &item_id).await;
            Outcome::Purged {
                item_id,
                result: result.map(|purged| purged.is_some()),
            }
        });
    }

    fn empty_trash(&mut self) {
        if !self.state.borrow().trash.pending_empty {
            self.state.send_modify(|state| {
                state.trash.pending_empty = true;
                state.trash.pending_purge = None;
            });
            return;
        }
        self.cancel_delete();
        let client = self.client.clone();
        self.tasks
            .spawn(async move { Outcome::Emptied(client.empty_trash().await) });
    }

    fn plugins_request(&mut self, request: PluginRequest) {
        let client = self.client.clone();
        match request {
            PluginRequest::Fetch { reply } => self.tasks.spawn(async move {
                let result = client.list_plugins().await;
                Outcome::PluginsFetched { result, reply }
            }),
            PluginRequest::Update {
                plugin_id,
                request,
                reply,
            } => self.tasks.spawn(async move {
                let result = client
                    .update_plugin(&plugin_id, &request)
                    .await
                    .map(Box::new);
                Outcome::PluginUpdated {
                    plugin_id,
                    result,
                    reply,
                }
            }),
        };
    }

    fn load_collections(&mut self) {
        cancel(&mut self.collections_task);
        let client = self.client.clone();
        self.collections_task = Some(
            self.tasks
                .spawn(async move { Outcome::Collections(client.list_collections().await) }),
        );
    }

    fn load_facets(&mut self) {
        cancel(&mut self.facets_task);
        let client = self.client.clone();
        self.facets_task = Some(
            self.tasks
                .spawn(async move { Outcome::Facets(client.facets().await) }),
        );
    }

    fn queue_thumbnails(&mut self) {
        let wanted: Vec<(String, String)> = {
            let state = self.state.borrow();
            state
                .items
                .iter()
                .filter_map(|item| Some((item.id.clone(), item.preview_blob_id.clone()?)))
                .collect()
        };
        for (_, blob_id) in self.thumbnail_queue.drain(..) {
            self.thumbnails_requested.remove(&blob_id);
        }
        let current: HashSet<&str> = wanted.iter().map(|(_, blob)| blob.as_str()).collect();
        self.state.send_if_modified(|state| {
            let is_over = state.thumbnails.len() > KEPT_THUMBNAILS
                && state
                    .thumbnails
                    .keys()
                    .any(|blob| !current.contains(blob.as_str()));
            if is_over {
                Arc::make_mut(&mut state.thumbnails)
                    .retain(|blob, _| current.contains(blob.as_str()));
            }
            is_over
        });
        let loaded = Arc::clone(&self.state.borrow().thumbnails);
        self.thumbnails_requested
            .retain(|blob| current.contains(blob.as_str()) || loaded.contains_key(blob));
        for (item_id, blob_id) in wanted {
            if self.thumbnails_requested.insert(blob_id.clone()) {
                self.thumbnail_queue.push_back((item_id, blob_id));
            }
        }
        self.pump_thumbnails();
    }

    fn pump_thumbnails(&mut self) {
        while self.thumbnails_in_flight < THUMBNAIL_CONCURRENCY
            && let Some((item_id, blob_id)) = self.thumbnail_queue.pop_front()
        {
            self.thumbnails_in_flight += 1;
            let (client, blobs) = (self.client.clone(), Arc::clone(&self.blobs));
            self.tasks.spawn(async move {
                let result = blobs.fetch(&client, &item_id, &blob_id).await;
                Outcome::Thumbnail { blob_id, result }
            });
        }
    }

    fn apply_thumbnail(&mut self, blob_id: String, result: ClientResult<Arc<CachedBlob>>) {
        self.thumbnails_in_flight = self.thumbnails_in_flight.saturating_sub(1);
        let image = match result {
            Ok(blob) => blob.image.clone(),
            Err(err) => {
                tracing::debug!(error = %err, blob_id, "failed to load a thumbnail");
                self.thumbnails_requested.remove(&blob_id);
                None
            }
        };
        if let Some(image) = image
            && self.thumbnails_requested.contains(&blob_id)
        {
            self.state.send_if_modified(|state| {
                let is_same = state
                    .thumbnails
                    .get(&blob_id)
                    .is_some_and(|current| Arc::ptr_eq(current, &image));
                if !is_same {
                    Arc::make_mut(&mut state.thumbnails).insert(blob_id, image);
                }
                !is_same
            });
        }
        self.pump_thumbnails();
    }

    fn schedule_refresh(&mut self) {
        self.has_stale_facets = true;
        self.search_due
            .get_or_insert_with(|| Instant::now() + SEARCH_DEBOUNCE);
    }

    fn search(&mut self) {
        if mem::take(&mut self.has_stale_facets) {
            self.load_facets();
        }
        if is_running(self.search_task.as_ref()) {
            self.search_due = Some(Instant::now() + SEARCH_DEBOUNCE);
            return;
        }
        self.search_due = None;
        self.generation += 1;
        cancel(&mut self.page_task);

        let (params, target) = {
            let state = self.state.borrow();
            let target = if state.is_showing_current_results() {
                state.items.len()
            } else {
                0
            };
            (page_params(&state), target)
        };
        let (client, generation) = (self.client.clone(), self.generation);
        self.search_task = Some(self.tasks.spawn(async move {
            let result = fetch_items(&client, params, target).await;
            Outcome::Search { generation, result }
        }));
        self.state.send_modify(|state| state.searching = true);
    }

    fn load_more(&mut self) {
        let is_busy = is_running(self.page_task.as_ref()) || is_running(self.search_task.as_ref());
        if is_busy || self.search_due.is_some() {
            return;
        }
        let params = {
            let state = self.state.borrow();
            let Some(cursor) = state.next_cursor.clone() else {
                return;
            };
            page_params(&state).with_cursor(cursor)
        };
        let (client, generation) = (self.client.clone(), self.generation);
        self.page_task = Some(self.tasks.spawn(async move {
            let result = client.list_items(&params).await;
            Outcome::NextPage { generation, result }
        }));
    }

    fn load_detail(&mut self, item_id: String) {
        self.cancel_detail();
        let (client, serial) = (self.client.clone(), self.detail_serial);
        self.detail_task = Some(self.tasks.spawn(async move {
            let result = client.get_item(&item_id).await.map(Arc::new);
            Outcome::Detail { serial, result }
        }));
    }

    fn cancel_detail(&mut self) {
        self.detail_serial += 1;
        cancel(&mut self.detail_task);
    }

    fn load_preview(&mut self, detail: &ItemDetail) {
        cancel(&mut self.preview_task);
        let Some(blob_id) = preview_blob_id(detail).map(str::to_string) else {
            self.preview_blob = None;
            self.state
                .send_modify(|state| state.preview = Loadable::Empty);
            return;
        };

        if self.preview_blob.as_ref() != Some(&blob_id) {
            let cached = self.blobs.get(&blob_id);
            self.state.send_modify(|state| {
                state.preview = cached.map_or(Loadable::Loading, |blob| preview_of(&blob));
            });
            self.preview_blob = Some(blob_id.clone());
        }

        let (client, blobs) = (self.client.clone(), Arc::clone(&self.blobs));
        let item_id = detail.summary.id.clone();
        self.preview_task = Some(self.tasks.spawn(async move {
            let result = blobs.fetch(&client, &item_id, &blob_id).await;
            Outcome::Preview { blob_id, result }
        }));
    }

    fn load_custom_preview(&mut self, detail: Arc<ItemDetail>) {
        self.cancel_custom_preview();
        if !self.plugins.provides(HookName::UiPreview) {
            return;
        }
        let (plugins, serial) = (self.plugins.clone(), self.custom_preview_serial);
        self.custom_preview_task = Some(self.tasks.spawn(async move {
            let preview = plugins.preview(detail).await;
            Outcome::CustomPreview { serial, preview }
        }));
    }

    fn cancel_custom_preview(&mut self) {
        self.custom_preview_serial += 1;
        cancel(&mut self.custom_preview_task);
    }

    fn capture(&mut self, capture: Capture, reply: Reply) {
        let client = self.client.clone();
        self.tasks.spawn(async move {
            let Capture { request, files } = capture;
            let created = if files.is_empty() {
                client.create_item(&request).await
            } else {
                client.create_item_with_files(&request, files).await
            };
            Outcome::Captured {
                result: created.map(|_| ()),
                reply,
            }
        });
    }

    fn update_item(&mut self, update: PendingUpdate) {
        self.pending_updates.push_back(update);
        if self.update_task.is_none() {
            self.start_next_update();
        }
    }

    fn start_next_update(&mut self) {
        self.update_task = self.pending_updates.pop_front().map(|update| {
            let client = self.client.clone();
            self.tasks.spawn(async move {
                let PendingUpdate {
                    item_id,
                    request,
                    reply,
                } = update;
                let result = client.update_item(&item_id, &request).await.map(Box::new);
                Outcome::Updated { result, reply }
            })
        });
    }

    fn save_blob(&mut self, item_id: String, blob_id: String, path: PathBuf, reply: Reply) {
        let (client, blobs) = (self.client.clone(), Arc::clone(&self.blobs));
        self.tasks.spawn(async move {
            let saved = save_blob(&client, &blobs, &item_id, &blob_id, path).await;
            respond(reply, saved);
            Outcome::Answered
        });
    }

    fn garden(&mut self, request: GardenRequest) {
        let client = self.client.clone();
        match request {
            GardenRequest::Propose { mut reply } => self.tasks.spawn(async move {
                let proposed = tokio::select! {
                    proposed = garden::propose_on_server(&client) => Some(proposed),
                    () = reply.closed() => None,
                };
                if let Some(proposed) = proposed {
                    respond(reply, proposed);
                }
                Outcome::Answered
            }),
            GardenRequest::CreateCollections { names, reply } => self.tasks.spawn(async move {
                let result = garden::create_collections(&client, &names).await;
                Outcome::CollectionsCreated { result, reply }
            }),
            GardenRequest::Reprocess { item_ids, reply } => self.tasks.spawn(async move {
                let queued = garden::reprocess_items(&client, &item_ids).await;
                respond(reply, queued.map_err(Into::into));
                Outcome::Answered
            }),
        };
    }

    fn copy_selected(&mut self) {
        let Some(item_id) = self.selected_id() else {
            return;
        };
        cancel(&mut self.copy_task);
        let loaded = self.state.borrow().detail.ready().map(Arc::clone);
        let client = self.client.clone();
        let blobs = Arc::clone(&self.blobs);
        let clipboard = Arc::clone(&self.clipboard);
        self.copy_task = Some(self.tasks.spawn(async move {
            let detail = match loaded {
                Some(detail) => detail,
                None => match client.get_item(&item_id).await {
                    Ok(detail) => Arc::new(detail),
                    Err(err) => return Outcome::Notify(Err(err.into())),
                },
            };
            Outcome::Notify(copy_primary(&client, &blobs, clipboard.as_ref(), &detail).await)
        }));
    }

    fn open_selected(&self) {
        let url = match self.state.borrow().selected_item() {
            Some(item) => item.source_url.clone(),
            None => return,
        };
        self.notify(match url.as_deref().map(open_url) {
            None => Toast::new(Tone::Warning, "This item has no link to open"),
            Some(Ok(())) => Toast::new(Tone::Success, "Opened in your browser"),
            Some(Err(err)) => Toast::new(Tone::Error, err.to_string()),
        });
    }

    fn reprocess_selected(&mut self) {
        let Some(item_id) = self.selected_id() else {
            return;
        };
        let client = self.client.clone();
        self.tasks.spawn(async move {
            let queued = client.reprocess_item(&item_id, None).await;
            Outcome::Notify(queued.map(|_| "Reprocessing queued").map_err(Into::into))
        });
    }

    fn delete_selected(&mut self) {
        let Some(item_id) = self.selected_id() else {
            return;
        };
        let is_confirmed = self.state.borrow().pending_delete.as_ref() == Some(&item_id);
        if !is_confirmed {
            self.state
                .send_modify(|state| state.pending_delete = Some(item_id));
            return;
        }
        self.cancel_delete();
        let client = self.client.clone();
        self.tasks.spawn(async move {
            let result = client.delete_item(&item_id).await;
            Outcome::Deleted { item_id, result }
        });
    }

    fn cancel_delete(&self) {
        self.state.send_if_modified(|state| {
            let deletes = state.pending_delete.take().is_some();
            let purges = state.trash.pending_purge.take().is_some();
            let empties = mem::take(&mut state.trash.pending_empty);
            deletes || purges || empties
        });
    }

    fn notify(&self, toast: Toast) {
        self.state.send_modify(|state| state.toast = Some(toast));
    }

    fn apply_live(&mut self, update: LiveUpdate) {
        match update {
            LiveUpdate::Connection(status) => {
                let connected = status == ConnectionStatus::Connected;
                self.state.send_modify(|state| state.connection = status);
                if connected {
                    self.refresh();
                }
            }
            LiveUpdate::Event(event) => {
                if self.changes_trash(&event) {
                    self.load_trash();
                }
                let item_id = match event {
                    ServerEvent::ItemDeleted { item_id } => {
                        self.blobs.invalidate_item(&item_id);
                        None
                    }
                    ServerEvent::ItemCreated { item_id, .. }
                    | ServerEvent::ItemUpdated { item_id, .. }
                    | ServerEvent::JobFailed { item_id, .. } => Some(item_id),
                };
                self.schedule_refresh();
                if let Some(item_id) = item_id
                    && self.selected_id().as_ref() == Some(&item_id)
                {
                    self.load_detail(item_id);
                }
            }
        }
    }

    fn changes_trash(&self, event: &ServerEvent) -> bool {
        match event {
            ServerEvent::ItemDeleted { .. } => self.shows_trash(),
            ServerEvent::ItemUpdated { item_id, .. } => {
                let state = self.state.borrow();
                let trash = state.trash.items.ready();
                trash.is_some_and(|items| items.iter().any(|item| item.id == *item_id))
            }
            ServerEvent::ItemCreated { .. } | ServerEvent::JobFailed { .. } => false,
        }
    }

    fn finish(&mut self, finished: Result<Outcome, JoinError>) {
        match finished {
            Ok(Outcome::Search { generation, result }) if generation == self.generation => {
                self.apply_search(result);
            }
            Ok(Outcome::NextPage { generation, result }) if generation == self.generation => {
                self.apply_next_page(result);
            }
            Ok(Outcome::Detail { serial, result }) if serial == self.detail_serial => {
                self.apply_detail(result);
            }
            Ok(Outcome::Preview { blob_id, result })
                if self.preview_blob.as_deref() == Some(&blob_id) =>
            {
                self.apply_preview(result);
            }
            Ok(Outcome::CustomPreview { serial, preview })
                if serial == self.custom_preview_serial =>
            {
                self.apply_custom_preview(preview);
            }
            Ok(Outcome::Thumbnail { blob_id, result }) => self.apply_thumbnail(blob_id, result),
            Ok(Outcome::Collections(result)) => self.apply_collections(result),
            Ok(Outcome::Facets(result)) => self.apply_facets(result),
            Ok(Outcome::Captured { result, reply }) => self.apply_capture(result, reply),
            Ok(Outcome::Updated { result, reply }) => {
                self.start_next_update();
                self.apply_update(result, reply);
            }
            Ok(Outcome::Trash(result)) => self.apply_trash(result),
            Ok(Outcome::Emptied(result)) => self.apply_emptied(result),
            Ok(Outcome::Plugins(result)) => self.state.send_modify(|state| {
                state.plugins = match result {
                    Ok(plugins) => Loadable::Ready(Arc::new(plugins)),
                    Err(err) => Loadable::Failed(err.to_string()),
                };
            }),
            Ok(Outcome::PluginsFetched { result, reply }) => {
                let fetched = result.map(Arc::new);
                if let Ok(plugins) = &fetched {
                    cancel(&mut self.plugins_task);
                    let plugins = Arc::clone(plugins);
                    self.state
                        .send_modify(|state| state.plugins = Loadable::Ready(plugins));
                }
                respond(reply, fetched.map_err(Into::into));
            }
            Ok(Outcome::PluginUpdated {
                plugin_id,
                result,
                reply,
            }) => {
                if let Ok(plugin) = &result {
                    self.replace_plugin(plugin);
                }
                let result = result.map(|plugin| *plugin);
                respond(reply, result.map_err(|err| plugin_error(err, &plugin_id)));
            }
            Ok(Outcome::Restored { item_id, result }) => {
                if result.is_ok() {
                    self.schedule_refresh();
                }
                self.leave_trash(&item_id, result.map(|()| true), "Item restored");
            }
            Ok(Outcome::Purged { item_id, result }) => {
                if matches!(result, Ok(true)) {
                    self.blobs.invalidate_item(&item_id);
                    self.load_facets();
                }
                self.leave_trash(&item_id, result, "Item deleted forever");
            }
            Ok(Outcome::Deleted { item_id, result }) => match result {
                Ok(()) => self.remove_item(&item_id),
                Err(err) => self.notify(Toast::new(Tone::Error, err.to_string())),
            },
            Ok(Outcome::CollectionsCreated { result, reply }) => {
                self.load_collections();
                respond(reply, result.map_err(Into::into));
            }
            Ok(Outcome::Notify(outcome)) => self.notify(match outcome {
                Ok(message) => Toast::new(Tone::Success, message),
                Err(err) => Toast::new(Tone::Error, err.to_string()),
            }),
            Ok(_) => {}
            Err(err) if err.is_cancelled() => {}
            Err(err) => tracing::error!(error = %err, "recall task failed"),
        }
    }

    fn apply_collections(&mut self, result: ClientResult<Vec<CollectionSummary>>) {
        let collections = match result {
            Ok(collections) => collections,
            Err(err) => {
                tracing::warn!(error = %err, "failed to load collections");
                return;
            }
        };
        let is_active_missing = {
            let state = self.state.borrow();
            state.active_collection.as_ref().is_some_and(|active| {
                !collections
                    .iter()
                    .any(|collection| collection.id == *active)
            })
        };
        self.state
            .send_modify(|state| state.collections = Arc::new(collections));
        if is_active_missing {
            self.set_collection(None);
        }
    }

    fn apply_facets(&self, result: ClientResult<VaultFacets>) {
        match result {
            Ok(facets) => {
                self.state.send_if_modified(|state| {
                    let is_changed = state.facets != facets;
                    state.facets = facets;
                    is_changed
                });
            }
            Err(err) => tracing::warn!(error = %err, "failed to load facets"),
        }
    }

    fn apply_emptied(&mut self, result: ClientResult<EmptyTrashResponse>) {
        let emptied = match result {
            Ok(emptied) => emptied,
            Err(err) => {
                self.notify(Toast::new(Tone::Error, err.to_string()));
                return;
            }
        };
        let trashed = self.state.borrow().trash.items.ready().map(Arc::clone);
        for item in trashed.iter().flat_map(|items| items.iter()) {
            self.blobs.invalidate_item(&item.id);
        }
        self.notify(Toast::new(
            Tone::Success,
            format!("Emptied trash ({} item(s))", emptied.purged),
        ));
        self.load_trash();
        self.load_facets();
    }

    fn replace_plugin(&mut self, plugin: &PluginInfo) {
        let is_listed = self.state.send_if_modified(|state| {
            let Loadable::Ready(plugins) = &mut state.plugins else {
                return false;
            };
            let Some(index) = plugins.iter().position(|listed| listed.id == plugin.id) else {
                return false;
            };
            Arc::make_mut(plugins)[index] = plugin.clone();
            true
        });
        if !is_listed {
            self.load_plugins();
        }
    }

    fn apply_trash(&self, result: ClientResult<Vec<ItemSummary>>) {
        self.state.send_modify(|state| match result {
            Ok(items) => {
                state
                    .trash
                    .pending_purge
                    .take_if(|pending| !items.iter().any(|item| item.id == *pending));
                state.trash.pending_empty &= !items.is_empty();
                state.trash.items = Loadable::Ready(Arc::new(items));
            }
            Err(err) => state.trash.items = Loadable::Failed(err.to_string()),
        });
    }

    fn leave_trash(&mut self, item_id: &str, result: ClientResult<bool>, message: &'static str) {
        let toast = match result {
            Ok(true) => Toast::new(Tone::Success, message),
            Ok(false) => Toast::new(Tone::Warning, NOT_IN_TRASH),
            Err(err) if err.is_not_found() => Toast::new(Tone::Warning, NOT_IN_TRASH),
            Err(err) => {
                self.notify(Toast::new(Tone::Error, err.to_string()));
                return;
            }
        };
        self.state.send_modify(|state| {
            if let Loadable::Ready(items) = &mut state.trash.items {
                Arc::make_mut(items).retain(|item| item.id != item_id);
            }
        });
        self.notify(toast);
        self.load_trash();
    }

    fn apply_capture(&mut self, result: ClientResult<()>, reply: Reply) {
        if result.is_ok() {
            let message = format!("Saved to {}", self.state.borrow().profile);
            self.notify(Toast::new(Tone::Success, message));
            self.schedule_refresh();
        }
        respond(reply, result.map_err(Into::into));
    }

    fn apply_update(&mut self, result: ClientResult<Box<ItemSummary>>, reply: Reply) {
        let outcome = result.map(|summary| {
            let is_selected = self.selected_id().as_ref() == Some(&summary.id);
            let item_id = summary.id.clone();
            self.state.send_modify(|state| {
                if let Loadable::Ready(detail) = &mut state.detail
                    && detail.summary.id == summary.id
                {
                    Arc::make_mut(detail).summary.clone_from(&summary);
                }
                let items = Arc::make_mut(&mut state.items);
                if let Some(item) = items.iter_mut().find(|item| item.id == summary.id) {
                    *item = *summary;
                }
            });
            self.schedule_refresh();
            if is_selected {
                self.load_detail(item_id);
            }
        });
        respond(reply, outcome.map_err(Into::into));
    }

    fn remove_item(&mut self, item_id: &str) {
        let previous = self.selected_id();
        self.generation += 1;
        cancel(&mut self.search_task);
        self.blobs.invalidate_item(item_id);
        self.state.send_modify(|state| {
            let mut items = Vec::clone(&state.items);
            items.retain(|item| item.id != item_id);
            state.selected = carry_selection(state, &items);
            state.items = Arc::new(items);
        });
        self.sync_detail(previous.as_deref());
        self.notify(Toast::new(Tone::Success, "Item deleted"));
        self.schedule_refresh();
    }

    fn apply_search(&mut self, result: ClientResult<Page<ItemSummary>>) {
        let previous = self.selected_id();
        let is_collection_missing = self.state.borrow().active_collection.is_some()
            && result.as_ref().is_err_and(ClientError::is_not_found);
        self.state.send_modify(|state| {
            state.searching = false;
            match result {
                Ok(page) => {
                    state.selected = carry_selection(state, &page.items);
                    state.results_query = Some(state.query.clone());
                    state
                        .results_collection
                        .clone_from(&state.active_collection);
                    state.results_kind.clone_from(&state.active_kind);
                    state.results_tag.clone_from(&state.active_tag);
                    state.items = Arc::new(page.items);
                    state.next_cursor = page.next_cursor;
                    state.search_error = None;
                }
                Err(err) => state.search_error = Some(err.to_string()),
            }
        });
        self.sync_detail(previous.as_deref());
        self.queue_thumbnails();
        if is_collection_missing {
            self.load_collections();
        }
    }

    fn apply_next_page(&mut self, result: ClientResult<Page<ItemSummary>>) {
        match result {
            Ok(page) => {
                self.state.send_modify(|state| {
                    Arc::make_mut(&mut state.items).extend(page.items);
                    state.next_cursor = page.next_cursor;
                });
                self.queue_thumbnails();
            }
            Err(err) => tracing::warn!(error = %err, "failed to load more items"),
        }
    }

    fn apply_detail(&mut self, result: ClientResult<Arc<ItemDetail>>) {
        match result {
            Ok(detail) => {
                self.state
                    .send_modify(|state| state.detail = Loadable::Ready(Arc::clone(&detail)));
                self.load_preview(&detail);
                self.load_custom_preview(detail);
            }
            Err(err) => {
                self.state.send_if_modified(|state| {
                    let keep_current = state.detail.ready().is_some();
                    if !keep_current {
                        state.detail = Loadable::Failed(err.to_string());
                    }
                    !keep_current
                });
            }
        }
    }

    fn apply_preview(&self, result: ClientResult<Arc<CachedBlob>>) {
        self.state.send_if_modified(|state| {
            let preview = match result {
                Ok(blob) => preview_of(&blob),
                Err(_) if state.preview.ready().is_some() => return false,
                Err(err) => Loadable::Failed(err.to_string()),
            };
            let changed = match (state.preview.ready(), preview.ready()) {
                (Some(current), Some(next)) => !Arc::ptr_eq(current, next),
                _ => true,
            };
            state.preview = preview;
            changed
        });
    }

    fn apply_custom_preview(&self, preview: Option<PluginPreview>) {
        self.state.send_if_modified(|state| {
            let is_changed = state.custom_preview.as_deref() != preview.as_ref();
            state.custom_preview = preview.map(Arc::new);
            is_changed
        });
    }

    fn sync_detail(&mut self, previous: Option<&str>) {
        let selected = self.selected_id();
        if selected.as_deref() == previous {
            return;
        }
        self.cancel_detail();
        self.cancel_custom_preview();
        cancel(&mut self.preview_task);
        self.preview_blob = None;
        self.state.send_modify(|state| {
            state.detail = if selected.is_some() {
                Loadable::Loading
            } else {
                Loadable::Empty
            };
            state.preview = Loadable::Empty;
            state.custom_preview = None;
            state.pending_delete = None;
        });
        if let Some(item_id) = selected {
            self.load_detail(item_id);
        }
    }

    fn selected_id(&self) -> Option<String> {
        self.state
            .borrow()
            .selected_item()
            .map(|item| item.id.clone())
    }
}

fn plugin_error(err: ClientError, plugin_id: &str) -> MimirError {
    if err.is_not_found() {
        missing_plugin(plugin_id)
    } else {
        err.into()
    }
}

fn cancel(task: &mut Option<AbortHandle>) {
    if let Some(task) = task.take() {
        task.abort();
    }
}

fn is_running(task: Option<&AbortHandle>) -> bool {
    task.is_some_and(|task| !task.is_finished())
}

fn respond<T>(reply: Reply<T>, outcome: MimirResult<T>) {
    if let Err(Err(err)) = reply.send(outcome) {
        tracing::error!(error = %err, "a request failed after its requester left");
    }
}

fn as_typed(query: &str) -> String {
    let is_word = search_terms(query).last().is_some_and(|term| {
        !term.starts_with('-')
            && !term.contains([':', '"'])
            && query.ends_with(term)
            && term.ends_with(char::is_alphanumeric)
    });
    if is_word {
        format!("{query}*")
    } else {
        query.to_string()
    }
}

fn page_params(state: &RecallState) -> ListItemsParams {
    let mut params = ListItemsParams::new().with_limit(PAGE_SIZE);
    if let Some(collection) = &state.active_collection {
        params = params.with_collection(collection);
    }
    let query = effective_query(
        &as_typed(&state.query),
        state.active_kind.as_deref(),
        state.active_tag.as_deref(),
    );
    match query.trim() {
        "" => params,
        query => params.with_query(query),
    }
}

async fn fetch_items(
    client: &MimirClient,
    mut params: ListItemsParams,
    target: usize,
) -> ClientResult<Page<ItemSummary>> {
    let mut items = Vec::new();
    loop {
        let page = client.list_items(&params).await?;
        items.extend(page.items);
        match page.next_cursor {
            Some(cursor) if items.len() < target => params = params.with_cursor(cursor),
            next_cursor => return Ok(Page { items, next_cursor }),
        }
    }
}

fn carry_selection(state: &RecallState, items: &[ItemSummary]) -> Option<usize> {
    let last = items.len().checked_sub(1)?;
    let same_item = state
        .selected_item()
        .and_then(|selected| items.iter().position(|item| item.id == selected.id));
    same_item.or_else(|| {
        let nearest = state
            .selected
            .filter(|_| state.is_showing_current_results())
            .unwrap_or(0);
        Some(nearest.min(last))
    })
}

fn preview_of(blob: &CachedBlob) -> Loadable<Arc<crate::picture::Picture>> {
    blob.image.as_ref().map_or_else(
        || Loadable::Failed(format!("cannot display {}", blob.content_type)),
        |image| Loadable::Ready(Arc::clone(image)),
    )
}
