use std::io::{self, BufRead};
use std::path::PathBuf;

use mimir_platform::paths::default_ipc_socket_path;
use mimir_platform::{LocalServerConfig, ProfileConfig, RemoteAuth, RemoteProfileConfig};

use super::{ProfileStore, ProfileSummary, env_var, summarize, test_connection};
use crate::cli::{AuthSource, ProfileChange, ProfileCommand, ProfileOptions};
use crate::error::{DesktopError, DesktopResult};
use crate::instance::reload_profiles;

pub async fn run_profile_command(
    options: ProfileOptions,
    input: &mut impl BufRead,
) -> DesktopResult<String> {
    let ProfileOptions {
        command,
        config,
        socket,
    } = options;
    let mut store = if matches!(command, ProfileCommand::Add { .. }) {
        ProfileStore::load_or_default(config)?
    } else {
        ProfileStore::load(config, None)?
    };

    let report = match command {
        ProfileCommand::List => return Ok(listing(&store)),
        ProfileCommand::Test(name) => {
            let name = name.unwrap_or_else(|| store.active().to_string());
            let check = test_connection(store.require(&name)?, env_var).await?;
            return Ok(format!(
                "ok: {name} ({}) — mimir-server {}, auth={}, actor={}",
                check.base_url, check.server_version, check.auth_plugin, check.actor_id
            ));
        }
        ProfileCommand::Add {
            name,
            change,
            activate,
        } => {
            if store.get(&name).is_some() {
                return Err(DesktopError::Rejected(format!(
                    "profile {name:?} already exists; use `mimir profile edit {name}` to change it"
                )));
            }
            let profile = changed_profile(change, None, input)?;
            store.add(name.clone(), profile, activate)?;
            report("Added", &name, &store)
        }
        ProfileCommand::Edit {
            name,
            change,
            activate,
        } => {
            let existing = store.require(&name)?.clone();
            let profile = changed_profile(change, Some(existing), input)?;
            store.upsert(name.clone(), profile, activate)?;
            report("Updated", &name, &store)
        }
        ProfileCommand::Use(name) => {
            store.require(&name)?;
            store.activate(name.clone())?;
            format!("{name} is now the active profile")
        }
        ProfileCommand::Remove(name) => {
            let active = store.remove(&name)?;
            format!("Removed {name}; the active profile is {active}")
        }
    };

    let socket = socket.unwrap_or_else(default_ipc_socket_path);
    if let Err(err) = reload_profiles(&socket).await {
        tracing::warn!("saved, but the running launcher did not pick it up: {err}");
    }
    Ok(report)
}

fn report(verb: &str, name: &str, store: &ProfileStore) -> String {
    let suffix = if store.active() == name {
        " (active)"
    } else {
        ""
    };
    format!("{verb} {name}{suffix}")
}

fn listing(store: &ProfileStore) -> String {
    let profiles = summarize(store.profiles());
    let width = |text: fn(&ProfileSummary) -> &str| {
        profiles
            .iter()
            .map(|profile| text(profile).chars().count())
            .max()
            .unwrap_or_default()
    };
    let name_width = width(|profile| &profile.name);
    let url_width = width(|profile| &profile.url);
    let lines: Vec<_> = profiles
        .iter()
        .map(|profile| {
            let marker = if profile.name == store.active() {
                '*'
            } else {
                ' '
            };
            format!(
                "{marker} {:<name_width$}  {:<6}  {:<url_width$}  {}",
                profile.name, profile.mode, profile.url, profile.auth
            )
        })
        .collect();
    lines.join("\n")
}

fn changed_profile(
    change: ProfileChange,
    existing: Option<ProfileConfig>,
    input: &mut impl BufRead,
) -> DesktopResult<ProfileConfig> {
    let rejected = |message: &str| DesktopError::Rejected(message.to_string());
    match change {
        ProfileChange::Keep => {
            existing.ok_or_else(|| rejected("a new profile needs --url <url> or --local"))
        }
        ProfileChange::Remote { url, auth } => {
            let (saved_url, saved_auth) = match existing {
                Some(ProfileConfig::Remote(remote)) => (Some(remote.base_url), remote.auth),
                Some(ProfileConfig::LocalManaged(_)) | None => (None, RemoteAuth::None),
            };
            let base_url = url
                .or(saved_url)
                .ok_or_else(|| rejected("a remote profile needs --url <url>"))?;
            let auth = match auth {
                None => saved_auth,
                Some(AuthSource::Given(auth)) => auth,
                Some(AuthSource::TokenStdin) => RemoteAuth::Bearer {
                    token: read_secret(input)?,
                },
            };
            Ok(ProfileConfig::Remote(RemoteProfileConfig {
                base_url,
                auth,
            }))
        }
        ProfileChange::Local {
            converts,
            bind,
            data_dir,
        } => {
            let local = match existing {
                Some(ProfileConfig::LocalManaged(local)) => local,
                _ if converts => LocalServerConfig::default(),
                _ => {
                    return Err(rejected(
                        "this profile is remote; pass --local to turn it into a local one",
                    ));
                }
            };
            Ok(ProfileConfig::LocalManaged(LocalServerConfig {
                bind: bind.unwrap_or(local.bind),
                data_dir: data_dir.map(absolute).or(local.data_dir),
                ..local
            }))
        }
    }
}

fn absolute(path: PathBuf) -> PathBuf {
    if path.starts_with("~") {
        return path;
    }
    std::path::absolute(&path).unwrap_or(path)
}

pub(crate) fn read_secret(input: &mut impl BufRead) -> DesktopResult<String> {
    let mut line = String::new();
    input
        .read_line(&mut line)
        .map_err(DesktopError::SecretInput)?;
    let secret = line.trim();
    if secret.is_empty() {
        return Err(DesktopError::SecretInput(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "nothing was given",
        )));
    }
    Ok(secret.to_string())
}
