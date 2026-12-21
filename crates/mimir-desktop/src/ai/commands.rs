use std::io::BufRead;

use mimir_client_sdk::MimirClient;
use mimir_platform::AiClassifierSettings;

use super::SavedKey;
use crate::capture::format_tags;
use crate::cli::{AiChange, AiCommand, AiOptions, ApiKeySource};
use crate::connection::ServerConnection;
use crate::error::{DesktopError, DesktopResult};
use crate::plugin_settings::{
    CLASSIFIER_PLUGIN, KeyChange, SavedClassifier, SettingsChange, classifier_request,
    classifier_settings, server_plugin, update_plugin, validate_classifier,
};
use crate::profile::commands::read_secret;
use crate::profile::{ProfileStore, hide_password};
use crate::vault::to_json;

pub async fn run_ai_command(options: AiOptions, input: &mut impl BufRead) -> DesktopResult<String> {
    let AiOptions {
        command,
        config,
        profile,
        json,
    } = options;
    let store = ProfileStore::load(config, profile)?;
    let connection = ServerConnection::open(store.resolve(store.active())?).await?;
    let outcome = run(connection.client(), store.active(), command, json, input).await;
    connection.close().await;
    outcome
}

async fn run(
    client: &MimirClient,
    profile: &str,
    command: AiCommand,
    json: bool,
    input: &mut impl BufRead,
) -> DesktopResult<String> {
    let plugin = server_plugin(client, CLASSIFIER_PLUGIN).await?;
    let saved = classifier_settings(&plugin);
    let change = match command {
        AiCommand::Status if json => return to_json(&plugin),
        AiCommand::Status => return Ok(status(&saved, profile)),
        AiCommand::Configure(change) => change,
    };

    let change = changed_settings(change, &saved, input)?;
    validate_classifier(&change.settings).map_err(DesktopError::Rejected)?;
    let updated = update_plugin(client, CLASSIFIER_PLUGIN, &classifier_request(&change)).await?;
    if json {
        return to_json(&updated);
    }
    let now = classifier_settings(&updated);
    let mut report = status(&now, profile);
    if SavedKey::from(&now).is_missing() && !SavedKey::from(&saved).is_missing() {
        report.push_str("\nThe previous API key was removed");
    }
    Ok(report)
}

fn changed_settings(
    change: AiChange,
    saved: &SavedClassifier,
    input: &mut impl BufRead,
) -> DesktopResult<SettingsChange<AiClassifierSettings>> {
    let current = &saved.settings;
    let base_url = change.base_url.unwrap_or_else(|| current.base_url.clone());
    let key = changed_key(change.api_key, saved.into(), &base_url, input)?;
    Ok(SettingsChange {
        settings: AiClassifierSettings {
            enabled: change.enabled.unwrap_or(current.enabled),
            protocol: change.protocol.unwrap_or_else(|| current.protocol.clone()),
            base_url,
            model: change.model.unwrap_or_else(|| current.model.clone()),
            api_key: None,
            api_key_env: None,
            tags: change.tags.unwrap_or_else(|| current.tags.clone()),
            tag_threshold: change.tag_threshold.unwrap_or(current.tag_threshold),
            tag_descriptions: current.tag_descriptions.clone(),
        },
        key,
    })
}

pub(crate) fn changed_key(
    source: Option<ApiKeySource>,
    saved: SavedKey<'_>,
    base_url: &str,
    input: &mut impl BufRead,
) -> DesktopResult<KeyChange> {
    Ok(match source {
        Some(ApiKeySource::Given(key)) => KeyChange::Set(key),
        Some(ApiKeySource::Stdin) => KeyChange::Set(read_secret(input)?),
        Some(ApiKeySource::Env(env)) => KeyChange::Env(env),
        None if saved.belongs_to(base_url) => KeyChange::Keep,
        Some(ApiKeySource::Clear) | None => KeyChange::Clear,
    })
}

fn status(saved: &SavedClassifier, profile: &str) -> String {
    let settings = &saved.settings;
    let state = if settings.enabled {
        "enabled"
    } else {
        "disabled"
    };
    format!(
        "Classifier     {state}\nProtocol       {}\nBase URL       {}\nModel          {}\nAPI key        {}\nTags           {}\nTag threshold  {}\nDescribed tags {}\nProfile        {profile}",
        settings.protocol,
        hide_password(&settings.base_url),
        settings.model,
        SavedKey::from(saved).summary(),
        label_summary(&settings.tags),
        settings.tag_threshold,
        settings.tag_descriptions.len(),
    )
}

fn label_summary(labels: &[String]) -> String {
    if labels.is_empty() {
        "none".to_string()
    } else {
        format_tags(labels)
    }
}
