#[cfg_attr(target_os = "linux", path = "window_focus/linux.rs")]
#[cfg_attr(not(target_os = "linux"), path = "window_focus/unsupported.rs")]
mod backend;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusState {
    Focused,
    Unfocused,
    Unknown,
}

pub async fn focus_niri_window_by_pid(pid: u32) -> Option<FocusState> {
    backend::focus_niri_window_by_pid(pid).await
}
