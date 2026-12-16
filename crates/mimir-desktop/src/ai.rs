use mimir_platform::{
    AiClassifierSettings, DEFAULT_AI_BASE_URL, DEFAULT_AI_MODEL, DEFAULT_AI_PROTOCOL,
    GardenerSettings,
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

#[derive(Clone, Copy)]
pub struct SavedKey<'a> {
    base_url: &'a str,
    api_key: Option<&'a str>,
    api_key_env: Option<&'a str>,
}

impl<'a> From<&'a AiClassifierSettings> for SavedKey<'a> {
    fn from(settings: &'a AiClassifierSettings) -> Self {
        Self {
            base_url: &settings.base_url,
            api_key: settings.api_key.as_deref(),
            api_key_env: settings.api_key_env.as_deref(),
        }
    }
}

impl<'a> From<&'a GardenerSettings> for SavedKey<'a> {
    fn from(settings: &'a GardenerSettings) -> Self {
        Self {
            base_url: &settings.base_url,
            api_key: settings.api_key.as_deref(),
            api_key_env: settings.api_key_env.as_deref(),
        }
    }
}

impl SavedKey<'_> {
    #[must_use]
    pub fn summary(self) -> String {
        match (self.api_key, self.api_key_env) {
            (Some(_), _) => "saved".to_string(),
            (None, Some(env)) => format!("from ${env}"),
            (None, None) => "none".to_string(),
        }
    }

    #[must_use]
    pub const fn is_missing(self) -> bool {
        self.api_key.is_none() && self.api_key_env.is_none()
    }

    #[must_use]
    pub fn belongs_to(self, base_url: &str) -> bool {
        is_same_server(base_url, self.base_url)
    }

    #[must_use]
    pub fn reusable_for(self, base_url: &str) -> Option<String> {
        self.api_key
            .filter(|_| self.belongs_to(base_url))
            .map(str::to_string)
    }
}

fn is_same_server(left: &str, right: &str) -> bool {
    match (Url::parse(left.trim()), Url::parse(right.trim())) {
        (Ok(left), Ok(right)) => left.origin() == right.origin(),
        _ => false,
    }
}
