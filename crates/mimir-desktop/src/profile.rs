use std::collections::BTreeMap;
use std::error::Error;
use std::path::PathBuf;
use std::time::Duration;

use mimir_client_sdk::{ClientAuth, ClientConfig, ClientError, MimirClient};
use mimir_platform::{
    DesktopConfig, DesktopPluginsConfig, LocalServerConfig, ProfileConfig, RemoteAuth,
    RemoteProfileConfig, default_server_config_path, paths::default_desktop_config_path,
    profile::DEFAULT_PROFILE,
};
use url::Url;

use crate::error::{DesktopError, DesktopResult};
use crate::presentation::{single_line, truncate_chars};

pub mod commands;
pub mod draft;

const TEST_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const TEST_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const HIDDEN_PASSWORD: &str = "***";
const MAX_REASON_CHARS: usize = 200;
const HTTP_UNAUTHORIZED: u16 = 401;
const HTTP_FORBIDDEN: u16 = 403;

pub type Profiles = BTreeMap<String, ProfileConfig>;

#[derive(Debug, Clone)]
pub enum ServerTarget {
    Managed(LocalServerConfig),
    Remote(MimirClient),
}

impl ServerTarget {
    pub fn new(
        profile: &ProfileConfig,
        env: impl Fn(&str) -> Option<String>,
    ) -> DesktopResult<Self> {
        Ok(match profile {
            ProfileConfig::LocalManaged(local) => Self::Managed(local.clone()),
            ProfileConfig::Remote(remote) => {
                Self::Remote(MimirClient::new(client_config(remote, env)?)?)
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileSummary {
    pub name: String,
    pub mode: &'static str,
    pub url: String,
    pub auth: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionCheck {
    pub base_url: String,
    pub server_version: String,
    pub auth_plugin: String,
    pub actor_id: String,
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

    pub fn load_or_default(path: Option<PathBuf>) -> DesktopResult<Self> {
        match path {
            Some(path) if !path.exists() => {
                let config = DesktopConfig::default();
                Ok(Self {
                    path,
                    active: config.active_profile.clone(),
                    config,
                    is_overridden: false,
                })
            }
            path => Self::load(path, None),
        }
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
    pub const fn profiles(&self) -> &Profiles {
        &self.config.profiles
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&ProfileConfig> {
        self.config.profiles.get(name)
    }

    pub fn require(&self, name: &str) -> DesktopResult<&ProfileConfig> {
        require(&self.config, name)
    }

    pub fn resolve(&self, name: &str) -> DesktopResult<ServerTarget> {
        resolve_profile(&self.config, name, env_var)
    }

    pub fn activate(&mut self, name: String) -> DesktopResult<()> {
        self.active.clone_from(&name);
        if self.is_overridden {
            return Ok(());
        }
        let mut next = self.latest()?;
        next.active_profile.clone_from(&name);
        self.commit(&next, Some(name))
    }

    pub fn upsert(
        &mut self,
        name: String,
        profile: ProfileConfig,
        activate: bool,
    ) -> DesktopResult<()> {
        let next = self.latest()?;
        self.store(next, name, profile, activate, false)
    }

    pub fn add(
        &mut self,
        name: String,
        profile: ProfileConfig,
        activate: bool,
    ) -> DesktopResult<()> {
        let next = self.latest()?;
        if next.profiles.contains_key(&name) {
            return Err(DesktopError::DuplicateProfile(name));
        }
        self.store(next, name, profile, activate, false)
    }

    pub fn replace(
        &mut self,
        original: &str,
        name: String,
        profile: ProfileConfig,
        activate: bool,
    ) -> DesktopResult<()> {
        let mut next = self.latest()?;
        require(&next, original)?;
        if original == name {
            return self.store(next, name, profile, activate, false);
        }
        if next.profiles.contains_key(&name) {
            return Err(DesktopError::DuplicateProfile(name));
        }
        next.profiles.remove(original);
        if next.active_profile == original {
            next.active_profile.clone_from(&name);
        }
        let is_running = self.active == original;
        self.store(next, name, profile, activate, is_running)
    }

    pub fn remove(&mut self, name: &str) -> DesktopResult<String> {
        let mut next = self.latest()?;
        require(&next, name)?;
        next.profiles.remove(name);
        let Some(first) = next.profiles.keys().next() else {
            return Err(DesktopError::LastProfile(name.to_string()));
        };
        if next.active_profile == name {
            next.active_profile.clone_from(first);
        }
        self.commit(&next, None)?;
        Ok(self.active.clone())
    }

    pub fn reload(&mut self) -> DesktopResult<bool> {
        let previous = self.running_profile();
        let latest = self.latest()?;
        self.adopt(latest);
        Ok(self.running_profile() != previous)
    }

    #[must_use]
    pub fn running_profile(&self) -> (String, Option<ProfileConfig>) {
        (self.active.clone(), self.get(&self.active).cloned())
    }

    #[must_use]
    pub fn active_server_config(&self) -> Option<PathBuf> {
        match self.get(&self.active) {
            Some(ProfileConfig::LocalManaged(local)) => Some(local.server_config_path()),
            Some(ProfileConfig::Remote(_)) | None => None,
        }
    }

    fn latest(&self) -> DesktopResult<DesktopConfig> {
        if self.path.exists() {
            Ok(DesktopConfig::load(Some(&self.path))?)
        } else {
            Ok(self.config.clone())
        }
    }

    fn store(
        &mut self,
        mut next: DesktopConfig,
        name: String,
        profile: ProfileConfig,
        activate: bool,
        is_running: bool,
    ) -> DesktopResult<()> {
        if name.is_empty() || name.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(DesktopError::InvalidProfileName(name));
        }
        ServerTarget::new(&profile, |_| Some("placeholder".to_string()))?;
        next.profiles.insert(name.clone(), profile);
        if activate && !self.is_overridden {
            next.active_profile.clone_from(&name);
        }
        self.commit(&next, (activate || is_running).then_some(name))
    }

    fn commit(&mut self, next: &DesktopConfig, running: Option<String>) -> DesktopResult<()> {
        next.save(&self.path)?;
        let saved = DesktopConfig::load(Some(&self.path))?;
        if let Some(running) = running {
            self.active = running;
        }
        self.adopt(saved);
        Ok(())
    }

    fn adopt(&mut self, config: DesktopConfig) {
        self.is_overridden &= config.profiles.contains_key(&self.active);
        if !self.is_overridden {
            self.active.clone_from(&config.active_profile);
        }
        self.config = config;
    }
}

#[must_use]
pub fn local_server_config(profiles: &Profiles, active: &str) -> PathBuf {
    [active, DEFAULT_PROFILE]
        .into_iter()
        .filter_map(|name| profiles.get(name))
        .chain(profiles.values())
        .find_map(|profile| match profile {
            ProfileConfig::LocalManaged(local) => Some(local.server_config_path()),
            ProfileConfig::Remote(_) => None,
        })
        .unwrap_or_else(default_server_config_path)
}

#[must_use]
pub fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

#[must_use]
pub fn summarize(profiles: &Profiles) -> Vec<ProfileSummary> {
    profiles
        .iter()
        .map(|(name, profile)| {
            let (mode, auth) = match profile {
                ProfileConfig::LocalManaged(_) => ("local", "no auth".to_string()),
                ProfileConfig::Remote(remote) => ("remote", auth_summary(&remote.auth)),
            };
            ProfileSummary {
                name: name.clone(),
                mode,
                url: display_url(profile),
                auth,
            }
        })
        .collect()
}

fn auth_summary(auth: &RemoteAuth) -> String {
    match auth {
        RemoteAuth::None => "no auth".to_string(),
        RemoteAuth::Bearer { .. } => "saved token".to_string(),
        RemoteAuth::BearerEnv { env } => format!("token from ${env}"),
        RemoteAuth::HeaderEnv { name, env } => format!("{name} from ${env}"),
    }
}

fn display_url(profile: &ProfileConfig) -> String {
    hide_password(&profile.base_url())
}

#[must_use]
pub fn hide_password(base_url: &str) -> String {
    match Url::parse(base_url) {
        Ok(mut url) if url.password().is_some() => {
            if url.set_password(Some(HIDDEN_PASSWORD)).is_err() {
                return String::new();
            }
            url.to_string()
        }
        _ => base_url.to_string(),
    }
}

fn require<'a>(config: &'a DesktopConfig, name: &str) -> DesktopResult<&'a ProfileConfig> {
    config
        .profiles
        .get(name)
        .ok_or_else(|| DesktopError::UnknownProfile {
            name: name.to_string(),
            available: Vec::from_iter(config.profiles.keys().map(String::as_str)).join(", "),
        })
}

pub fn resolve_profile(
    config: &DesktopConfig,
    name: &str,
    env: impl Fn(&str) -> Option<String>,
) -> DesktopResult<ServerTarget> {
    ServerTarget::new(require(config, name)?, env)
}

pub async fn test_connection(
    profile: &ProfileConfig,
    env: impl Fn(&str) -> Option<String>,
) -> DesktopResult<ConnectionCheck> {
    let config = match profile {
        ProfileConfig::LocalManaged(local) => ClientConfig::new(local.base_url()),
        ProfileConfig::Remote(remote) => client_config(remote, env)?,
    };
    let client = MimirClient::new(
        config
            .with_connect_timeout(TEST_CONNECT_TIMEOUT)
            .with_request_timeout(TEST_REQUEST_TIMEOUT),
    )?;
    let failure = |err: ClientError| connection_failure(profile, &err);
    let health = client.health().await.map_err(failure)?;
    let actor = client.me().await.map_err(failure)?;
    Ok(ConnectionCheck {
        base_url: display_url(profile),
        server_version: health.version,
        auth_plugin: health.auth_plugin,
        actor_id: actor.id,
    })
}

fn connection_failure(profile: &ProfileConfig, err: &ClientError) -> DesktopError {
    let url = display_url(profile);
    let reason = |text: &str| {
        let mut reason = single_line(text);
        truncate_chars(&mut reason, MAX_REASON_CHARS);
        reason
    };
    match (err, err.status_code()) {
        (_, Some(HTTP_UNAUTHORIZED | HTTP_FORBIDDEN)) => DesktopError::Unauthorized {
            url,
            reason: reason(&err.to_string()),
        },
        (ClientError::Http(_), None) => {
            let hint = match profile {
                ProfileConfig::LocalManaged(_) => {
                    " (a local server only runs while its profile is active)"
                }
                ProfileConfig::Remote(_) => "",
            };
            DesktopError::Unreachable {
                url,
                reason: format!("{}{hint}", reason(&root_cause(err))),
            }
        }
        _ => DesktopError::UnexpectedAnswer {
            url,
            reason: reason(&err.to_string()),
        },
    }
}

fn root_cause(err: &ClientError) -> String {
    let mut cause: &dyn Error = err;
    while let Some(source) = cause.source() {
        cause = source;
    }
    cause.to_string()
}

fn client_config(
    remote: &RemoteProfileConfig,
    env: impl Fn(&str) -> Option<String>,
) -> DesktopResult<ClientConfig> {
    let auth = client_auth(&remote.auth, env)?;
    Ok(ClientConfig::new(&remote.base_url).with_auth(auth))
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
