use std::pin::pin;
use std::sync::Arc;

use tokio::sync::{mpsc, oneshot, watch};

use super::session::run_session;
use super::stopped;
use crate::error::{DesktopError, DesktopResult};
use crate::profile::{ProfileStore, ProfileSummary, ServerTarget};
use crate::recall::RecallDriver;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchOutcome {
    Switched,
    NotPersisted(String),
}

#[derive(Debug)]
pub struct SwitchRequest {
    profile: String,
    reply: oneshot::Sender<DesktopResult<SwitchOutcome>>,
}

#[derive(Debug, Clone)]
pub struct ProfileSwitcher {
    profiles: Arc<[ProfileSummary]>,
    requests: mpsc::UnboundedSender<SwitchRequest>,
}

impl ProfileSwitcher {
    pub(super) fn channel(
        profiles: Vec<ProfileSummary>,
    ) -> (Self, mpsc::UnboundedReceiver<SwitchRequest>) {
        let (requests, inbox) = mpsc::unbounded_channel();
        let switcher = Self {
            profiles: profiles.into(),
            requests,
        };
        (switcher, inbox)
    }

    #[must_use]
    pub fn profiles(&self) -> &[ProfileSummary] {
        &self.profiles
    }

    pub async fn switch(&self, profile: String) -> DesktopResult<SwitchOutcome> {
        let stopped = || DesktopError::Rejected("the launcher is shutting down".to_string());
        let (reply, outcome) = oneshot::channel();
        self.requests
            .send(SwitchRequest { profile, reply })
            .map_err(|_| stopped())?;
        outcome.await.map_err(|_| stopped())?
    }
}

pub async fn run_profiles(
    mut profiles: ProfileStore,
    mut target: ServerTarget,
    mut recall: RecallDriver,
    mut switches: mpsc::UnboundedReceiver<SwitchRequest>,
    stop: watch::Receiver<bool>,
) {
    let mut stop = pin!(stopped(stop));
    loop {
        let (end_session, session_stop) = watch::channel(false);
        let ((), switch) = tokio::join!(run_session(target, &mut recall, session_stop), async {
            let switch = tokio::select! {
                () = stop.as_mut() => None,
                switch = next_switch(&profiles, &mut switches) => switch,
            };
            end_session.send_replace(true);
            switch
        });
        let Some((next_target, SwitchRequest { profile, reply })) = switch else {
            return;
        };

        recall.reset(&profile);
        target = next_target;
        let outcome = match profiles.activate(profile) {
            Ok(()) => SwitchOutcome::Switched,
            Err(err) => {
                tracing::warn!(error = %err, "failed to remember the active profile");
                SwitchOutcome::NotPersisted(err.to_string())
            }
        };
        if reply.send(Ok(outcome)).is_err() {
            tracing::debug!("requester left before the profile switch finished");
        }
    }
}

async fn next_switch(
    profiles: &ProfileStore,
    switches: &mut mpsc::UnboundedReceiver<SwitchRequest>,
) -> Option<(ServerTarget, SwitchRequest)> {
    while let Some(request) = switches.recv().await {
        let rejected = if request.profile == profiles.active() {
            Ok(SwitchOutcome::Switched)
        } else {
            match profiles.resolve(&request.profile) {
                Ok(target) => return Some((target, request)),
                Err(err) => Err(err),
            }
        };
        if request.reply.send(rejected).is_err() {
            tracing::debug!("requester left before the profile switch was answered");
        }
    }
    std::future::pending().await
}
