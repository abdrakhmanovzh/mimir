#[cfg(target_os = "linux")]
use std::ffi::OsString;
#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
const OVERRIDE_VARS: [&str; 5] = [
    "VK_DRIVER_FILES",
    "VK_ICD_FILENAMES",
    "WGPU_BACKEND",
    "DRI_PRIME",
    "__NV_PRIME_RENDER_OFFLOAD",
];

#[cfg(target_os = "linux")]
const DRM_CLASS_DIR: &str = "/sys/class/drm";

#[cfg(target_os = "linux")]
const ICD_DIRS: [&str; 3] = [
    "/usr/share/vulkan/icd.d",
    "/etc/vulkan/icd.d",
    "/run/opengl-driver/share/vulkan/icd.d",
];

#[cfg(target_os = "linux")]
pub fn prefer_active_igpu() {
    if OVERRIDE_VARS
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        return;
    }
    let icd_dirs = ICD_DIRS.map(Path::new);
    let Some(drivers) =
        preferred_vk_driver_files(Path::new(DRM_CLASS_DIR), &icd_dirs, std::env::consts::ARCH)
    else {
        return;
    };
    unsafe {
        std::env::set_var("VK_DRIVER_FILES", drivers);
    }
}

#[cfg(not(target_os = "linux"))]
pub const fn prefer_active_igpu() {}

#[cfg(target_os = "linux")]
fn preferred_vk_driver_files(drm_dir: &Path, icd_dirs: &[&Path], arch: &str) -> Option<OsString> {
    let cards = read_drm_cards(drm_dir);
    let has_suspended_discrete = cards
        .iter()
        .any(|card| !card.boot_vga && card.runtime_status.as_deref() == Some("suspended"));
    if !has_suspended_discrete {
        return None;
    }
    let active_boot = cards
        .iter()
        .find(|card| card.boot_vga && card.runtime_status.as_deref() != Some("suspended"))?;
    let stems = icd_stems(&active_boot.vendor)?;
    let mut files = find_icd_files(icd_dirs, stems, arch);
    if files.is_empty() {
        return None;
    }
    files.extend(find_icd_files(icd_dirs, &["lvp_icd"], arch));
    join_paths(&files)
}

#[cfg(target_os = "linux")]
struct DrmCard {
    vendor: String,
    boot_vga: bool,
    runtime_status: Option<String>,
}

#[cfg(target_os = "linux")]
fn read_drm_cards(drm_dir: &Path) -> Vec<DrmCard> {
    let Ok(entries) = fs::read_dir(drm_dir) else {
        return Vec::new();
    };
    let mut cards = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !is_card_name(name) {
            continue;
        }
        let device = entry.path().join("device");
        let Some(vendor) = read_trimmed(&device.join("vendor")) else {
            continue;
        };
        let boot_vga = read_trimmed(&device.join("boot_vga")).as_deref() == Some("1");
        let runtime_status = read_trimmed(&device.join("power/runtime_status"));
        cards.push(DrmCard {
            vendor: vendor.to_ascii_lowercase(),
            boot_vga,
            runtime_status,
        });
    }
    cards
}

#[cfg(target_os = "linux")]
fn is_card_name(name: &str) -> bool {
    name.strip_prefix("card")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(target_os = "linux")]
fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

#[cfg(target_os = "linux")]
fn icd_stems(vendor: &str) -> Option<&'static [&'static str]> {
    match vendor {
        "0x1002" => Some(&["radeon_icd"]),
        "0x8086" => Some(&["intel_icd", "intel_hasvk_icd"]),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn find_icd_files(icd_dirs: &[&Path], stems: &[&str], arch: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for stem in stems {
        let candidates = [format!("{stem}.{arch}.json"), format!("{stem}.json")];
        'dir: for dir in icd_dirs {
            for candidate in &candidates {
                let path = dir.join(candidate);
                if path.is_file() {
                    found.push(path);
                    break 'dir;
                }
            }
        }
    }
    found
}

#[cfg(target_os = "linux")]
fn join_paths(paths: &[PathBuf]) -> Option<OsString> {
    let mut joined = OsString::new();
    for (index, path) in paths.iter().enumerate() {
        if index > 0 {
            joined.push(":");
        }
        joined.push(path.as_os_str());
    }
    (!joined.is_empty()).then_some(joined)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::preferred_vk_driver_files;

    fn write_card(drm: &Path, name: &str, vendor: &str, boot_vga: &str, status: &str) {
        let device = drm.join(name).join("device");
        fs::create_dir_all(device.join("power")).unwrap();
        fs::write(device.join("vendor"), vendor).unwrap();
        fs::write(device.join("boot_vga"), boot_vga).unwrap();
        fs::write(device.join("power/runtime_status"), status).unwrap();
    }

    #[test]
    fn hybrid_suspended_dgpu_selects_active_igpu_icd_only() {
        let dir = tempfile::tempdir().unwrap();
        let drm = dir.path().join("drm");
        let icd = dir.path().join("icd.d");
        fs::create_dir_all(&icd).unwrap();

        let radeon = icd.join("radeon_icd.x86_64.json");
        let nvidia = icd.join("nvidia_icd.x86_64.json");
        let lvp = icd.join("lvp_icd.x86_64.json");
        for file in [&radeon, &nvidia, &lvp] {
            fs::write(file, "{}").unwrap();
        }

        write_card(&drm, "card0", "0x10de\n", "0\n", "suspended\n");
        write_card(&drm, "card1", "0x1002\n", "1\n", "active\n");
        write_card(&drm, "card1-eDP-1", "0x10de\n", "0\n", "suspended\n");

        let selected = preferred_vk_driver_files(&drm, &[icd.as_path()], "x86_64").unwrap();
        assert_eq!(
            selected,
            format!("{}:{}", radeon.display(), lvp.display()).as_str()
        );

        write_card(&drm, "card0", "0x10de\n", "0\n", "active\n");
        assert_eq!(
            preferred_vk_driver_files(&drm, &[icd.as_path()], "x86_64"),
            None
        );
    }
}
