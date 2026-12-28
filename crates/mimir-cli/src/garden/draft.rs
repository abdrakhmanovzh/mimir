use mimir_platform::{GardenerSettings, MAX_GARDENER_ITEMS};

use super::{GardenerPreset, matching_gardener_preset};
use crate::ai::draft::{KeyDraft, KeyKind, filled};
use crate::plugin_settings::{KeyChange, SavedGardener, SettingsChange};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct GardenerDraft {
    pub enabled: bool,
    pub llm_plugin: String,
    pub base_url: String,
    pub model: String,
    pub max_items: String,
    pub key: KeyKind,
    pub api_key: String,
    pub api_key_env: String,
}

impl From<&SavedGardener> for GardenerDraft {
    fn from(saved: &SavedGardener) -> Self {
        let settings = &saved.settings;
        Self {
            enabled: settings.enabled,
            llm_plugin: settings.llm_plugin.clone().unwrap_or_default(),
            base_url: settings.base_url.clone(),
            model: settings.model.clone(),
            max_items: settings.max_items.to_string(),
            key: KeyKind::of(saved.into()),
            api_key: String::new(),
            api_key_env: settings.api_key_env.clone().unwrap_or_default(),
        }
    }
}

impl GardenerDraft {
    pub fn choose_provider(&mut self, provider: Option<GardenerPreset>, saved: &SavedGardener) {
        self.api_key.clear();
        if matching_gardener_preset(&saved.settings.base_url) == provider {
            let original = Self::from(saved);
            self.base_url = original.base_url;
            self.model = original.model;
            self.key = original.key;
        } else if let Some(preset) = provider {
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
        saved: &SavedGardener,
    ) -> Result<SettingsChange<GardenerSettings>, String> {
        if let Some(llm_plugin) = filled(&self.llm_plugin) {
            return Ok(SettingsChange {
                settings: GardenerSettings {
                    enabled: self.enabled,
                    llm_plugin: Some(llm_plugin),
                    base_url: saved.settings.base_url.clone(),
                    model: saved.settings.model.clone(),
                    api_key: None,
                    api_key_env: None,
                    max_items: self.max_items()?,
                },
                key: KeyChange::Keep,
            });
        }
        let base_url = filled(&self.base_url).ok_or("Enter the base URL")?;
        let model = filled(&self.model).ok_or("Enter the model name")?;
        let max_items = self.max_items()?;
        let key = KeyDraft {
            kind: self.key,
            api_key: &self.api_key,
            api_key_env: &self.api_key_env,
        }
        .resolve(saved.into(), &base_url, self.enabled)?;
        Ok(SettingsChange {
            settings: GardenerSettings {
                enabled: self.enabled,
                llm_plugin: None,
                base_url,
                model,
                api_key: None,
                api_key_env: None,
                max_items,
            },
            key,
        })
    }

    fn max_items(&self) -> Result<u32, String> {
        self.max_items
            .trim()
            .parse()
            .ok()
            .filter(|count| (1..=MAX_GARDENER_ITEMS).contains(count))
            .ok_or_else(|| format!("Enter how many items to read, from 1 to {MAX_GARDENER_ITEMS}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::garden::GARDENER_PRESETS;
    use crate::plugin_settings::Saved;

    type Edit<'a> = &'a dyn Fn(&mut GardenerDraft);

    fn saved() -> SavedGardener {
        Saved {
            settings: GardenerSettings {
                enabled: true,
                llm_plugin: None,
                base_url: "https://api.openai.com/v1".into(),
                model: "gpt-4.1".into(),
                api_key: None,
                api_key_env: None,
                max_items: 25,
            },
            has_saved_api_key: true,
        }
    }

    #[test]
    fn edited_fields_become_a_change_and_a_blank_key_stays_with_its_server() {
        let saved = saved();
        let cases: [(Edit<'_>, Result<SettingsChange<GardenerSettings>, &str>); 10] = [
            (
                &|_| {},
                Ok(SettingsChange {
                    settings: saved.settings.clone(),
                    key: KeyChange::Keep,
                }),
            ),
            (
                &|draft| {
                    draft.max_items = " 100 ".into();
                    draft.key = KeyKind::Env;
                    draft.api_key_env = " GARDEN_KEY ".into();
                },
                Ok(SettingsChange {
                    settings: GardenerSettings {
                        max_items: 100,
                        ..saved.settings.clone()
                    },
                    key: KeyChange::Env("GARDEN_KEY".into()),
                }),
            ),
            (
                &|draft| {
                    draft.llm_plugin = " llm-openai ".into();
                    draft.base_url = "https://openrouter.ai/api/v1".into();
                    draft.model.clear();
                    draft.key = KeyKind::Env;
                },
                Ok(SettingsChange {
                    settings: GardenerSettings {
                        llm_plugin: Some("llm-openai".into()),
                        ..saved.settings.clone()
                    },
                    key: KeyChange::Keep,
                }),
            ),
            (
                &|draft| {
                    draft.llm_plugin = "llm-openai".into();
                    draft.max_items = "0".into();
                },
                Err("from 1 to 100"),
            ),
            (
                &|draft| draft.base_url = "https://openrouter.ai/api/v1".into(),
                Err("API key for this server"),
            ),
            (&|draft| draft.base_url = " ".into(), Err("base URL")),
            (&|draft| draft.model.clear(), Err("model")),
            (&|draft| draft.max_items = "0".into(), Err("from 1 to 100")),
            (
                &|draft| draft.max_items = "101".into(),
                Err("from 1 to 100"),
            ),
            (
                &|draft| draft.max_items = "many".into(),
                Err("from 1 to 100"),
            ),
        ];
        for (edit, expected) in cases {
            let mut draft = GardenerDraft::from(&saved);
            assert_eq!(draft.api_key, "");
            edit(&mut draft);
            match (draft.into_change(&saved), expected) {
                (Ok(change), Ok(expected)) => assert_eq!(change, expected),
                (Err(message), Err(expected)) => assert!(message.contains(expected), "{message}"),
                (actual, expected) => panic!("{actual:?} is not {expected:?}"),
            }
        }
    }

    #[test]
    fn choosing_a_provider_fills_in_its_endpoint_and_restores_the_saved_one() {
        let saved = saved();
        let mut draft = GardenerDraft::from(&saved);
        for preset in GARDENER_PRESETS {
            draft.api_key = "sk-other-server".into();
            draft.choose_provider(Some(preset), &saved);
            let expected_model = if preset.base_url == saved.settings.base_url {
                saved.settings.model.as_str()
            } else {
                preset.model
            };
            assert_eq!(
                (
                    matching_gardener_preset(&draft.base_url),
                    draft.model.as_str(),
                    draft.key == KeyKind::None,
                    draft.api_key.as_str(),
                ),
                (Some(preset), expected_model, !preset.needs_key, "")
            );
        }

        draft.choose_provider(None, &saved);
        assert_eq!((draft.base_url.as_str(), draft.model.as_str()), ("", ""));
    }
}
