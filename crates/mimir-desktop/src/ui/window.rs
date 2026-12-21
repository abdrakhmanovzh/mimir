use std::cell::RefCell;
use std::future::pending;
use std::ops::ControlFlow;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AsyncApp, Entity, Focusable, Pixels, QuitMode, Size, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions, prelude::*, px, size,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::icons::MimirAssets;
use super::launcher::{self, Launcher};
use super::text_input;
use crate::capture::CaptureDraft;
use crate::palette::PaletteHandle;
use crate::plugins::ClientPluginStatus;
use crate::recall::{RecallCommand, RecallHandle, Toast, Tone};
use crate::services::{
    CaptureSources, ProfileSwitcher, ShutdownHandle, WindowCommand, WindowRequest, WindowRequests,
};
use mimir_cli::error::{MimirError, MimirResult};

const APP_ID: &str = "mimir";
const MAIN_WIDTH: f32 = 1200.;
const MAIN_HEIGHT: f32 = 720.;
const SLIP_WIDTH: f32 = 440.;
const SLIP_HEIGHT: f32 = 500.;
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
}

pub fn run(session: LauncherSession) -> MimirResult<()> {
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

async fn serve_window(session: LauncherSession, cx: &mut AsyncApp) -> MimirResult<()> {
    let LauncherSession {
        initial,
        recall,
        palette,
        startup_warning,
        client_plugins,
        profiles,
        sources,
        requests,
        mut inbox,
        ..
    } = session;
    let launcher = cx.update(|cx| {
        if cx.compositor_name() == "headless" {
            return Err(MimirError::Rejected(
                "failed to open the launcher window: no Wayland or X11 display is available"
                    .to_string(),
            ));
        }
        Ok(cx.new(|cx| {
            let mut launcher = Launcher::new(
                recall.clone(),
                palette,
                profiles,
                requests.clone(),
                client_plugins,
                cx,
            );
            if let Some(warning) = startup_warning {
                launcher.show_toast(Toast::new(Tone::Warning, warning), cx);
            }
            launcher
        }))
    })?;
    let mut window = LauncherWindow {
        launcher,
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
    draft: JoinHandle<MimirResult<Option<CaptureDraft>>>,
    fallback: Option<CaptureDraft>,
    restores: Option<Surface>,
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

struct LauncherWindow {
    launcher: Entity<Launcher>,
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
                let shown = [Surface::Main, Surface::Slip]
                    .into_iter()
                    .find(|surface| self.find(*surface, cx).is_some());
                if shown.is_some() {
                    restores = shown;
                    self.hide(cx);
                    cx.background_executor().timer(UNMAP_DELAY).await;
                }
                self.staging = Some(Staging {
                    draft: self.sources.stage_screenshot(),
                    fallback: None,
                    restores,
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

    fn cancel_staging(&mut self) -> Option<Surface> {
        let replaced = self.staging.take()?;
        replaced.draft.abort();
        if let Some(request) = replaced.request {
            request.complete(Ok(()));
        }
        replaced.restores
    }

    async fn finish_staging(
        &mut self,
        draft: MimirResult<Option<CaptureDraft>>,
        cx: &mut AsyncApp,
    ) {
        let Some(staging) = self.staging.take() else {
            return;
        };
        let shown = self
            .present_draft(draft, staging.fallback, staging.restores, cx)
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
        draft: MimirResult<Option<CaptureDraft>>,
        fallback: Option<CaptureDraft>,
        restores: Option<Surface>,
        cx: &mut AsyncApp,
    ) -> MimirResult<()> {
        let draft = match draft {
            Ok(None) if restores.is_none() => return Ok(()),
            Ok(draft) => draft,
            Err(err) => {
                tracing::warn!(error = %err, "capture failed");
                self.launcher.update(cx, |launcher, cx| {
                    launcher.show_toast(Toast::new(Tone::Error, err.to_string()), cx);
                });
                fallback
            }
        };
        let surface = match restores {
            Some(Surface::Main) => Surface::Main,
            _ if self.find(Surface::Main, cx).is_none() => Surface::Slip,
            _ => Surface::Main,
        };
        if let Some(draft) = draft {
            self.launcher.update(cx, |launcher, cx| {
                launcher.begin_capture(draft.into(), surface == Surface::Slip, cx);
            });
        }
        self.show(surface, cx).await
    }

    async fn toggle(&mut self, cx: &mut AsyncApp) -> MimirResult<()> {
        if self.find(Surface::Main, cx).is_some() {
            self.hide(cx);
            return Ok(());
        }
        self.show(Surface::Main, cx).await
    }

    async fn show(&mut self, surface: Surface, cx: &mut AsyncApp) -> MimirResult<()> {
        if let Some(handle) = self.find(surface, cx)
            && activate(handle, cx)
        {
            return Ok(());
        }

        self.hide(cx);
        self.recall.send(RecallCommand::Refresh);
        let opened = match surface {
            Surface::Main => self.open_main(cx).await,
            Surface::Slip => self.open_slip(cx).await,
        };
        let handle = opened.map_err(|err| {
            MimirError::Rejected(format!("failed to open the launcher window: {err}"))
        })?;
        self.open = Some((surface, handle));
        cx.update(|cx| cx.activate(true));
        Ok(())
    }

    async fn open_main(&mut self, cx: &mut AsyncApp) -> gpui::Result<WindowHandle<Launcher>> {
        if let Some(staging) = &mut self.staging {
            staging.restores = None;
        }
        self.launcher.update(cx, Launcher::leave_slip);
        open_overlay(&self.launcher, size(px(MAIN_WIDTH), px(MAIN_HEIGHT)), cx).await
    }

    async fn open_slip(&self, cx: &mut AsyncApp) -> gpui::Result<WindowHandle<Launcher>> {
        open_overlay(&self.launcher, size(px(SLIP_WIDTH), px(SLIP_HEIGHT)), cx).await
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

async fn open_overlay(
    launcher: &Entity<Launcher>,
    overlay_size: Size<Pixels>,
    cx: &mut AsyncApp,
) -> gpui::Result<WindowHandle<Launcher>> {
    let options = cx.update(|cx| overlay_options(overlay_kind(), overlay_size, cx));
    match open_window(launcher, options, cx).await {
        Ok(handle) => Ok(handle),
        Err(err) => {
            tracing::info!(error = %err, "overlay is unavailable, opening a normal window");
            let options = cx.update(|cx| overlay_options(WindowKind::Normal, overlay_size, cx));
            open_window(launcher, options, cx).await
        }
    }
}

fn overlay_options(kind: WindowKind, overlay_size: Size<Pixels>, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, overlay_size, cx)),
        window_min_size: Some(overlay_size),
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
        keyboard_interactivity: KeyboardInteractivity::OnDemand,
        ..LayerShellOptions::default()
    })
}

#[cfg(not(target_os = "linux"))]
const fn overlay_kind() -> WindowKind {
    WindowKind::PopUp
}
