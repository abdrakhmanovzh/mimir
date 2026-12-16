use std::cell::RefCell;
use std::future::pending;
use std::ops::ControlFlow;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AsyncApp, Entity, Focusable, QuitMode, TitlebarOptions, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions, prelude::*, px, size,
};
use mimir_platform::{FocusState, focus_niri_window_by_pid};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::icons::MimirAssets;
use super::launcher::{self, Launcher};
use super::text_input;
use crate::capture::CaptureDraft;
use crate::error::{DesktopError, DesktopResult};
use crate::palette::PaletteHandle;
use crate::recall::{RecallCommand, RecallHandle, Toast, Tone};
use crate::services::{
    CaptureSources, ProfileSwitcher, ShutdownHandle, WindowCommand, WindowRequest, WindowRequests,
};

const APP_ID: &str = "mimir";
const TITLE: &str = "Mimir";
const MAIN_WIDTH: f32 = 1120.;
const MAIN_HEIGHT: f32 = 720.;
const MAIN_MIN_WIDTH: f32 = 360.;
const MAIN_MIN_HEIGHT: f32 = 480.;
const SLIP_WIDTH: f32 = 440.;
const SLIP_HEIGHT: f32 = 500.;
const SAVE_TIMEOUT: Duration = Duration::from_secs(3);
const UNMAP_DELAY: Duration = Duration::from_millis(150);

#[derive(Debug)]
pub struct LauncherSession {
    pub initial: Option<WindowCommand>,
    pub runtime: Handle,
    pub recall: RecallHandle,
    pub palette: PaletteHandle,
    pub startup_warning: Option<String>,
    pub profiles: ProfileSwitcher,
    pub sources: CaptureSources,
    pub requests: WindowRequests,
    pub inbox: mpsc::UnboundedReceiver<WindowRequest>,
    pub shutdown: ShutdownHandle,
}

pub fn run(session: LauncherSession) -> DesktopResult<()> {
    let failure = Rc::new(RefCell::new(None));
    let reported = Rc::clone(&failure);
    gpui_platform::application()
        .with_assets(MimirAssets)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            cx.bind_keys(launcher::key_bindings());
            cx.bind_keys(text_input::key_bindings());
            cx.spawn(async move |cx| {
                let shutdown = session.shutdown.clone();
                if let Err(err) = serve_window(session, cx).await {
                    reported.replace(Some(err));
                }
                shutdown.finish().await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    failure.take().map_or(Ok(()), Err)
}

async fn serve_window(session: LauncherSession, cx: &mut AsyncApp) -> DesktopResult<()> {
    let LauncherSession {
        initial,
        runtime,
        recall,
        palette,
        startup_warning,
        profiles,
        sources,
        requests,
        mut inbox,
        ..
    } = session;
    let launcher = cx.update(|cx| {
        if cx.compositor_name() == "headless" {
            return Err(DesktopError::Window(
                "no Wayland or X11 display is available".to_string(),
            ));
        }
        Ok(cx.new(|cx| {
            let mut launcher =
                Launcher::new(recall.clone(), palette, profiles, requests.clone(), cx);
            if let Some(warning) = startup_warning {
                launcher.show_toast(Toast::new(Tone::Warning, warning), cx);
            }
            launcher
        }))
    })?;
    let mut window = LauncherWindow {
        launcher,
        runtime,
        recall,
        sources,
        open: None,
        staging: None,
    };

    match initial {
        Some(WindowCommand::Show) => window.show(Surface::Main, cx).await?,
        Some(command) => requests.send(command),
        None => {}
    }
    loop {
        tokio::select! {
            draft = staged_draft(&mut window.staging) => window.finish_staging(draft, cx).await,
            request = inbox.recv() => {
                let flow = match request {
                    Some(request) => window.serve(request, cx).await,
                    None => ControlFlow::Break(()),
                };
                if flow.is_break() {
                    return Ok(());
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Surface {
    Main,
    Slip,
}

struct Staging {
    draft: JoinHandle<DesktopResult<Option<CaptureDraft>>>,
    fallback: Option<CaptureDraft>,
    restores_slip: bool,
    request: Option<WindowRequest>,
}

async fn staged_draft(staging: &mut Option<Staging>) -> DesktopResult<Option<CaptureDraft>> {
    let Some(staging) = staging else {
        return pending().await;
    };
    (&mut staging.draft)
        .await
        .unwrap_or_else(|err| Err(DesktopError::Capture(format!("capture failed: {err}"))))
}

struct LauncherWindow {
    launcher: Entity<Launcher>,
    runtime: Handle,
    recall: RecallHandle,
    sources: CaptureSources,
    open: Option<(Surface, WindowHandle<Launcher>)>,
    staging: Option<Staging>,
}

impl LauncherWindow {
    async fn serve(&mut self, request: WindowRequest, cx: &mut AsyncApp) -> ControlFlow<()> {
        let outcome = match request.command {
            WindowCommand::Toggle => self.toggle(cx).await,
            WindowCommand::Show => self.show(Surface::Main, cx).await,
            WindowCommand::Hide => {
                self.hide(cx);
                Ok(())
            }
            WindowCommand::Capture => {
                let restores_slip = self.cancel_staging();
                self.staging = Some(Staging {
                    draft: self.sources.stage_clipboard(),
                    fallback: Some(CaptureDraft::Text(String::new())),
                    restores_slip,
                    request: Some(request),
                });
                return ControlFlow::Continue(());
            }
            WindowCommand::CaptureScreenshot => {
                let mut restores_slip = self.cancel_staging();
                if self.find(Surface::Slip, cx).is_some() {
                    restores_slip = true;
                    self.hide(cx);
                    cx.background_executor().timer(UNMAP_DELAY).await;
                }
                self.staging = Some(Staging {
                    draft: self.sources.stage_screenshot(),
                    fallback: None,
                    restores_slip,
                    request: None,
                });
                Ok(())
            }
            WindowCommand::Quit => {
                self.cancel_staging();
                self.hide(cx);
                self.finish_saves(cx).await;
                request.complete(Ok(()));
                return ControlFlow::Break(());
            }
        };
        request.complete(outcome.map_err(|err| err.to_string()));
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
        replaced.restores_slip
    }

    async fn finish_staging(
        &mut self,
        draft: DesktopResult<Option<CaptureDraft>>,
        cx: &mut AsyncApp,
    ) {
        let Some(staging) = self.staging.take() else {
            return;
        };
        let shown = self
            .present_draft(draft, staging.fallback, staging.restores_slip, cx)
            .await;
        if let Some(request) = staging.request {
            request.complete(shown.map_err(|err| err.to_string()));
        } else if let Err(err) = shown {
            tracing::error!(error = %err, "failed to show the capture");
        }
    }

    fn find(&self, surface: Surface, cx: &mut AsyncApp) -> Option<WindowHandle<Launcher>> {
        let (open, handle) = self.open?;
        (open == surface && handle.update(cx, |_, _, _| ()).is_ok()).then_some(handle)
    }

    async fn present_draft(
        &mut self,
        draft: DesktopResult<Option<CaptureDraft>>,
        fallback: Option<CaptureDraft>,
        restores_slip: bool,
        cx: &mut AsyncApp,
    ) -> DesktopResult<()> {
        let draft = match draft {
            Ok(None) if !restores_slip => return Ok(()),
            Ok(draft) => draft,
            Err(err) => {
                tracing::warn!(error = %err, "capture failed");
                self.launcher.update(cx, |launcher, cx| {
                    launcher.show_toast(Toast::new(Tone::Error, err.to_string()), cx);
                });
                fallback
            }
        };
        let needs_slip = draft.is_some() || restores_slip;
        let surface = if needs_slip && self.find(Surface::Main, cx).is_none() {
            Surface::Slip
        } else {
            Surface::Main
        };
        if let Some(draft) = draft {
            self.launcher.update(cx, |launcher, cx| {
                launcher.begin_capture(draft.into(), surface == Surface::Slip, cx);
            });
        }
        self.show(surface, cx).await
    }

    async fn toggle(&mut self, cx: &mut AsyncApp) -> DesktopResult<()> {
        let Some(handle) = self.find(Surface::Main, cx) else {
            return self.show(Surface::Main, cx).await;
        };
        match self.focus_main().await {
            FocusState::Focused => self.hide(cx),
            FocusState::Unfocused => {}
            FocusState::Unknown => {
                let is_active = handle.update(cx, |_, window, _| window.is_window_active());
                if is_active.unwrap_or_default() {
                    self.hide(cx);
                } else {
                    activate(handle, cx);
                }
            }
        }
        Ok(())
    }

    async fn focus_main(&self) -> FocusState {
        self.runtime
            .spawn(focus_niri_window_by_pid(std::process::id()))
            .await
            .unwrap_or_else(|err| {
                tracing::warn!(error = %err, "failed to ask the compositor for focus");
                None
            })
            .unwrap_or(FocusState::Unknown)
    }

    async fn show(&mut self, surface: Surface, cx: &mut AsyncApp) -> DesktopResult<()> {
        if let Some(handle) = self.find(surface, cx) {
            if surface == Surface::Main {
                self.focus_main().await;
            }
            if activate(handle, cx) {
                return Ok(());
            }
        }

        self.hide(cx);
        self.recall.send(RecallCommand::Refresh);
        let opened = match surface {
            Surface::Main => self.open_main(cx).await,
            Surface::Slip => self.open_slip(cx).await,
        };
        let handle = opened.map_err(|err| DesktopError::Window(err.to_string()))?;
        self.open = Some((surface, handle));
        cx.update(|cx| cx.activate(true));
        Ok(())
    }

    async fn open_main(&mut self, cx: &mut AsyncApp) -> gpui::Result<WindowHandle<Launcher>> {
        if let Some(staging) = &mut self.staging {
            staging.restores_slip = false;
        }
        self.launcher.update(cx, Launcher::leave_slip);
        let options = cx.update(|cx| main_options(cx));
        open_window(&self.launcher, options, cx).await
    }

    async fn open_slip(&self, cx: &mut AsyncApp) -> gpui::Result<WindowHandle<Launcher>> {
        let options = cx.update(|cx| slip_options(overlay_kind(), cx));
        match open_window(&self.launcher, options, cx).await {
            Ok(handle) => Ok(handle),
            Err(err) => {
                tracing::info!(error = %err, "overlay is unavailable, opening a normal window");
                let options = cx.update(|cx| slip_options(WindowKind::Normal, cx));
                open_window(&self.launcher, options, cx).await
            }
        }
    }

    async fn finish_saves(&self, cx: &mut AsyncApp) {
        let saved = self
            .launcher
            .read_with(cx, |launcher, _| launcher.saves_finished());
        tokio::select! {
            () = saved => {}
            () = cx.background_executor().timer(SAVE_TIMEOUT) => {
                tracing::warn!("quit before every edit was saved");
            }
        }
    }

    fn hide(&mut self, cx: &mut AsyncApp) {
        if let Some((_, handle)) = self.open.take()
            && let Err(err) = handle.update(cx, |launcher, window, cx| {
                launcher.commit_edits(cx);
                window.remove_window();
            })
        {
            tracing::debug!(error = %err, "launcher window was already closed");
        }
    }
}

fn activate(handle: WindowHandle<Launcher>, cx: &mut AsyncApp) -> bool {
    let activated = handle.update(cx, |launcher, window, cx| {
        window.activate_window();
        window.focus(&launcher.focus_handle(cx), cx);
        cx.activate(true);
    });
    activated.is_ok()
}

async fn open_window(
    launcher: &Entity<Launcher>,
    options: WindowOptions,
    cx: &mut AsyncApp,
) -> gpui::Result<WindowHandle<Launcher>> {
    let root = launcher.clone();
    let opening = cx.update(|cx| {
        cx.open_window(options, move |window, cx| {
            root.update(cx, |launcher, cx| launcher.prepare(window, cx));
            root
        })
    });
    opening.await
}

fn main_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(
            None,
            size(px(MAIN_WIDTH), px(MAIN_HEIGHT)),
            cx,
        )),
        window_min_size: Some(size(px(MAIN_MIN_WIDTH), px(MAIN_MIN_HEIGHT))),
        window_background: WindowBackgroundAppearance::Opaque,
        window_decorations: Some(WindowDecorations::Server),
        titlebar: Some(TitlebarOptions {
            title: Some(TITLE.into()),
            ..TitlebarOptions::default()
        }),
        is_resizable: true,
        is_minimizable: true,
        app_id: Some(APP_ID.to_string()),
        kind: WindowKind::Normal,
        ..WindowOptions::default()
    }
}

fn slip_options(kind: WindowKind, cx: &App) -> WindowOptions {
    let slip_size = size(px(SLIP_WIDTH), px(SLIP_HEIGHT));
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, slip_size, cx)),
        window_min_size: Some(slip_size),
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        titlebar: None,
        is_resizable: false,
        is_minimizable: false,
        app_id: Some(APP_ID.to_string()),
        kind,
        ..WindowOptions::default()
    }
}

#[cfg(target_os = "linux")]
fn overlay_kind() -> WindowKind {
    use gpui::layer_shell::{KeyboardInteractivity, Layer, LayerShellOptions};

    WindowKind::LayerShell(LayerShellOptions {
        namespace: APP_ID.to_string(),
        layer: Layer::Overlay,
        keyboard_interactivity: KeyboardInteractivity::Exclusive,
        ..LayerShellOptions::default()
    })
}

#[cfg(not(target_os = "linux"))]
const fn overlay_kind() -> WindowKind {
    WindowKind::PopUp
}
