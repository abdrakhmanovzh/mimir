use gpui::{Div, SharedString, div, prelude::*, px, rgb};

use super::theme;
use crate::recall::{ConnectionStatus, RecallState, Toast, Tone};
use mimir_cli::presentation::{self, single_line, truncate_chars};

const MAX_TITLE_CHARS: usize = 50;

pub fn message(
    state: &RecallState,
    toast: Option<&Toast>,
    switching_to: Option<&str>,
) -> Option<(u32, SharedString)> {
    if let Some(profile) = switching_to {
        return Some((
            theme::TEXT_MUTED,
            format!("Switching to {profile}...").into(),
        ));
    }
    if state.pending_delete.is_some()
        && let Some(item) = state.selected_item()
    {
        let mut title = single_line(&presentation::title(item));
        truncate_chars(&mut title, MAX_TITLE_CHARS);
        return Some((
            theme::DANGER,
            format!("Ctrl+D again to delete {title}").into(),
        ));
    }
    if let Some(toast) = toast {
        let color = match toast.tone {
            Tone::Success => theme::TEXT,
            Tone::Warning => theme::WARNING,
            Tone::Error => theme::DANGER,
        };
        return Some((color, single_line(&toast.message).into()));
    }
    match &state.connection {
        ConnectionStatus::Error(problem) if state.results_query.is_some() => {
            Some((theme::DANGER, single_line(problem).into()))
        }
        _ => None,
    }
}

pub fn render((color, message): (u32, SharedString)) -> Div {
    div()
        .flex()
        .flex_none()
        .justify_center()
        .px_5()
        .pb_5()
        .child(
            div()
                .max_w(px(560.))
                .line_clamp(3)
                .text_ellipsis()
                .px_3()
                .py_2()
                .rounded(px(theme::CARD_RADIUS))
                .border_1()
                .border_color(rgb(theme::BORDER))
                .bg(rgb(theme::RAISED))
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(rgb(color))
                .child(message),
        )
}
