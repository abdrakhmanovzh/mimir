use std::path::PathBuf;
use std::sync::Arc;

use sinus_desktop::error::DesktopError;
use sinus_desktop::palette::palette;
use sinus_desktop::plugins::ClientPlugins;
use sinus_desktop::profile::ProfileStore;
use sinus_desktop::recall::{ConnectionStatus, Loadable, RecallCommand, RecallHandle, recall};
use sinus_desktop::services::{Services, SwitchOutcome, WindowRequests};
use sinus_platform::DesktopConfig;
use sinus_protocol::{CollectionKind, CreateCollectionRequest, Visibility};
use tempfile::TempDir;
use tokio::runtime::Runtime;

use crate::common::{FakeClipboard, LiveServer, wait_for};

struct Desktop {
    dir: TempDir,
    runtime: Runtime,
    home: LiveServer,
    work: LiveServer,
}

impl Desktop {
    fn new() -> Self {
        let runtime = Runtime::new().unwrap();
        let (home, work) =
            runtime.block_on(async { tokio::join!(LiveServer::start(), LiveServer::start()) });
        let desktop = Self {
            dir: tempfile::tempdir().unwrap(),
            runtime,
            home,
            work,
        };
        let config = format!(
            r#"
            active_profile = "home"
            [profiles.home]
            mode = "remote"
            base_url = "{}"
            [profiles.work]
            mode = "remote"
            base_url = "{}"
            [profiles.locked]
            mode = "remote"
            base_url = "https://vault.example.com"
            auth = {{ type = "bearer_env", env = "SINUS_TEST_ABSENT_TOKEN" }}
            "#,
            desktop.home.url, desktop.work.url
        );
        std::fs::write(desktop.config_path(), config).unwrap();
        desktop
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("desktop.toml")
    }

    fn saved_profile(&self) -> String {
        DesktopConfig::load(Some(&self.config_path()))
            .unwrap()
            .active_profile
    }

    fn launch(&self, requested: Option<&str>) -> (Services, RecallHandle) {
        let profiles =
            ProfileStore::load(Some(self.config_path()), requested.map(str::to_string)).unwrap();
        let clipboard = Arc::new(FakeClipboard::default());
        let (recall, driver) = recall(Arc::clone(&clipboard) as _, ClientPlugins::default());
        let (_, palette) = palette(clipboard, ClientPlugins::default());
        let (requests, _) = WindowRequests::channel();
        let socket = self.dir.path().join("ipc.sock");
        let services =
            Services::start_without_tray(&socket, profiles, driver, palette, requests).unwrap();
        (services, recall)
    }
}

#[test]
fn switching_profiles_replaces_the_vault_and_is_remembered() {
    let desktop = Desktop::new();
    let (services, recall) = desktop.launch(None);
    let profiles = services.profiles();
    let names: Vec<_> = profiles
        .profiles()
        .iter()
        .map(|profile| (profile.name.as_str(), profile.mode))
        .collect();
    assert_eq!(
        names,
        [("home", "remote"), ("locked", "remote"), ("work", "remote")]
    );

    desktop.runtime.block_on(async {
        let collection = CreateCollectionRequest {
            name: "Home only".into(),
            kind: CollectionKind::Smart,
            query: Some("has:blob".into()),
            visibility: Visibility::Private,
        };
        let collection = desktop.home.client.create_collection(&collection).await;
        let collection = collection.unwrap().id;
        desktop.home.create_image(10).await;
        recall.send(RecallCommand::Refresh);
        recall.send(RecallCommand::SetCollection(Some(collection)));
        wait_for(&recall, |state| {
            state.profile == "home"
                && state.active_collection.is_some()
                && matches!(state.preview, Loadable::Ready(_))
        })
        .await;

        let rejected = profiles.switch("locked".into()).await;
        assert!(matches!(rejected, Err(DesktopError::MissingAuthEnv(_))));
        let unknown = profiles.switch("nope".into()).await;
        assert!(matches!(unknown, Err(DesktopError::UnknownProfile { .. })));
        desktop.home.create_text("still live at home").await;
        recall.send(RecallCommand::SetCollection(None));
        let kept = wait_for(&recall, |state| state.items.len() == 2).await;
        assert_eq!(kept.profile, "home");
        assert_eq!(desktop.saved_profile(), "home");

        let switched = profiles.switch("work".into()).await.unwrap();
        assert_eq!(switched, SwitchOutcome::Switched);
        let empty = wait_for(&recall, |state| {
            state.results_query.is_some() && state.connection == ConnectionStatus::Connected
        })
        .await;
        assert_eq!(empty.profile, "work");
        assert!(empty.items.is_empty() && empty.collections.is_empty());
        assert_eq!(empty.active_collection, None);
        assert_eq!(
            (empty.detail, empty.preview),
            (Loadable::Empty, Loadable::Empty)
        );
        assert_eq!(desktop.saved_profile(), "work");

        desktop.home.create_text("not for work").await;
        let arrived = desktop.work.create_text("live at work").await;
        let live = wait_for(&recall, |state| !state.items.is_empty()).await;
        assert_eq!(live.items.len(), 1);
        assert_eq!(live.items[0].id, arrived);
    });
    services.join();
}

#[test]
fn profile_override_is_never_persisted_and_save_failures_only_warn() {
    let desktop = Desktop::new();
    let (services, recall) = desktop.launch(Some("work"));
    desktop.runtime.block_on(async {
        assert_eq!(recall.state().profile, "work");
        let switched = services.profiles().switch("home".into()).await.unwrap();
        assert_eq!(switched, SwitchOutcome::Switched);
        assert_eq!(recall.state().profile, "home");
    });
    services.join();
    assert_eq!(desktop.saved_profile(), "home");

    let (services, recall) = desktop.launch(None);
    std::fs::write(desktop.config_path(), "not toml at all").unwrap();
    desktop.runtime.block_on(async {
        let switched = services.profiles().switch("work".into()).await.unwrap();
        assert!(matches!(switched, SwitchOutcome::NotPersisted(_)));
        assert_eq!(recall.state().profile, "work");
    });
    services.join();
    let untouched = std::fs::read_to_string(desktop.config_path()).unwrap();
    assert_eq!(untouched, "not toml at all");
}
