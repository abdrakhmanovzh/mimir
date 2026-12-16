use std::io::BufRead;
use std::path::{Path, PathBuf};

use mimir_platform::paths::default_ipc_socket_path;
use mimir_platform::{
    GardenerSettings, load_ai_settings, load_gardener_settings, save_gardener_settings,
};

use super::{
    GardenProposal, GardenTarget, NOTHING_TO_SUGGEST, apply_proposal, counted, create_collections,
    propose, reprocess_items,
};
use crate::ai::SavedKey;
use crate::ai::commands::changed_key;
use crate::cli::{GardenChange, GardenCommand, GardenOptions};
use crate::connection::ServerConnection;
use crate::error::{DesktopError, DesktopResult};
use crate::instance::{Wake, reload_profiles};
use crate::profile::{ProfileStore, hide_password, local_server_config};

pub async fn run_garden_command(
    options: GardenOptions,
    input: &mut impl BufRead,
) -> DesktopResult<String> {
    let GardenOptions {
        command,
        config,
        socket,
    } = options;
    let store = ProfileStore::load(config, None)?;
    let path = local_server_config(store.profiles(), store.active());
    let socket = socket.unwrap_or_else(default_ipc_socket_path);
    let saved = load_gardener_settings(&path)?;
    match command {
        GardenCommand::Status => Ok(status(&saved, &path)),
        GardenCommand::Configure(change) => {
            configure(change, &saved, &store, &path, &socket, input).await
        }
        GardenCommand::Run {
            applies,
            reprocesses,
        } => {
            if store.active_server_config().is_some() && !saved.enabled {
                return Err(DesktopError::Rejected(
                    "the Taxonomy Gardener is disabled; run `mimir garden enable` first"
                        .to_string(),
                ));
            }
            let mut garden = LiveGarden {
                connection: ServerConnection::open(store.resolve(store.active())?).await?,
                socket,
            };
            let outcome = run(&mut garden, &path, applies, reprocesses).await;
            garden.connection.close().await;
            outcome
        }
    }
}

async fn configure(
    change: GardenChange,
    saved: &GardenerSettings,
    store: &ProfileStore,
    path: &Path,
    socket: &Path,
    input: &mut impl BufRead,
) -> DesktopResult<String> {
    let base_url = change.base_url.unwrap_or_else(|| saved.base_url.clone());
    let (api_key, api_key_env) = changed_key(change.api_key, saved.into(), &base_url, input)?;
    let settings = GardenerSettings {
        enabled: change.enabled.unwrap_or(saved.enabled),
        base_url,
        model: change.model.unwrap_or_else(|| saved.model.clone()),
        api_key,
        api_key_env,
        max_items: change.max_items.unwrap_or(saved.max_items),
    };
    save_gardener_settings(path, &settings)?;

    let mut report = status(&settings, path);
    if SavedKey::from(&settings).is_missing() && !SavedKey::from(saved).is_missing() {
        report.push_str("\nThe previous API key was removed");
    }
    if store.active_server_config().is_none() {
        report.push_str("\nThese settings apply to the local server, but the active profile is ");
        report.push_str(store.active());
    }
    if let Err(err) = reload_profiles(socket).await {
        tracing::warn!("saved, but the running launcher did not pick it up: {err}");
    }
    Ok(report)
}

fn status(settings: &GardenerSettings, path: &Path) -> String {
    let state = if settings.enabled {
        "enabled"
    } else {
        "disabled"
    };
    format!(
        "Gardener   {state}\nBase URL   {}\nModel      {}\nAPI key    {}\nMax items  {}\nSaved in   {}",
        hide_password(&settings.base_url),
        settings.model,
        SavedKey::from(settings).summary(),
        settings.max_items,
        path.display()
    )
}

async fn run(
    garden: &mut LiveGarden,
    server_config: &Path,
    applies: bool,
    reprocesses: bool,
) -> DesktopResult<String> {
    let taxonomy = load_ai_settings(server_config)?;
    let proposal = propose(garden.connection.client(), &taxonomy).await?;
    let mut report = describe(&proposal);
    if proposal.is_empty() {
        return Ok(report);
    }
    if !applies {
        report
            .push_str("\n\nNothing was changed. Pass --apply to accept the suggestions of a run.");
        return Ok(report);
    }

    let outcome = apply_proposal(&proposal, server_config, reprocesses, garden).await?;
    report.push_str("\n\n");
    report.push_str(&outcome.summary());
    let waits_for_server = outcome.reprocessed > 0 && garden.connection.owns_server();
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

struct LiveGarden {
    connection: ServerConnection,
    socket: PathBuf,
}

impl GardenTarget for LiveGarden {
    async fn reload_taxonomy(&mut self) -> DesktopResult<bool> {
        let Some(startup_timeout) = self.connection.local_startup_timeout() else {
            return Ok(false);
        };
        if self.connection.restart_owned_server().await? {
            return Ok(true);
        }
        if reload_profiles(&self.socket).await? != Wake::Delivered {
            return Err(DesktopError::UnmanagedServer);
        }
        self.connection.wait_until_healthy(startup_timeout).await?;
        Ok(true)
    }

    async fn create_collections(&mut self, names: Vec<String>) -> DesktopResult<usize> {
        Ok(create_collections(self.connection.client(), &names).await?)
    }

    async fn reprocess(&mut self, item_ids: Vec<String>) -> DesktopResult<usize> {
        Ok(reprocess_items(self.connection.client(), &item_ids).await?)
    }
}
