use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use reqwest::header::LOCATION;
use reqwest::{Client, RequestBuilder, Response, StatusCode, redirect};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use url::Url;
use zip::ZipArchive;

use crate::error::{PlatformError, PlatformResult};
use crate::paths::{default_config_dir, default_data_dir};

const RELEASES_URL: &str = "https://github.com/abdrakhmanovzh/mimir/releases";
const RELEASES_API_ENV: &str = "MIMIR_UPDATE_URL";
const NO_CHECK_ENV: &str = "MIMIR_NO_UPDATE_CHECK";
const CACHE_FILENAME: &str = "update-check.json";
const CACHE_TTL_SECS: u64 = 24 * 60 * 60;
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_METADATA_BYTES: usize = 4 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
const CHECKSUMS: &str = "SHA256SUMS.txt";
const DESKTOP_BIN: &str = "mimir-desktop";
const DESKTOP_ENTRY: &str = "mimir.desktop";
const DESKTOP_ICON: &str = "mimir.svg";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    Headless,
    Desktop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub latest_tag: String,
    pub release_url: String,
    pub asset_name: String,
    pub asset_url: String,
    pub checksums_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    pub current_version: String,
    pub latest_version: String,
    pub is_available: bool,
    pub release: Release,
}

#[derive(Serialize, Deserialize)]
struct CachedCheck {
    checked_at_unix: u64,
    #[serde(flatten)]
    release: Release,
}

#[derive(Debug, Clone)]
pub struct Updater {
    pub api_base: String,
    pub current_version: String,
    pub install_dir: PathBuf,
    pub cache_path: PathBuf,
    pub data_home: PathBuf,
}

impl Updater {
    pub fn from_env() -> PlatformResult<Self> {
        let mut executable = std::env::current_exe()
            .map_err(PlatformError::io("failed to locate the running program"))?;
        if cfg!(unix)
            && let Ok(resolved) = fs::canonicalize(&executable)
        {
            executable = resolved;
        }
        executable.pop();
        let mut data_home = default_data_dir();
        data_home.pop();
        Ok(Self {
            api_base: std::env::var(RELEASES_API_ENV)
                .ok()
                .filter(|url| !url.is_empty())
                .unwrap_or_else(|| RELEASES_URL.to_string()),
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            install_dir: executable,
            cache_path: default_config_dir().join(CACHE_FILENAME),
            data_home,
        })
    }

    #[must_use]
    pub fn install_kind(&self) -> InstallKind {
        if self.install_dir.join(executable(DESKTOP_BIN)).is_file() {
            InstallKind::Desktop
        } else {
            InstallKind::Headless
        }
    }

    pub fn asset_name(&self, tag: &str) -> PlatformResult<String> {
        let (target, extension) = release_target()?;
        let bundle = match self.install_kind() {
            InstallKind::Headless => "mimir",
            InstallKind::Desktop => DESKTOP_BIN,
        };
        Ok(format!("{bundle}-{tag}-{target}.{extension}"))
    }

    pub async fn check_for_update(&self) -> PlatformResult<UpdateCheck> {
        let base = self.api_base.trim_end_matches('/');
        let latest_url = format!("{base}/latest");
        let probe = self.probe_client()?;
        let response = probe
            .head(&latest_url)
            .timeout(CHECK_TIMEOUT)
            .send()
            .await
            .map_err(|err| request_failed(&err))?;
        let release_url = resolve_redirect(&latest_url, &response)?;
        let latest_tag = tag_from_release_url(&release_url)?;

        let asset_name = self.asset_name(&latest_tag)?;
        let asset_url = format!("{base}/download/{latest_tag}/{asset_name}");
        let checksums_url = format!("{base}/download/{latest_tag}/{CHECKSUMS}");
        let (asset_url, checksums_url) = if is_newer(&latest_tag, &self.current_version) {
            let has_asset = asset_exists(&probe, &asset_url).await?;
            let has_checksums = asset_exists(&probe, &checksums_url).await?;
            if !(has_asset && has_checksums) {
                return Err(PlatformError::Update(format!(
                    "{latest_tag} does not offer {asset_name} with its {CHECKSUMS}; see {release_url}"
                )));
            }
            (asset_url, checksums_url)
        } else {
            Default::default()
        };
        let release = Release {
            latest_tag,
            release_url,
            asset_name,
            asset_url,
            checksums_url,
        };
        self.remember(&release);
        Ok(self.compare(release))
    }

    pub async fn check_for_update_cached(&self) -> PlatformResult<Option<UpdateCheck>> {
        let is_disabled = std::env::var(NO_CHECK_ENV).is_ok_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            )
        });
        if is_disabled {
            return Ok(None);
        }
        if let Some(release) = self.remembered() {
            return Ok(Some(self.compare(release)));
        }
        self.check_for_update().await.map(Some)
    }

    pub async fn install_update(&self, update: &UpdateCheck) -> PlatformResult<()> {
        let staging = self.create_staging()?;
        let client = self.client()?;
        let release = update.release.clone();
        let checksums = fetch(client.get(&release.checksums_url), MAX_METADATA_BYTES).await?;
        let archive = fetch(client.get(&release.asset_url), MAX_ARCHIVE_BYTES).await?;
        let updater = self.clone();
        tokio::task::spawn_blocking(move || {
            verify(
                &archive,
                &String::from_utf8_lossy(&checksums),
                &release.asset_name,
            )?;
            updater.replace_files(&archive, &release.asset_name, &staging)?;
            updater.remember(&release);
            Ok(())
        })
        .await
        .map_err(|err| PlatformError::Update(err.to_string()))?
    }

    pub fn launch_desktop(&self, args: impl IntoIterator<Item = OsString>) -> PlatformResult<()> {
        let program = self.install_dir.join(executable(DESKTOP_BIN));
        let mut command = Command::new(&program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command.spawn().map(drop).map_err(PlatformError::io(format!(
            "failed to start {}",
            program.display()
        )))
    }

    fn client(&self) -> PlatformResult<Client> {
        self.client_builder()
            .build()
            .map_err(|err| request_failed(&err))
    }

    fn probe_client(&self) -> PlatformResult<Client> {
        self.client_builder()
            .redirect(redirect::Policy::none())
            .build()
            .map_err(|err| request_failed(&err))
    }

    fn client_builder(&self) -> reqwest::ClientBuilder {
        Client::builder()
            .user_agent(format!("mimir/{}", self.current_version))
            .https_only(!self.api_base.starts_with("http://"))
            .connect_timeout(CHECK_TIMEOUT)
            .read_timeout(STALL_TIMEOUT)
    }

    fn compare(&self, release: Release) -> UpdateCheck {
        let tag = &release.latest_tag;
        UpdateCheck {
            current_version: self.current_version.clone(),
            latest_version: tag.strip_prefix('v').unwrap_or(tag).to_string(),
            is_available: is_newer(tag, &self.current_version),
            release,
        }
    }

    fn remembered(&self) -> Option<Release> {
        let CachedCheck {
            checked_at_unix,
            release,
        } = serde_json::from_slice(&fs::read(&self.cache_path).ok()?).ok()?;
        let is_fresh = unix_now()
            .checked_sub(checked_at_unix)
            .is_some_and(|age| age < CACHE_TTL_SECS);
        let is_same_bundle = self
            .asset_name(&release.latest_tag)
            .is_ok_and(|name| name == release.asset_name);
        (is_fresh && is_same_bundle).then_some(release)
    }

    fn remember(&self, release: &Release) {
        let cached = CachedCheck {
            checked_at_unix: unix_now(),
            release: release.clone(),
        };
        let written = serde_json::to_vec_pretty(&cached)
            .map_err(io::Error::from)
            .and_then(|json| {
                if let Some(parent) = self.cache_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&self.cache_path, json)
            });
        if let Err(err) = written {
            tracing::warn!(error = %err, "failed to remember the update check");
        }
    }

    fn create_staging(&self) -> PlatformResult<TempDir> {
        let dir = self.install_dir.display();
        tempfile::Builder::new()
            .prefix(".mimir-update-")
            .tempdir_in(&self.install_dir)
            .map_err(|err| match err.kind() {
                io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                    PlatformError::Update(format!(
                        "{dir} is not writable; update Mimir with the package manager that installed it, or run this as a user who can write there"
                    ))
                }
                _ => PlatformError::Io {
                    context: format!("failed to prepare the update in {dir}"),
                    source: err,
                },
            })
    }

    fn replace_files(
        &self,
        archive: &[u8],
        asset_name: &str,
        staging: &TempDir,
    ) -> PlatformResult<()> {
        let is_desktop = self.install_kind() == InstallKind::Desktop;
        let mut binaries = vec![executable("mimir"), executable("mimir-server")];
        if is_desktop {
            binaries.push(executable(DESKTOP_BIN));
        }
        let mut wanted = binaries.clone();
        if is_desktop && cfg!(target_os = "linux") {
            wanted.extend([DESKTOP_ENTRY, DESKTOP_ICON].map(String::from));
        }
        let staging = staging.path();
        unpack(archive, asset_name, &wanted, staging)
            .map_err(|err| PlatformError::Update(format!("cannot unpack {asset_name}: {err}")))?;

        for name in &binaries {
            let staged = staging.join(name);
            if !staged.is_file() {
                return Err(PlatformError::Update(format!(
                    "{asset_name} does not contain {name}"
                )));
            }
            make_executable(&staged)
                .map_err(PlatformError::io(format!("failed to prepare {name}")))?;
        }
        for name in &binaries {
            let target = self.install_dir.join(name);
            replace(&staging.join(name), &target).map_err(PlatformError::io(format!(
                "failed to replace {}",
                target.display()
            )))?;
        }
        if let Err(err) = self.refresh_desktop_entry(staging) {
            tracing::warn!(error = %err, "failed to update the application menu entry");
        }
        Ok(())
    }

    fn refresh_desktop_entry(&self, staging: &Path) -> io::Result<()> {
        let (staged_icon, staged_entry) = (staging.join(DESKTOP_ICON), staging.join(DESKTOP_ENTRY));
        let icon = self
            .data_home
            .join("icons/hicolor/scalable/apps")
            .join(DESKTOP_ICON);
        if staged_icon.is_file() && icon.is_file() {
            fs::copy(staged_icon, icon)?;
        }
        let entry = self.data_home.join("applications").join(DESKTOP_ENTRY);
        if staged_entry.is_file() && entry.is_file() {
            let is_exec = |line: &&str| line.starts_with("Exec=");
            let installed = fs::read_to_string(&entry)?;
            let exec = installed.lines().find(is_exec);
            let updated: String = fs::read_to_string(staged_entry)?
                .lines()
                .map(|line| exec.filter(|_| is_exec(&line)).unwrap_or(line))
                .flat_map(|line| [line, "\n"])
                .collect();
            fs::write(entry, updated)?;
        }
        Ok(())
    }
}

fn release_target() -> PlatformResult<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok(("x86_64-unknown-linux-gnu", "tar.gz")),
        ("linux", "aarch64") => Ok(("aarch64-unknown-linux-gnu", "tar.gz")),
        ("macos", "aarch64") => Ok(("aarch64-apple-darwin", "tar.gz")),
        ("windows", "x86_64") => Ok(("x86_64-pc-windows-msvc", "zip")),
        (os, arch) => Err(PlatformError::Unsupported(format!(
            "there are no prebuilt releases for {os} on {arch}; build Mimir from source instead"
        ))),
    }
}

fn executable(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn parse_version(version: &str) -> Option<([u64; 3], bool)> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let version = version.split_once('+').map_or(version, |(core, _)| core);
    let (core, is_prerelease) = version
        .split_once('-')
        .map_or((version, false), |(core, _)| (core, true));
    let numbers: Vec<u64> = core
        .split('.')
        .map(|number| number.parse().ok())
        .collect::<Option<_>>()?;
    Some((numbers.try_into().ok()?, is_prerelease))
}

fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some((latest, false)), Some((current, is_prerelease))) => {
            latest > current || (latest == current && is_prerelease)
        }
        _ => false,
    }
}

fn resolve_redirect(latest_url: &str, response: &Response) -> PlatformResult<String> {
    if !response.status().is_redirection() {
        return Err(PlatformError::Update(format!(
            "expected a redirect from {latest_url}, got HTTP {}",
            response.status()
        )));
    }
    let location = response
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            PlatformError::Update(format!("missing redirect location from {latest_url}"))
        })?;
    let base = Url::parse(latest_url)
        .map_err(|err| PlatformError::Update(format!("invalid release url {latest_url}: {err}")))?;
    base.join(location)
        .map(String::from)
        .map_err(|err| PlatformError::Update(format!("invalid redirect {location}: {err}")))
}

fn tag_from_release_url(release_url: &str) -> PlatformResult<String> {
    let parsed = Url::parse(release_url).map_err(|err| {
        PlatformError::Update(format!("invalid release url {release_url}: {err}"))
    })?;
    let mut segments = parsed
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|segment| !segment.is_empty());
    let mut previous = None;
    let mut tag = None;
    for segment in &mut segments {
        if previous == Some("tag") {
            tag = Some(segment.to_string());
            break;
        }
        previous = Some(segment);
    }
    tag.ok_or_else(|| {
        PlatformError::Update(format!(
            "unexpected release redirect without a tag: {release_url}"
        ))
    })
}

async fn asset_exists(client: &Client, url: &str) -> PlatformResult<bool> {
    let response = client
        .head(url)
        .timeout(CHECK_TIMEOUT)
        .send()
        .await
        .map_err(|err| request_failed(&err))?;
    match response.status() {
        status if status.is_success() || status.is_redirection() => Ok(true),
        StatusCode::NOT_FOUND => Ok(false),
        status => Err(PlatformError::Update(format!(
            "HTTP status error ({status}) for url ({url})"
        ))),
    }
}

fn request_failed(err: &reqwest::Error) -> PlatformError {
    let mut message = err.to_string();
    let mut cause = err.source();
    while let Some(current) = cause {
        message.push_str(": ");
        message.push_str(&current.to_string());
        cause = current.source();
    }
    PlatformError::Update(message)
}

async fn fetch(request: RequestBuilder, limit: usize) -> PlatformResult<Vec<u8>> {
    let mut response = request
        .send()
        .await
        .and_then(Response::error_for_status)
        .map_err(|err| request_failed(&err))?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| request_failed(&err))? {
        if body.len() + chunk.len() > limit {
            return Err(PlatformError::Update(format!(
                "{} is larger than {limit} bytes",
                response.url()
            )));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn verify(archive: &[u8], checksums: &str, asset_name: &str) -> PlatformResult<()> {
    let expected = checksums
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim().trim_start_matches('*') == asset_name)
        .map(|(digest, _)| digest)
        .ok_or_else(|| PlatformError::Update(format!("{CHECKSUMS} does not list {asset_name}")))?;
    let actual = format!("{:x}", Sha256::digest(archive));
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(PlatformError::Update(format!(
            "the checksum of {asset_name} does not match {CHECKSUMS}: expected {expected}, got {actual}"
        )))
    }
}

fn unpack(archive: &[u8], asset_name: &str, wanted: &[String], staging: &Path) -> io::Result<()> {
    if let Some(root) = asset_name.strip_suffix(".zip") {
        let mut archive = ZipArchive::new(Cursor::new(archive))?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index)?;
            let path = PathBuf::from(entry.name()?.replace('\\', "/"));
            if let Some(name) = wanted_file(&path, root, wanted)?
                && entry.is_file()
            {
                stage(&mut entry, &staging.join(name))?;
            }
        }
    } else {
        let root = asset_name.trim_end_matches(".tar.gz");
        for entry in tar::Archive::new(GzDecoder::new(archive)).entries()? {
            let mut entry = entry?;
            let path = entry.path()?.into_owned();
            if let Some(name) = wanted_file(&path, root, wanted)?
                && entry.header().entry_type().is_file()
            {
                stage(&mut entry, &staging.join(name))?;
            }
        }
    }
    Ok(())
}

fn wanted_file<'a>(
    path: &Path,
    root: &str,
    wanted: &'a [String],
) -> io::Result<Option<&'a String>> {
    let is_safe = path
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    if !is_safe {
        return Err(io::Error::other(format!(
            "it contains the unsafe path {}",
            path.display()
        )));
    }
    let root = Path::new(root);
    Ok(wanted.iter().find(|name| path == root.join(name)))
}

fn stage(content: &mut impl Read, target: &Path) -> io::Result<()> {
    let mut file = File::create(target)?;
    io::copy(content, &mut file)?;
    file.sync_all()
}

#[cfg(unix)]
fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(not(windows))]
fn replace(staged: &Path, target: &Path) -> io::Result<()> {
    fs::rename(staged, target)
}

#[cfg(windows)]
fn replace(staged: &Path, target: &Path) -> io::Result<()> {
    let previous = target.with_extension("exe.old");
    let discard = || {
        if let Err(err) = fs::remove_file(&previous)
            && err.kind() != io::ErrorKind::NotFound
        {
            tracing::debug!(error = %err, "the previous version is still in use");
        }
    };
    discard();
    let has_previous = target.is_file();
    if has_previous {
        fs::rename(target, &previous)?;
    }
    if let Err(err) = fs::rename(staged, target) {
        if has_previous {
            fs::rename(&previous, target)?;
        }
        return Err(err);
    }
    discard();
    Ok(())
}
