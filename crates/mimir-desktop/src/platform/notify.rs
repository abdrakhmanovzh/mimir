use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use mimir_platform::{Notifier, PlatformError, PlatformResult};
use rune_notify::{Identity, Notification, Permission};
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use super::{APP_ID, APP_NAME};

const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

type Reply<T> = Box<dyn FnOnce(T) + Send>;

#[derive(Debug, Clone, Copy, Default)]
pub struct RuneNotifier;

#[async_trait]
impl Notifier for RuneNotifier {
    async fn notify(&self, title: &str, body: &str) {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let notification =
            Notification::new(format!("{APP_ID}-{}-{id}", process::id()), title).body(body);
        let sent = timeout(REPLY_TIMEOUT, send(notification))
            .await
            .unwrap_or_else(|_| Err(failed("the notification service did not reply")));
        if let Err(err) = sent {
            tracing::debug!(error = %err, "failed to send a desktop notification");
        }
    }
}

async fn send(notification: Notification) -> PlatformResult<()> {
    run_blocking(|| rune_notify::register(&Identity::new(APP_ID, APP_NAME)))
        .await?
        .map_err(failed)?;

    let permission = answer(rune_notify::permission).await?;
    if matches!(permission, Permission::Denied | Permission::Unavailable) {
        return Err(failed(format!("notifications are {permission:?}")));
    }
    if !run_blocking(move || rune_notify::post(&notification)).await? {
        return Err(failed("the notification service refused it"));
    }
    answer(rune_notify::delivered).await?;
    Ok(())
}

async fn answer<T: Send + 'static>(ask: impl FnOnce(Reply<T>) + Send) -> PlatformResult<T> {
    let (sender, answered) = oneshot::channel();
    ask(Box::new(move |value| drop(sender.send(value))));
    answered
        .await
        .map_err(|_| failed("the notification service stopped"))
}

async fn run_blocking<T: Send + 'static>(
    task: impl FnOnce() -> T + Send + 'static,
) -> PlatformResult<T> {
    spawn_blocking(task)
        .await
        .map_err(|err| failed(format!("notification task failed: {err}")))
}

fn failed(reason: impl Into<String>) -> PlatformError {
    PlatformError::Notification(reason.into())
}
