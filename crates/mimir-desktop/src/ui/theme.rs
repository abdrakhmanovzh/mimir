use gpui::{App, SharedString};

pub const BACKGROUND: u32 = 0x000e_1113;
pub const SURFACE: u32 = 0x0015_191c;
pub const RAISED: u32 = 0x001c_2125;
pub const SELECTED: u32 = RAISED;
pub const RADIUS: f32 = 4.;
pub const CARD_RADIUS: f32 = 6.;
pub const HOVERED: u32 = SURFACE;
pub const BORDER: u32 = 0x0027_2d31;
pub const TEXT: u32 = 0x00e8_e3d8;
pub const TEXT_MUTED: u32 = 0x00a2_9e94;
pub const TEXT_FAINT: u32 = 0x008c_897f;
pub const BRONZE: u32 = 0x00d4_a254;
pub const TEAL: u32 = 0x006f_b3ae;
pub const ACCENT: u32 = BRONZE;
pub const SUCCESS: u32 = TEAL;
pub const WARNING: u32 = BRONZE;
pub const DANGER: u32 = 0x00d9_776a;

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
