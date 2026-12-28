use std::future::pending;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mimir_cli::error::{MimirError, MimirResult};
use rune::{App, AppHandle, AppSpec, GpuBudget, Titlebar, Waker};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::actions;
use super::sample;
use super::shell;
use super::state::{Live, Ui};
use super::theme;
use super::update;
use crate::capture::CaptureDraft;
use crate::palette::PaletteHandle;
use crate::plugins::ClientPluginStatus;
use crate::recall::{RecallCommand, RecallHandle, Tone};
use crate::route::Route;
use crate::services::{
    CaptureSources, ProfileSwitcher, ShutdownHandle, WindowCommand, WindowRequest, WindowRequests,
};

const APP_ID: &str = "mimir";
const TITLE: &str = "Mimir";
const SIZE: (f32, f32) = (1280.0, 820.0);
const MIN_SIZE: (f32, f32) = (860.0, 560.0);
const SAVE_TIMEOUT: Duration = Duration::from_secs(3);
const UNMAP_DELAY: Duration = Duration::from_millis(150);

#[derive(Debug)]
pub struct LauncherSession {
    pub initial: Option<WindowCommand>,
    pub recall: RecallHandle,
    pub palette: PaletteHandle,
    pub startup_warning: Option<String>,
    pub client_plugins: Vec<ClientPluginStatus>,
    pub profiles: ProfileSwitcher,
    pub sources: CaptureSources,
    pub requests: WindowRequests,
    pub inbox: mpsc::UnboundedReceiver<WindowRequest>,
    pub shutdown: ShutdownHandle,
    pub restarts: Arc<AtomicBool>,
    pub runtime: Handle,
}

fn spec(init: fn() -> Ui) -> AppSpec<Ui> {
    AppSpec {
        min_size: Some(MIN_SIZE),
        setup: Some(attach_images),
        scenes: sample::SCENES,
        fonts: &[
            include_bytes!("../../assets/fonts/Geist.ttf"),
            include_bytes!("../../assets/fonts/GeistMono.ttf"),
        ],
        families: (theme::SANS_FAMILIES, theme::MONO_FAMILIES),
        ..AppSpec::new(TITLE, SIZE, init, shell::view)
    }
}

fn attach_images(ui: &mut Ui, waker: Waker) {
    ui.images.attach(waker);
    let state = ui.recall.clone();
    ui.images.sync(&state);
}

const IMAGE_BUDGET: GpuBudget = GpuBudget {
    resident: 384 * 1024 * 1024,
    volatile: 0,
};

fn window_error(reason: &str) -> MimirError {
    MimirError::Rejected(format!("failed to open the launcher window: {reason}"))
}

fn is_tiling_wm() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("NIRI_SOCKET").is_some()
            || std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
            || std::env::var_os("SWAYSOCK").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn titlebar() -> Titlebar {
    Titlebar::new(theme::TOP_BAR)
        .own_frame(true)
        .controls(!is_tiling_wm())
}

pub fn preview(arguments: Vec<String>) -> MimirResult<()> {
    App::new(spec(sample::empty))
        .app_id(APP_ID)
        .titlebar(titlebar())
        .args(arguments)
        .on_key_capture(actions::on_key)
        .try_run()
        .map_err(|reason| window_error(&reason))
}

pub fn run(session: LauncherSession) -> MimirResult<()> {
    let LauncherSession {
        initial,
        recall,
        palette,
        startup_warning,
        client_plugins,
        profiles,
        sources,
        requests,
        inbox,
        shutdown,
        restarts,
        runtime,
    } = session;
    let opens = initial == Some(WindowCommand::Show);
    let mut app = App::new(spec(sample::empty))
        .app_id(APP_ID)
        .titlebar(titlebar())
        .args(Vec::new())
        .image_gpu_budget(Some(IMAGE_BUDGET))
        .keep_running()
        .on_key_capture(actions::on_key)
        .on_focus(|ui, is_focused, _| {
            if let Some(live) = &ui.live {
                live.focused.store(is_focused, Ordering::Relaxed);
            }
            if !is_focused {
                ui.commit_edits();
                ui.is_dropping = false;
            }
        })
        .on_close(|ui, _| {
            if let Some(live) = &ui.live {
                live.focused.store(false, Ordering::Relaxed);
            }
            ui.commit_edits();
        });
    if !opens {
        app = app.windowless();
    }
    let handle = app.handle();
    let (saves, _) = watch::channel(0_usize);
    let live = Live {
        recall: recall.clone(),
        palette: palette.clone(),
        profiles: profiles.clone(),
        requests: requests.clone(),
        runtime: runtime.clone(),
        app: handle.clone(),
        saves: Arc::new(saves),
        focused: Arc::new(AtomicBool::new(false)),
        restarts,
    };
    let desk = Desk {
        app: handle.clone(),
        live: live.clone(),
        sources,
        staging: None,
    };
    let app = app.init(move || {
        let mut ui = Ui::new(Some(live), client_plugins);
        if let Some(warning) = startup_warning {
            ui.notify(Tone::Warning, warning);
        }
        ui
    });

    let watchers = [
        runtime.spawn(watch_recall(recall, handle.clone())),
        runtime.spawn(watch_palette(palette, handle.clone())),
        runtime.spawn(watch_profiles(profiles, handle.clone())),
        runtime.spawn(update::check_on_startup(handle.clone())),
    ];
    match initial {
        Some(WindowCommand::Show) => desk.live.recall.send(RecallCommand::Refresh),
        Some(command) => requests.send(command),
        None => {}
    }
    let stopper = shutdown.clone();
    runtime.spawn(async move {
        desk.serve(inbox).await;
        stopper.finish().await;
        handle.quit();
    });

    let outcome = app.try_run().map_err(|reason| window_error(&reason));
    shutdown.begin();
    for watcher in watchers {
        watcher.abort();
    }
    outcome
}

async fn watch_recall(recall: RecallHandle, app: AppHandle<Ui>) {
    let mut states = recall.subscribe();
    while states.changed().await.is_ok() {
        let state = states.borrow_and_update().clone();
        app.update(move |ui, tx| ui.apply_recall(state, tx));
    }
}

async fn watch_palette(palette: PaletteHandle, app: AppHandle<Ui>) {
    let mut states = palette.subscribe();
    while states.changed().await.is_ok() {
        let state = states.borrow_and_update().clone();
        app.update(move |ui, tx| {
            let is_moved = state.selected != ui.palette.selected;
            if let Some(entry) = state.entries.get(state.selected).filter(|_| is_moved) {
                tx.scroll_into_view(format!("command-{}", entry.id));
            }
            ui.palette = state;
        });
    }
}

async fn watch_profiles(profiles: ProfileSwitcher, app: AppHandle<Ui>) {
    let mut changes = profiles.subscribe();
    while changes.changed().await.is_ok() {
        changes.borrow_and_update();
        app.update(|ui, _| ui.refresh_profiles());
    }
}

struct Staging {
    draft: JoinHandle<MimirResult<Option<CaptureDraft>>>,
    fallback: Option<CaptureDraft>,
    restores: bool,
    request: Option<WindowRequest>,
}

async fn staged_draft(staging: &mut Option<Staging>) -> MimirResult<Option<CaptureDraft>> {
    let Some(staging) = staging else {
        return pending().await;
    };
    (&mut staging.draft)
        .await
        .unwrap_or_else(|err| Err(MimirError::Capture(format!("capture failed: {err}"))))
}

struct Desk {
    app: AppHandle<Ui>,
    live: Live,
    sources: CaptureSources,
    staging: Option<Staging>,
}

impl Desk {
    async fn serve(mut self, mut inbox: mpsc::UnboundedReceiver<WindowRequest>) {
        loop {
            tokio::select! {
                draft = staged_draft(&mut self.staging) => self.finish_staging(draft),
                request = inbox.recv() => {
                    let flow = match request {
                        Some(request) => self.handle(request).await,
                        None => ControlFlow::Break(()),
                    };
                    if flow.is_break() {
                        return;
                    }
                }
            }
        }
    }

    async fn handle(&mut self, request: WindowRequest) -> ControlFlow<()> {
        match request.command {
            WindowCommand::Toggle => {
                if self.app.is_visible() && self.live.focused.load(Ordering::Relaxed) {
                    self.hide();
                } else {
                    self.show();
                }
            }
            WindowCommand::Show => self.show(),
            WindowCommand::Hide => self.hide(),
            WindowCommand::Capture => {
                let restores = self.cancel_staging();
                self.staging = Some(Staging {
                    draft: self.sources.stage_clipboard(),
                    fallback: Some(CaptureDraft::Text(String::new())),
                    restores,
                    request: Some(request),
                });
                return ControlFlow::Continue(());
            }
            WindowCommand::CaptureScreenshot => {
                let mut restores = self.cancel_staging();
                if self.app.is_visible() {
                    restores = true;
                    self.hide();
                    tokio::time::sleep(UNMAP_DELAY).await;
                }
                self.staging = Some(Staging {
                    draft: self.sources.stage_screenshot(),
                    fallback: None,
                    restores,
                    request: None,
                });
            }
            WindowCommand::Quit => {
                self.cancel_staging();
                self.hide();
                self.finish_saves().await;
                request.complete(Ok(()));
                return ControlFlow::Break(());
            }
        }
        request.complete(Ok(()));
        ControlFlow::Continue(())
    }

    fn cancel_staging(&mut self) -> bool {
        let Some(replaced) = self.staging.take() else {
            return false;
        };
        replaced.draft.abort();
        if let Some(request) = replaced.request {
            request.complete(Ok(()));
        }
        replaced.restores
    }

    fn finish_staging(&mut self, draft: MimirResult<Option<CaptureDraft>>) {
        let Some(staging) = self.staging.take() else {
            return;
        };
        let draft = match draft {
            Ok(None) if !staging.restores => None,
            Ok(None) => {
                self.show();
                None
            }
            Ok(Some(draft)) => Some(draft),
            Err(err) => {
                tracing::warn!(error = %err, "capture failed");
                let message = err.to_string();
                self.app
                    .update(move |ui, _| ui.notify(Tone::Error, message));
                if staging.fallback.is_none() && staging.restores {
                    self.show();
                }
                staging.fallback
            }
        };
        if let Some(draft) = draft {
            self.app.update(move |ui, tx| {
                if ui.route != Route::Browse {
                    ui.navigate(Route::Browse, tx);
                }
                ui.begin_capture(draft.into(), tx);
            });
            self.show();
        }
        if let Some(request) = staging.request {
            request.complete(Ok(()));
        }
    }

    fn show(&self) {
        self.live.recall.send(RecallCommand::Refresh);
        self.app.open();
    }

    fn hide(&self) {
        self.live.focused.store(false, Ordering::Relaxed);
        self.app.update(|ui, _| {
            ui.commit_edits();
            ui.is_dropping = false;
        });
        self.app.hide();
    }

    async fn finish_saves(&self) {
        let mut unfinished = self.live.saves.subscribe();
        let saved = unfinished.wait_for(|count| *count == 0);
        match tokio::time::timeout(SAVE_TIMEOUT, saved).await {
            Ok(Ok(_)) => {}
            Ok(Err(_)) => tracing::debug!("launcher was gone before its edits were saved"),
            Err(_) => tracing::warn!("quit before every edit was saved"),
        }
    }
}
