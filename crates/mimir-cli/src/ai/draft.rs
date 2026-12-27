use mimir_platform::{AiClassifierSettings, normalize_labels};

use super::{AiPreset, SavedKey, matching_preset};
use crate::capture::format_tags;
use crate::plugin_settings::{KeyChange, SavedClassifier, SettingsChange};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KeyKind {
    #[default]
    None,
    Saved,
    Env,
}

impl KeyKind {
    #[must_use]
    pub const fn of(saved: SavedKey<'_>) -> Self {
        match (saved.has_api_key, saved.api_key_env) {
            (true, _) => Self::Saved,
            (false, Some(_)) => Self::Env,
            (false, None) => Self::None,
        }
    }

    #[must_use]
    pub const fn for_preset(self, needs_key: bool) -> Self {
        match (needs_key, self) {
            (false, _) => Self::None,
            (true, Self::None) => Self::Saved,
            (true, key) => key,
        }
    }
}

pub struct KeyDraft<'a> {
    pub kind: KeyKind,
    pub api_key: &'a str,
    pub api_key_env: &'a str,
}

impl KeyDraft<'_> {
    pub fn resolve(
        self,
        saved: SavedKey<'_>,
        base_url: &str,
        is_required: bool,
    ) -> Result<KeyChange, String> {
        let (change, missing) = match self.kind {
            KeyKind::None => return Ok(KeyChange::Clear),
            KeyKind::Saved => match filled(self.api_key) {
                Some(key) => return Ok(KeyChange::Set(key)),
                None if saved.keeps_key_for(base_url) => return Ok(KeyChange::Keep),
                None => (KeyChange::Clear, "Enter the API key for this server"),
            },
            KeyKind::Env => match filled(self.api_key_env) {
                Some(env) => return Ok(KeyChange::Env(env)),
                None => (
                    KeyChange::Clear,
                    "Enter the environment variable that holds the API key",
                ),
            },
        };
        if is_required {
            return Err(missing.to_string());
        }
        Ok(change)
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct AiDraft {
    pub enabled: bool,
    pub protocol: String,
    pub base_url: String,
    pub model: String,
    pub key: KeyKind,
    pub api_key: String,
    pub api_key_env: String,
    pub tags: String,
    pub tag_threshold: String,
}

impl From<&SavedClassifier> for AiDraft {
    fn from(saved: &SavedClassifier) -> Self {
        let settings = &saved.settings;
        Self {
            enabled: settings.enabled,
            protocol: settings.protocol.clone(),
            base_url: settings.base_url.clone(),
            model: settings.model.clone(),
            key: KeyKind::of(saved.into()),
            api_key: String::new(),
            api_key_env: settings.api_key_env.clone().unwrap_or_default(),
            tags: format_tags(&settings.tags),
            tag_threshold: settings.tag_threshold.to_string(),
        }
    }
}

impl AiDraft {
    pub fn choose_provider(&mut self, provider: Option<AiPreset>, saved: &SavedClassifier) {
        self.api_key.clear();
        let settings = &saved.settings;
        if matching_preset(&settings.base_url, &settings.protocol) == provider {
            let original = Self::from(saved);
            self.protocol = original.protocol;
            self.base_url = original.base_url;
            self.model = original.model;
            self.key = original.key;
        } else if let Some(preset) = provider {
            self.protocol = preset.protocol.to_string();
            self.base_url = preset.base_url.to_string();
            self.model = preset.model.to_string();
            self.key = self.key.for_preset(preset.needs_key);
        } else {
            self.base_url.clear();
            self.model.clear();
        }
    }

    pub fn into_change(
        self,
        saved: &SavedClassifier,
    ) -> Result<SettingsChange<AiClassifierSettings>, String> {
        let protocol = filled(&self.protocol).ok_or("Enter the protocol")?;
        let base_url = filled(&self.base_url).ok_or("Enter the base URL")?;
        let model = filled(&self.model).ok_or("Enter the model name")?;
        let tag_threshold = self
            .tag_threshold
            .trim()
            .parse()
            .map_err(|_| "Enter a tag threshold from 0 to 1, e.g. 0.8")?;
        let key = KeyDraft {
            kind: self.key,
            api_key: &self.api_key,
            api_key_env: &self.api_key_env,
        }
        .resolve(saved.into(), &base_url, self.enabled)?;
        Ok(SettingsChange {
            settings: AiClassifierSettings {
                enabled: self.enabled,
                protocol,
                base_url,
                model,
                api_key: None,
                api_key_env: None,
                tags: normalize_labels(self.tags.split(',')),
                tag_threshold,
                tag_descriptions: saved.settings.tag_descriptions.clone(),
            },
            key,
        })
    }
}

pub(crate) fn filled(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use mimir_platform::TagDescription;

    use super::*;
    use crate::ai::PRESETS;
    use crate::plugin_settings::Saved;

    type Edit<'a> = &'a dyn Fn(&mut AiDraft);

    #[test]
    fn edited_fields_become_a_change_and_a_blank_key_stays_with_its_server() {
        let settings = AiClassifierSettings {
            enabled: true,
            protocol: "openai".into(),
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-6-luna".into(),
            api_key: None,
            api_key_env: None,
            tags: vec!["rust".into(), "ai".into()],
            tag_threshold: 0.875,
            tag_descriptions: [(
                "rust".to_string(),
                TagDescription {
                    true_description: "The content is about Rust".into(),
                    false_description: "Rust is only mentioned".into(),
                },
            )]
            .into(),
        };
        let saved = Saved {
            settings: settings.clone(),
            has_saved_api_key: true,
        };
        let change = |key: KeyChange| SettingsChange {
            settings: settings.clone(),
            key,
        };
        let moved = |draft: &mut AiDraft| draft.base_url = "https://api.typesafe.ai/v1".into();
        let cases: [(Edit<'_>, Result<SettingsChange<AiClassifierSettings>, &str>); 12] = [
            (&|_| {}, Ok(change(KeyChange::Keep))),
            (
                &|draft| draft.api_key = " sk-new ".into(),
                Ok(change(KeyChange::Set("sk-new".into()))),
            ),
            (
                &|draft| draft.key = KeyKind::None,
                Ok(change(KeyChange::Clear)),
            ),
            (
                &|draft| {
                    draft.key = KeyKind::Env;
                    draft.api_key_env = "AI_KEY".into();
                },
                Ok(change(KeyChange::Env("AI_KEY".into()))),
            ),
            (&moved, Err("API key for this server")),
            (
                &|draft| draft.key = KeyKind::Env,
                Err("environment variable"),
            ),
            (&|draft| draft.base_url = " ".into(), Err("base URL")),
            (&|draft| draft.model.clear(), Err("model")),
            (&|draft| draft.protocol = " ".into(), Err("protocol")),
            (
                &|draft| {
                    draft.tags = "GPUI, gpui,ai,".into();
                    draft.tag_threshold = " 1 ".into();
                },
                Ok(SettingsChange {
                    settings: AiClassifierSettings {
                        tags: vec!["gpui".into(), "ai".into()],
                        tag_threshold: 1.0,
                        ..settings.clone()
                    },
                    key: KeyChange::Keep,
                }),
            ),
            (
                &|draft| draft.tags = " , ".into(),
                Ok(SettingsChange {
                    settings: AiClassifierSettings {
                        tags: Vec::new(),
                        ..settings.clone()
                    },
                    key: KeyChange::Keep,
                }),
            ),
            (
                &|draft| draft.tag_threshold = "high".into(),
                Err("tag threshold"),
            ),
        ];
        for (edit, expected) in cases {
            let mut draft = AiDraft::from(&saved);
            assert_eq!(draft.api_key, "");
            edit(&mut draft);
            match (draft.into_change(&saved), expected) {
                (Ok(change), Ok(expected)) => assert_eq!(change, expected),
                (Err(message), Err(expected)) => assert!(message.contains(expected), "{message}"),
                (actual, expected) => panic!("{actual:?} is not {expected:?}"),
            }
        }

        let mut disabled = AiDraft::from(&saved);
        moved(&mut disabled);
        disabled.enabled = false;
        let disabled = disabled.into_change(&saved).unwrap();
        assert_eq!(
            (disabled.settings.enabled, disabled.key),
            (false, KeyChange::Clear)
        );
    }

    #[test]
    fn choosing_a_provider_fills_in_its_protocol_and_restores_the_saved_one() {
        let saved = Saved {
            settings: AiClassifierSettings {
                enabled: true,
                protocol: "in-house-v2".into(),
                base_url: "https://decisions.example.com".into(),
                model: "in-house".into(),
                api_key: None,
                api_key_env: Some("AI_KEY".into()),
                ..AiClassifierSettings::default()
            },
            has_saved_api_key: false,
        };
        let mut draft = AiDraft::from(&saved);
        for preset in PRESETS {
            draft.api_key = "sk-other-server".into();
            draft.choose_provider(Some(preset), &saved);
            assert_eq!(
                (
                    matching_preset(&draft.base_url, &draft.protocol),
                    draft.model.as_str(),
                    draft.key == KeyKind::None,
                    draft.api_key.as_str(),
                ),
                (Some(preset), preset.model, !preset.needs_key, "")
            );
        }

        draft.protocol = "openai".into();
        assert_eq!(matching_preset(&draft.base_url, &draft.protocol), None);

        draft.choose_provider(None, &saved);
        assert_eq!(
            draft.into_change(&saved),
            Ok(SettingsChange {
                settings: AiClassifierSettings {
                    api_key_env: None,
                    ..saved.settings.clone()
                },
                key: KeyChange::Env("AI_KEY".into()),
            })
        );

        let jev = Saved {
            settings: AiClassifierSettings::default(),
            has_saved_api_key: false,
        };
        let mut custom = AiDraft::from(&jev);
        custom.choose_provider(None, &jev);
        assert_eq!((custom.base_url.as_str(), custom.model.as_str()), ("", ""));
        assert_eq!(matching_preset(&custom.base_url, &custom.protocol), None);
    }
}
