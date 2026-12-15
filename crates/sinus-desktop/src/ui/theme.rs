use gpui::{App, SharedString};

pub const BACKGROUND: u32 = 0x0016_171b;
pub const SURFACE: u32 = 0x001e_2025;
pub const SELECTED: u32 = 0x002a_2d35;
pub const HOVERED: u32 = 0x0021_2329;
pub const BORDER: u32 = 0x002e_3138;
pub const TEXT: u32 = 0x00ec_edf0;
pub const TEXT_MUTED: u32 = 0x009b_a0aa;
pub const TEXT_FAINT: u32 = 0x006c_717c;
pub const ACCENT: u32 = 0x007a_a2f7;
pub const SUCCESS: u32 = 0x0073_c991;
pub const WARNING: u32 = 0x00e0_af68;
pub const DANGER: u32 = 0x00f0_7178;

const SANS_FAMILIES: [&str; 7] = [
    "Inter",
    "Inter Variable",
    "Adwaita Sans",
    "SF Pro Text",
    "Segoe UI",
    "Noto Sans",
    "DejaVu Sans",
];
const MONO_FAMILIES: [&str; 7] = [
    "JetBrains Mono",
    "Adwaita Mono",
    "SF Mono",
    "Menlo",
    "Cascadia Code",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
];
const SYSTEM_FONT: &str = ".SystemUIFont";

#[derive(Debug, Clone)]
pub struct Fonts {
    pub sans: SharedString,
    pub mono: SharedString,
}

impl Fonts {
    pub fn detect(cx: &App) -> Self {
        let installed = cx.text_system().all_font_names();
        let pick = |families: [&'static str; 7]| {
            families
                .into_iter()
                .find(|family| installed.iter().any(|name| name == family))
                .unwrap_or(SYSTEM_FONT)
                .into()
        };
        Self {
            sans: pick(SANS_FAMILIES),
            mono: pick(MONO_FAMILIES),
        }
    }
}

pub fn kind_color(kind: &str) -> u32 {
    match kind {
        "article" | "webpage" => ACCENT,
        "image" => 0x00bb_9af7,
        "screenshot" => 0x007d_cfff,
        "snippet" | "code" => SUCCESS,
        "note" => WARNING,
        "link" => 0x0073_daca,
        _ => TEXT_MUTED,
    }
}
