use std::path::PathBuf;

use sinus_client_sdk::{ClientAuth, ClientConfig, SinusClient};
use sinus_platform::{
    DesktopConfig, DesktopPluginsConfig, LocalServerConfig, ProfileConfig, RemoteAuth,
    paths::default_desktop_config_path,
};

use crate::error::{DesktopError, DesktopResult};

#[derive(Debug, Clone)]
pub enum ServerTarget {
    Managed(LocalServerConfig),
    Remote(SinusClient),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileSummary {
    pub name: String,
    pub mode: &'static str,
    pub url: String,
}

#[derive(Debug)]
pub struct ProfileStore {
    config: DesktopConfig,
    path: PathBuf,
    active: String,
    is_overridden: bool,
}

impl ProfileStore {
    pub fn load(path: Option<PathBuf>, requested: Option<String>) -> DesktopResult<Self> {
        let config = DesktopConfig::load(path.as_deref())?;
        let is_overridden = requested.is_some();
        Ok(Self {
            path: path.unwrap_or_else(default_desktop_config_path),
            active: requested.unwrap_or_else(|| config.active_profile.clone()),
            config,
            is_overridden,
        })
    }

    #[must_use]
    pub fn active(&self) -> &str {
        &self.active
    }

    #[must_use]
    pub const fn plugins(&self) -> &DesktopPluginsConfig {
        &self.config.plugins
    }

    #[must_use]
    pub fn summaries(&self) -> Vec<ProfileSummary> {
        self.config
            .profiles
            .iter()
            .map(|(name, profile)| ProfileSummary {
                name: name.clone(),
                mode: match profile {
                    ProfileConfig::LocalManaged(_) => "local",
                    ProfileConfig::Remote(_) => "remote",
                },
                url: profile.base_url(),
            })
            .collect()
    }

    pub fn resolve(&self, name: &str) -> DesktopResult<ServerTarget> {
        resolve_profile(&self.config, name, |name| std::env::var(name).ok())
    }

    pub fn activate(&mut self, name: String) -> DesktopResult<()> {
        self.active = name;
        if self.is_overridden {
            return Ok(());
        }
        let mut saved = if self.path.exists() {
            DesktopConfig::load(Some(&self.path))?
        } else {
            self.config.clone()
        };
        saved.active_profile.clone_from(&self.active);
        saved.save(&self.path)?;
        Ok(())
    }
}

pub fn resolve_profile(
    config: &DesktopConfig,
    name: &str,
    env: impl Fn(&str) -> Option<String>,
) -> DesktopResult<ServerTarget> {
    let Some(profile) = config.profiles.get(name) else {
        return Err(DesktopError::UnknownProfile {
            name: name.to_string(),
            available: Vec::from_iter(config.profiles.keys().map(String::as_str)).join(", "),
        });
    };
    Ok(match profile {
        ProfileConfig::LocalManaged(local) => ServerTarget::Managed(local.clone()),
        ProfileConfig::Remote(remote) => {
            let auth = client_auth(&remote.auth, env)?;
            ServerTarget::Remote(SinusClient::new(
                ClientConfig::new(&remote.base_url).with_auth(auth),
            )?)
        }
    })
}

pub fn client_auth(
    auth: &RemoteAuth,
    env: impl Fn(&str) -> Option<String>,
) -> DesktopResult<ClientAuth> {
    let required = |name: &str| {
        env(name)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| DesktopError::MissingAuthEnv(name.to_string()))
    };
    Ok(match auth {
        RemoteAuth::None => ClientAuth::None,
        RemoteAuth::Bearer { token } => ClientAuth::bearer(token),
        RemoteAuth::BearerEnv { env } => ClientAuth::bearer(required(env)?),
        RemoteAuth::HeaderEnv { name, env } => ClientAuth::header(name, required(env)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(name: &str) -> Option<String> {
        match name {
            "TOKEN" => Some("s3cret".into()),
            "BLANK" => Some(" ".into()),
            _ => None,
        }
    }

    #[test]
    fn remote_auth_resolves_secrets_or_names_the_missing_variable() {
        let bearer = |env: &str| RemoteAuth::BearerEnv { env: env.into() };
        let header = |env: &str| RemoteAuth::HeaderEnv {
            name: "x-api-key".into(),
            env: env.into(),
        };
        let literal = RemoteAuth::Bearer {
            token: "inline".into(),
        };
        let cases = [
            (RemoteAuth::None, Ok(ClientAuth::None)),
            (literal, Ok(ClientAuth::bearer("inline"))),
            (bearer("TOKEN"), Ok(ClientAuth::bearer("s3cret"))),
            (
                header("TOKEN"),
                Ok(ClientAuth::header("x-api-key", "s3cret")),
            ),
            (bearer("BLANK"), Err("BLANK")),
            (header("ABSENT"), Err("ABSENT")),
        ];

        for (auth, expected) in cases {
            match (client_auth(&auth, env), expected) {
                (Ok(resolved), Ok(expected)) => assert_eq!(resolved, expected, "{auth:?}"),
                (Err(DesktopError::MissingAuthEnv(name)), Err(expected)) => {
                    assert_eq!(name, expected, "{auth:?}");
                }
                (resolved, expected) => panic!("{auth:?}: {resolved:?} is not {expected:?}"),
            }
        }
    }

    #[test]
    fn profile_must_exist_and_have_its_secrets() {
        let config = DesktopConfig::from_toml_str(
            r#"
            [profiles.local]
            mode = "local_managed"

            [profiles.vps]
            mode = "remote"
            base_url = "https://vault.example.com"
            auth = { type = "bearer_env", env = "ABSENT" }
            "#,
        )
        .unwrap();

        assert!(matches!(
            resolve_profile(&config, "local", env),
            Ok(ServerTarget::Managed(_))
        ));
        assert!(matches!(
            resolve_profile(&config, "vps", env),
            Err(DesktopError::MissingAuthEnv(_))
        ));
        let unknown = resolve_profile(&config, "nope", env).unwrap_err();
        assert!(unknown.to_string().contains("local, vps"), "{unknown}");
    }
}
