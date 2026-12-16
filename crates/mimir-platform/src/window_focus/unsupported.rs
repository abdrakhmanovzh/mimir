use std::future::{Ready, ready};

use super::FocusState;

pub(super) fn focus_niri_window_by_pid(_: u32) -> Ready<Option<FocusState>> {
    ready(None)
}
