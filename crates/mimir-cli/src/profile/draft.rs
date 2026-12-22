use std::path::PathBuf;

use mimir_platform::{LocalServerConfig, ProfileConfig, RemoteAuth, RemoteProfileConfig};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProfileKind {
    #[default]
    Remote,
    Local,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AuthKind {
    #[default]
    None,
    Token,
    TokenEnv,
    HeaderEnv,
}

#[derive(Clone, Default)]
pub struct ProfileDraft {
    pub kind: ProfileKind,
    pub url: String,
    pub auth: AuthKind,
    pub token: String,
    pub token_env: String,
    pub header_name: String,
    pub header_env: String,
    pub bind: String,
    pub data_dir: String,
}

impl From<&ProfileConfig> for ProfileDraft {
    fn from(profile: &ProfileConfig) -> Self {
        match profile {
            ProfileConfig::LocalManaged(local) => Self {
                kind: ProfileKind::Local,
                bind: local.bind.to_string(),
                data_dir: local
                    .data_dir
                    .as_ref()
                    .map_or_default(|dir| dir.display().to_string()),
                ..Self::default()
            },
            ProfileConfig::Remote(RemoteProfileConfig { base_url, auth }) => {
                let draft = Self {
                    url: base_url.clone(),
                    ..Self::default()
                };
                match auth {
                    RemoteAuth::None => draft,
                    RemoteAuth::Bearer { .. } => Self {
                        auth: AuthKind::Token,
                        ..draft
                    },
                    RemoteAuth::BearerEnv { env } => Self {
                        auth: AuthKind::TokenEnv,
                        token_env: env.clone(),
                        ..draft
                    },
                    RemoteAuth::HeaderEnv { name, env } => Self {
                        auth: AuthKind::HeaderEnv,
                        header_name: name.clone(),
                        header_env: env.clone(),
                        ..draft
                    },
                }
            }
        }
    }
}

impl ProfileDraft {
    pub fn into_profile(self, existing: Option<&ProfileConfig>) -> Result<ProfileConfig, String> {
        match self.kind {
            ProfileKind::Remote => {
                let saved_token = match existing {
                    Some(ProfileConfig::Remote(RemoteProfileConfig {
                        auth: RemoteAuth::Bearer { token },
                        ..
                    })) => token.as_str(),
                    _ => "",
                };
                let auth = match self.auth {
                    AuthKind::None => RemoteAuth::None,
                    AuthKind::Token => RemoteAuth::Bearer {
                        token: required(&self.token)
                            .or_else(|| required(saved_token))
                            .ok_or("Enter the access token")?,
                    },
                    AuthKind::TokenEnv => RemoteAuth::BearerEnv {
                        env: required(&self.token_env)
                            .ok_or("Enter the environment variable that holds the token")?,
                    },
                    AuthKind::HeaderEnv => RemoteAuth::HeaderEnv {
                        name: required(&self.header_name).ok_or("Enter the header name")?,
                        env: required(&self.header_env)
                            .ok_or("Enter the environment variable that holds the header value")?,
                    },
                };
                Ok(ProfileConfig::Remote(RemoteProfileConfig {
                    base_url: required(&self.url).ok_or("Enter the server URL")?,
                    auth,
                }))
            }
            ProfileKind::Local => {
                let local = match existing {
                    Some(ProfileConfig::LocalManaged(local)) => local.clone(),
                    _ => LocalServerConfig::default(),
                };
                let bind = match self.bind.trim() {
                    "" => LocalServerConfig::default().bind,
                    bind => bind.parse().map_err(|_| {
                        format!("{bind:?} is not a bind address like 127.0.0.1:7420")
                    })?,
                };
                let data_dir = required(&self.data_dir).map(PathBuf::from);
                if data_dir
                    .as_ref()
                    .is_some_and(|dir| !dir.is_absolute() && !dir.starts_with("~"))
                {
                    return Err("The data directory must be an absolute path".to_string());
                }
                Ok(ProfileConfig::LocalManaged(LocalServerConfig {
                    bind,
                    data_dir,
                    ..local
                }))
            }
        }
    }
}

fn required(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(auth: RemoteAuth) -> ProfileConfig {
        ProfileConfig::Remote(RemoteProfileConfig {
            base_url: "https://vault.example.com".into(),
            auth,
        })
    }

    fn bearer(token: &str) -> ProfileConfig {
        remote(RemoteAuth::Bearer {
            token: token.into(),
        })
    }

    #[test]
    fn untouched_edits_keep_every_setting_the_form_does_not_show() {
        let root = std::env::temp_dir();
        let profiles = [
            remote(RemoteAuth::None),
            bearer("s3cret"),
            remote(RemoteAuth::BearerEnv {
                env: "TOKEN".into(),
            }),
            remote(RemoteAuth::HeaderEnv {
                name: "x-api-key".into(),
                env: "KEY".into(),
            }),
            ProfileConfig::LocalManaged(LocalServerConfig {
                data_dir: Some(root.join("vault")),
                config_path: Some(root.join("mimir.toml")),
                server_bin: Some(root.join("mimir-server")),
                startup_timeout_ms: 1234,
                ..LocalServerConfig::default()
            }),
        ];
        for profile in profiles {
            let draft = ProfileDraft::from(&profile);
            assert!(!draft.token.contains("s3cret"));
            assert_eq!(draft.into_profile(Some(&profile)), Ok(profile));
        }
    }

    #[test]
    fn typed_values_replace_saved_ones_and_gaps_are_named() {
        let draft = |change: fn(&mut ProfileDraft)| {
            let mut draft = ProfileDraft {
                url: " https://vault.example.com ".into(),
                ..ProfileDraft::default()
            };
            change(&mut draft);
            draft
        };
        let saved = bearer("old");
        let cases: [(ProfileDraft, Option<&ProfileConfig>, Result<_, &str>); 7] = [
            (draft(|_| {}), Some(&saved), Ok(remote(RemoteAuth::None))),
            (
                draft(|d| {
                    d.auth = AuthKind::Token;
                    d.token = " new ".into();
                }),
                Some(&saved),
                Ok(bearer("new")),
            ),
            (draft(|d| d.url.clear()), None, Err("server URL")),
            (draft(|d| d.auth = AuthKind::Token), None, Err("token")),
            (
                draft(|d| d.auth = AuthKind::HeaderEnv),
                None,
                Err("header name"),
            ),
            (
                draft(|d| {
                    d.kind = ProfileKind::Local;
                    d.bind = "localhost".into();
                }),
                None,
                Err("bind address"),
            ),
            (
                draft(|d| {
                    d.kind = ProfileKind::Local;
                    d.data_dir = "vault".into();
                }),
                None,
                Err("absolute path"),
            ),
        ];

        for (draft, existing, expected) in cases {
            match (draft.into_profile(existing), expected) {
                (Ok(profile), Ok(expected)) => assert_eq!(profile, expected),
                (Err(message), Err(expected)) => assert!(message.contains(expected), "{message}"),
                (actual, expected) => panic!("{actual:?} is not {expected:?}"),
            }
        }
    }
}
