use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, ScrollHandle, Task, Window, div, prelude::*,
};
use mimir_platform::ProfileConfig;

use super::form::{button, choices, field, heading, neighbor, page};
use super::launcher::Launcher;
use super::results::{banner, pill};
use super::text_input::TextInput;
use super::theme;
use mimir_cli::presentation::single_line;
use mimir_cli::profile::draft::{AuthKind, ProfileDraft, ProfileKind};

const KINDS: [(ProfileKind, &str); 2] = [
    (ProfileKind::Remote, "Remote"),
    (ProfileKind::Local, "Local"),
];
const AUTH_KINDS: [(AuthKind, &str); 4] = [
    (AuthKind::None, "None"),
    (AuthKind::Token, "Token"),
    (AuthKind::TokenEnv, "Token Env"),
    (AuthKind::HeaderEnv, "Header Env"),
];

pub enum Check {
    Idle,
    Running { _task: Task<()> },
    Passed(String),
    Failed(String),
}

pub struct Original {
    pub name: String,
    pub profile: ProfileConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Kind(ProfileKind),
    Auth(AuthKind),
}

pub struct ProfileForm {
    original: Option<Original>,
    kind: ProfileKind,
    auth: AuthKind,
    kind_focus: FocusHandle,
    auth_focus: FocusHandle,
    name: Entity<TextInput>,
    url: Entity<TextInput>,
    token: Entity<TextInput>,
    token_env: Entity<TextInput>,
    header_name: Entity<TextInput>,
    header_env: Entity<TextInput>,
    bind: Entity<TextInput>,
    data_dir: Entity<TextInput>,
    pub check: Check,
    pub is_saving: bool,
    scroll: ScrollHandle,
}

impl ProfileForm {
    pub fn new(original: Option<Original>, cx: &mut App) -> Self {
        let draft = original
            .as_ref()
            .map_or_default(|original| ProfileDraft::from(&original.profile));
        let name = original.as_ref().map_or("", |original| &original.name);
        let token_hint = if original.is_some() && draft.auth == AuthKind::Token {
            "Leave blank to keep the saved token"
        } else {
            "Paste the access token"
        };
        let mut input =
            |placeholder, text: &str| cx.new(|cx| TextInput::single_line(placeholder, text, cx));
        Self {
            name: input("e.g. home", name),
            url: input("https://vault.example.com", &draft.url),
            token_env: input("MIMIR_AUTH_TOKEN", &draft.token_env),
            header_name: input("x-api-key", &draft.header_name),
            header_env: input("MIMIR_API_KEY", &draft.header_env),
            bind: input("127.0.0.1:7420", &draft.bind),
            data_dir: input("Optional, uses the default location", &draft.data_dir),
            token: cx.new(|cx| TextInput::masked(token_hint, cx)),
            kind_focus: cx.focus_handle(),
            auth_focus: cx.focus_handle(),
            kind: draft.kind,
            auth: draft.auth,
            original,
            check: Check::Idle,
            is_saving: false,
            scroll: ScrollHandle::new(),
        }
    }

    pub const fn inputs(&self) -> [&Entity<TextInput>; 8] {
        [
            &self.name,
            &self.url,
            &self.token,
            &self.token_env,
            &self.header_name,
            &self.header_env,
            &self.bind,
            &self.data_dir,
        ]
    }

    pub const fn initial_input(&self) -> &Entity<TextInput> {
        &self.name
    }

    pub fn original_name(&self) -> Option<&str> {
        self.original
            .as_ref()
            .map(|original| original.name.as_str())
    }

    pub fn name(&self, cx: &App) -> String {
        self.name.read(cx).text().trim().to_string()
    }

    pub fn profile(&self, cx: &App) -> Result<ProfileConfig, String> {
        let text = |input: &Entity<TextInput>| input.read(cx).text().to_string();
        let draft = ProfileDraft {
            kind: self.kind,
            url: text(&self.url),
            auth: self.auth,
            token: text(&self.token),
            token_env: text(&self.token_env),
            header_name: text(&self.header_name),
            header_env: text(&self.header_env),
            bind: text(&self.bind),
            data_dir: text(&self.data_dir),
        };
        draft.into_profile(self.original.as_ref().map(|original| &original.profile))
    }

    pub fn focus_targets(&self, cx: &App) -> Vec<FocusHandle> {
        let inputs: &[&Entity<TextInput>] = match (self.kind, self.auth) {
            (ProfileKind::Local, _) => &[&self.bind, &self.data_dir],
            (ProfileKind::Remote, AuthKind::None) => &[],
            (ProfileKind::Remote, AuthKind::Token) => &[&self.token],
            (ProfileKind::Remote, AuthKind::TokenEnv) => &[&self.token_env],
            (ProfileKind::Remote, AuthKind::HeaderEnv) => &[&self.header_name, &self.header_env],
        };
        let mut targets = vec![self.kind_focus.clone(), self.name.focus_handle(cx)];
        if self.kind == ProfileKind::Remote {
            targets.extend([self.url.focus_handle(cx), self.auth_focus.clone()]);
        }
        targets.extend(inputs.iter().map(|input| input.focus_handle(cx)));
        targets
    }

    pub fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut App) {
        self.check = Check::Idle;
        match choice {
            Choice::Kind(kind) => {
                self.kind = kind;
                window.focus(&self.kind_focus, cx);
            }
            Choice::Auth(auth) => {
                self.auth = auth;
                window.focus(&self.auth_focus, cx);
            }
        }
    }

    pub fn neighbor_choice(&self, is_forward: bool, window: &Window) -> Option<Choice> {
        if self.kind_focus.is_focused(window) {
            Some(Choice::Kind(neighbor(&KINDS, self.kind, is_forward)))
        } else if self.auth_focus.is_focused(window) {
            Some(Choice::Auth(neighbor(&AUTH_KINDS, self.auth, is_forward)))
        } else {
            None
        }
    }

    pub fn render(&self, window: &Window, cx: &Context<Launcher>) -> Div {
        let title = self
            .original_name()
            .map_or_else(|| "New profile".to_string(), |name| format!("Edit {name}"));
        let panel = div()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(heading(title))
                    .children(self.is_saving.then(|| pill(theme::TEAL, "saving"))),
            )
            .child(choices(
                "Mode",
                KINDS.map(|(kind, label)| (Choice::Kind(kind), label)),
                Choice::Kind(self.kind),
                &self.kind_focus,
                Launcher::choose_in_profile_form,
                window,
                cx,
            ))
            .child(field("Name", &self.name, window, cx));
        let panel = match self.kind {
            ProfileKind::Remote => panel
                .child(field("Server URL", &self.url, window, cx))
                .child(choices(
                    "Sign in with",
                    AUTH_KINDS.map(|(auth, label)| (Choice::Auth(auth), label)),
                    Choice::Auth(self.auth),
                    &self.auth_focus,
                    Launcher::choose_in_profile_form,
                    window,
                    cx,
                ))
                .children(self.render_auth(window, cx)),
            ProfileKind::Local => panel
                .child(field("Bind address", &self.bind, window, cx))
                .child(field("Data directory", &self.data_dir, window, cx)),
        };
        page(
            panel
                .children(self.render_check())
                .child(Self::render_buttons(cx)),
            &self.scroll,
        )
    }

    fn render_auth(&self, window: &Window, cx: &App) -> Option<Div> {
        match self.auth {
            AuthKind::None => None,
            AuthKind::Token => Some(field("Access token", &self.token, window, cx)),
            AuthKind::TokenEnv => Some(field(
                "Environment variable with the token",
                &self.token_env,
                window,
                cx,
            )),
            AuthKind::HeaderEnv => Some(
                div()
                    .flex()
                    .gap_3()
                    .child(field("Header name", &self.header_name, window, cx).flex_1())
                    .child(
                        field(
                            "Environment variable with the value",
                            &self.header_env,
                            window,
                            cx,
                        )
                        .flex_1(),
                    ),
            ),
        }
    }

    fn render_check(&self) -> Option<Div> {
        match &self.check {
            Check::Idle => None,
            Check::Running { .. } => {
                Some(banner(theme::WARNING, "Testing the connection...".into()))
            }
            Check::Passed(message) => Some(banner(theme::SUCCESS, message.clone().into())),
            Check::Failed(message) => Some(banner(theme::DANGER, single_line(message).into())),
        }
    }

    fn render_buttons(cx: &Context<Launcher>) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                button("test-connection", "Test Connection", theme::TEXT)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.test_profile(cx))),
            )
            .child(div().flex_1())
            .child(
                button("cancel-profile", "Cancel", theme::TEXT_MUTED)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.leave_profile_form(cx))),
            )
            .child(
                button("save-profile", "Save", theme::ACCENT)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.save_profile(cx))),
            )
    }
}
