use std::collections::HashMap;
use std::time::Duration;

use ashpd::zbus::{self, Connection, Variant};
use tokio::time::timeout;

use crate::error::{PlatformError, PlatformResult};

const SERVICE: &str = "org.freedesktop.Notifications";
const OBJECT_PATH: &str = "/org/freedesktop/Notifications";
const APP_NAME: &str = "Sinus";
const APP_ICON: &str = "";
const NEW_NOTIFICATION: u32 = 0;
const SERVER_DEFAULT_EXPIRY: i32 = -1;
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) async fn notify(title: &str, body: &str) -> PlatformResult<()> {
    timeout(REPLY_TIMEOUT, send(title, &escape_markup(body)))
        .await
        .map_err(|_| PlatformError::Notification("the notification service did not reply".into()))?
        .map_err(|err| PlatformError::Notification(err.to_string()))
}

async fn send(title: &str, body: &str) -> zbus::Result<()> {
    let actions: [&str; 0] = [];
    let hints: HashMap<&str, Variant<'_>> = HashMap::new();
    let message = (
        APP_NAME,
        NEW_NOTIFICATION,
        APP_ICON,
        title,
        body,
        actions.as_slice(),
        hints,
        SERVER_DEFAULT_EXPIRY,
    );
    Connection::session()
        .await?
        .call_method(
            Some(SERVICE),
            OBJECT_PATH,
            Some(SERVICE),
            "Notify",
            &message,
        )
        .await?;
    Ok(())
}

fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
