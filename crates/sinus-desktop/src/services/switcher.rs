use std::fs;
use std::future::pending;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;

use sinus_platform::ProfileConfig;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, watch};

use super::session::{ServerOwnership, run_session};
use super::stopped;
use crate::error::{DesktopError, DesktopResult};
use crate::profile::{
    ConnectionCheck, ProfileStore, ProfileSummary, Profiles, ServerTarget, env_var,
    local_server_config, summarize, test_connection,
};
use crate::recall::RecallDriver;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchOutcome {
    Switched,
    NotPersisted(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    Activated,
    Unusable(String),
}

#[derive(Debug)]
enum ProfileChange {
    Switch(String),
    Save {
        original: Option<String>,
        name: String,
        profile: ProfileConfig,
        activate: bool,
    },
    Remove(String),
    Reload,
    RestartServer,
}

#[derive(Debug)]
struct Applied {
    active: String,
    has_restarted: bool,
    is_server_outdated: bool,
    warning: Option<String>,
}

type Reply = oneshot::Sender<DesktopResult<Applied>>;

#[derive(Debug)]
struct ProfileRequest {
    change: ProfileChange,
    reply: Reply,
}

#[derive(Debug, Clone)]
pub struct ProfileSwitcher {
    profiles: watch::Receiver<Arc<Profiles>>,
    requests: mpsc::UnboundedSender<ProfileRequest>,
    runtime: Handle,
}

impl ProfileSwitcher {
    pub(super) fn channel(store: ProfileStore, runtime: Handle) -> (Self, ProfileDriver) {
        let (requests, inbox) = mpsc::unbounded_channel();
        let (publisher, profiles) = watch::channel(Arc::new(store.profiles().clone()));
        let switcher = Self {
            profiles,
            requests,
            runtime,
        };
        let driver = ProfileDriver {
            store,
            publisher,
            requests: inbox,
            server_settings: None,
        };
        (switcher, driver)
    }

    #[must_use]
    pub fn profiles(&self) -> Vec<ProfileSummary> {
        summarize(&self.profiles.borrow())
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<ProfileConfig> {
        self.profiles.borrow().get(name).cloned()
    }

    #[must_use]
    pub fn local_server_config(&self, active: &str) -> PathBuf {
        local_server_config(&self.profiles.borrow(), active)
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Arc<Profiles>> {
        self.profiles.clone()
    }

    pub async fn switch(&self, name: String) -> DesktopResult<SwitchOutcome> {
        let applied = self.request(ProfileChange::Switch(name)).await?;
        Ok(applied
            .warning
            .map_or(SwitchOutcome::Switched, SwitchOutcome::NotPersisted))
    }

    pub async fn upsert(
        &self,
        original_name: Option<String>,
        name: String,
        profile: ProfileConfig,
        activate: bool,
    ) -> DesktopResult<SaveOutcome> {
        let change = ProfileChange::Save {
            original: original_name,
            name: name.clone(),
            profile,
            activate,
        };
        let applied = self.request(change).await?;
        Ok(match applied.warning {
            Some(reason) => SaveOutcome::Unusable(reason),
            None if applied.active == name => SaveOutcome::Activated,
            None => SaveOutcome::Saved,
        })
    }

    pub async fn remove(&self, name: String) -> DesktopResult<String> {
        let applied = self.request(ProfileChange::Remove(name)).await?;
        Ok(applied.active)
    }

    pub async fn reload(&self) -> DesktopResult<bool> {
        let applied = self.request(ProfileChange::Reload).await?;
        Ok(applied.has_restarted)
    }

    pub async fn restart_managed_server(&self) -> DesktopResult<bool> {
        let applied = self.request(ProfileChange::RestartServer).await?;
        Ok(applied.has_restarted)
    }

    pub async fn test_connection(&self, profile: ProfileConfig) -> DesktopResult<ConnectionCheck> {
        let check = self
            .runtime
            .spawn(async move { test_connection(&profile, env_var).await });
        check
            .await
            .map_err(|err| DesktopError::Rejected(format!("connection test failed: {err}")))?
    }

    async fn request(&self, change: ProfileChange) -> DesktopResult<Applied> {
        let stopped = || DesktopError::Rejected("the launcher is shutting down".to_string());
        let (reply, outcome) = oneshot::channel();
        self.requests
            .send(ProfileRequest { change, reply })
            .map_err(|_| stopped())?;
        outcome.await.map_err(|_| stopped())?
    }
}

#[derive(Debug)]
pub(super) struct ProfileDriver {
    store: ProfileStore,
    publisher: watch::Sender<Arc<Profiles>>,
    requests: mpsc::UnboundedReceiver<ProfileRequest>,
    server_settings: Option<u64>,
}

impl ProfileDriver {
    pub(super) async fn run(
        mut self,
        mut target: DesktopResult<ServerTarget>,
        mut recall: RecallDriver,
        stop: watch::Receiver<bool>,
    ) {
        let mut stop = pin!(stopped(stop));
        loop {
            self.server_settings = self.current_server_settings();
            let (end_session, session_stop) = watch::channel(false);
            let (ownership, restart) =
                tokio::join!(run_session(target, &mut recall, session_stop), async {
                    let restart = tokio::select! {
                        () = stop.as_mut() => None,
                        restart = self.next_restart() => Some(restart),
                    };
                    end_session.send_replace(true);
                    restart
                });
            let Some((applied, reply)) = restart else {
                return;
            };

            recall.reset(self.store.active());
            target = self.store.resolve(self.store.active());
            let outcome = if applied.is_server_outdated && ownership == ServerOwnership::Foreign {
                Err(DesktopError::UnmanagedServer)
            } else {
                Ok(applied)
            };
            respond(reply, outcome);
        }
    }

    async fn next_restart(&mut self) -> (Applied, Reply) {
        while let Some(ProfileRequest { change, reply }) = self.requests.recv().await {
            let previous = self.store.running_profile();
            let must_restart = matches!(change, ProfileChange::RestartServer);
            let is_reload = matches!(change, ProfileChange::Reload);
            let outcome = self.apply(change);
            self.publish();
            let has_moved = self.store.running_profile() != previous;
            let is_server_outdated = !has_moved
                && self.store.active_server_config().is_some()
                && (must_restart
                    || is_reload && self.current_server_settings() != self.server_settings);
            let has_restarted = has_moved || is_server_outdated;
            let applied = outcome.map(|warning| Applied {
                active: self.store.active().to_string(),
                has_restarted,
                is_server_outdated,
                warning,
            });
            match applied {
                Ok(applied) if has_restarted => return (applied, reply),
                applied => respond(reply, applied),
            }
        }
        pending().await
    }

    fn apply(&mut self, change: ProfileChange) -> DesktopResult<Option<String>> {
        match change {
            ProfileChange::Switch(name) => {
                if name == self.store.active() {
                    return Ok(None);
                }
                self.store.resolve(&name)?;
                Ok(self.store.activate(name).err().map(|err| {
                    tracing::warn!(error = %err, "failed to remember the active profile");
                    err.to_string()
                }))
            }
            ProfileChange::Save {
                original,
                name,
                profile,
                activate,
            } => {
                let problem = activate
                    .then(|| ServerTarget::new(&profile, env_var))
                    .and_then(Result::err)
                    .map(|err| err.to_string());
                let activate = activate && problem.is_none();
                match original {
                    Some(original) => self.store.replace(&original, name, profile, activate)?,
                    None => self.store.add(name, profile, activate)?,
                }
                Ok(problem)
            }
            ProfileChange::Remove(name) => self.store.remove(&name).map(|_| None),
            ProfileChange::Reload => self.store.reload().map(|_| None),
            ProfileChange::RestartServer => Ok(None),
        }
    }

    fn current_server_settings(&self) -> Option<u64> {
        let contents = fs::read(self.store.active_server_config()?).ok()?;
        let mut hasher = DefaultHasher::new();
        contents.hash(&mut hasher);
        Some(hasher.finish())
    }

    fn publish(&self) {
        self.publisher.send_if_modified(|published| {
            let is_changed = published.as_ref() != self.store.profiles();
            if is_changed {
                *published = Arc::new(self.store.profiles().clone());
            }
            is_changed
        });
    }
}

fn respond(reply: Reply, outcome: DesktopResult<Applied>) {
    if reply.send(outcome).is_err() {
        tracing::debug!("requester left before the profile change was answered");
    }
}
