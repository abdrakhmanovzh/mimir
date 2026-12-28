use std::io::BufRead;

use mimir_platform::GardenerSettings;
use serde::Serialize;

use super::{
    ApplyReport, ClientGarden, GardenProposal, NOTHING_TO_SUGGEST, apply_proposal, counted,
    propose_on_server,
};
use crate::ai::SavedKey;
use crate::ai::commands::changed_key;
use crate::ai::draft::filled;
use crate::cli::{GardenChange, GardenCommand, GardenOptions};
use crate::connection::ServerConnection;
use crate::error::{MimirError, MimirResult};
use crate::plugin_settings::{
    GARDENER_PLUGIN, SavedGardener, SettingsChange, gardener_request, gardener_settings,
    server_plugin, update_plugin, validate_gardener,
};
use crate::profile::{ProfileStore, hide_password};
use crate::vault::to_json;

#[derive(Serialize)]
struct GardenRun<'a> {
    proposal: &'a GardenProposal,
    applied: Option<&'a ApplyReport>,
}

pub async fn run_garden_command(
    options: GardenOptions,
    input: &mut impl BufRead,
) -> MimirResult<String> {
    let GardenOptions {
        command,
        config,
        profile,
        json,
    } = options;
    let store = ProfileStore::load(config, profile)?;
    let connection = ServerConnection::open(store.resolve(store.active())?).await?;
    let outcome = run(&connection, store.active(), command, json, input).await;
    connection.close().await;
    outcome
}

async fn run(
    connection: &ServerConnection,
    profile: &str,
    command: GardenCommand,
    json: bool,
    input: &mut impl BufRead,
) -> MimirResult<String> {
    let client = connection.client();
    let plugin = server_plugin(client, GARDENER_PLUGIN).await?;
    let saved = gardener_settings(&plugin);
    match command {
        GardenCommand::Status if json => to_json(&plugin),
        GardenCommand::Status => Ok(status(&saved, profile)),
        GardenCommand::Configure(change) => {
            let change = changed_settings(change, &saved, input)?;
            validate_gardener(&change.settings).map_err(MimirError::Rejected)?;
            let updated =
                update_plugin(client, GARDENER_PLUGIN, &gardener_request(&change)).await?;
            if json {
                return to_json(&updated);
            }
            let now = gardener_settings(&updated);
            let mut report = status(&now, profile);
            if SavedKey::from(&now).is_missing() && !SavedKey::from(&saved).is_missing() {
                report.push_str("\nThe previous API key was removed");
            }
            Ok(report)
        }
        GardenCommand::Run {
            applies,
            reprocesses,
        } => {
            if !saved.settings.enabled {
                return Err(MimirError::Rejected(
                    "the Taxonomy Gardener is disabled; run `mimir garden enable` first"
                        .to_string(),
                ));
            }
            garden(connection, applies, reprocesses, json).await
        }
    }
}

fn changed_settings(
    change: GardenChange,
    saved: &SavedGardener,
    input: &mut impl BufRead,
) -> MimirResult<SettingsChange<GardenerSettings>> {
    let current = &saved.settings;
    let base_url = change.base_url.unwrap_or_else(|| current.base_url.clone());
    let key = changed_key(change.api_key, saved.into(), &base_url, input)?;
    Ok(SettingsChange {
        settings: GardenerSettings {
            enabled: change.enabled.unwrap_or(current.enabled),
            llm_plugin: match change.llm_plugin {
                Some(plugin) => filled(&plugin),
                None => current.llm_plugin.clone(),
            },
            base_url,
            model: change.model.unwrap_or_else(|| current.model.clone()),
            api_key: None,
            api_key_env: None,
            max_items: change.max_items.unwrap_or(current.max_items),
        },
        key,
    })
}

fn status(saved: &SavedGardener, profile: &str) -> String {
    let settings = &saved.settings;
    let state = if settings.enabled {
        "enabled"
    } else {
        "disabled"
    };
    let source = settings.llm_plugin.as_ref().map_or_else(
        || {
            format!(
                "Base URL   {}\nModel      {}\nAPI key    {}",
                hide_password(&settings.base_url),
                settings.model,
                SavedKey::from(saved).summary(),
            )
        },
        |plugin| format!("LLM plugin {plugin}"),
    );
    format!(
        "Gardener   {state}\n{source}\nMax items  {}\nProfile    {profile}",
        settings.max_items,
    )
}

async fn garden(
    connection: &ServerConnection,
    applies: bool,
    reprocesses: bool,
    json: bool,
) -> MimirResult<String> {
    let client = connection.client();
    let proposal = propose_on_server(client).await?;
    let outcome = if applies && !proposal.is_empty() {
        Some(apply_proposal(&proposal, reprocesses, &mut ClientGarden(client)).await?)
    } else {
        None
    };
    if json {
        return to_json(&GardenRun {
            proposal: &proposal,
            applied: outcome.as_ref(),
        });
    }

    let mut report = describe(&proposal);
    let Some(outcome) = outcome else {
        if !proposal.is_empty() {
            report.push_str(
                "\n\nNothing was changed. Pass --apply to accept the suggestions of a run.",
            );
        }
        return Ok(report);
    };
    report.push_str("\n\n");
    report.push_str(&outcome.summary());
    let waits_for_server = outcome.reprocessed > 0 && connection.owns_server();
    let waiting = waits_for_server
        .then(|| "The items are classified the next time the local server runs".to_string());
    for notice in outcome.notices.into_iter().chain(waiting) {
        report.push('\n');
        report.push_str(&notice);
    }
    Ok(report)
}

fn describe(proposal: &GardenProposal) -> String {
    let mut lines = vec![format!(
        "Analyzed {} ({} untagged) with {}",
        counted(proposal.analyzed_count, "item"),
        proposal.untagged_count,
        proposal.model
    )];
    if proposal.is_empty() {
        lines.push(NOTHING_TO_SUGGEST.to_string());
    }
    let new_tags = proposal.new_tags.iter().map(|tag| {
        (
            format!("#{} — {}", tag.name, tag.true_description),
            &tag.reason,
        )
    });
    let improved_tags = proposal.improved_tags.iter().map(|tag| {
        (
            format!("#{} — {}", tag.name, tag.true_description),
            &tag.reason,
        )
    });
    let new_collections = proposal
        .new_collections
        .iter()
        .map(|collection| (collection.name.clone(), &collection.reason));
    for (title, entries) in [
        ("New tags", new_tags.collect::<Vec<_>>()),
        ("Improved tags", improved_tags.collect()),
        ("New collections", new_collections.collect()),
    ] {
        if !entries.is_empty() {
            lines.push(format!("\n{title}"));
        }
        for (entry, reason) in entries {
            lines.push(format!("  {entry}"));
            if !reason.is_empty() {
                lines.push(format!("      {reason}"));
            }
        }
    }
    lines.join("\n")
}
