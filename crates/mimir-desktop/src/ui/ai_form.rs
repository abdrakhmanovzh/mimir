use gpui::{App, Context, Div, Entity, FocusHandle, Focusable, Window, div, prelude::*, px};
use mimir_platform::{AiClassifierSettings, DEFAULT_AI_BASE_URL};

use super::form::{button, choices, field, heading, neighbor, wide_overlay};
use super::launcher::Launcher;
use super::results::{banner, pill};
use super::text_input::TextInput;
use super::theme;
use crate::ai::draft::{AiDraft, KeyKind};
use crate::ai::{AiPreset, PRESETS, SavedKey, matching_preset};
use crate::presentation::single_line;

pub const STATES: [(bool, &str); 2] = [(true, "Enabled"), (false, "Disabled")];
pub const KEY_KINDS: [(KeyKind, &str); 3] = [
    (KeyKind::None, "None"),
    (KeyKind::Saved, "API Key"),
    (KeyKind::Env, "Environment"),
];
const PROTOCOL_WIDTH: f32 = 110.;
const MODEL_WIDTH: f32 = 150.;
const THRESHOLD_WIDTH: f32 = 110.;
pub const REMOTE_NOTICE: &str =
    "The active profile is remote. These settings apply to the server on this computer.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiChoice {
    Enabled(bool),
    Provider(Option<AiPreset>),
    Key(KeyKind),
}

pub struct AiForm {
    saved: AiClassifierSettings,
    is_remote: bool,
    enabled: bool,
    key: KeyKind,
    enabled_focus: FocusHandle,
    provider_focus: FocusHandle,
    key_focus: FocusHandle,
    protocol: Entity<TextInput>,
    base_url: Entity<TextInput>,
    model: Entity<TextInput>,
    api_key: Entity<TextInput>,
    api_key_env: Entity<TextInput>,
    categories: Entity<TextInput>,
    tags: Entity<TextInput>,
    tag_threshold: Entity<TextInput>,
    pub problem: Option<String>,
    pub is_saving: bool,
}

impl AiForm {
    pub fn new(saved: AiClassifierSettings, is_remote: bool, cx: &mut App) -> Self {
        let draft = AiDraft::from(&saved);
        let mut input =
            |placeholder, text: &str| cx.new(|cx| TextInput::single_line(placeholder, text, cx));
        Self {
            protocol: input("systemone, gemini, or openai", &draft.protocol),
            base_url: input(DEFAULT_AI_BASE_URL, &draft.base_url),
            model: input("jev-latest or gemini-decision-2", &draft.model),
            api_key_env: input("TYPESAFE_API_KEY", &draft.api_key_env),
            categories: input(
                "Separate with commas. Blank uses the default categories.",
                &draft.categories,
            ),
            tags: input("Separate with commas. Blank adds no tags.", &draft.tags),
            tag_threshold: input("0 to 1, e.g. 0.8", &draft.tag_threshold),
            api_key: cx.new(|cx| TextInput::masked("Paste the API key", cx)),
            enabled_focus: cx.focus_handle(),
            provider_focus: cx.focus_handle(),
            key_focus: cx.focus_handle(),
            enabled: draft.enabled,
            key: draft.key,
            saved,
            is_remote,
            problem: None,
            is_saving: false,
        }
    }

    pub const fn inputs(&self) -> [&Entity<TextInput>; 8] {
        [
            &self.protocol,
            &self.base_url,
            &self.model,
            &self.api_key,
            &self.api_key_env,
            &self.categories,
            &self.tags,
            &self.tag_threshold,
        ]
    }

    pub const fn initial_focus(&self) -> &FocusHandle {
        &self.enabled_focus
    }

    fn draft(&self, cx: &App) -> AiDraft {
        let text = |input: &Entity<TextInput>| input.read(cx).text().to_string();
        AiDraft {
            enabled: self.enabled,
            protocol: text(&self.protocol),
            base_url: text(&self.base_url),
            model: text(&self.model),
            key: self.key,
            api_key: text(&self.api_key),
            api_key_env: text(&self.api_key_env),
            categories: text(&self.categories),
            tags: text(&self.tags),
            tag_threshold: text(&self.tag_threshold),
        }
    }

    pub fn settings(&self, cx: &App) -> Result<AiClassifierSettings, String> {
        self.draft(cx).into_settings(&self.saved)
    }

    pub fn focus_targets(&self, cx: &App) -> Vec<FocusHandle> {
        let mut targets = vec![
            self.enabled_focus.clone(),
            self.provider_focus.clone(),
            self.base_url.focus_handle(cx),
            self.protocol.focus_handle(cx),
            self.model.focus_handle(cx),
            self.key_focus.clone(),
        ];
        match self.key {
            KeyKind::None => {}
            KeyKind::Saved => targets.push(self.api_key.focus_handle(cx)),
            KeyKind::Env => targets.push(self.api_key_env.focus_handle(cx)),
        }
        targets.extend(
            [&self.categories, &self.tags, &self.tag_threshold].map(|input| input.focus_handle(cx)),
        );
        targets
    }

    pub fn choose(&mut self, choice: AiChoice, window: &mut Window, cx: &mut App) {
        self.problem = None;
        match choice {
            AiChoice::Enabled(enabled) => {
                self.enabled = enabled;
                window.focus(&self.enabled_focus, cx);
            }
            AiChoice::Provider(provider) => {
                self.choose_provider(provider, cx);
                window.focus(&self.provider_focus, cx);
            }
            AiChoice::Key(key) => {
                self.key = key;
                window.focus(&self.key_focus, cx);
            }
        }
    }

    fn choose_provider(&mut self, provider: Option<AiPreset>, cx: &mut App) {
        let mut draft = self.draft(cx);
        draft.choose_provider(provider, &self.saved);
        self.key = draft.key;
        for (input, text) in [
            (&self.protocol, draft.protocol),
            (&self.base_url, draft.base_url),
            (&self.model, draft.model),
            (&self.api_key, draft.api_key),
        ] {
            input.update(cx, |input, cx| input.set_text(&text, cx));
        }
    }

    fn provider(&self, cx: &App) -> Option<AiPreset> {
        matching_preset(self.base_url.read(cx).text(), self.protocol.read(cx).text())
    }

    pub fn neighbor_choice(&self, is_forward: bool, window: &Window, cx: &App) -> Option<AiChoice> {
        if self.enabled_focus.is_focused(window) {
            let enabled = neighbor(&STATES, self.enabled, is_forward);
            Some(AiChoice::Enabled(enabled))
        } else if self.provider_focus.is_focused(window) {
            let provider = neighbor(&providers(), self.provider(cx), is_forward);
            Some(AiChoice::Provider(provider))
        } else if self.key_focus.is_focused(window) {
            Some(AiChoice::Key(neighbor(&KEY_KINDS, self.key, is_forward)))
        } else {
            None
        }
    }

    pub fn render(&self, window: &Window, cx: &Context<Launcher>) -> Div {
        wide_overlay(
            div()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(heading("System 1 classifier"))
                        .children(self.is_saving.then(|| pill(theme::WARNING, "saving")))
                        .child(div().flex_1())
                        .child(choices(
                            "Status",
                            STATES.map(|(enabled, label)| (AiChoice::Enabled(enabled), label)),
                            AiChoice::Enabled(self.enabled),
                            &self.enabled_focus,
                            Launcher::choose_in_ai_form,
                            window,
                            cx,
                        )),
                )
                .children(self.render_banner())
                .child(choices(
                    "Provider",
                    providers().map(|(provider, label)| (AiChoice::Provider(provider), label)),
                    AiChoice::Provider(self.provider(cx)),
                    &self.provider_focus,
                    Launcher::choose_in_ai_form,
                    window,
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap_3()
                        .child(
                            field("Base URL", &self.base_url, window, cx)
                                .flex_1()
                                .min_w_0(),
                        )
                        .child(field("Protocol", &self.protocol, window, cx).w(px(PROTOCOL_WIDTH)))
                        .child(field("Model", &self.model, window, cx).w(px(MODEL_WIDTH))),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_end()
                        .gap_3()
                        .child(choices(
                            "Sign in with",
                            KEY_KINDS.map(|(key, label)| (AiChoice::Key(key), label)),
                            AiChoice::Key(self.key),
                            &self.key_focus,
                            Launcher::choose_in_ai_form,
                            window,
                            cx,
                        ))
                        .children(
                            self.render_key(window, cx)
                                .map(|field| field.flex_1().min_w_0()),
                        ),
                )
                .child(field("Categories", &self.categories, window, cx))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap_3()
                        .child(field("Tags", &self.tags, window, cx).flex_1().min_w_0())
                        .child(
                            field("Tag threshold", &self.tag_threshold, window, cx)
                                .w(px(THRESHOLD_WIDTH)),
                        ),
                )
                .child(Self::render_buttons(cx)),
        )
    }

    fn render_banner(&self) -> Option<Div> {
        match &self.problem {
            Some(problem) => Some(banner(theme::DANGER, single_line(problem).into())),
            None => self
                .is_remote
                .then(|| banner(theme::WARNING, REMOTE_NOTICE.into())),
        }
    }

    fn render_key(&self, window: &Window, cx: &App) -> Option<Div> {
        match self.key {
            KeyKind::None => None,
            KeyKind::Saved => {
                let base_url = self.base_url.read(cx).text();
                let label = key_label((&self.saved).into(), base_url);
                Some(field(label, &self.api_key, window, cx))
            }
            KeyKind::Env => Some(field(
                "Environment variable with the API key",
                &self.api_key_env,
                window,
                cx,
            )),
        }
    }

    fn render_buttons(cx: &Context<Launcher>) -> Div {
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .child(
                button("cancel-ai", "Cancel", theme::TEXT_MUTED)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.leave_ai_form(cx))),
            )
            .child(
                button("save-ai", "Save", theme::ACCENT)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.save_ai_form(cx))),
            )
    }
}

pub fn key_label(saved: SavedKey<'_>, base_url: &str) -> &'static str {
    if saved.reusable_for(base_url).is_some() {
        "API key (leave blank to keep the saved one)"
    } else {
        "API key"
    }
}

fn providers() -> [(Option<AiPreset>, &'static str); 5] {
    let [jev, gemini, openai, local] = PRESETS.map(|preset| (Some(preset), preset.name));
    [jev, gemini, openai, local, (None, "Custom")]
}
