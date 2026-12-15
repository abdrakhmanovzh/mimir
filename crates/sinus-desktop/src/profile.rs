use sinus_client_sdk::{ClientAuth, ClientConfig, SinusClient};
use sinus_platform::{DesktopConfig, LocalServerConfig, ProfileConfig, RemoteAuth};

use crate::error::{DesktopError, DesktopResult};

#[derive(Debug, Clone)]
pub struct ActiveProfile {
    pub name: String,
    pub target: ServerTarget,
}

#[derive(Debug, Clone)]
pub enum ServerTarget {
    Managed(LocalServerConfig),
    Remote(SinusClient),
}

pub fn resolve_profile(
    mut config: DesktopConfig,
    requested: Option<&str>,
    env: impl Fn(&str) -> Option<String>,
) -> DesktopResult<ActiveProfile> {
    let name = requested.map_or_else(|| config.active_profile.clone(), str::to_string);
    let Some(profile) = config.profiles.remove(&name) else {
        return Err(DesktopError::UnknownProfile {
            name,
            available: Vec::from_iter(config.profiles.into_keys()).join(", "),
        });
    };

    let target = match profile {
        ProfileConfig::LocalManaged(local) => ServerTarget::Managed(local),
        ProfileConfig::Remote(remote) => {
            let auth = client_auth(&remote.auth, env)?;
            ServerTarget::Remote(SinusClient::new(
                ClientConfig::new(remote.base_url).with_auth(auth),
            )?)
        }
    };
    Ok(ActiveProfile { name, target })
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
    fn requested_profile_must_exist_and_overrides_the_active_one() {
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

        let default = resolve_profile(config.clone(), None, env).unwrap();
        assert!(matches!(default.target, ServerTarget::Managed(_)));
        assert!(matches!(
            resolve_profile(config.clone(), Some("vps"), env),
            Err(DesktopError::MissingAuthEnv(_))
        ));
        let unknown = resolve_profile(config, Some("nope"), env).unwrap_err();
        assert!(unknown.to_string().contains("local, vps"), "{unknown}");
    }
}
