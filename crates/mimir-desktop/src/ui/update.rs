use std::sync::atomic::Ordering;

use mimir_platform::{PlatformResult, UpdateCheck, Updater};
use rune::AppHandle;

use super::state::Ui;
use crate::recall::Tone;
use crate::services::WindowCommand;

pub async fn check_on_startup(app: AppHandle<Ui>) {
    let checked = match Updater::from_env() {
        Ok(updater) => updater.check_for_update_cached().await,
        Err(err) => Err(err),
    };
    match checked {
        Ok(update) => {
            let update = update.filter(|update| update.is_available);
            app.update(move |ui, _| ui.updates.available = update);
        }
        Err(err) => tracing::debug!(error = %err, "failed to check for updates"),
    }
}

async fn check() -> PlatformResult<UpdateCheck> {
    Updater::from_env()?.check_for_update().await
}

async fn install(update: UpdateCheck) -> PlatformResult<()> {
    Updater::from_env()?.install_update(&update).await
}

impl Ui {
    pub fn check_for_updates(&mut self) {
        let Some(live) = self.live.clone().filter(|_| !self.updates.is_installing) else {
            return;
        };
        live.then(check(), |ui, checked, _| match checked {
            Ok(update) if update.is_available => {
                ui.notify(
                    Tone::Success,
                    format!(
                        "Mímir v{} is available in the More menu",
                        update.latest_version
                    ),
                );
                ui.updates.available = Some(update);
            }
            Ok(update) => {
                ui.notify(
                    Tone::Success,
                    format!("Mímir is up to date (v{})", update.current_version),
                );
                ui.updates.available = None;
            }
            Err(err) => ui.notify(Tone::Error, err.to_string()),
        });
    }

    pub fn install_update(&mut self) {
        self.menu = None;
        let (Some(live), Some(update), false) = (
            self.live.clone(),
            self.updates.available.clone(),
            self.updates.is_installing,
        ) else {
            return;
        };
        self.updates.is_installing = true;
        self.toast = None;
        let version = update.latest_version.clone();
        let restarts = live.restarts.clone();
        live.then(install(update), move |ui, installed, _| {
            ui.updates.is_installing = false;
            match installed {
                Ok(()) if ui.capture.is_some() => {
                    ui.updates.available = None;
                    ui.notify(
                        Tone::Success,
                        format!("Updated to v{version}. Restart Mímir to use it"),
                    );
                }
                Ok(()) => {
                    restarts.store(true, Ordering::Relaxed);
                    ui.request(WindowCommand::Quit);
                }
                Err(err) => ui.notify(Tone::Error, err.to_string()),
            }
        });
    }
}
