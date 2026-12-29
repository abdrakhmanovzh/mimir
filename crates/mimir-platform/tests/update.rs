#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use mimir_platform::{InstallKind, Updater};
use mimir_testkit::releases::{CHECKSUMS, ReleaseServer, release_archive, with_checksums};
use serde_json::Value;
use tempfile::TempDir;

const TAG: &str = "v0.4.0";
const BINARIES: [&str; 3] = ["mimir", "mimir-server", "mimir-desktop"];
const NEW_FILES: [(&str, &str); 6] = [
    ("LICENSE", "MIT"),
    ("mimir", "new mimir"),
    ("mimir-server", "new mimir-server"),
    ("mimir-desktop", "new mimir-desktop"),
    (
        "mimir.desktop",
        "[Desktop Entry]\nName=New\nExec=mimir toggle\nIcon=mimir\n",
    ),
    ("mimir.svg", "new icon"),
];

struct Install {
    dir: TempDir,
    updater: Updater,
}

impl Install {
    fn new(api_base: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let install_dir = dir.path().join("bin");
        fs::create_dir(&install_dir).unwrap();
        for name in BINARIES {
            fs::write(install_dir.join(name), format!("old {name}")).unwrap();
        }
        let updater = Updater {
            api_base: api_base.to_string(),
            current_version: "0.3.0".to_string(),
            install_dir,
            cache_path: dir.path().join("config/update-check.json"),
            data_home: dir.path().join("share"),
        };
        Self { dir, updater }
    }

    fn installed(&self) -> BTreeMap<String, String> {
        fs::read_dir(&self.updater.install_dir)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().into_string().unwrap(),
                    fs::read_to_string(entry.path()).unwrap(),
                )
            })
            .collect()
    }

    fn write_shared(&self, path: &str, content: &str) -> PathBuf {
        let path = self.updater.data_home.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }
}

fn binaries(age: &str) -> BTreeMap<String, String> {
    BINARIES
        .map(|name| (name.to_string(), format!("{age} {name}")))
        .into()
}

fn asset_name() -> String {
    Install::new("").updater.asset_name(TAG).unwrap()
}

async fn publish(files: &[(&str, &str)]) -> ReleaseServer {
    let name = asset_name();
    let archive = release_archive(&name, files);
    ReleaseServer::start(TAG, with_checksums(&name, archive)).await
}

#[tokio::test]
async fn only_newer_stable_releases_are_updates() {
    for (tag, current, is_available) in [
        ("v0.4.0", "0.3.0", true),
        ("0.3.10", "0.3.9", true),
        ("v1.0.0", "0.99.99", true),
        ("v0.4.0", "0.4.0-rc.1", true),
        ("v0.4.0+build.7", "0.3.0", true),
        ("v0.3.0", "0.3.0", false),
        ("v0.2.9", "0.3.0", false),
        ("v0.4.0-rc.1", "0.3.0", false),
        ("nightly", "0.3.0", false),
        ("v0.4", "0.3.0", false),
    ] {
        let mut install = Install::new("");
        let name = install.updater.asset_name(tag).unwrap();
        let server = ReleaseServer::start(tag, with_checksums(&name, Vec::new())).await;
        install.updater.api_base.clone_from(&server.url);
        install.updater.current_version = current.to_string();

        let update = install.updater.check_for_update().await.unwrap();
        assert_eq!(update.is_available, is_available, "{current} -> {tag}");
        assert_eq!(update.latest_version, tag.trim_start_matches('v'));
        assert_eq!(update.release.asset_name, name);
        assert_eq!(
            update.release.release_url,
            format!("{}/tag/{tag}", server.url)
        );
    }

    let server = ReleaseServer::start(TAG, BTreeMap::new()).await;
    let mut install = Install::new(&server.url);
    let missing = install.updater.check_for_update().await.unwrap_err();
    assert!(missing.to_string().contains("does not offer"), "{missing}");
    install.updater.current_version = "0.4.0".to_string();
    let current = install.updater.check_for_update().await.unwrap();
    assert!(!current.is_available);
}

#[tokio::test]
async fn passive_checks_ask_once_a_day_for_each_kind_of_install() {
    let server = publish(&NEW_FILES).await;
    let install = Install::new(&server.url);
    let updater = &install.updater;
    let check = async || updater.check_for_update_cached().await;

    let first = check().await.unwrap().unwrap();
    assert!(first.is_available);
    assert_eq!(check().await.unwrap(), Some(first));
    assert_eq!(server.checks(), 1);

    let mut cached: Value =
        serde_json::from_slice(&fs::read(&updater.cache_path).unwrap()).unwrap();
    let checked_at = cached["checked_at_unix"].as_u64().unwrap();
    cached["checked_at_unix"] = (checked_at - 25 * 60 * 60).into();
    fs::write(&updater.cache_path, cached.to_string()).unwrap();
    check().await.unwrap();
    assert_eq!(server.checks(), 2);

    fs::remove_file(updater.install_dir.join("mimir-desktop")).unwrap();
    assert_eq!(updater.install_kind(), InstallKind::Headless);
    let headless = check().await;
    assert!(headless.is_err(), "{headless:?}");
    assert_eq!(server.checks(), 3);
}

#[test]
fn passive_checks_can_be_turned_off() {
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "passive_check_while_turned_off", "--ignored"])
        .env("MIMIR_NO_UPDATE_CHECK", "yes")
        .status()
        .unwrap();
    assert!(status.success());
}

#[tokio::test]
#[ignore = "helper process launched by passive_checks_can_be_turned_off"]
async fn passive_check_while_turned_off() {
    let server = publish(&NEW_FILES).await;
    let install = Install::new(&server.url);
    let skipped = install.updater.check_for_update_cached().await;
    assert_eq!(skipped.unwrap(), None);
    assert_eq!(server.checks(), 0);
}

#[tokio::test]
async fn an_update_replaces_every_binary_and_keeps_the_menu_entry_working() {
    let server = publish(&NEW_FILES).await;
    let install = Install::new(&server.url);
    let updater = &install.updater;
    let entry = install.write_shared(
        "applications/mimir.desktop",
        "[Desktop Entry]\nName=Old\nExec=\"/opt/my apps/mimir\" toggle\n",
    );
    let icon = install.write_shared("icons/hicolor/scalable/apps/mimir.svg", "old icon");

    let update = updater.check_for_update().await.unwrap();
    fs::remove_file(&updater.cache_path).unwrap();
    updater.install_update(&update).await.unwrap();

    assert_eq!(install.installed(), binaries("new"));
    for name in BINARIES {
        let metadata = fs::metadata(updater.install_dir.join(name)).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o755, "{name}");
    }
    if cfg!(target_os = "linux") {
        assert_eq!(
            fs::read_to_string(entry).unwrap(),
            "[Desktop Entry]\nName=New\nExec=\"/opt/my apps/mimir\" toggle\nIcon=mimir\n"
        );
        assert_eq!(fs::read_to_string(icon).unwrap(), "new icon");
    }

    let next_start = Updater {
        current_version: update.latest_version,
        ..updater.clone()
    };
    let check = next_start.check_for_update_cached().await.unwrap().unwrap();
    assert!(!check.is_available);
    assert_eq!(server.checks(), 1);
}

#[tokio::test]
async fn an_update_adds_no_menu_entry_and_reads_windows_archives() {
    let name = asset_name().replace(".tar.gz", ".zip");
    let archive = release_archive(&name, &NEW_FILES);
    let mut assets = with_checksums(&name, archive);
    assets.insert(asset_name(), Vec::new());
    let server = ReleaseServer::start(TAG, assets).await;
    let install = Install::new(&server.url);

    let mut update = install.updater.check_for_update().await.unwrap();
    update.release.asset_url = format!("{}/download/{TAG}/{name}", server.url);
    update.release.asset_name = name;
    install.updater.install_update(&update).await.unwrap();

    assert_eq!(install.installed(), binaries("new"));
    assert!(!install.updater.data_home.exists());
}

#[tokio::test]
async fn untrustworthy_releases_leave_the_install_untouched() {
    let name = asset_name();
    let zip = name.replace(".tar.gz", ".zip");
    let good = release_archive(&name, &NEW_FILES);
    let hostile = [&NEW_FILES[..], &[("../../mimir", "escaped")]].concat();
    let mut mismatched = with_checksums(&name, good.clone());
    mismatched.insert(name.clone(), release_archive(&name, &NEW_FILES[..4]));
    let mut unlisted = with_checksums("other.tar.gz", good.clone());
    unlisted.insert(name.clone(), good.clone());
    let mut truncated = good;
    truncated.truncate(60);

    for (assets, name, reason) in [
        (mismatched, &name, "does not match"),
        (unlisted, &name, "does not list"),
        (with_checksums(&name, truncated), &name, "cannot unpack"),
        (
            with_checksums(&name, release_archive(&name, &hostile)),
            &name,
            "unsafe path",
        ),
        (
            with_checksums(&zip, release_archive(&zip, &hostile)),
            &zip,
            "unsafe path",
        ),
        (
            with_checksums(&name, release_archive(&name, &NEW_FILES[..3])),
            &name,
            "does not contain mimir-desktop",
        ),
    ] {
        let mut listed = assets.clone();
        listed.entry(asset_name()).or_default();
        assert!(listed.contains_key(CHECKSUMS));
        let server = ReleaseServer::start(TAG, listed).await;
        let install = Install::new(&server.url);
        let mut update = install.updater.check_for_update().await.unwrap();
        update.release.asset_url = format!("{}/download/{TAG}/{name}", server.url);
        update.release.asset_name.clone_from(name);

        let rejected = install.updater.install_update(&update).await.unwrap_err();
        assert!(rejected.to_string().contains(reason), "{rejected}");
        assert_eq!(install.installed(), binaries("old"), "{reason}");
        assert!(!escaped(install.dir.path()), "{reason}");
    }
}

fn escaped(dir: &Path) -> bool {
    dir.join("mimir").exists()
}

#[tokio::test]
async fn a_read_only_install_points_at_the_package_manager() {
    let server = publish(&NEW_FILES).await;
    let install = Install::new(&server.url);
    let update = install.updater.check_for_update().await.unwrap();
    let mode = |mode| {
        fs::set_permissions(
            &install.updater.install_dir,
            fs::Permissions::from_mode(mode),
        )
        .unwrap();
    };

    mode(0o555);
    let refused = install.updater.install_update(&update).await.unwrap_err();
    mode(0o755);
    assert!(refused.to_string().contains("package manager"), "{refused}");
    assert_eq!(install.installed(), binaries("old"));
}
