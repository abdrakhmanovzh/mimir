use gpui::{Context, Div, SharedString, div, prelude::*, px, rgb};

use super::launcher::Launcher;
use super::theme;
use crate::presentation::{self, single_line, truncate_chars};
use crate::recall::{ConnectionStatus, RecallState, Toast, Tone};

const MAX_TITLE_CHARS: usize = 50;

pub struct Footer<'a> {
    pub state: &'a RecallState,
    pub toast: Option<&'a Toast>,
    pub switching_to: Option<&'a str>,
    pub command_count: Option<usize>,
    pub hints: &'static str,
}

impl Footer<'_> {
    pub fn render(&self, cx: &Context<Launcher>) -> Div {
        let (connection_color, connection) = connection(&self.state.connection);
        let message = self.message();
        let hints = message.is_none().then_some(self.hints);
        let (message_color, message) = message.unwrap_or((theme::TEXT_FAINT, connection));
        let more = if self.state.next_cursor.is_some() {
            "+"
        } else {
            ""
        };
        let count = match (self.command_count, self.state.items.len()) {
            (Some(1), _) => "1 command".to_string(),
            (Some(count), _) => format!("{count} commands"),
            (None, 1) => "1 item".to_string(),
            (None, count) => format!("{count}{more} items"),
        };

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .h(px(34.))
            .px_4()
            .border_t_1()
            .border_color(rgb(theme::BORDER))
            .text_size(px(12.))
            .text_color(rgb(theme::TEXT_MUTED))
            .child(
                div()
                    .id("active-profile")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(2.))
                    .rounded(px(6.))
                    .bg(rgb(theme::SURFACE))
                    .cursor_pointer()
                    .hover(|pill| pill.bg(rgb(theme::SELECTED)))
                    .on_click(cx.listener(|launcher, _, window, cx| {
                        launcher.toggle_profiles(window, cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .size(px(7.))
                            .rounded_full()
                            .bg(rgb(connection_color)),
                    )
                    .child(
                        div()
                            .max_w(px(140.))
                            .truncate()
                            .child(self.state.profile.clone()),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(message_color))
                    .child(message),
            )
            .child(div().flex_none().child(count))
            .children(hints.map(|hints| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme::TEXT_FAINT))
                    .child(hints)
            }))
    }

    fn message(&self) -> Option<(u32, SharedString)> {
        if let Some(profile) = self.switching_to {
            return Some((theme::WARNING, format!("Switching to {profile}...").into()));
        }
        if self.state.pending_delete.is_some()
            && let Some(item) = self.state.selected_item()
        {
            let mut title = single_line(&presentation::title(item));
            truncate_chars(&mut title, MAX_TITLE_CHARS);
            return Some((
                theme::DANGER,
                format!("Press Ctrl+D again to delete {title} · Esc to cancel").into(),
            ));
        }
        let toast = self.toast?;
        let color = match toast.tone {
            Tone::Success => theme::SUCCESS,
            Tone::Warning => theme::WARNING,
            Tone::Error => theme::DANGER,
        };
        Some((color, single_line(&toast.message).into()))
    }
}

fn connection(status: &ConnectionStatus) -> (u32, SharedString) {
    match status {
        ConnectionStatus::Connecting => (theme::WARNING, "Connecting".into()),
        ConnectionStatus::Connected => (theme::SUCCESS, "Live".into()),
        ConnectionStatus::Reconnecting => (theme::WARNING, "Reconnecting".into()),
        ConnectionStatus::Error(message) => (theme::DANGER, single_line(message).into()),
    }
}
