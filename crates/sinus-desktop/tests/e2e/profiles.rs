use std::path::{Path, PathBuf};
use std::sync::Arc;

use sinus_desktop::cli::{Invocation, parse_args};
use sinus_desktop::error::{DesktopError, DesktopResult};
use sinus_desktop::instance::reload_profiles;
use sinus_desktop::palette::palette;
use sinus_desktop::plugins::ClientPlugins;
use sinus_desktop::profile::ProfileStore;
use sinus_desktop::profile::commands::run_profile_command;
use sinus_desktop::recall::{ConnectionStatus, Loadable, RecallCommand, RecallHandle, recall};
use sinus_desktop::services::{SaveOutcome, Services, SwitchOutcome, WindowRequests};
use sinus_platform::{DesktopConfig, ProfileConfig, RemoteAuth, RemoteProfileConfig};
use sinus_protocol::{CollectionKind, CreateCollectionRequest, Visibility};
use tempfile::TempDir;
use tokio::runtime::Runtime;

use crate::common::{FakeClipboard, LiveServer, wait_for};

const TOKEN: &str = "s3cret-token";

async fn sinus(config: &Path, socket: &Path, command: &str, input: &str) -> DesktopResult<String> {
    let line = format!(
        "profile {command} --config {} --socket {}",
        config.display(),
        socket.display()
    );
    match parse_args(line.split(' ').map(str::to_string)) {
        Ok(Invocation::Profile(options)) => {
            run_profile_command(options, &mut input.as_bytes()).await
        }
        parsed => panic!("{command:?} is not a profile command: {parsed:?}"),
    }
}

fn remote(url: &str, auth: RemoteAuth) -> ProfileConfig {
    ProfileConfig::Remote(RemoteProfileConfig {
        base_url: url.to_string(),
        auth,
    })
}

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
        let services =
            Services::start_without_tray(&self.socket(), profiles, driver, palette, requests)
                .unwrap();
        (services, recall)
    }

    fn socket(&self) -> PathBuf {
        self.dir.path().join("ipc.sock")
    }

    async fn sinus(&self, command: &str, input: &str) -> DesktopResult<String> {
        sinus(&self.config_path(), &self.socket(), command, input).await
    }
}

#[test]
fn switching_profiles_replaces_the_vault_and_is_remembered() {
    let desktop = Desktop::new();
    let (services, recall) = desktop.launch(None);
    let profiles = services.profiles();
    let listed = profiles.profiles();
    let names: Vec<_> = listed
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

#[test]
fn startup_with_missing_auth_env_reports_error_and_allows_switching() {
    let desktop = Desktop::new();
    let (services, recall) = desktop.launch(Some("locked"));
    desktop.runtime.block_on(async {
        wait_for(&recall, |state| {
            matches!(
                &state.connection,
                ConnectionStatus::Error(message) if message.contains("SINUS_TEST_ABSENT_TOKEN")
            )
        })
        .await;
        let switched = services.profiles().switch("home".into()).await.unwrap();
        assert_eq!(switched, SwitchOutcome::Switched);
        wait_for(&recall, |state| {
            state.profile == "home" && state.connection == ConnectionStatus::Connected
        })
        .await;
    });
    services.join();
}

#[tokio::test]
async fn cli_manages_profiles_without_hand_editing_the_config() {
    let vault = LiveServer::start_with_token(TOKEN).await;
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("desktop.toml");
    let socket = dir.path().join("ipc.sock");
    let run = async |command: &str, input: &str| sinus(&config, &socket, command, input).await;
    let url = vault.url.trim_end_matches('/');

    assert!(run("list", "").await.is_err(), "missing config is reported");
    let add = format!("add vault --url {url} --token-stdin --use");
    assert!(matches!(
        run(&add, "\n").await,
        Err(DesktopError::TokenInput(_))
    ));
    run(&add, &format!(" {TOKEN} \n")).await.unwrap();
    let duplicate = run(&add, TOKEN).await.unwrap_err().to_string();
    assert!(duplicate.contains("profile edit vault"), "{duplicate}");
    let tested = run("test", "").await.unwrap();
    assert_eq!(
        tested,
        format!(
            "ok: vault ({url}) — sinus-server {}, auth=auth-token, actor=local",
            env!("CARGO_PKG_VERSION")
        )
    );

    run("edit vault --token wrong", "").await.unwrap();
    for command in ["test vault", "edit vault --auth-none", "test vault"] {
        let outcome = run(command, "").await;
        if command.starts_with("test") {
            assert!(
                matches!(outcome, Err(DesktopError::Unauthorized { .. })),
                "{outcome:?}"
            );
        }
    }
    run(&format!("edit vault --token {TOKEN}"), "")
        .await
        .unwrap();
    run("add down --url http://me:hunter2@127.0.0.1:9", "")
        .await
        .unwrap();
    let down = run("test down", "").await;
    assert!(
        matches!(&down, Err(DesktopError::Unreachable { reason, .. }) if reason.contains("refused")),
        "{down:?}"
    );
    let listed = run("ls", "").await.unwrap();
    let lines: Vec<Vec<_>> = listed
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    assert_eq!(
        lines,
        [
            vec!["down", "remote", "http://me:***@127.0.0.1:9/", "no", "auth"],
            vec!["local", "local", "http://127.0.0.1:7420", "no", "auth"],
            vec!["*", "vault", "remote", url, "saved", "token"],
        ]
    );

    let saved = std::fs::read_to_string(&config).unwrap();
    for rejected in [
        "add other --url ftp://example.com",
        "add other --url https://example.com?q=1",
        "add other --local --bind 127.0.0.1:0",
        "edit vault --header-env bad@name:KEY",
        "edit vault --bind 127.0.0.1:9",
        "edit local --token x",
        "edit nope --use",
        "use nope",
        "rm nope",
        "test nope",
    ] {
        assert!(run(rejected, "").await.is_err(), "{rejected}");
    }
    assert_eq!(std::fs::read_to_string(&config).unwrap(), saved);

    run("edit local --data-dir /srv/vault", "").await.unwrap();
    run("edit down --local --bind 127.0.0.1:9", "")
        .await
        .unwrap();
    run("rm vault", "").await.unwrap();
    let listed = run("list", "").await.unwrap();
    assert!(listed.starts_with("* down"), "{listed}");
    run("use local", "").await.unwrap();
    run("rm down", "").await.unwrap();
    let last = run("rm local", "").await;
    assert!(matches!(last, Err(DesktopError::LastProfile(_))));
}

#[test]
fn cli_changes_reach_the_running_launcher_live() {
    let desktop = Desktop::new();
    let (services, recall) = desktop.launch(None);
    let switcher = services.profiles();
    desktop.runtime.block_on(async {
        let vault = LiveServer::start_with_token(TOKEN).await;
        let secret = vault.create_text("behind a token").await;
        let shared = desktop.work.create_text("at work").await;
        wait_for(&recall, |state| {
            state.connection == ConnectionStatus::Connected
        })
        .await;
        let home_session = recall.state().session;

        let add = format!("add vault --url {} --token-stdin", vault.url);
        desktop.sinus(&add, TOKEN).await.unwrap();
        assert!(switcher.get("vault").is_some());
        assert_eq!(recall.state().session, home_session);

        desktop.sinus("use vault", "").await.unwrap();
        let live = wait_for(&recall, |state| !state.items.is_empty()).await;
        assert_eq!(
            (live.profile.as_str(), &live.items[0].id),
            ("vault", &secret)
        );

        let edit = format!("edit vault --url {} --auth-none", desktop.work.url);
        desktop.sinus(&edit, "").await.unwrap();
        let moved = wait_for(&recall, |state| !state.items.is_empty()).await;
        assert_eq!(
            (moved.profile.as_str(), &moved.items[0].id),
            ("vault", &shared)
        );
        assert!(moved.session > live.session);

        desktop.sinus("use locked", "").await.unwrap();
        let locked = wait_for(&recall, |state| {
            matches!(&state.connection, ConnectionStatus::Error(message)
                if message.contains("SINUS_TEST_ABSENT_TOKEN"))
        })
        .await;
        assert_eq!(locked.profile, "locked");
        desktop.sinus("rm locked", "").await.unwrap();
        let recovered = wait_for(&recall, |state| {
            state.connection == ConnectionStatus::Connected
        })
        .await;
        assert_eq!(recovered.profile, "home");
        assert_eq!(switcher.profiles().len(), 3);

        std::fs::write(desktop.config_path(), "not toml at all").unwrap();
        let broken = reload_profiles(&desktop.socket()).await;
        assert!(matches!(broken, Err(DesktopError::Rejected(_))));
        assert_eq!(recall.state().session, recovered.session);
        assert_eq!(switcher.profiles().len(), 3);
    });
    services.join();
}

#[test]
fn profile_override_survives_reloads_until_it_is_removed() {
    let desktop = Desktop::new();
    let (services, recall) = desktop.launch(Some("work"));
    desktop.runtime.block_on(async {
        let session = recall.state().session;
        desktop.sinus("use locked", "").await.unwrap();
        assert_eq!(recall.state().session, session);

        let at_home = desktop.home.create_text("at home").await;
        let edit = format!("edit work --url {}", desktop.home.url);
        desktop.sinus(&edit, "").await.unwrap();
        let edited = wait_for(&recall, |state| !state.items.is_empty()).await;
        assert_eq!(
            (edited.profile.as_str(), &edited.items[0].id),
            ("work", &at_home)
        );

        let work = services.profiles().get("work").unwrap();
        let renamed = services
            .profiles()
            .upsert(Some("work".into()), "office".into(), work, true)
            .await;
        assert_eq!(renamed.unwrap(), SaveOutcome::Activated);
        assert_eq!(recall.state().profile, "office");
        assert_eq!(desktop.saved_profile(), "locked");

        desktop.sinus("use home", "").await.unwrap();
        assert_eq!(recall.state().profile, "office");
        desktop.sinus("rm office", "").await.unwrap();
        assert_eq!(recall.state().profile, "home");
    });
    services.join();
}

#[test]
fn launcher_saves_renames_tests_and_removes_profiles() {
    let desktop = Desktop::new();
    let (services, recall) = desktop.launch(None);
    let profiles = services.profiles();
    desktop.runtime.block_on(async {
        let vault = LiveServer::start_with_token(TOKEN).await;
        let bearer = |token: &str| {
            let token = token.to_string();
            remote(&vault.url, RemoteAuth::Bearer { token })
        };
        let check = profiles.test_connection(bearer(TOKEN)).await.unwrap();
        assert_eq!(
            (check.auth_plugin.as_str(), check.actor_id.as_str()),
            ("auth-token", "local")
        );
        let denied = profiles.test_connection(bearer("wrong")).await;
        assert!(matches!(denied, Err(DesktopError::Unauthorized { .. })));

        let save = async |original: Option<&str>, name: &str, profile, activate| {
            let original = original.map(str::to_string);
            profiles
                .upsert(original, name.to_string(), profile, activate)
                .await
        };
        let added = save(None, "vault", bearer(TOKEN), true).await.unwrap();
        assert_eq!(added, SaveOutcome::Activated);
        assert_eq!(
            (recall.state().profile, desktop.saved_profile()),
            ("vault".to_string(), "vault".to_string())
        );

        for (original, name) in [(None, "home"), (Some("vault"), "home")] {
            let taken = save(original, name, bearer(TOKEN), true).await;
            assert!(matches!(taken, Err(DesktopError::DuplicateProfile(_))));
        }
        for name in ["", "my vault"] {
            let invalid = save(None, name, bearer(TOKEN), false).await;
            assert!(matches!(invalid, Err(DesktopError::InvalidProfileName(_))));
        }
        let gone = save(Some("nope"), "nope", bearer(TOKEN), false).await;
        assert!(matches!(gone, Err(DesktopError::UnknownProfile { .. })));

        let renamed = save(Some("vault"), "safe", bearer(TOKEN), true).await;
        assert_eq!(renamed.unwrap(), SaveOutcome::Activated);
        assert_eq!(recall.state().profile, "safe");
        assert_eq!(desktop.saved_profile(), "safe");
        assert_eq!(profiles.get("vault"), None);

        let env = "SINUS_TEST_ABSENT_TOKEN".to_string();
        let keyless = remote(&vault.url, RemoteAuth::BearerEnv { env });
        let unusable = save(None, "keyless", keyless, true).await.unwrap();
        assert!(matches!(unusable, SaveOutcome::Unusable(_)));
        assert_eq!(recall.state().profile, "safe");

        for name in ["keyless", "locked", "work"] {
            assert_eq!(profiles.remove(name.into()).await.unwrap(), "safe");
        }
        assert_eq!(profiles.remove("safe".into()).await.unwrap(), "home");
        assert_eq!(recall.state().profile, "home");
        let last = profiles.remove("home".into()).await;
        assert!(matches!(last, Err(DesktopError::LastProfile(_))));
        assert_eq!(profiles.profiles().len(), 1);
    });
    services.join();
}
