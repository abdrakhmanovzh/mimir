use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, AsyncApp, Entity, Focusable, QuitMode, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowHandle, WindowKind, WindowOptions, prelude::*, px, size,
};
use tokio::sync::mpsc;

use super::launcher::{self, Launcher};
use super::search_input;
use crate::error::{DesktopError, DesktopResult};
use crate::recall::{RecallCommand, RecallHandle};
use crate::services::{ShutdownHandle, WindowCommand, WindowRequest, WindowRequests};

const APP_ID: &str = "sinus";
const WIDTH: f32 = 880.;
const HEIGHT: f32 = 580.;

#[derive(Debug)]
pub struct LauncherSession {
    pub profile: String,
    pub recall: RecallHandle,
    pub requests: WindowRequests,
    pub inbox: mpsc::UnboundedReceiver<WindowRequest>,
    pub shutdown: ShutdownHandle,
}

pub fn run(session: LauncherSession) -> DesktopResult<()> {
    let failure = Rc::new(RefCell::new(None));
    let reported = Rc::clone(&failure);
    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            cx.bind_keys(launcher::key_bindings());
            cx.bind_keys(search_input::key_bindings());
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
        profile,
        recall,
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
        Ok(cx.new(|cx| Launcher::new(profile.into(), recall.clone(), requests, cx)))
    })?;
    let mut window = LauncherWindow {
        launcher,
        recall,
        handle: None,
    };

    window.show(cx).await?;
    while let Some(request) = inbox.recv().await {
        let outcome = match request.command {
            WindowCommand::Toggle if window.is_open(cx) => {
                window.hide(cx);
                Ok(())
            }
            WindowCommand::Toggle | WindowCommand::Show => window.show(cx).await,
            WindowCommand::Hide => {
                window.hide(cx);
                Ok(())
            }
            WindowCommand::Quit => {
                window.hide(cx);
                request.complete(Ok(()));
                break;
            }
        };
        request.complete(outcome.map_err(|err| err.to_string()));
    }
    Ok(())
}

struct LauncherWindow {
    launcher: Entity<Launcher>,
    recall: RecallHandle,
    handle: Option<WindowHandle<Launcher>>,
}

impl LauncherWindow {
    fn is_open(&self, cx: &mut AsyncApp) -> bool {
        self.handle
            .is_some_and(|handle| handle.update(cx, |_, _, _| ()).is_ok())
    }

    async fn show(&mut self, cx: &mut AsyncApp) -> DesktopResult<()> {
        if let Some(handle) = self.handle {
            let activated = handle.update(cx, |launcher, window, cx| {
                window.activate_window();
                window.focus(&launcher.focus_handle(cx), cx);
            });
            if activated.is_ok() {
                return Ok(());
            }
        }

        self.recall.send(RecallCommand::Refresh);
        let opened = match open_window(&self.launcher, overlay_kind(), cx).await {
            Ok(handle) => Ok(handle),
            Err(err) => {
                tracing::info!(error = %err, "overlay is unavailable, opening a normal window");
                open_window(&self.launcher, WindowKind::Normal, cx).await
            }
        };
        let handle = opened.map_err(|err| DesktopError::Window(err.to_string()))?;
        self.handle = Some(handle);
        cx.update(|cx| cx.activate(true));
        Ok(())
    }

    fn hide(&mut self, cx: &mut AsyncApp) {
        if let Some(handle) = self.handle.take()
            && let Err(err) = handle.update(cx, |_, window, _| window.remove_window())
        {
            tracing::debug!(error = %err, "launcher window was already closed");
        }
    }
}

async fn open_window(
    launcher: &Entity<Launcher>,
    kind: WindowKind,
    cx: &mut AsyncApp,
) -> gpui::Result<WindowHandle<Launcher>> {
    let root = launcher.clone();
    let opening = cx.update(|cx| {
        let window_size = size(px(WIDTH), px(HEIGHT));
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, window_size, cx)),
                window_min_size: Some(window_size),
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                titlebar: None,
                is_resizable: false,
                is_minimizable: false,
                app_id: Some(APP_ID.to_string()),
                kind,
                ..WindowOptions::default()
            },
            move |window, cx| {
                root.update(cx, |launcher, cx| launcher.prepare(window, cx));
                root
            },
        )
    });
    opening.await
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
