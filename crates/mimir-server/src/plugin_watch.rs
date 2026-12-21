use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use mimir_plugin_rt::MANIFEST_FILENAME;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::state::AppState;

pub const PLUGIN_WATCH_INTERVAL: Duration = Duration::from_secs(1);
const MAX_WATCH_DEPTH: usize = 3;

type Snapshot = Vec<(PathBuf, u64, Option<SystemTime>)>;

#[must_use]
pub fn spawn_plugin_watcher(
    state: AppState,
    dirs: Vec<PathBuf>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut last = snapshot_async(dirs.clone()).await;
        loop {
            if *shutdown.borrow() {
                break;
            }
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                () = tokio::time::sleep(PLUGIN_WATCH_INTERVAL) => {}
            }
            let current = snapshot_async(dirs.clone()).await;
            if current == last {
                continue;
            }
            last = current;
            match reload_plugins(&state).await {
                Ok(()) => tracing::info!(
                    plugins = ?state.registry().enabled_ids(),
                    "reloaded plugins after a change on disk"
                ),
                Err(err) => tracing::warn!(
                    error = %err,
                    "plugin reload failed; keeping the previous plugins"
                ),
            }
        }
        tracing::debug!("plugin watcher stopped");
    })
}

pub async fn reload_plugins(state: &AppState) -> Result<(), String> {
    let _guard = state.plugin_lock.lock().await;
    let current = state.registry();
    let fresh = tokio::task::spawn_blocking(move || current.reloaded())
        .await
        .map_err(|e| format!("plugin reload aborted: {e}"))?
        .map_err(|e| e.to_string())?;
    state.replace_registry(fresh).map_err(|e| e.to_string())
}

async fn snapshot_async(dirs: Vec<PathBuf>) -> Snapshot {
    tokio::task::spawn_blocking(move || snapshot(&dirs))
        .await
        .unwrap_or_default()
}

fn snapshot(dirs: &[PathBuf]) -> Snapshot {
    let mut entries = Vec::new();
    for dir in dirs {
        collect(dir, 0, &mut entries);
    }
    entries.sort();
    entries
}

fn collect(dir: &Path, depth: usize, entries: &mut Snapshot) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if depth < MAX_WATCH_DEPTH {
                collect(&path, depth + 1, entries);
            }
        } else if is_watched_file(&path) {
            entries.push((path, meta.len(), meta.modified().ok()));
        }
    }
}

fn is_watched_file(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name == MANIFEST_FILENAME)
        || path.extension().is_some_and(|ext| ext == "luau")
}
