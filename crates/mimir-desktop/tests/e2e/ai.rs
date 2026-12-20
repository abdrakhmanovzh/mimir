use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use mimir_client_sdk::MimirClient;
use mimir_desktop::ai::commands::run_ai_command;
use mimir_desktop::cli::{Invocation, parse_args};
use mimir_desktop::error::DesktopError;
use mimir_desktop::instance::reload_profiles;
use mimir_desktop::profile::ProfileStore;
use mimir_desktop::recall::{ConnectionStatus, RecallHandle};
use mimir_desktop::services::SwitchOutcome;
use mimir_platform::{load_ai_settings, save_ai_settings};
use mimir_server::ServerConfig;
use tokio::signal::unix::{SignalKind, signal};

use crate::common::{LiveServer, ServerSetup, idle_devices, launch, wait_for};

const API_KEY: &str = "sk-secret";
const CLASSIFIER: &str = "classifier-system1";

async fn mimir_ai(dir: &Path, command: &str, input: &str) -> String {
    let line = format!(
        "ai {command} --config {} --socket {}",
        dir.join("desktop.toml").display(),
        dir.join("ipc.sock").display()
    );
    let Ok(Invocation::Ai(options)) = parse_args(line.split(' ').map(str::to_string)) else {
        panic!("{command:?} is not an ai command");
    };
    run_ai_command(options, &mut input.as_bytes())
        .await
        .unwrap()
}

pub async fn connected_since(recall: &RecallHandle, session: u64) -> u64 {
    wait_for(recall, |state| {
        state.session > session && state.connection == ConnectionStatus::Connected
    })
    .await
    .session
}

async fn has_classifier(client: &MimirClient) -> bool {
    let plugins = client.list_plugins().await.unwrap();
    plugins
        .iter()
        .any(|plugin| plugin.id == CLASSIFIER && plugin.enabled)
}

fn write_configs(dir: &Path, server_config: &Path, bind: SocketAddr, foreign_url: &str) {
    let foreign_addr = foreign_url
        .trim_start_matches("http://")
        .trim_end_matches('/');
    std::fs::write(server_config, "[server]\nmax_upload_bytes = 1048576\n").unwrap();
    std::fs::write(
        dir.join("test-binary"),
        std::env::current_exe().unwrap().to_str().unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("desktop.toml"),
        format!(
            r#"
            active_profile = "local"
            [profiles.local]
            mode = "local_managed"
            bind = "{bind}"
            data_dir = "{dir}"
            config_path = "{config}"
            server_bin = "{fixtures}/managed-server.sh"
            [profiles.attached]
            mode = "local_managed"
            bind = "{foreign_addr}"
            config_path = "{config}"
            [profiles.remote]
            mode = "remote"
            base_url = "{foreign_url}"
            "#,
            dir = dir.display(),
            config = server_config.display(),
            fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"),
        ),
    )
    .unwrap();
}

#[test]
fn ai_settings_reach_the_managed_server_without_showing_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let server_config = dir.path().join("mimir.toml");
    let socket = dir.path().join("ipc.sock");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let foreign = runtime.block_on(LiveServer::start());
    let bind = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap();
    write_configs(dir.path(), &server_config, bind, &foreign.url);
    let profiles = ProfileStore::load(Some(dir.path().join("desktop.toml")), None).unwrap();
    let launched = launch(&socket, profiles, idle_devices());
    let recall = launched.recall;
    let switcher = launched.services.profiles();

    runtime.block_on(async {
        let client = MimirClient::from_url(format!("http://{bind}")).unwrap();
        let first = connected_since(&recall, 0).await;
        assert!(!has_classifier(&client).await);

        let configured = mimir_ai(
            dir.path(),
            "configure --enable --protocol in-house-v2 --url https://ai.example.com/v1 --model eyes --api-key-stdin --tags gpui,tea --tag-threshold 0.875",
            &format!("{API_KEY}\n"),
        )
        .await;
        let second = connected_since(&recall, first).await;
        assert!(has_classifier(&client).await);
        assert_eq!(
            load_ai_settings(&server_config).unwrap().api_key.as_deref(),
            Some(API_KEY)
        );
        let status = mimir_ai(dir.path(), "status", "").await;
        for report in [configured, status] {
            for expected in [
                "enabled",
                "in-house-v2",
                "https://ai.example.com/v1",
                "eyes",
                "saved",
                "gpui, tea",
                "0.875",
            ] {
                assert!(report.contains(expected), "{report}");
            }
            assert!(!report.contains(API_KEY), "{report}");
            assert!(!report.contains("Categories"), "{report}");
        }

        reload_profiles(&socket).await.unwrap();
        assert_eq!(recall.state().session, second);

        let moved = mimir_ai(dir.path(), "configure --url https://other.example.com", "").await;
        assert!(moved.contains("API key was removed"), "{moved}");
        assert!(moved.contains("gpui, tea"), "{moved}");
        let third = connected_since(&recall, second).await;

        let mut settings = load_ai_settings(&server_config).unwrap();
        settings.enabled = false;
        save_ai_settings(&server_config, &settings).unwrap();
        assert!(switcher.restart_managed_server().await.unwrap());
        connected_since(&recall, third).await;
        assert!(!has_classifier(&client).await);

        for (profile, is_attached) in [("attached", true), ("remote", false)] {
            let outcome = switcher.switch(profile.into()).await.unwrap();
            assert_eq!(outcome, SwitchOutcome::Switched);
            wait_for(&recall, |state| {
                state.connection == ConnectionStatus::Connected
            })
            .await;
            let restarted = switcher.restart_managed_server().await;
            assert!(
                matches!(
                    (&restarted, is_attached),
                    (Err(DesktopError::UnmanagedServer), true) | (Ok(false), false)
                ),
                "{profile}: {restarted:?}"
            );
        }
        let enabled = mimir_ai(dir.path(), "enable", "").await;
        assert!(
            enabled.contains("the active profile is remote"),
            "{enabled}"
        );
    });
    launched.services.join();
}

#[tokio::test]
#[ignore = "helper process launched by fixtures/managed-server.sh"]
async fn managed_server_process() {
    let (Ok(bind), Ok(config), Ok(data_dir)) = (
        std::env::var("MIMIR_TEST_SERVER_BIND"),
        std::env::var("MIMIR_TEST_SERVER_CONFIG"),
        std::env::var("MIMIR_TEST_SERVER_DATA"),
    ) else {
        return;
    };
    let mut terminate = signal(SignalKind::terminate()).unwrap();
    let config = ServerConfig::load_from_path(Path::new(&config)).unwrap();
    let _server = LiveServer::serve(ServerSetup {
        bind,
        enabled: config.effective_enabled_plugins(),
        auth_plugin: config.auth.plugin,
        plugin_configs: config.plugins.config,
        data_dir: Some(data_dir.into()),
        runs_jobs: true,
        token: None,
    })
    .await;
    tokio::select! {
        _ = terminate.recv() => {}
        () = tokio::time::sleep(Duration::from_secs(60)) => {}
    }
}
