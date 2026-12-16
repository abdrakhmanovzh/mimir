use sinus_platform::{AiClassifierSettings, server_config};
use url::Url;

pub mod commands;
pub mod draft;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiPreset {
    pub name: &'static str,
    pub base_url: &'static str,
    pub model: &'static str,
    pub needs_key: bool,
}

pub const PRESETS: [AiPreset; 4] = [
    AiPreset {
        name: "Ollama",
        base_url: server_config::DEFAULT_AI_BASE_URL,
        model: server_config::DEFAULT_AI_MODEL,
        needs_key: false,
    },
    AiPreset {
        name: "Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        model: "gemini-2.5-flash-lite",
        needs_key: true,
    },
    AiPreset {
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        model: "gpt-4.1-mini",
        needs_key: true,
    },
    AiPreset {
        name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        model: "google/gemini-2.5-flash-lite",
        needs_key: true,
    },
];

#[must_use]
pub fn matching_preset(base_url: &str) -> Option<AiPreset> {
    let base_url = base_url.trim().trim_end_matches('/');
    PRESETS
        .into_iter()
        .find(|preset| preset.base_url == base_url)
}

#[must_use]
pub fn key_summary(settings: &AiClassifierSettings) -> String {
    match (&settings.api_key_env, &settings.api_key) {
        (Some(env), _) => format!("from ${env}"),
        (None, Some(_)) => "saved".to_string(),
        (None, None) => "none".to_string(),
    }
}

fn is_same_server(left: &str, right: &str) -> bool {
    match (Url::parse(left.trim()), Url::parse(right.trim())) {
        (Ok(left), Ok(right)) => left.origin() == right.origin(),
        _ => false,
    }
}
