use std::path::Path;
use std::time::Duration;

use mimir_platform::paths::default_ipc_socket_path;
use mimir_platform::{InstallKind, IpcCommand, PlatformError, UpdateCheck, Updater, send_command};
use serde_json::json;
use tokio::time::{Instant, sleep};

use crate::cli::{Action, UpdateOptions};
use crate::error::MimirResult;
use crate::instance::{Wake, wake};
use crate::vault::to_json;

const QUIT_TIMEOUT: Duration = Duration::from_secs(15);
const PING_TIMEOUT: Duration = Duration::from_secs(1);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Checked,
    Installed,
    Restarted,
    StillRunning,
}

pub async fn run_update_command(options: UpdateOptions) -> MimirResult<String> {
    let updater = Updater::from_env()?;
    let update = updater.check_for_update().await?;
    let outcome = if options.check_only || !update.is_available {
        Outcome::Checked
    } else {
        install(&updater, &update).await?
    };
    if options.json {
        return to_json(&json!({
            "current": update.current_version,
            "latest": update.latest_version,
            "url": update.release.release_url,
            "update_available": update.is_available,
            "updated": outcome != Outcome::Checked,
            "desktop_restarted": outcome == Outcome::Restarted,
        }));
    }
    Ok(describe(&update, outcome))
}

fn describe(update: &UpdateCheck, outcome: Outcome) -> String {
    let (current, latest) = (&update.current_version, &update.latest_version);
    let next_step = match outcome {
        Outcome::Checked if !update.is_available => {
            return format!("mimir {current} is up to date");
        }
        Outcome::Checked => {
            return format!(
                "Update available: {current} -> {latest} ({})\nRun `mimir update` to install.",
                update.release.release_url
            );
        }
        Outcome::Installed => "Restart mimir-server if you run it yourself.",
        Outcome::Restarted => "Restarted mimir-desktop.",
        Outcome::StillRunning => {
            "mimir-desktop is still running the previous version; quit it, then run `mimir start`."
        }
    };
    format!("Updated mimir {current} -> {latest}\n{next_step}")
}

async fn install(updater: &Updater, update: &UpdateCheck) -> MimirResult<Outcome> {
    let socket = default_ipc_socket_path();
    let is_running = updater.install_kind() == InstallKind::Desktop
        && matches!(wake(&socket, Action::Start).await, Ok(Wake::Delivered));
    tracing::info!("downloading {}", update.release.asset_name);
    updater.install_update(update).await?;
    if !is_running {
        return Ok(Outcome::Installed);
    }
    if !quit_desktop(&socket).await {
        return Ok(Outcome::StillRunning);
    }
    updater.launch_desktop([Action::Start.command().into()])?;
    Ok(Outcome::Restarted)
}

async fn quit_desktop(socket: &Path) -> bool {
    let deadline = Instant::now() + QUIT_TIMEOUT;
    if let Err(err) = send_command(socket, IpcCommand::Quit, QUIT_TIMEOUT).await {
        tracing::debug!(error = %err, "mimir-desktop did not confirm that it quits");
    }
    loop {
        let answer = send_command(socket, IpcCommand::Ping, PING_TIMEOUT).await;
        if matches!(answer, Err(PlatformError::NotRunning { .. })) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(POLL_INTERVAL).await;
    }
}
