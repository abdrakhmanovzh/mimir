use std::path::{Path, PathBuf};

const APP_DIR: &str = "mimir";
const DESKTOP_CONFIG_FILENAME: &str = "desktop.toml";
const IPC_SOCKET_FILENAME: &str = "ipc.sock";
const OPENED_FILES_DIR: &str = "opened";
const TEMP_OPENED_FILES_DIR: &str = "mimir-open";

#[must_use]
pub fn default_config_dir() -> PathBuf {
    resolve_app_dir(env_path("XDG_CONFIG_HOME"), home_dir(), ".config")
}

#[must_use]
pub fn default_desktop_config_path() -> PathBuf {
    default_config_dir().join(DESKTOP_CONFIG_FILENAME)
}

#[must_use]
pub fn default_data_dir() -> PathBuf {
    resolve_app_dir(env_path("XDG_DATA_HOME"), home_dir(), ".local/share")
}

#[must_use]
pub fn default_ipc_socket_path() -> PathBuf {
    resolve_ipc_socket_path(env_path("XDG_RUNTIME_DIR"), &default_data_dir())
}

#[must_use]
pub fn default_opened_files_dir() -> PathBuf {
    env_path("XDG_RUNTIME_DIR")
        .filter(|dir| dir.is_absolute())
        .map_or_else(
            || std::env::temp_dir().join(TEMP_OPENED_FILES_DIR),
            |dir| dir.join(APP_DIR).join(OPENED_FILES_DIR),
        )
}

#[must_use]
pub fn home_dir() -> Option<PathBuf> {
    std::env::home_dir().filter(|home| !home.as_os_str().is_empty())
}

#[must_use]
pub fn expand_home(path: &Path, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_path_buf(),
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from)
}

fn resolve_app_dir(xdg: Option<PathBuf>, home: Option<PathBuf>, home_suffix: &str) -> PathBuf {
    xdg.filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| home.join(home_suffix)))
        .map_or_else(|| PathBuf::from(".mimir"), |base| base.join(APP_DIR))
}

fn resolve_ipc_socket_path(runtime_dir: Option<PathBuf>, data_dir: &Path) -> PathBuf {
    runtime_dir
        .filter(|dir| dir.is_absolute())
        .map_or_else(|| data_dir.join("run"), |dir| dir.join(APP_DIR))
        .join(IPC_SOCKET_FILENAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_socket_never_leaves_per_user_directories() {
        let data_dir = Path::new("/home/u/.local/share/mimir");
        let cases = [
            (Some("/run/user/1000"), "/run/user/1000/mimir/ipc.sock"),
            (Some("relative"), "/home/u/.local/share/mimir/run/ipc.sock"),
            (Some(""), "/home/u/.local/share/mimir/run/ipc.sock"),
            (None, "/home/u/.local/share/mimir/run/ipc.sock"),
        ];

        for (runtime_dir, expected) in cases {
            assert_eq!(
                resolve_ipc_socket_path(runtime_dir.map(PathBuf::from), data_dir),
                PathBuf::from(expected),
                "runtime dir {runtime_dir:?}"
            );
        }
    }
}
