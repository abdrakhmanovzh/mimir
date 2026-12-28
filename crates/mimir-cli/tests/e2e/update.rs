use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use mimir_platform::{IpcCommand, IpcResponse, IpcServer, Updater};
use mimir_testkit::releases::{ReleaseServer, release_archive, with_checksums};
use serde_json::Value;
use tempfile::TempDir;
use tokio::process::Command;

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const TAG: &str = "v999.0.0";

struct Install {
    dir: TempDir,
    bin: PathBuf,
    api_base: String,
}

impl Install {
    async fn new() -> (Self, ReleaseServer) {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        fs::hard_link(env!("CARGO_BIN_EXE_mimir"), bin.join("mimir")).unwrap();
        for name in ["mimir-server", "mimir-desktop"] {
            fs::write(bin.join(name), "old").unwrap();
        }

        let updater = Updater {
            install_dir: bin.clone(),
            ..Updater::from_env().unwrap()
        };
        let name = updater.asset_name(TAG).unwrap();
        let started = dir.path().join("started");
        let desktop = format!("#!/bin/sh\nprintf '%s' \"$*\" > '{}'\n", started.display());
        let archive = release_archive(
            &name,
            &[
                ("mimir", "new"),
                ("mimir-server", "new"),
                ("mimir-desktop", &desktop),
            ],
        );
        let server = ReleaseServer::start(TAG, with_checksums(&name, archive)).await;
        let api_base = server.url.clone();
        (Self { dir, bin, api_base }, server)
    }

    async fn run(&self, args: &[&str]) -> String {
        let output = Command::new(self.bin.join("mimir"))
            .arg("update")
            .args(args)
            .env("MIMIR_UPDATE_URL", &self.api_base)
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.dir.path().join("config"))
            .env("XDG_DATA_HOME", self.dir.path().join("share"))
            .env("XDG_RUNTIME_DIR", self.dir.path())
            .output()
            .await
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.bin.join(name)).unwrap()
    }
}

#[tokio::test]
async fn update_checks_first_and_then_replaces_the_binaries() {
    let (install, server) = Install::new().await;
    let url = format!("{}/tag/{TAG}", server.url);

    assert_eq!(
        install.run(&["--check"]).await,
        format!("Update available: {CURRENT} -> 999.0.0 ({url})\nRun `mimir update` to install.\n")
    );
    let checked: Value = serde_json::from_str(&install.run(&["--check", "--json"]).await).unwrap();
    assert_eq!(checked["update_available"], true);
    assert_eq!(checked["updated"], false);
    assert_eq!(checked["url"], url);
    assert_eq!(install.read("mimir-server"), "old");

    let updated = install.run(&[]).await;
    assert!(
        updated.starts_with(&format!("Updated mimir {CURRENT} -> 999.0.0\n")),
        "{updated}"
    );
    assert_eq!(install.read("mimir"), "new");
    assert_eq!(install.read("mimir-server"), "new");
    assert!(!install.dir.path().join("started").exists());
}

#[tokio::test]
async fn update_reports_the_current_release_without_installing_it() {
    let (mut install, _) = Install::new().await;
    let tag = format!("v{CURRENT}");
    let server = ReleaseServer::start(&tag, std::collections::BTreeMap::new()).await;
    install.api_base.clone_from(&server.url);
    for args in [&["--check"][..], &[]] {
        assert_eq!(
            install.run(args).await,
            format!("mimir {CURRENT} is up to date\n")
        );
    }
    assert_eq!(install.read("mimir-server"), "old");
}

#[tokio::test]
async fn update_restarts_the_running_desktop_app() {
    let (install, _server) = Install::new().await;
    let ipc = IpcServer::bind(&install.dir.path().join("mimir/ipc.sock"))
        .await
        .unwrap();
    let server_bin = install.bin.join("mimir-server");
    let desktop = tokio::spawn(async move {
        loop {
            let (command, responder) = ipc.accept_one().await.unwrap();
            let installed = fs::read_to_string(&server_bin).unwrap();
            responder.respond(&IpcResponse::Ok).await.unwrap();
            if command == IpcCommand::Quit {
                return installed;
            }
        }
    });

    let updated: Value = serde_json::from_str(&install.run(&["--json"]).await).unwrap();
    assert_eq!(updated["desktop_restarted"], true, "{updated}");
    assert_eq!(desktop.await.unwrap(), "new", "quit before the update");
    let started = install.dir.path().join("started");
    let arguments = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match fs::read_to_string(&started) {
                Ok(arguments) if !arguments.is_empty() => return arguments,
                _ => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(arguments, "start");
}
