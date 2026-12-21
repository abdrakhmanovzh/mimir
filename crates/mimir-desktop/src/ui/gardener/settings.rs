use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, ScrollHandle, Window, div, prelude::*, px,
};
use mimir_platform::{DEFAULT_GARDENER_BASE_URL, DEFAULT_GARDENER_MODEL, GardenerSettings};

use super::super::ai_form::{KEY_KINDS, STATES, key_label};
use super::super::form::{button, choices, field, neighbor, page, steady_button};
use super::super::launcher::Launcher;
use super::super::results::{banner, pill};
use super::super::text_input::TextInput;
use super::super::theme;
use mimir_cli::ai::draft::KeyKind;
use mimir_cli::garden::draft::GardenerDraft;
use mimir_cli::garden::{GARDENER_PRESETS, GardenerPreset, matching_gardener_preset};
use mimir_cli::plugin_settings::{SavedGardener, SettingsChange, validate_gardener};
use mimir_cli::presentation::single_line;

const MODEL_WIDTH: f32 = 190.;
const MAX_ITEMS_WIDTH: f32 = 90.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GardenerChoice {
    Enabled(bool),
    Provider(Option<GardenerPreset>),
    Key(KeyKind),
}

pub struct GardenerForm {
    saved: SavedGardener,
    enabled: bool,
    key: KeyKind,
    enabled_focus: FocusHandle,
    provider_focus: FocusHandle,
    key_focus: FocusHandle,
    base_url: Entity<TextInput>,
    model: Entity<TextInput>,
    max_items: Entity<TextInput>,
    api_key: Entity<TextInput>,
    api_key_env: Entity<TextInput>,
    pub problem: Option<String>,
    pub is_saving: bool,
    scroll: ScrollHandle,
}

impl GardenerForm {
    pub fn new(saved: SavedGardener, cx: &mut App) -> Self {
        let draft = GardenerDraft::from(&saved);
        let mut input =
            |placeholder, text: &str| cx.new(|cx| TextInput::single_line(placeholder, text, cx));
        Self {
            base_url: input(DEFAULT_GARDENER_BASE_URL, &draft.base_url),
            model: input(DEFAULT_GARDENER_MODEL, &draft.model),
            max_items: input("1 to 100", &draft.max_items),
            api_key_env: input("GEMINI_API_KEY", &draft.api_key_env),
            api_key: cx.new(|cx| TextInput::masked("Paste the API key", cx)),
            enabled_focus: cx.focus_handle(),
            provider_focus: cx.focus_handle(),
            key_focus: cx.focus_handle(),
            enabled: draft.enabled,
            key: draft.key,
            saved,
            problem: None,
            is_saving: false,
            scroll: ScrollHandle::new(),
        }
    }

    pub const fn inputs(&self) -> [&Entity<TextInput>; 5] {
        [
            &self.base_url,
            &self.model,
            &self.max_items,
            &self.api_key,
            &self.api_key_env,
        ]
    }

    pub const fn initial_focus(&self) -> &FocusHandle {
        &self.enabled_focus
    }

    fn draft(&self, cx: &App) -> GardenerDraft {
        let text = |input: &Entity<TextInput>| input.read(cx).text().to_string();
        GardenerDraft {
            enabled: self.enabled,
            base_url: text(&self.base_url),
            model: text(&self.model),
            max_items: text(&self.max_items),
            key: self.key,
            api_key: text(&self.api_key),
            api_key_env: text(&self.api_key_env),
        }
    }

    pub fn is_ready_to_run(&self, cx: &App) -> bool {
        self.saved.settings.enabled && self.draft(cx) == GardenerDraft::from(&self.saved)
    }

    pub fn change(
        &mut self,
        runs: bool,
        cx: &App,
    ) -> Result<SettingsChange<GardenerSettings>, String> {
        self.enabled |= runs;
        let change = self.draft(cx).into_change(&self.saved)?;
        validate_gardener(&change.settings)?;
        Ok(change)
    }

    pub fn focus_targets(&self, cx: &App) -> Vec<FocusHandle> {
        let mut targets = vec![
            self.enabled_focus.clone(),
            self.provider_focus.clone(),
            self.base_url.focus_handle(cx),
            self.model.focus_handle(cx),
            self.max_items.focus_handle(cx),
            self.key_focus.clone(),
        ];
        match self.key {
            KeyKind::None => {}
            KeyKind::Saved => targets.push(self.api_key.focus_handle(cx)),
            KeyKind::Env => targets.push(self.api_key_env.focus_handle(cx)),
        }
        targets
    }

    pub fn choose(&mut self, choice: GardenerChoice, window: &mut Window, cx: &mut App) {
        self.problem = None;
        match choice {
            GardenerChoice::Enabled(enabled) => {
                self.enabled = enabled;
                window.focus(&self.enabled_focus, cx);
            }
            GardenerChoice::Provider(provider) => {
                self.choose_provider(provider, cx);
                window.focus(&self.provider_focus, cx);
            }
            GardenerChoice::Key(key) => {
                self.key = key;
                window.focus(&self.key_focus, cx);
            }
        }
    }

    fn choose_provider(&mut self, provider: Option<GardenerPreset>, cx: &mut App) {
        let mut draft = self.draft(cx);
        draft.choose_provider(provider, &self.saved);
        self.key = draft.key;
        for (input, text) in [
            (&self.base_url, draft.base_url),
            (&self.model, draft.model),
            (&self.api_key, draft.api_key),
        ] {
            input.update(cx, |input, cx| input.set_text(&text, cx));
        }
    }

    fn provider(&self, cx: &App) -> Option<GardenerPreset> {
        matching_gardener_preset(self.base_url.read(cx).text())
    }

    pub fn neighbor_choice(
        &self,
        is_forward: bool,
        window: &Window,
        cx: &App,
    ) -> Option<GardenerChoice> {
        if self.enabled_focus.is_focused(window) {
            let enabled = neighbor(&STATES, self.enabled, is_forward);
            Some(GardenerChoice::Enabled(enabled))
        } else if self.provider_focus.is_focused(window) {
            let provider = neighbor(&providers(), self.provider(cx), is_forward);
            Some(GardenerChoice::Provider(provider))
        } else if self.key_focus.is_focused(window) {
            let key = neighbor(&KEY_KINDS, self.key, is_forward);
            Some(GardenerChoice::Key(key))
        } else {
            None
        }
    }

    pub fn render(&self, window: &Window, cx: &Context<Launcher>) -> Div {
        page(
            div()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .child(choices(
                            "Status",
                            STATES
                                .map(|(enabled, label)| (GardenerChoice::Enabled(enabled), label)),
                            GardenerChoice::Enabled(self.enabled),
                            &self.enabled_focus,
                            Launcher::choose_in_gardener_form,
                            window,
                            cx,
                        ))
                        .children(self.is_saving.then(|| pill(theme::TEAL, "saving"))),
                )
                .children(self.render_banner())
                .child(choices(
                    "Provider",
                    providers()
                        .map(|(provider, label)| (GardenerChoice::Provider(provider), label)),
                    GardenerChoice::Provider(self.provider(cx)),
                    &self.provider_focus,
                    Launcher::choose_in_gardener_form,
                    window,
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .gap_3()
                        .child(
                            field("Base URL", &self.base_url, window, cx)
                                .flex_1()
                                .min_w(px(180.)),
                        )
                        .child(field("Model", &self.model, window, cx).w(px(MODEL_WIDTH)))
                        .child(
                            field("Max items", &self.max_items, window, cx).w(px(MAX_ITEMS_WIDTH)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .items_end()
                        .gap_3()
                        .child(choices(
                            "Sign in with",
                            KEY_KINDS.map(|(key, label)| (GardenerChoice::Key(key), label)),
                            GardenerChoice::Key(self.key),
                            &self.key_focus,
                            Launcher::choose_in_gardener_form,
                            window,
                            cx,
                        ))
                        .children(
                            self.render_key(window, cx)
                                .map(|field| field.flex_1().min_w(px(180.))),
                        ),
                )
                .child(self.render_buttons(cx)),
            &self.scroll,
        )
    }

    fn render_banner(&self) -> Option<Div> {
        self.problem
            .as_ref()
            .map(|problem| banner(theme::DANGER, single_line(problem).into()))
    }

    fn render_key(&self, window: &Window, cx: &App) -> Option<Div> {
        match self.key {
            KeyKind::None => None,
            KeyKind::Saved => {
                let label = key_label((&self.saved).into(), self.base_url.read(cx).text());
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

    fn render_buttons(&self, cx: &Context<Launcher>) -> Div {
        let (run_only, save_and_run) = ("Run review", "Save & Run");
        let run = if self.is_ready_to_run(cx) {
            run_only
        } else {
            save_and_run
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap_2()
            .child(
                button("save-gardener", "Save", theme::TEXT)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.save_gardener(false, cx))),
            )
            .child(
                steady_button(
                    "run-gardener",
                    run,
                    &[run_only, save_and_run],
                    theme::ACCENT,
                )
                .on_click(cx.listener(|launcher, _, _, cx| launcher.save_gardener(true, cx))),
            )
    }
}

fn providers() -> [(Option<GardenerPreset>, &'static str); 5] {
    let [gemini, openai, openrouter, ollama] =
        GARDENER_PRESETS.map(|preset| (Some(preset), preset.name));
    [gemini, openai, openrouter, ollama, (None, "Custom")]
}
