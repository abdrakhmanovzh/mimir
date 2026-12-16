use mimir_platform::AiClassifierSettings;

use super::is_same_server;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KeyKind {
    #[default]
    None,
    Saved,
    Env,
}

#[derive(Clone, Default)]
pub struct AiDraft {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub key: KeyKind,
    pub api_key: String,
    pub api_key_env: String,
}

impl From<&AiClassifierSettings> for AiDraft {
    fn from(settings: &AiClassifierSettings) -> Self {
        Self {
            enabled: settings.enabled,
            base_url: settings.base_url.clone(),
            model: settings.model.clone(),
            key: match (&settings.api_key_env, &settings.api_key) {
                (Some(_), _) => KeyKind::Env,
                (None, Some(_)) => KeyKind::Saved,
                (None, None) => KeyKind::None,
            },
            api_key: String::new(),
            api_key_env: settings.api_key_env.clone().unwrap_or_default(),
        }
    }
}

impl AiDraft {
    pub fn into_settings(
        self,
        saved: &AiClassifierSettings,
    ) -> Result<AiClassifierSettings, String> {
        let base_url = filled(&self.base_url).ok_or("Enter the base URL")?;
        let model = filled(&self.model).ok_or("Enter the model name")?;
        let saved_key = reusable_key(saved, &base_url);
        let (api_key, api_key_env) = match self.key {
            KeyKind::None => (None, None),
            KeyKind::Saved => (filled(&self.api_key).or(saved_key), None),
            KeyKind::Env => (None, filled(&self.api_key_env)),
        };
        if self.enabled && self.key != KeyKind::None && api_key.is_none() && api_key_env.is_none() {
            return Err(match self.key {
                KeyKind::Env => "Enter the environment variable that holds the API key",
                KeyKind::Saved | KeyKind::None => "Enter the API key for this server",
            }
            .to_string());
        }
        Ok(AiClassifierSettings {
            enabled: self.enabled,
            base_url,
            model,
            api_key,
            api_key_env,
        })
    }
}

#[must_use]
pub fn reusable_key(saved: &AiClassifierSettings, base_url: &str) -> Option<String> {
    saved
        .api_key
        .clone()
        .filter(|_| is_same_server(base_url, &saved.base_url))
}

fn filled(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    type Edit<'a> = &'a dyn Fn(&mut AiDraft);

    #[test]
    fn blank_key_keeps_the_saved_one_only_for_the_same_server() {
        let saved = AiClassifierSettings {
            enabled: true,
            base_url: "https://api.openai.com/v1".into(),
            model: "gpt-4.1-mini".into(),
            api_key: Some("sk-old".into()),
            api_key_env: None,
        };
        let with_key = |api_key: Option<&str>, api_key_env: Option<&str>| AiClassifierSettings {
            api_key: api_key.map(str::to_string),
            api_key_env: api_key_env.map(str::to_string),
            ..saved.clone()
        };
        let moved = |draft: &mut AiDraft| draft.base_url = "https://openrouter.ai/api/v1".into();
        let cases: [(Edit<'_>, Result<AiClassifierSettings, &str>); 8] = [
            (&|_| {}, Ok(saved.clone())),
            (
                &|draft| draft.api_key = " sk-new ".into(),
                Ok(with_key(Some("sk-new"), None)),
            ),
            (&|draft| draft.key = KeyKind::None, Ok(with_key(None, None))),
            (
                &|draft| {
                    draft.key = KeyKind::Env;
                    draft.api_key_env = "LLM_KEY".into();
                },
                Ok(with_key(None, Some("LLM_KEY"))),
            ),
            (&moved, Err("API key for this server")),
            (
                &|draft| draft.key = KeyKind::Env,
                Err("environment variable"),
            ),
            (&|draft| draft.base_url = " ".into(), Err("base URL")),
            (&|draft| draft.model.clear(), Err("model")),
        ];
        for (edit, expected) in cases {
            let mut draft = AiDraft::from(&saved);
            assert_eq!(draft.api_key, "");
            edit(&mut draft);
            match (draft.into_settings(&saved), expected) {
                (Ok(settings), Ok(expected)) => assert_eq!(settings, expected),
                (Err(message), Err(expected)) => assert!(message.contains(expected), "{message}"),
                (actual, expected) => panic!("{actual:?} is not {expected:?}"),
            }
        }

        let mut disabled = AiDraft::from(&saved);
        moved(&mut disabled);
        disabled.enabled = false;
        let disabled = disabled.into_settings(&saved).unwrap();
        assert_eq!((disabled.enabled, disabled.api_key), (false, None));
    }
}
