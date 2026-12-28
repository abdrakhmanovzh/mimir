use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use mimir_cli::edit::{self, Details};
use mimir_cli::profile::ProfileSummary;
use mimir_platform::UpdateCheck;
use mimir_protocol::{ItemSummary, UpdateItemRequest};
use rune::{AppHandle, Image, ImageCache, TextEdit, Tx, Waker};
use rune_kit::Kit;
use tokio::runtime::Handle;
use tokio::sync::watch;

use super::capture::CaptureForm;
use super::settings::Settings;
use super::theme::{Appearance, Theme};
use super::wall::Browsing;
use crate::palette::{PaletteHandle, PaletteState};
use crate::picture::Picture;
use crate::plugins::ClientPluginStatus;
use crate::recall::{RecallCommand, RecallHandle, RecallState, Toast, Tone};
use crate::route::Route;
use crate::services::{ProfileSwitcher, WindowCommand, WindowRequests};

#[derive(Clone)]
pub struct Live {
    pub recall: RecallHandle,
    pub palette: PaletteHandle,
    pub profiles: ProfileSwitcher,
    pub requests: WindowRequests,
    pub runtime: Handle,
    pub app: AppHandle<Ui>,
    pub saves: Arc<watch::Sender<usize>>,
    pub focused: Arc<AtomicBool>,
    pub restarts: Arc<AtomicBool>,
}

impl Live {
    pub fn then<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        done: impl FnOnce(&mut Ui, T, &mut Tx) + Send + 'static,
    ) {
        let app = self.app.clone();
        self.runtime.spawn(async move {
            let outcome = work.await;
            app.update(move |ui, tx| done(ui, outcome, tx));
        });
    }
}

const SLOW_SEARCH: std::time::Duration = std::time::Duration::from_millis(600);

pub struct Looks {
    pub theme: Theme,
    pub kit: Kit,
}

impl Looks {
    fn new(theme: &Theme) -> Self {
        Self {
            kit: theme.kit(),
            theme: *theme,
        }
    }
}

const DARK_BRANCH: &[u8] = include_bytes!("../../assets/branch-dark.png");
const LIGHT_BRANCH: &[u8] = include_bytes!("../../assets/branch-light.png");
const KEPT_THUMBNAILS: usize = 160;

type Loaded = (Arc<Picture>, Image);

struct Thumbnail {
    loaded: Loaded,
    used: u64,
}

#[derive(Default)]
pub struct Images {
    cache: Option<ImageCache>,
    pictures: Arc<HashMap<String, Arc<Picture>>>,
    thumbs: RefCell<HashMap<String, Thumbnail>>,
    uses: Cell<u64>,
    preview: Option<Loaded>,
    draft: Option<Loaded>,
    branches: Option<[Image; 2]>,
}

impl Images {
    pub fn attach(&mut self, waker: Waker) {
        if self.cache.is_none() {
            let cache = ImageCache::new(waker);
            self.branches = Some([DARK_BRANCH, LIGHT_BRANCH].map(|bytes| cache.load(bytes)));
            self.cache = Some(cache);
        }
    }

    fn load(&self, current: Option<Loaded>, picture: Option<&Arc<Picture>>) -> Option<Loaded> {
        let picture = picture?;
        if let Some(loaded) = current
            && Arc::ptr_eq(&loaded.0, picture)
        {
            return Some(loaded);
        }
        let cache = self.cache.as_ref()?;
        Some((Arc::clone(picture), cache.load(Arc::clone(picture.bytes()))))
    }

    pub fn sync(&mut self, state: &RecallState) {
        self.pictures = Arc::clone(&state.thumbnails);
        let current = self.preview.take();
        self.preview = self.load(current, state.preview.ready());
    }

    pub fn set_draft(&mut self, picture: Option<&Arc<Picture>>) {
        let current = self.draft.take();
        self.draft = self.load(current, picture);
    }

    pub fn wait(&self) {
        for blob_id in self.pictures.keys() {
            self.loaded_thumbnail(blob_id);
        }
        let thumbs = self.thumbs.borrow();
        let loaded = thumbs
            .values()
            .map(|thumb| &thumb.loaded)
            .chain(self.preview.iter())
            .chain(self.draft.iter());
        let images = loaded.map(|(_, image)| image);
        for image in images.chain(self.branches.iter().flatten()) {
            if let Err(err) = image.wait() {
                tracing::debug!(error = ?err, "image failed to decode");
            }
        }
    }

    #[must_use]
    pub fn thumbnail(&self, item: &ItemSummary) -> Option<Image> {
        self.loaded_thumbnail(item.preview_blob_id.as_ref()?)
    }

    fn loaded_thumbnail(&self, blob_id: &str) -> Option<Image> {
        let picture = self.pictures.get(blob_id)?;
        let used = self.uses.get() + 1;
        self.uses.set(used);
        let mut thumbs = self.thumbs.borrow_mut();
        let current = thumbs.remove(blob_id).map(|thumb| thumb.loaded);
        if thumbs.len() >= KEPT_THUMBNAILS
            && let Some(oldest) = thumbs
                .iter()
                .min_by_key(|(_, thumb)| thumb.used)
                .map(|(id, _)| id.clone())
        {
            thumbs.remove(&oldest);
        }
        let loaded = self.load(current, Some(picture))?;
        let image = loaded.1.clone();
        thumbs.insert(blob_id.to_string(), Thumbnail { loaded, used });
        Some(image)
    }

    #[must_use]
    pub fn branch(&self, is_dark: bool) -> Option<&Image> {
        self.branches
            .as_ref()
            .map(|[dark, light]| if is_dark { dark } else { light })
    }

    #[must_use]
    pub fn preview(&self) -> Option<&Image> {
        self.preview.as_ref().map(|(_, image)| image)
    }

    #[must_use]
    pub fn draft(&self) -> Option<&Image> {
        self.draft.as_ref().map(|(_, image)| image)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Filters,
    App,
    Item,
}

pub type ItemUpdate = (String, UpdateItemRequest);

#[derive(Default)]
pub struct Reading {
    pub item: Option<ItemSummary>,
    base: Details,
    pub title: TextEdit,
    pub note: TextEdit,
    pub tag: TextEdit,
    pub is_adding_note: bool,
}

impl Reading {
    #[must_use]
    pub fn item_id(&self) -> Option<&str> {
        self.item.as_ref().map(|item| item.id.as_str())
    }

    pub fn show(&mut self, item: &ItemSummary) {
        let is_same = self.item_id() == Some(item.id.as_str());
        let shown = Details::from(item);
        let is_clean = self.title.text == self.base.title && self.note.text == self.base.note;
        if !is_same || is_clean {
            self.title.replace_text(shown.title.clone());
            self.note.replace_text(shown.note.clone());
            self.base = shown;
        }
        if !is_same {
            self.tag.clear();
            self.is_adding_note = false;
        }
        self.item = Some(item.clone());
    }

    pub fn forget(&mut self) {
        *self = Self::default();
    }

    pub fn take_edits(&mut self) -> Option<ItemUpdate> {
        let item_id = self.item_id()?.to_string();
        let edited = Details {
            title: self.title.text.clone(),
            note: self.note.text.clone(),
        };
        let request = self.base.changes_to(&edited)?;
        self.base = edited;
        Some((item_id, request))
    }

    pub fn keep_unsaved(&mut self, item_id: &str) {
        if let Some(item) = self.item.as_ref().filter(|item| item.id == item_id) {
            self.base = Details::from(item);
        }
    }

    pub fn add_tags(&mut self, tags: &[String]) -> Option<ItemUpdate> {
        let item = self.item.as_mut()?;
        let request = edit::add_tags(item, tags)?;
        edit::preview_tags(item, &request);
        Some((item.id.clone(), request))
    }

    pub fn remove_tag(&mut self, tag: &str) -> Option<ItemUpdate> {
        let item = self.item.as_mut()?;
        let request = edit::remove_tag(item, tag)?;
        edit::preview_tags(item, &request);
        Some((item.id.clone(), request))
    }
}

#[derive(Default)]
pub struct Updates {
    pub available: Option<UpdateCheck>,
    pub is_installing: bool,
}

pub struct Ui {
    pub live: Option<Live>,
    pub recall: RecallState,
    pub palette: PaletteState,
    pub profiles: Vec<ProfileSummary>,
    pub client_plugins: Vec<ClientPluginStatus>,
    pub route: Route,
    pub search: TextEdit,
    pub focus_open: bool,
    pub lightbox: Option<bool>,
    pub reading: Reading,
    pub capture: Option<CaptureForm>,
    pub settings: Settings,
    pub toast: Option<(u64, Toast)>,
    pub switching_to: Option<String>,
    pub updates: Updates,
    pub images: Images,
    pub appearance: Appearance,
    pub dark: Looks,
    pub light: Looks,
    pub is_dropping: bool,
    pub is_search_slow: bool,
    pub search_wait: u64,

    pub menu: Option<Menu>,
    pub serial: u64,
    pub window: Cell<(f32, f32)>,
    pub browsing: RefCell<Browsing>,
    pub opened: Option<String>,
}

impl Ui {
    #[must_use]
    pub fn new(live: Option<Live>, client_plugins: Vec<ClientPluginStatus>) -> Self {
        let recall = live.as_ref().map_or_default(|live| live.recall.state());
        let palette = live.as_ref().map_or_default(|live| live.palette.state());
        let profiles = live
            .as_ref()
            .map_or_default(|live| live.profiles.profiles());
        Self {
            live,
            recall,
            palette,
            profiles,
            client_plugins,
            route: Route::Browse,
            search: TextEdit::new(""),
            focus_open: false,
            lightbox: None,
            reading: Reading::default(),
            capture: None,
            settings: Settings::default(),
            toast: None,
            switching_to: None,
            updates: Updates::default(),
            images: Images::default(),
            appearance: Appearance::System,
            dark: Looks::new(&Theme::dark()),
            light: Looks::new(&Theme::light()),
            is_dropping: false,
            is_search_slow: false,
            search_wait: 0,

            menu: None,
            serial: 0,
            window: Cell::new((1280.0, 820.0)),
            browsing: RefCell::default(),
            opened: None,
        }
    }

    #[must_use]
    pub const fn looks(&self, system_dark: bool) -> &Looks {
        if self.appearance.is_dark(system_dark) {
            &self.dark
        } else {
            &self.light
        }
    }

    pub fn send(&self, command: RecallCommand) {
        if let Some(live) = &self.live {
            live.recall.send(command);
        }
    }

    pub fn request(&self, command: WindowCommand) {
        if let Some(live) = &self.live {
            live.requests.send(command);
        }
    }

    pub fn watch_search(&mut self) {
        self.serial += 1;
        self.search_wait = self.serial;
        self.is_search_slow = false;
        let id = self.serial;
        if let Some(live) = &self.live {
            live.then(
                async { tokio::time::sleep(SLOW_SEARCH).await },
                move |ui, (), _| {
                    if ui.search_wait == id {
                        ui.is_search_slow = true;
                    }
                },
            );
        }
    }

    pub fn show_toast(&mut self, toast: Toast) {
        self.serial += 1;
        let id = self.serial;
        let seconds = match toast.tone {
            Tone::Success | Tone::Warning => 4,
            Tone::Error => 8,
        };
        self.toast = Some((id, toast));
        if let Some(live) = &self.live {
            live.then(
                async move {
                    tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
                },
                move |ui, (), _| {
                    if ui.toast.as_ref().is_some_and(|(shown, _)| *shown == id) {
                        ui.toast = None;
                    }
                },
            );
        }
    }

    pub fn notify(&mut self, tone: Tone, message: impl Into<String>) {
        self.show_toast(Toast::new(tone, message));
    }

    #[must_use]
    pub fn is_saving(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| *live.saves.borrow() > 0)
    }

    pub fn save_item(&mut self, update: Option<ItemUpdate>) {
        let (Some((item_id, request)), Some(live)) = (update, self.live.clone()) else {
            return;
        };
        live.saves.send_modify(|count| *count += 1);
        let saved = live.recall.update_item(item_id.clone(), request);
        live.then(saved, move |ui, outcome, _| {
            if let Some(live) = &ui.live {
                live.saves
                    .send_modify(|count| *count = count.saturating_sub(1));
            }
            if let Err(err) = outcome {
                ui.reading.keep_unsaved(&item_id);
                ui.notify(Tone::Error, format!("Changes were not saved: {err}"));
            }
            if !ui.is_saving() {
                let detail = ui.recall.selected_detail().cloned();
                if let Some(detail) = detail {
                    ui.reading.show(&detail.summary);
                }
            }
        });
    }

    pub fn commit_edits(&mut self) {
        let update = self.reading.take_edits();
        self.save_item(update);
    }
}
