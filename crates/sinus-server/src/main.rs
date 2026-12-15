use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use sinus_core::BlobStore;
use sinus_plugin_rt::{PluginRegistry, PluginTarget, RuntimeConfig, generate_luau_sdk};
use sinus_server::config::{expand_home, home_dir};
use sinus_server::{
    AppSettings, AppState, ServerConfig, ServerHostBridge, Stores, build_router, bundled_plugins,
    run_startup_recovery, spawn_worker,
};
use sinus_storage::{LocalFsBlobStore, SqliteStorage};
use tracing_subscriber::EnvFilter;

const USAGE: &str = "Usage: sinus-server [--config <path>] [--bind <addr>] [--data-dir <dir>]
       sinus-server --emit-sdk <path>";

#[derive(Debug, Default)]
struct CliArgs {
    config: Option<PathBuf>,
    bind: Option<SocketAddr>,
    data_dir: Option<PathBuf>,
    emit_sdk: Option<PathBuf>,
    help: bool,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<CliArgs, String> {
    let mut parsed = CliArgs::default();
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_string(), Some(value.to_string()))
            }
            _ => (arg.clone(), None),
        };

        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| iter.next())
                .ok_or_else(|| format!("missing value for {name}"))
        };

        match flag.as_str() {
            "--config" | "-c" => parsed.config = Some(PathBuf::from(value("--config")?)),
            "--bind" => {
                let raw = value("--bind")?;
                parsed.bind = Some(
                    raw.parse()
                        .map_err(|e| format!("invalid --bind address {raw}: {e}"))?,
                );
            }
            "--data-dir" => parsed.data_dir = Some(PathBuf::from(value("--data-dir")?)),
            "--emit-sdk" => parsed.emit_sdk = Some(PathBuf::from(value("--emit-sdk")?)),
            "--help" | "-h" => parsed.help = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(parsed)
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {err}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if args.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }

    let result = match &args.emit_sdk {
        Some(path) => emit_sdk(&expand_home(path, home_dir().as_deref())),
        None => run(args).await,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!("{err}");
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn emit_sdk(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    std::fs::write(path, generate_luau_sdk())
        .map_err(|e| format!("failed to write {}: {e}", path.display()))
}

async fn run(args: CliArgs) -> Result<(), String> {
    let mut config = ServerConfig::load(args.config.as_deref()).map_err(|e| e.to_string())?;
    if let Some(bind) = args.bind {
        config.server.bind = bind;
    }
    if let Some(data_dir) = args.data_dir {
        config.set_data_dir(&data_dir);
    }

    let blobs_dir = config.blobs_dir();
    std::fs::create_dir_all(&blobs_dir)
        .map_err(|e| format!("failed to create {}: {e}", blobs_dir.display()))?;

    let database_url = format!("sqlite://{}", config.database_path().display());
    let db = Arc::new(
        SqliteStorage::connect(&database_url)
            .await
            .map_err(|e| format!("failed to open database: {e}"))?,
    );
    let blob_store: Arc<dyn BlobStore> = Arc::new(LocalFsBlobStore::new(blobs_dir));
    let stores = Stores::from_sqlite(&db, blob_store);

    if config.plugins.hot_reload {
        tracing::warn!(
            "plugins.hot_reload is not supported by this build; restart to reload plugins"
        );
    }

    let host = Arc::new(ServerHostBridge::new(&stores));
    let enabled = config.effective_enabled_plugins();
    let registry = PluginRegistry::load(
        RuntimeConfig {
            embedded_plugins: bundled_plugins(),
            plugin_dirs: config.plugins.dirs,
            enabled: Some(enabled),
            target: PluginTarget::Server,
            plugin_configs: config.plugins.config,
            ..RuntimeConfig::default()
        },
        host,
    )
    .map_err(|e| format!("failed to load plugins: {e}"))?;

    let state = AppState::new(
        stores,
        registry,
        AppSettings {
            auth_plugin: config.auth.plugin.clone(),
            max_upload_bytes: config.server.max_upload_bytes,
            worker: config.worker,
        },
    )
    .map_err(|e| e.to_string())?;

    run_startup_recovery(&state)
        .await
        .map_err(|e| format!("startup recovery failed: {e}"))?;

    let worker = spawn_worker(state.clone(), state.shutdown_receiver());

    let listener = tokio::net::TcpListener::bind(config.server.bind)
        .await
        .map_err(|e| format!("failed to bind {}: {e}", config.server.bind))?;
    tracing::info!(
        addr = %config.server.bind,
        data_dir = %config.server.data_dir.display(),
        auth = %config.auth.plugin,
        plugins = ?state.registry().enabled_ids(),
        "sinus-server listening"
    );

    let shutdown_state = state.clone();
    let served = axum::serve(listener, build_router(state.clone()))
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            tracing::info!("shutdown requested");
            shutdown_state.begin_shutdown();
        })
        .await;

    state.begin_shutdown();
    if let Err(err) = worker.await {
        tracing::error!(error = %err, "worker task panicked");
    }

    served.map_err(|e| format!("server error: {e}"))
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %err, "failed to listen for ctrl-c");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                tracing::error!(error = %err, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_separate_and_inline_flag_values() {
        let parsed = parse_args(args(&[
            "--config",
            "/etc/sinus.toml",
            "--bind=0.0.0.0:8080",
            "--data-dir",
            "/srv/sinus",
            "--emit-sdk=~/plugins/demo/sinus.luau",
        ]))
        .unwrap();
        assert_eq!(
            (parsed.config, parsed.bind, parsed.data_dir, parsed.emit_sdk),
            (
                Some(PathBuf::from("/etc/sinus.toml")),
                Some("0.0.0.0:8080".parse().unwrap()),
                Some(PathBuf::from("/srv/sinus")),
                Some(PathBuf::from("~/plugins/demo/sinus.luau")),
            )
        );
    }

    #[test]
    fn rejects_unknown_flags_and_missing_values() {
        assert!(parse_args(args(&["--nope"])).is_err());
        assert!(parse_args(args(&["--bind"])).is_err());
        assert!(parse_args(args(&["--bind", "not-an-addr"])).is_err());
        assert!(parse_args(args(&["--emit-sdk"])).is_err());
    }

    #[test]
    fn emit_sdk_writes_generated_source_and_creates_missing_parents() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("plugins/demo/sinus.luau");
        emit_sdk(&target).unwrap();
        assert_eq!(
            std::fs::read_to_string(target).unwrap(),
            generate_luau_sdk()
        );
    }
}
