use std::sync::Arc;
use std::time::Duration;

use sinus_client_sdk::{ClientResult, ListItemsParams, SinusClient};
use sinus_protocol::{ItemDetail, ItemSummary, Page, ServerEvent};
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinError, JoinSet};
use tokio::time::{Instant, sleep_until};

use super::blob_cache::{BlobCache, CachedBlob};
use super::live::{LiveUpdate, follow_events};
use super::{ConnectionStatus, Loadable, RecallCommand, RecallState};

const PAGE_SIZE: u32 = 50;
const PREFETCH_DISTANCE: usize = 10;
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(120);

#[derive(Debug)]
pub struct RecallDriver {
    commands: mpsc::UnboundedReceiver<RecallCommand>,
    state: watch::Sender<RecallState>,
}

impl RecallDriver {
    pub(super) const fn new(
        commands: mpsc::UnboundedReceiver<RecallCommand>,
        state: watch::Sender<RecallState>,
    ) -> Self {
        Self { commands, state }
    }

    pub fn report_connection(&self, status: ConnectionStatus) {
        self.state.send_modify(|state| state.connection = status);
    }

    pub async fn run(self, client: SinusClient) {
        let Self {
            mut commands,
            state,
        } = self;
        let (live_sender, mut live) = mpsc::unbounded_channel();
        let mut subscription = JoinSet::new();
        subscription.spawn(follow_events(client.clone(), live_sender));

        let mut controller = Controller::new(client, state);
        controller.search();
        loop {
            let search_due = controller.search_due;
            tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => controller.handle(command),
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
        item_id: String,
        result: ClientResult<Arc<ItemDetail>>,
    },
    Preview {
        blob_id: String,
        result: ClientResult<Arc<CachedBlob>>,
    },
}

struct Controller {
    client: SinusClient,
    state: watch::Sender<RecallState>,
    blobs: Arc<BlobCache>,
    tasks: JoinSet<Outcome>,
    generation: u64,
    search_due: Option<Instant>,
    search_task: Option<AbortHandle>,
    page_task: Option<AbortHandle>,
    detail_task: Option<AbortHandle>,
    preview_task: Option<AbortHandle>,
    preview_blob: Option<String>,
}

impl Controller {
    fn new(client: SinusClient, state: watch::Sender<RecallState>) -> Self {
        Self {
            client,
            state,
            blobs: Arc::default(),
            tasks: JoinSet::new(),
            generation: 0,
            search_due: None,
            search_task: None,
            page_task: None,
            detail_task: None,
            preview_task: None,
            preview_blob: None,
        }
    }

    fn handle(&mut self, command: RecallCommand) {
        match command {
            RecallCommand::SetQuery(query) => self.set_query(query),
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
        });
        self.search_due = Some(Instant::now() + SEARCH_DEBOUNCE);
    }

    fn select(&mut self, target: impl FnOnce(&RecallState) -> Option<usize>) {
        let previous = self.selected_id();
        self.state.send_modify(|state| {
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
        if let Some(item_id) = self.selected_id() {
            self.load_detail(item_id);
        }
    }

    fn schedule_refresh(&mut self) {
        self.search_due
            .get_or_insert_with(|| Instant::now() + SEARCH_DEBOUNCE);
    }

    fn search(&mut self) {
        if is_running(self.search_task.as_ref()) {
            self.search_due = Some(Instant::now() + SEARCH_DEBOUNCE);
            return;
        }
        self.search_due = None;
        self.generation += 1;
        cancel(&mut self.page_task);

        let (query, target) = {
            let state = self.state.borrow();
            let is_refresh = state.results_query.as_ref() == Some(&state.query);
            let target = if is_refresh { state.items.len() } else { 0 };
            (state.query.clone(), target)
        };
        let (client, generation) = (self.client.clone(), self.generation);
        self.search_task = Some(self.tasks.spawn(async move {
            let result = fetch_items(&client, &query, target).await;
            Outcome::Search { generation, result }
        }));
        self.state.send_modify(|state| state.searching = true);
    }

    fn load_more(&mut self) {
        let is_busy = is_running(self.page_task.as_ref()) || is_running(self.search_task.as_ref());
        if is_busy || self.search_due.is_some() {
            return;
        }
        let (query, cursor) = {
            let state = self.state.borrow();
            let Some(cursor) = state.next_cursor.clone() else {
                return;
            };
            (state.query.clone(), cursor)
        };
        let (client, generation) = (self.client.clone(), self.generation);
        self.page_task = Some(self.tasks.spawn(async move {
            let params = page_params(&query).with_cursor(cursor);
            let result = client.list_items(&params).await;
            Outcome::NextPage { generation, result }
        }));
    }

    fn load_detail(&mut self, item_id: String) {
        cancel(&mut self.detail_task);
        let client = self.client.clone();
        self.detail_task = Some(self.tasks.spawn(async move {
            let result = client.get_item(&item_id).await.map(Arc::new);
            Outcome::Detail { item_id, result }
        }));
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

    fn finish(&mut self, finished: Result<Outcome, JoinError>) {
        match finished {
            Ok(Outcome::Search { generation, result }) if generation == self.generation => {
                self.apply_search(result);
            }
            Ok(Outcome::NextPage { generation, result }) if generation == self.generation => {
                self.apply_next_page(result);
            }
            Ok(Outcome::Detail { item_id, result })
                if self.selected_id().as_deref() == Some(&item_id) =>
            {
                self.apply_detail(result);
            }
            Ok(Outcome::Preview { blob_id, result })
                if self.preview_blob.as_deref() == Some(&blob_id) =>
            {
                self.apply_preview(result);
            }
            Ok(_) => {}
            Err(err) if err.is_cancelled() => {}
            Err(err) => tracing::error!(error = %err, "recall task failed"),
        }
    }

    fn apply_search(&mut self, result: ClientResult<Page<ItemSummary>>) {
        let previous = self.selected_id();
        self.state.send_modify(|state| {
            state.searching = false;
            match result {
                Ok(page) => {
                    state.selected = carry_selection(state, &page.items);
                    state.results_query = Some(state.query.clone());
                    state.items = Arc::new(page.items);
                    state.next_cursor = page.next_cursor;
                    state.search_error = None;
                }
                Err(err) => state.search_error = Some(err.to_string()),
            }
        });
        self.sync_detail(previous.as_deref());
    }

    fn apply_next_page(&self, result: ClientResult<Page<ItemSummary>>) {
        match result {
            Ok(page) => self.state.send_modify(|state| {
                Arc::make_mut(&mut state.items).extend(page.items);
                state.next_cursor = page.next_cursor;
            }),
            Err(err) => tracing::warn!(error = %err, "failed to load more items"),
        }
    }

    fn apply_detail(&mut self, result: ClientResult<Arc<ItemDetail>>) {
        match result {
            Ok(detail) => {
                self.state
                    .send_modify(|state| state.detail = Loadable::Ready(Arc::clone(&detail)));
                self.load_preview(&detail);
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

    fn sync_detail(&mut self, previous: Option<&str>) {
        let selected = self.selected_id();
        if selected.as_deref() == previous {
            return;
        }
        cancel(&mut self.detail_task);
        cancel(&mut self.preview_task);
        self.preview_blob = None;
        self.state.send_modify(|state| {
            state.detail = if selected.is_some() {
                Loadable::Loading
            } else {
                Loadable::Empty
            };
            state.preview = Loadable::Empty;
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

fn cancel(task: &mut Option<AbortHandle>) {
    if let Some(task) = task.take() {
        task.abort();
    }
}

fn is_running(task: Option<&AbortHandle>) -> bool {
    task.is_some_and(|task| !task.is_finished())
}

fn page_params(query: &str) -> ListItemsParams {
    let params = ListItemsParams::new().with_limit(PAGE_SIZE);
    match query.trim() {
        "" => params,
        query => params.with_query(query),
    }
}

async fn fetch_items(
    client: &SinusClient,
    query: &str,
    target: usize,
) -> ClientResult<Page<ItemSummary>> {
    let mut items = Vec::new();
    let mut params = page_params(query);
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
        let is_refresh = state.results_query.as_ref() == Some(&state.query);
        let nearest = state.selected.filter(|_| is_refresh).unwrap_or(0);
        Some(nearest.min(last))
    })
}

fn preview_blob_id(detail: &ItemDetail) -> Option<&str> {
    detail.summary.preview_blob_id.as_deref().or_else(|| {
        detail
            .blobs
            .iter()
            .find(|blob| blob.mime_type.starts_with("image/"))
            .map(|blob| blob.id.as_str())
    })
}

fn preview_of(blob: &CachedBlob) -> Loadable<Arc<gpui::Image>> {
    blob.image.as_ref().map_or_else(
        || Loadable::Failed(format!("cannot display {}", blob.content_type)),
        |image| Loadable::Ready(Arc::clone(image)),
    )
}
