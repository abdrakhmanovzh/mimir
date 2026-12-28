use std::fs;

use mimir_platform::{
    DesktopConfig, DesktopPluginsConfig, LocalServerConfig, PlatformError, ProfileConfig,
};
use serde_json::json;

#[cfg(unix)]
mod ipc {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use mimir_platform::{IpcCommand, IpcResponse, IpcServer, PlatformError, send_command};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{UnixSocket, UnixStream};
    use tokio::sync::Notify;

    const LIMIT: Duration = Duration::from_secs(2);

    #[tokio::test]
    async fn serves_commands_until_quit_and_guards_the_live_instance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mimir/ipc.sock");
        let server = IpcServer::bind(&path).await.unwrap();
        let mode = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode(&path) & 0o777, 0o600);
        assert_eq!(mode(path.parent().unwrap()) & 0o777, 0o700);

        let received = Arc::new(Mutex::new(Vec::new()));
        let quit = Arc::new(Notify::new());
        let serving = tokio::spawn({
            let (received, quit) = (Arc::clone(&received), Arc::clone(&quit));
            async move {
                let shutdown = Arc::clone(&quit);
                let handler = move |command| {
                    received.lock().unwrap().push(command);
                    let quit = Arc::clone(&quit);
                    async move {
                        match command {
                            IpcCommand::CaptureScreenshot => IpcResponse::Error {
                                message: "no display".into(),
                            },
                            IpcCommand::Quit => {
                                quit.notify_one();
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                IpcResponse::Ok
                            }
                            _ => IpcResponse::Ok,
                        }
                    }
                };
                server.serve(handler, shutdown.notified()).await;
            }
        });

        let _silent_client = UnixStream::connect(&path).await.unwrap();
        let mut malformed_client = UnixStream::connect(&path).await.unwrap();
        malformed_client
            .write_all(b"GET / HTTP/1.1\n")
            .await
            .unwrap();
        let mut rejection = String::new();
        malformed_client
            .read_to_string(&mut rejection)
            .await
            .unwrap();
        assert!(rejection.contains("invalid command"), "{rejection}");

        assert_eq!(
            send_command(&path, IpcCommand::Toggle, LIMIT)
                .await
                .unwrap(),
            IpcResponse::Ok
        );
        assert_eq!(
            send_command(&path, IpcCommand::CaptureScreenshot, LIMIT)
                .await
                .unwrap(),
            IpcResponse::Error {
                message: "no display".into()
            }
        );

        let conflict = IpcServer::bind(&path).await.unwrap_err();
        assert!(
            matches!(&conflict, PlatformError::Ipc(message) if message == "another mimir instance is already running"),
            "{conflict}"
        );

        assert_eq!(
            send_command(&path, IpcCommand::Quit, LIMIT).await.unwrap(),
            IpcResponse::Ok
        );
        serving.await.unwrap();
        assert_eq!(
            *received.lock().unwrap(),
            [
                IpcCommand::Toggle,
                IpcCommand::CaptureScreenshot,
                IpcCommand::Quit
            ]
        );
        assert!(!path.exists());
        assert!(matches!(
            send_command(&path, IpcCommand::Toggle, LIMIT).await,
            Err(PlatformError::NotRunning { .. })
        ));
    }

    #[tokio::test]
    async fn bind_recovers_stale_sockets_without_clobbering_anything_else() {
        let dir = tempfile::tempdir().unwrap();

        let stale = dir.path().join("stale.sock");
        let never_listening = UnixSocket::new_stream().unwrap();
        never_listening.bind(&stale).unwrap();
        assert!(matches!(
            send_command(&stale, IpcCommand::Show, LIMIT).await,
            Err(PlatformError::NotRunning { .. })
        ));
        let server = IpcServer::bind(&stale).await.unwrap();
        let (accepted, response) = tokio::join!(
            async {
                let (command, responder) = server.accept_one().await.unwrap();
                responder.respond(&IpcResponse::Ok).await.unwrap();
                command
            },
            send_command(&stale, IpcCommand::Show, LIMIT)
        );
        assert_eq!(
            (accepted, response.unwrap()),
            (IpcCommand::Show, IpcResponse::Ok)
        );

        let foreign = dir.path().join("foreign.sock");
        let listener = UnixListener::bind(&foreign).unwrap();
        assert!(IpcServer::bind(&foreign).await.is_err());
        assert!(foreign.exists());
        drop(listener);

        let document = dir.path().join("notes.txt");
        fs::write(&document, "keep me").unwrap();
        assert!(IpcServer::bind(&document).await.is_err());
        assert_eq!(fs::read_to_string(&document).unwrap(), "keep me");
    }

    #[tokio::test]
    async fn send_command_gives_up_on_an_unresponsive_instance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hung.sock");
        let _listener = UnixListener::bind(&path).unwrap();

        let err = send_command(&path, IpcCommand::Toggle, Duration::from_millis(50))
            .await
            .unwrap_err();

        assert!(matches!(err, PlatformError::Ipc(_)), "{err}");
    }
}

#[cfg(unix)]
mod server {
    use std::fs;
    use std::net::{SocketAddr, TcpListener};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use axum::Router;
    use axum::routing::get;
    use mimir_platform::{LocalServerConfig, ManagedServer, PlatformError};
    use tokio::net::TcpStream;
    use tokio::signal::unix::{SignalKind, signal};

    fn health_router() -> Router {
        Router::new().route("/v1/health", get(|| async { "ok" }))
    }

    fn unused_addr() -> SocketAddr {
        let offset = u16::try_from(std::process::id() % 10_000).unwrap();
        (20_000 + offset..32_000)
            .map(|port| SocketAddr::from(([127, 0, 0, 1], port)))
            .find(|addr| TcpListener::bind(addr).is_ok())
            .unwrap()
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    #[tokio::test]
    async fn attaches_to_a_running_server_and_leaves_it_running() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, health_router()).await });
        let config = LocalServerConfig {
            bind,
            server_bin: Some("/nonexistent/mimir-server".into()),
            ..LocalServerConfig::default()
        };

        let attached = ManagedServer::ensure_running(&config).await.unwrap();
        assert!(!attached.is_owned());
        attached.shutdown().await.unwrap();

        let reattached = ManagedServer::ensure_running(&config).await.unwrap();
        assert!(!reattached.is_owned());
    }

    #[tokio::test]
    async fn spawns_a_healthy_child_and_stops_it_gracefully() {
        let data_dir = tempfile::tempdir().unwrap();
        fs::write(
            data_dir.path().join("test-binary"),
            std::env::current_exe().unwrap().to_str().unwrap(),
        )
        .unwrap();
        let config = LocalServerConfig {
            bind: unused_addr(),
            data_dir: Some(data_dir.path().to_path_buf()),
            server_bin: Some(fixture("fake-server.sh")),
            ..LocalServerConfig::default()
        };

        let server = ManagedServer::ensure_running(&config).await.unwrap();
        assert!(server.is_owned());
        assert_eq!(server.base_url(), format!("http://{}", config.bind));
        TcpStream::connect(config.bind).await.unwrap();

        server.shutdown().await.unwrap();
        assert!(data_dir.path().join("stopped-gracefully").exists());
        assert!(TcpStream::connect(config.bind).await.is_err());
    }

    #[tokio::test]
    async fn reports_stderr_immediately_when_the_child_exits_early() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, Router::new()).await });
        let config = LocalServerConfig {
            bind,
            server_bin: Some(fixture("failing-server.sh")),
            startup_timeout_ms: 30_000,
            ..LocalServerConfig::default()
        };

        let started = Instant::now();
        let err = ManagedServer::ensure_running(&config).await.unwrap_err();

        assert!(
            matches!(&err, PlatformError::ServerStartup(message) if message.contains("database is locked")),
            "{err}"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    #[ignore = "helper process launched by fixtures/fake-server.sh"]
    async fn fake_server_process() {
        let (Ok(bind), Ok(data_dir)) = (
            std::env::var("MIMIR_FAKE_SERVER_BIND"),
            std::env::var("MIMIR_FAKE_SERVER_DATA_DIR"),
        ) else {
            return;
        };
        let mut terminate = signal(SignalKind::terminate()).unwrap();
        let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
        axum::serve(listener, health_router())
            .with_graceful_shutdown(async move {
                terminate.recv().await;
            })
            .await
            .unwrap();
        fs::write(Path::new(&data_dir).join("stopped-gracefully"), "").unwrap();
    }
}

#[test]
fn desktop_config_persists_profile_switches_and_expands_home() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/desktop.toml");
    let mut config = DesktopConfig::from_toml_str(
        r#"
        [profiles.local]
        mode = "local_managed"
        data_dir = "~/vault"

        [profiles.vps]
        mode = "remote"
        base_url = "https://vault.example.com/"
        auth = { type = "header_env", name = "x-api-key", env = "MIMIR_KEY" }
        "#,
    )
    .unwrap();
    assert_eq!(
        config.active().unwrap(),
        (
            "local",
            &ProfileConfig::LocalManaged(LocalServerConfig {
                data_dir: std::env::home_dir().map(|home| home.join("vault")),
                ..LocalServerConfig::default()
            })
        )
    );
    config.save(&path).unwrap();

    config.active_profile = "vps".into();
    config.save(&path).unwrap();

    let reloaded = DesktopConfig::load(Some(&path)).unwrap();
    assert_eq!(reloaded, config);
    let (name, profile) = reloaded.active().unwrap();
    assert_eq!(
        (name, profile.base_url().as_str()),
        ("vps", "https://vault.example.com")
    );
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);

    let mut dangling = reloaded;
    dangling.active_profile = "missing".into();
    assert!(dangling.save(&path).is_err());
    assert_eq!(DesktopConfig::load(Some(&path)).unwrap(), config);
}

#[test]
fn desktop_config_round_trips_plugins_and_omits_them_when_unused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("desktop.toml");

    DesktopConfig::default().save(&path).unwrap();
    let untouched = fs::read_to_string(&path).unwrap();
    assert!(!untouched.contains("plugins"), "{untouched}");
    assert_eq!(
        DesktopConfig::load(Some(&path)).unwrap().plugins,
        DesktopPluginsConfig::default()
    );

    let config = DesktopConfig::from_toml_str(
        r#"
        [plugins]
        dirs = ["~/mimir-plugins", "/opt/plugins"]
        enabled = ["quick-note"]

        [plugins.config.quick-note]
        prefix = "todo"
        limit = 3
        ratio = 0.5
        tags = ["inbox", "todo"]
        "#,
    )
    .unwrap();
    let home = std::env::home_dir().unwrap();
    assert_eq!(
        config.plugins.dirs,
        [home.join("mimir-plugins"), "/opt/plugins".into()]
    );
    assert_eq!(config.plugins.enabled, Some(vec!["quick-note".into()]));
    assert_eq!(
        json!(config.plugins.config["quick-note"]),
        json!({ "prefix": "todo", "limit": 3, "ratio": 0.5, "tags": ["inbox", "todo"] })
    );
    config.save(&path).unwrap();
    assert_eq!(DesktopConfig::load(Some(&path)).unwrap(), config);

    let none_enabled = DesktopConfig {
        plugins: DesktopPluginsConfig {
            enabled: Some(vec![]),
            ..DesktopPluginsConfig::default()
        },
        ..DesktopConfig::default()
    };
    none_enabled.save(&path).unwrap();
    assert_eq!(DesktopConfig::load(Some(&path)).unwrap(), none_enabled);
}

#[cfg(unix)]
#[test]
fn desktop_config_with_secrets_is_private_and_keeps_symlinks() {
    use std::os::unix::fs::PermissionsExt;

    use mimir_platform::{RemoteAuth, RemoteProfileConfig};

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("dotfiles.toml");
    let link = dir.path().join("desktop.toml");
    fs::write(&target, "").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let mut config = DesktopConfig::load(Some(&link)).unwrap();
    let remote = ProfileConfig::Remote(RemoteProfileConfig {
        base_url: "https://vault.example.com".into(),
        auth: RemoteAuth::Bearer {
            token: "top-secret".into(),
        },
    });
    assert!(!format!("{remote:?}").contains("top-secret"));
    config.profiles.insert("vps".into(), remote);

    config.save(&link).unwrap();

    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(DesktopConfig::load(Some(&target)).unwrap(), config);
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

const EXISTING_SERVER_CONFIG: &str = r#"
[server]
max_upload_bytes = 1024

[auth]
plugin = "auth-token"

[plugins]
dirs = ["/opt/plugins"]
enabled = ["auth-token", "my-plugin"]

[plugins.config.auth-token]
token_env = "VAULT_TOKEN"

[plugins.config.classifier-system1]
api_key = "old"
categories = ["work", "other"]
max_prompt_chars = 100
"#;

#[cfg(unix)]
#[test]
fn ai_settings_edit_only_the_classifier_and_stay_private() {
    use std::os::unix::fs::PermissionsExt;

    use mimir_platform::{
        AiClassifierSettings, DEFAULT_AI_PROTOCOL, load_ai_settings, save_ai_settings,
    };

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mimir/mimir.toml");
    let read = || -> toml::Table { fs::read_to_string(&path).unwrap().parse().unwrap() };
    let direct = AiClassifierSettings {
        enabled: true,
        protocol: "in-house-v2".into(),
        base_url: "https://api.example.com/v1".into(),
        model: "decision-1".into(),
        api_key: Some("sk-secret".into()),
        api_key_env: None,
        tags: vec!["rust".into(), "gpui".into()],
        tag_threshold: 0.875,
        tag_descriptions: [].into(),
    };
    assert!(!format!("{direct:?}").contains("sk-secret"));
    assert_eq!(
        load_ai_settings(&path).unwrap(),
        AiClassifierSettings::default()
    );

    let untidy = AiClassifierSettings {
        tags: ["Rust", " rust", "GPUI", " "].map(String::from).into(),
        ..direct.clone()
    };
    save_ai_settings(&path, &untidy).unwrap();
    assert_eq!(load_ai_settings(&path).unwrap(), direct);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        read()["plugins"]["enabled"],
        toml::Value::from(vec!["auth-none", "extractor-web", "classifier-system1"])
    );

    fs::write(&path, EXISTING_SERVER_CONFIG).unwrap();
    let loaded = load_ai_settings(&path).unwrap();
    assert_eq!(
        (loaded.enabled, loaded.protocol.as_str()),
        (false, DEFAULT_AI_PROTOCOL)
    );
    let mut expected = read();
    let disabled = AiClassifierSettings {
        enabled: false,
        api_key: None,
        api_key_env: Some("AI_KEY".into()),
        tags: Vec::new(),
        ..direct
    };
    let enabled = AiClassifierSettings {
        enabled: true,
        ..disabled.clone()
    };
    expected["plugins"]["config"]["classifier-system1"] = toml::toml! {
        protocol = "in-house-v2"
        base_url = "https://api.example.com/v1"
        model = "decision-1"
        api_key_env = "AI_KEY"
        tags = []
        tag_threshold = 0.875
        max_prompt_chars = 100
    }
    .into();
    for (settings, plugins) in [
        (
            &enabled,
            vec![
                "auth-token",
                "my-plugin",
                "extractor-web",
                "classifier-system1",
            ],
        ),
        (&disabled, vec!["auth-token", "my-plugin", "extractor-web"]),
    ] {
        save_ai_settings(&path, settings).unwrap();
        expected["plugins"]["enabled"] = plugins.into();
        assert_eq!(read(), expected);
        assert_eq!(&load_ai_settings(&path).unwrap(), settings);
    }
}

#[test]
fn tag_descriptions_are_tidied_kept_and_removed_with_the_last_one() {
    use mimir_platform::{
        AiClassifierSettings, TagDescription, load_ai_settings, save_ai_settings,
    };

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mimir.toml");
    let saved_table = || {
        let table: toml::Table = fs::read_to_string(&path).unwrap().parse().unwrap();
        table["plugins"]["config"]["classifier-system1"]
            .get("tag_descriptions")
            .cloned()
    };
    let described = |true_description: &str, false_description: &str| TagDescription {
        true_description: true_description.into(),
        false_description: false_description.into(),
    };
    let untidy = AiClassifierSettings {
        tag_descriptions: [
            (
                " GPUI ".to_string(),
                described(" About GPUI ", "Only a GPUI window\n"),
            ),
            ("tea".to_string(), described("About tea", " ")),
            ("rust".to_string(), TagDescription::default()),
        ]
        .into(),
        ..AiClassifierSettings::default()
    };
    save_ai_settings(&path, &untidy).unwrap();
    assert_eq!(
        saved_table(),
        Some(
            toml::toml! {
                gpui = { true_description = "About GPUI", false_description = "Only a GPUI window" }
                tea = { true_description = "About tea" }
            }
            .into()
        )
    );

    let loaded = load_ai_settings(&path).unwrap();
    assert_eq!(
        loaded.tag_descriptions,
        [
            (
                "gpui".to_string(),
                described("About GPUI", "Only a GPUI window")
            ),
            ("tea".to_string(), described("About tea", "")),
        ]
        .into()
    );
    let undescribed = AiClassifierSettings {
        tag_descriptions: [].into(),
        ..loaded
    };
    save_ai_settings(&path, &undescribed).unwrap();
    assert_eq!(saved_table(), None);
}

#[cfg(unix)]
#[test]
fn gardener_settings_edit_only_the_gardener_and_stay_private() {
    use std::os::unix::fs::PermissionsExt;

    use mimir_platform::{
        AiClassifierSettings, GardenerSettings, load_ai_settings, load_gardener_settings,
        save_ai_settings, save_gardener_settings,
    };

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mimir/mimir.toml");
    let read = || -> toml::Table { fs::read_to_string(&path).unwrap().parse().unwrap() };
    let gardener = GardenerSettings {
        enabled: true,
        llm_plugin: None,
        base_url: "https://api.example.com/v1".into(),
        model: "thinker-1".into(),
        api_key: Some("sk-secret".into()),
        api_key_env: None,
        max_items: 25,
    };
    assert!(!format!("{gardener:?}").contains("sk-secret"));
    assert_eq!(
        load_gardener_settings(&path).unwrap(),
        GardenerSettings::default()
    );

    save_gardener_settings(&path, &gardener).unwrap();
    assert_eq!(load_gardener_settings(&path).unwrap(), gardener);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        read()["plugins"]["enabled"],
        toml::Value::from(vec!["auth-none", "extractor-web", "taxonomy-gardener"])
    );

    fs::write(
        &path,
        format!("{EXISTING_SERVER_CONFIG}\n[plugins.config.taxonomy-gardener]\ntimeout_ms = 5\n"),
    )
    .unwrap();
    let classifier = AiClassifierSettings {
        enabled: true,
        ..load_ai_settings(&path).unwrap()
    };
    save_ai_settings(&path, &classifier).unwrap();
    let mut expected = read();
    expected["plugins"]["config"]["taxonomy-gardener"] = toml::toml! {
        base_url = "https://api.example.com/v1"
        model = "thinker-1"
        api_key_env = "GARDEN_KEY"
        max_items = 25
        timeout_ms = 5
    }
    .into();
    let others = [
        "auth-token",
        "my-plugin",
        "extractor-web",
        "classifier-system1",
    ];
    for (enabled, plugins) in [
        (true, [&others[..], &["taxonomy-gardener"]].concat()),
        (false, others.to_vec()),
    ] {
        let settings = GardenerSettings {
            enabled,
            api_key: None,
            api_key_env: Some("GARDEN_KEY".into()),
            ..gardener.clone()
        };
        save_gardener_settings(&path, &settings).unwrap();
        expected["plugins"]["enabled"] = plugins.into();
        assert_eq!(read(), expected);
        assert_eq!(load_gardener_settings(&path).unwrap(), settings);
        assert_eq!(load_ai_settings(&path).unwrap(), classifier);
    }

    let delegated = GardenerSettings {
        llm_plugin: Some("llm-openai".into()),
        ..load_gardener_settings(&path).unwrap()
    };
    save_gardener_settings(&path, &delegated).unwrap();
    assert_eq!(load_gardener_settings(&path).unwrap(), delegated);
    let direct = GardenerSettings {
        llm_plugin: Some(" ".into()),
        ..delegated
    };
    save_gardener_settings(&path, &direct).unwrap();
    assert_eq!(read(), expected);
}

#[test]
fn gardener_settings_default_to_the_bundled_manifest_and_bad_ones_are_rejected() {
    use mimir_platform::{GardenerSettings, load_gardener_settings, save_gardener_settings};

    let manifest: serde_json::Value = serde_json::from_str(include_str!(
        "../../../plugins/taxonomy-gardener/mimir-plugin.json"
    ))
    .unwrap();
    let schema = &manifest["config_schema"];
    let defaults = GardenerSettings::default();
    assert_eq!(
        serde_json::json!([defaults.base_url, defaults.model, defaults.max_items]),
        serde_json::json!([
            schema["base_url"]["default"],
            schema["model"]["default"],
            schema["max_items"]["default"]
        ])
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mimir.toml");
    for invalid in [
        GardenerSettings {
            base_url: "localhost:11434".into(),
            ..defaults.clone()
        },
        GardenerSettings {
            model: " ".into(),
            ..defaults.clone()
        },
        GardenerSettings {
            max_items: 0,
            ..defaults.clone()
        },
        GardenerSettings {
            max_items: 101,
            ..defaults
        },
    ] {
        assert!(
            save_gardener_settings(&path, &invalid).is_err(),
            "{invalid:?}"
        );
    }
    assert!(!path.exists());

    for value in ["0", "101", "-1", "2.5", "\"40\""] {
        fs::write(
            &path,
            format!("[plugins.config.taxonomy-gardener]\nmax_items = {value}\n"),
        )
        .unwrap();
        let error = load_gardener_settings(&path).unwrap_err();
        assert!(
            matches!(&error, PlatformError::ServerConfig { message, .. } if message.contains("max_items")),
            "{value}: {error}"
        );
    }
}

#[test]
fn invalid_ai_settings_are_not_saved() {
    use mimir_platform::{AiClassifierSettings, save_ai_settings};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mimir.toml");
    for invalid in [
        AiClassifierSettings {
            base_url: "localhost:11434".into(),
            ..AiClassifierSettings::default()
        },
        AiClassifierSettings {
            protocol: " ".into(),
            ..AiClassifierSettings::default()
        },
        AiClassifierSettings {
            model: " ".into(),
            ..AiClassifierSettings::default()
        },
        AiClassifierSettings {
            tag_threshold: 1.01,
            ..AiClassifierSettings::default()
        },
        AiClassifierSettings {
            tag_threshold: f64::NAN,
            ..AiClassifierSettings::default()
        },
    ] {
        assert!(save_ai_settings(&path, &invalid).is_err(), "{invalid:?}");
    }
    assert!(!path.exists());
}

#[test]
fn ai_labels_default_to_the_bundled_manifest_and_bad_ones_are_reported() {
    use mimir_platform::{AiClassifierSettings, load_ai_settings};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mimir.toml");
    let manifest: serde_json::Value = serde_json::from_str(include_str!(
        "../../../plugins/classifier-system1/mimir-plugin.json"
    ))
    .unwrap();
    let schema = &manifest["config_schema"];
    let defaults = AiClassifierSettings::default();
    assert_eq!(
        serde_json::json!([[], defaults.tags, defaults.tag_threshold]),
        serde_json::json!([
            schema["categories"]["default"],
            schema["tags"]["default"],
            schema["tag_threshold"]["default"]
        ])
    );

    let load = |line: &str| {
        fs::write(
            &path,
            format!("[plugins.config.classifier-system1]\n{line}\n"),
        )
        .unwrap();
        load_ai_settings(&path)
    };
    assert_eq!(
        load("categories = \"work\"\ntags = [\" Rust\", \"rust\", \"\"]\ntag_threshold = 1")
            .unwrap(),
        AiClassifierSettings {
            tags: vec!["rust".into()],
            tag_threshold: 1.0,
            ..defaults
        }
    );
    for (line, key) in [
        ("tags = [\"rust\", true]", "tags"),
        ("tag_threshold = \"0.8\"", "tag_threshold"),
        ("tag_threshold = -0.1", "tag_threshold"),
        ("tag_threshold = 2", "tag_threshold"),
        ("tag_threshold = nan", "tag_threshold"),
        ("tag_descriptions = []", "tag_descriptions"),
        (
            "tag_descriptions.rust = \"crates\"",
            "tag_descriptions.rust",
        ),
        (
            "tag_descriptions.rust.true_description = 1",
            "tag_descriptions.rust",
        ),
    ] {
        let error = load(line).unwrap_err();
        assert!(
            matches!(&error, PlatformError::ServerConfig { message, .. } if message.contains(key)),
            "{line}: {error}"
        );
    }
}

#[test]
fn unreadable_ai_settings_are_reported_without_leaking_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mimir.toml");
    fs::write(&path, "api_key = \"sk-secret").unwrap();
    let error = mimir_platform::load_ai_settings(&path)
        .unwrap_err()
        .to_string();
    assert!(!error.contains("sk-secret"), "{error}");
}

#[test]
fn desktop_config_rejects_invalid_profiles() {
    let cases = [
        "active_profile = \"missing\"",
        "[profiles.local]\nmode = \"local_managed\"\nstartup_timeout_ms = 0",
        "[profiles.local]\nmode = \"local_managed\"\nbind = \"127.0.0.1:0\"",
        "[profiles.local]\nmode = \"local_managed\"\nprot = 1",
        "[profiles.local]\nmode = \"remote\"\nbase_url = \"ftp://example.com\"",
        "[profiles.local]\nmode = \"remote\"\nbase_url = \"example.com\"",
        "[profiles.local]\nmode = \"remote\"\nbase_url = \"https://a.b\"\nauth = { type = \"bearer\", token = \" \" }",
        "[profiles.local]\nmode = \"remote\"\nbase_url = \"https://a.b\"\nauth = { type = \"bearer_env\", env = \"\" }",
        "[profiles.local]\nmode = \"remote\"\nbase_url = \"https://a.b\"\nauth = { type = \"header_env\", name = \"\", env = \"KEY\" }",
        "[plugins]\ndir = [\"/opt/plugins\"]",
    ];

    for raw in cases {
        assert!(
            matches!(
                DesktopConfig::from_toml_str(raw),
                Err(PlatformError::Config(_))
            ),
            "{raw}"
        );
    }
}

#[cfg(feature = "desktop")]
mod opener {
    use mimir_platform::{PlatformError, open_file, open_url};

    #[test]
    fn open_url_rejects_everything_but_http_urls() {
        for url in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "-flag",
            "--help",
            "/usr/bin/true",
            "https://",
            "",
        ] {
            assert!(
                matches!(open_url(url), Err(PlatformError::Unsupported(_))),
                "{url}"
            );
        }
    }

    #[test]
    fn open_file_rejects_everything_but_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.pdf");
        assert!(matches!(open_file(&missing), Err(PlatformError::Io { .. })));
        assert!(matches!(
            open_file(dir.path()),
            Err(PlatformError::Unsupported(_))
        ));
    }
}
