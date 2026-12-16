use std::io::BufRead;
use std::path::Path;

use mimir_platform::paths::default_ipc_socket_path;
use mimir_platform::{AiClassifierSettings, load_ai_settings, save_ai_settings};

use super::{is_same_server, key_summary};
use crate::capture::format_tags;
use crate::cli::{AiChange, AiCommand, AiOptions, ApiKeySource};
use crate::error::DesktopResult;
use crate::instance::reload_profiles;
use crate::profile::commands::read_secret;
use crate::profile::{ProfileStore, hide_password, local_server_config};

pub async fn run_ai_command(options: AiOptions, input: &mut impl BufRead) -> DesktopResult<String> {
    let AiOptions {
        command,
        config,
        socket,
    } = options;
    let store = ProfileStore::load(config, None)?;
    let path = local_server_config(store.profiles(), store.active());
    let saved = load_ai_settings(&path)?;
    let change = match command {
        AiCommand::Status => return Ok(status(&saved, &path)),
        AiCommand::Configure(change) => change,
    };

    let settings = changed_settings(change, &saved, input)?;
    save_ai_settings(&path, &settings)?;
    let mut report = status(&settings, &path);
    if key_summary(&settings) == "none" && key_summary(&saved) != "none" {
        report.push_str("\nThe previous API key was removed");
    }
    if store.active_server_config().is_none() {
        report.push_str("\nThese settings apply to the local server, but the active profile is ");
        report.push_str(store.active());
    }

    let socket = socket.unwrap_or_else(default_ipc_socket_path);
    if let Err(err) = reload_profiles(&socket).await {
        tracing::warn!("saved, but the running launcher did not pick it up: {err}");
    }
    Ok(report)
}

fn changed_settings(
    change: AiChange,
    saved: &AiClassifierSettings,
    input: &mut impl BufRead,
) -> DesktopResult<AiClassifierSettings> {
    let base_url = change.base_url.unwrap_or_else(|| saved.base_url.clone());
    let (api_key, api_key_env) = match change.api_key {
        Some(ApiKeySource::Given(key)) => (Some(key), None),
        Some(ApiKeySource::Stdin) => (Some(read_secret(input)?), None),
        Some(ApiKeySource::Env(env)) => (None, Some(env)),
        None if is_same_server(&base_url, &saved.base_url) => {
            (saved.api_key.clone(), saved.api_key_env.clone())
        }
        Some(ApiKeySource::Clear) | None => (None, None),
    };
    Ok(AiClassifierSettings {
        enabled: change.enabled.unwrap_or(saved.enabled),
        protocol: change.protocol.unwrap_or_else(|| saved.protocol.clone()),
        base_url,
        model: change.model.unwrap_or_else(|| saved.model.clone()),
        api_key,
        api_key_env,
        categories: change
            .categories
            .unwrap_or_else(|| saved.categories.clone()),
        tags: change.tags.unwrap_or_else(|| saved.tags.clone()),
        tag_threshold: change.tag_threshold.unwrap_or(saved.tag_threshold),
    })
}

fn status(settings: &AiClassifierSettings, path: &Path) -> String {
    let state = if settings.enabled {
        "enabled"
    } else {
        "disabled"
    };
    format!(
        "Classifier     {state}\nProtocol       {}\nBase URL       {}\nModel          {}\nAPI key        {}\nCategories     {}\nTags           {}\nTag threshold  {}\nSaved in       {}",
        settings.protocol,
        hide_password(&settings.base_url),
        settings.model,
        key_summary(settings),
        label_summary(&settings.categories),
        label_summary(&settings.tags),
        settings.tag_threshold,
        path.display()
    )
}

fn label_summary(labels: &[String]) -> String {
    if labels.is_empty() {
        "none".to_string()
    } else {
        format_tags(labels)
    }
}
