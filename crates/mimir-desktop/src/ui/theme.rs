use rune::{Color, Family, TextStyle};
use rune_kit::{Kit, PaletteFocus, PaletteSeed, SwitchLook};

use crate::recall::Tone;

pub const SANS_FAMILIES: &str = "Inter Variable, Adwaita Sans, Noto Sans, Inter, sans-serif";
pub const MONO_FAMILIES: &str = "Fira Code, Adwaita Mono, monospace";
const MONO: Family = Family::Named(MONO_FAMILIES);

pub const CONTROL_HEIGHT: f32 = 34.0;
pub const FIELD_HEIGHT: f32 = 38.0;
pub const COMPACT_HEIGHT: f32 = 28.0;
pub const GUTTER: f32 = 20.0;
pub const BAR_PAD_Y: f32 = 16.0;
pub const BAR_HEIGHT: f32 = CONTROL_HEIGHT + 2.0 * BAR_PAD_Y;
pub const STRIP_HEIGHT: f32 = COMPACT_HEIGHT;
pub const SECTION_GAP: f32 = 16.0;
pub const PAGE_WIDTH: f32 = 880.0;
pub const LEDGER_WIDTH: f32 = 212.0;

pub const CONTROL_RADIUS: f32 = 9.0;

pub const KEY_INSET: f32 = 5.0;
pub const KEY_RADIUS: f32 = inside(CONTROL_RADIUS, KEY_INSET);
pub const KEY_HEIGHT: f32 = CONTROL_HEIGHT - 2.0 * KEY_INSET;

pub const SEGMENT_INSET: f32 = 3.0;
pub const SEGMENT_RADIUS: f32 = inside(CONTROL_RADIUS, SEGMENT_INSET);
pub const SEGMENT_HEIGHT: f32 = CONTROL_HEIGHT - 2.0 * SEGMENT_INSET;
pub const CHIP_BUTTON: f32 = COMPACT_HEIGHT - 2.0 * SEGMENT_INSET;

pub const MENU_INSET: f32 = 5.0;
pub const CARD_RADIUS: f32 = around(CONTROL_RADIUS, MENU_INSET);
pub const MENU_RADIUS: f32 = CARD_RADIUS;

pub const THUMB_INSET: f32 = 10.0;
pub const THUMB_RADIUS: f32 = inside(CARD_RADIUS, THUMB_INSET);
pub const THUMB_SIZE: f32 = 44.0;

pub const STAGE_INSET: f32 = 8.0;
pub const SHEET_RADIUS: f32 = around(CARD_RADIUS, STAGE_INSET);
pub const SHEET_INSET: f32 = SHEET_RADIUS - CONTROL_RADIUS;
pub const SHEET_BAR: f32 = CONTROL_HEIGHT + 2.0 * SHEET_INSET;

pub const RING_WIDTH: f32 = 2.0;

#[must_use]
pub const fn inside(outer: f32, inset: f32) -> f32 {
    if outer > inset { outer - inset } else { 0.0 }
}

#[must_use]
pub const fn around(inner: f32, inset: f32) -> f32 {
    inner + inset
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Dark,
    Light,
}

impl Appearance {
    #[must_use]
    pub const fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Dark => true,
            Self::Light => false,
        }
    }

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::System => Self::Dark,
            Self::Dark => Self::Light,
            Self::Light => Self::System,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "Appearance: match the system",
            Self::Dark => "Appearance: dark",
            Self::Light => "Appearance: light",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Material {
    pub fill: Color,
    pub hover: Color,
    pub edge: Color,
    pub ink: Color,
    pub soft: Color,
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub bg: Color,
    pub raised: Color,
    pub sunken: Color,
    pub field: Color,
    pub stage: Color,
    pub ink: Color,
    pub soft: Color,
    pub faint: Color,
    pub line: Color,
    pub line_strong: Color,
    pub hover: Color,
    pub selected: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub danger: Color,
    pub warning: Color,
    pub success: Color,
    pub scrim: Color,
    pub shadow: Color,
    pub card: Material,
    pub note: Material,
    pub code: Material,
}

impl Theme {
    #[must_use]
    pub fn dark() -> Self {
        let ink = Color::srgb(0x00ed_e8e2);
        let soft = Color::srgb(0x00b8_b0a7);
        Self {
            bg: Color::srgb(0x001f_1b18),
            raised: Color::srgb(0x002e_2925),
            sunken: Color::srgb(0x0018_1512),
            field: Color::srgb(0x001c_1815),
            stage: Color::srgb(0x0019_1613),
            ink,
            soft,
            faint: Color::srgb(0x0099_9188),
            line: Color::srgb(0x003b_3530),
            line_strong: Color::srgb(0x0050_4840),
            hover: Color::srgb(0x0035_302b),
            selected: Color::srgb(0x0040_3932),
            accent: Color::srgb(0x00df_b981),
            on_accent: Color::srgb(0x0024_1c12),
            danger: Color::srgb(0x00ea_9084),
            warning: Color::srgb(0x00e5_a062),
            success: Color::srgb(0x009f_c191),
            scrim: Color::srgb(0x000c_0b0a).alpha(0.68),
            shadow: Color::srgb(0x0005_0404).alpha(0.5),
            card: Material {
                fill: Color::srgb(0x002a_2522),
                hover: Color::srgb(0x0032_2c28),
                edge: Color::srgb(0x003b_3430),
                ink,
                soft,
            },
            note: Material {
                fill: Color::srgb(0x0038_302b),
                hover: Color::srgb(0x0040_3631),
                edge: Color::srgb(0x0049_3e38),
                ink: Color::srgb(0x00f1_eae0),
                soft: Color::srgb(0x00bd_b1a2),
            },
            code: Material {
                fill: Color::srgb(0x0017_1411),
                hover: Color::srgb(0x001c_1815),
                edge: Color::srgb(0x003b_3430),
                ink: Color::srgb(0x00e4_ded6),
                soft: Color::srgb(0x00a9_a197),
            },
        }
    }

    #[must_use]
    pub fn light() -> Self {
        let ink = Color::srgb(0x002b_2723);
        let soft = Color::srgb(0x005e_574f);
        Self {
            bg: Color::srgb(0x00ec_e9e5),
            raised: Color::srgb(0x00fb_faf8),
            sunken: Color::srgb(0x00e3_dfda),
            field: Color::srgb(0x00f3_f1ee),
            stage: Color::srgb(0x00e8_e4df),
            ink,
            soft,
            faint: Color::srgb(0x0071_6a61),
            line: Color::srgb(0x00dc_d7d1),
            line_strong: Color::srgb(0x00c6_c0b8),
            hover: Color::srgb(0x00e4_e0da),
            selected: Color::srgb(0x00d7_d1c9),
            accent: Color::srgb(0x008f_5c1f),
            on_accent: Color::srgb(0x00ff_fdfa),
            danger: Color::srgb(0x00a5_392b),
            warning: Color::srgb(0x009b_550f),
            success: Color::srgb(0x0049_6e3c),
            scrim: Color::srgb(0x002b_2723).alpha(0.34),
            shadow: Color::srgb(0x002b_2723).alpha(0.18),
            card: Material {
                fill: Color::srgb(0x00fa_f9f7),
                hover: Color::srgb(0x00ff_ffff),
                edge: Color::srgb(0x00dc_d7d1),
                ink,
                soft,
            },
            note: Material {
                fill: Color::srgb(0x00f6_efe3),
                hover: Color::srgb(0x00fa_f4ea),
                edge: Color::srgb(0x00e2_d8c8),
                ink,
                soft: Color::srgb(0x0067_5d50),
            },
            code: Material {
                fill: Color::srgb(0x00e1_ddd7),
                hover: Color::srgb(0x00e6_e2dd),
                edge: Color::srgb(0x00d0_cac2),
                ink,
                soft: Color::srgb(0x0057_5048),
            },
        }
    }

    #[must_use]
    pub fn kit(&self) -> Kit {
        let mut kit = Kit::from_palette_focus(
            PaletteSeed {
                bg: self.bg,
                fg: self.ink,
                accent: self.accent,
            },
            PaletteFocus::Accent,
        );
        let (knob, knob_on) = if self.is_dark() {
            (self.soft, self.on_accent)
        } else {
            (self.raised, self.raised)
        };
        kit.c.knob = knob;
        kit.c.knob_on = knob_on;
        kit.metrics.switch_look = Some(SwitchLook::flat(&kit));
        kit
    }

    #[must_use]
    pub const fn tone(&self, tone: Tone) -> Color {
        match tone {
            Tone::Success => self.success,
            Tone::Warning => self.warning,
            Tone::Error => self.danger,
        }
    }

    #[must_use]
    pub const fn ring(&self) -> Color {
        self.accent
    }

    #[must_use]
    pub const fn lifted(&self) -> Color {
        if self.is_dark() {
            self.selected
        } else {
            self.raised
        }
    }

    const fn is_dark(&self) -> bool {
        self.ink.r > self.bg.r
    }

    #[must_use]
    pub fn tint(&self) -> Color {
        self.accent.alpha(0.14)
    }
}

#[must_use]
pub const fn title(size: f32) -> TextStyle {
    TextStyle::new(size, 600.0)
        .lh(size * 1.38)
        .tracking(-0.011 * size)
}

#[must_use]
pub const fn display(size: f32) -> TextStyle {
    TextStyle::new(size, 640.0)
        .lh(size * 1.22)
        .tracking(-0.015 * size)
}

#[must_use]
pub const fn note(size: f32) -> TextStyle {
    TextStyle::new(size, 400.0)
        .lh(size * 1.55)
        .tracking(-0.006 * size)
}

#[must_use]
pub const fn prose() -> TextStyle {
    TextStyle::new(16.0, 400.0).lh(27.0).tracking(-0.12)
}

#[must_use]
pub const fn ui(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
        .lh(size * 1.45)
        .tracking(-0.004 * size)
}

#[must_use]
pub const fn wordmark(size: f32) -> TextStyle {
    TextStyle::new(size, 650.0)
        .lh(size * 1.2)
        .tracking(-0.018 * size)
}

#[must_use]
pub const fn meta() -> TextStyle {
    TextStyle::new(12.0, 450.0).lh(17.0)
}

#[must_use]
pub const fn mono(size: f32) -> TextStyle {
    TextStyle::new(size, 400.0).family(MONO).lh(size * 1.6)
}
