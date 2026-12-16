use std::time::Duration;

use serde::Deserialize;
use tokio::process::Command;
use tokio::time::timeout;

use super::FocusState;
use crate::command;

const NIRI_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct NiriWindow {
    id: u64,
    pid: Option<u32>,
    is_focused: bool,
}

pub(super) async fn focus_niri_window_by_pid(pid: u32) -> Option<FocusState> {
    std::env::var_os("NIRI_SOCKET").filter(|socket| !socket.is_empty())?;
    timeout(NIRI_TIMEOUT, focus_window(pid)).await.ok()?
}

async fn focus_window(pid: u32) -> Option<FocusState> {
    let windows = niri_msg(&["--json", "windows"]).await?;
    let window = find_window(&windows, pid)?;
    if window.is_focused {
        return Some(FocusState::Focused);
    }
    niri_msg(&["action", "focus-window", "--id", &window.id.to_string()]).await?;
    Some(FocusState::Unfocused)
}

async fn niri_msg(args: &[&str]) -> Option<Vec<u8>> {
    let mut niri = Command::new("niri");
    niri.arg("msg").args(args);
    let output = command::capture(niri)
        .await
        .inspect_err(|err| tracing::debug!(error = %err, "failed to run niri"))
        .ok()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::debug!(error = stderr.trim(), ?args, "niri rejected the request");
        return None;
    }
    Some(output.stdout)
}

fn find_window(payload: &[u8], pid: u32) -> Option<NiriWindow> {
    serde_json::from_slice::<Vec<NiriWindow>>(payload)
        .inspect_err(|err| tracing::debug!(error = %err, "failed to read niri windows"))
        .ok()?
        .into_iter()
        .find(|window| window.pid == Some(pid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niri_window_is_found_by_pid() {
        let window = |id, is_focused| {
            Some(NiriWindow {
                id,
                pid: Some(9670),
                is_focused,
            })
        };
        let cases = [
            (
                r#"[{"id":3,"pid":9670,"app_id":"mimir","is_focused":true}]"#,
                window(3, true),
            ),
            (
                r#"[{"id":1,"pid":null,"is_focused":false},{"id":2,"pid":41,"title":"Terminal","is_focused":true},{"id":7,"pid":9670,"app_id":"mimir","is_focused":false,"layout":{"window_size":[1120,720]}}]"#,
                window(7, false),
            ),
            (r#"[{"id":2,"pid":41,"is_focused":true}]"#, None),
            (r#"[{"id":2,"is_focused":true}]"#, None),
            ("[]", None),
            (r#"{"Err":"unavailable"}"#, None),
            ("not json", None),
        ];
        for (payload, expected) in cases {
            assert_eq!(find_window(payload.as_bytes(), 9670), expected, "{payload}");
        }
    }
}
