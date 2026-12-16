use async_trait::async_trait;

#[cfg_attr(target_os = "linux", path = "notify/linux.rs")]
#[cfg_attr(not(target_os = "linux"), path = "notify/unsupported.rs")]
mod backend;

#[async_trait]
pub trait Notifier: Send + Sync {
    async fn notify(&self, title: &str, body: &str);
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemNotifier;

#[async_trait]
impl Notifier for SystemNotifier {
    async fn notify(&self, title: &str, body: &str) {
        if let Err(err) = backend::notify(title, body).await {
            tracing::debug!(error = %err, "failed to send a desktop notification");
        }
    }
}
