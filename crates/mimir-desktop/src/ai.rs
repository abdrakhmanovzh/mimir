use mimir_platform::{
    AiClassifierSettings, DEFAULT_AI_BASE_URL, DEFAULT_AI_MODEL, DEFAULT_AI_PROTOCOL,
};
use url::Url;

pub mod commands;
pub mod draft;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiPreset {
    pub name: &'static str,
    pub protocol: &'static str,
    pub base_url: &'static str,
    pub model: &'static str,
    pub needs_key: bool,
}

pub const PRESETS: [AiPreset; 4] = [
    AiPreset {
        name: "TypeSafe Jev",
        protocol: DEFAULT_AI_PROTOCOL,
        base_url: DEFAULT_AI_BASE_URL,
        model: DEFAULT_AI_MODEL,
        needs_key: true,
    },
    AiPreset {
        name: "Gemini Decision",
        protocol: "gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        model: "gemini-decision-2",
        needs_key: true,
    },
    AiPreset {
        name: "OpenAI Decisions",
        protocol: "openai",
        base_url: "https://api.openai.com/v1",
        model: "gpt-6-luna",
        needs_key: true,
    },
    AiPreset {
        name: "Local System 1",
        protocol: DEFAULT_AI_PROTOCOL,
        base_url: "http://localhost:11434/v1",
        model: "clef-flash",
        needs_key: false,
    },
];

#[must_use]
pub fn matching_preset(base_url: &str, protocol: &str) -> Option<AiPreset> {
    let base_url = base_url.trim().trim_end_matches('/');
    PRESETS
        .into_iter()
        .find(|preset| preset.base_url == base_url && preset.protocol == protocol.trim())
}

#[must_use]
pub fn key_summary(settings: &AiClassifierSettings) -> String {
    match (&settings.api_key, &settings.api_key_env) {
        (Some(_), _) => "saved".to_string(),
        (None, Some(env)) => format!("from ${env}"),
        (None, None) => "none".to_string(),
    }
}

fn is_same_server(left: &str, right: &str) -> bool {
    match (Url::parse(left.trim()), Url::parse(right.trim())) {
        (Ok(left), Ok(right)) => left.origin() == right.origin(),
        _ => false,
    }
}
