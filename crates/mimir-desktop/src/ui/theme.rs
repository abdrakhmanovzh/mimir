use rune::{Color, Family, TextStyle};
use rune_kit::{Kit, PaletteFocus, PaletteSeed, SwitchLook};

use crate::recall::Tone;

pub const SANS_FAMILIES: &str = "Geist, Adwaita Sans, Noto Sans, sans-serif";
pub const MONO_FAMILIES: &str = "Geist Mono, Adwaita Mono, monospace";
const MONO: Family = Family::Named(MONO_FAMILIES);

pub const CONTROL_HEIGHT: f32 = 34.0;
pub const FIELD_HEIGHT: f32 = 38.0;
pub const COMPACT_HEIGHT: f32 = 28.0;
pub const GUTTER: f32 = 20.0;
pub const TOP_BAR: f32 = 56.0;
pub const PAGE_START: f32 = 40.0;
pub const PAGE_WIDTH: f32 = 880.0;
pub const LEDGER_WIDTH: f32 = 200.0;

pub const CONTROL_RADIUS: f32 = 8.0;

pub const KEY_INSET: f32 = 5.0;
pub const KEY_RADIUS: f32 = inside(CONTROL_RADIUS, KEY_INSET);
pub const KEY_HEIGHT: f32 = CONTROL_HEIGHT - 2.0 * KEY_INSET;

pub const SEGMENT_INSET: f32 = 3.0;
pub const SEGMENT_RADIUS: f32 = inside(CONTROL_RADIUS, SEGMENT_INSET);
pub const SEGMENT_HEIGHT: f32 = CONTROL_HEIGHT - 2.0 * SEGMENT_INSET;

pub const MENU_INSET: f32 = 5.0;
pub const CARD_RADIUS: f32 = 10.0;
pub const MENU_RADIUS: f32 = CONTROL_RADIUS + MENU_INSET;

pub const THUMB_INSET: f32 = 10.0;
pub const THUMB_RADIUS: f32 = 6.0;
pub const THUMB_SIZE: f32 = 44.0;

pub const SHEET_INSET: f32 = 13.0;
pub const SHEET_BAR: f32 = CONTROL_HEIGHT + 2.0 * SHEET_INSET;

pub const RING_WIDTH: f32 = 2.0;

#[must_use]
pub const fn inside(outer: f32, inset: f32) -> f32 {
    if outer > inset { outer - inset } else { 0.0 }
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
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Material {
    pub fill: Color,
    pub edge: Color,
    pub ink: Color,
    pub soft: Color,
}

#[derive(Debug, Clone, Copy)]
pub struct Syntax {
    pub keyword: Color,
    pub value: Color,
    pub string: Color,
    pub comment: Color,
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub bg: Color,
    pub surface: Color,
    pub raised: Color,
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
    pub code: Material,
    pub syntax: Syntax,
}

impl Theme {
    #[must_use]
    pub fn dark() -> Self {
        let ink = Color::srgb(0x00f2_eee8);
        let soft = Color::srgb(0x00b4_b1ac);
        Self {
            bg: Color::srgb(0x0009_0909),
            surface: Color::srgb(0x0018_1818),
            raised: Color::srgb(0x0021_2121),
            stage: Color::srgb(0x0013_1313),
            ink,
            soft,
            faint: Color::srgb(0x0093_908b),
            line: Color::srgb(0x002c_2c2b),
            line_strong: Color::srgb(0x0043_4341),
            hover: Color::srgb(0x0026_2626),
            selected: Color::srgb(0x0032_3231),
            accent: Color::srgb(0x00e2_c791),
            on_accent: Color::srgb(0x0018_1409),
            danger: Color::srgb(0x00ea_9084),
            warning: Color::srgb(0x00dd_a866),
            success: Color::srgb(0x009f_c191),
            scrim: Color::srgb(0x0004_0404).alpha(0.7),
            shadow: Color::srgb(0).alpha(0.5),
            code: Material {
                fill: Color::srgb(0x0013_1313),
                edge: Color::srgb(0x002c_2c2b),
                ink,
                soft,
            },
            syntax: Syntax {
                keyword: Color::srgb(0x00cf_b3e6),
                value: Color::srgb(0x00e2_b04a),
                string: Color::srgb(0x00a9_c791),
                comment: Color::srgb(0x008b_8883),
            },
        }
    }

    #[must_use]
    pub fn light() -> Self {
        let ink = Color::srgb(0x0017_1614);
        let soft = Color::srgb(0x0053_504b);
        Self {
            bg: Color::srgb(0x00f6_f3ee),
            surface: Color::srgb(0x00e9_e6e1),
            raised: Color::srgb(0x00fc_faf6),
            stage: Color::srgb(0x00e3_dfd9),
            ink,
            soft,
            faint: Color::srgb(0x0066_625c),
            line: Color::srgb(0x00d9_d5ce),
            line_strong: Color::srgb(0x00bd_b8b0),
            hover: Color::srgb(0x00e1_ddd6),
            selected: Color::srgb(0x00da_d5cd),
            accent: Color::srgb(0x0085_5b28),
            on_accent: Color::srgb(0x00ff_fdf9),
            danger: Color::srgb(0x00a5_392b),
            warning: Color::srgb(0x0093_540f),
            success: Color::srgb(0x0049_6e3c),
            scrim: Color::srgb(0x0024_211d).alpha(0.36),
            shadow: Color::srgb(0x0024_211d).alpha(0.16),
            code: Material {
                fill: Color::srgb(0x00e3_dfd9),
                edge: Color::srgb(0x00d9_d5ce),
                ink,
                soft,
            },
            syntax: Syntax {
                keyword: Color::srgb(0x0073_1f8f),
                value: Color::srgb(0x0096_5a08),
                string: Color::srgb(0x003d_6a32),
                comment: Color::srgb(0x0069_655e),
            },
        }
    }

    #[must_use]
    pub fn kit(&self) -> Kit {
        let mut kit = Kit::from_palette_focus(
            PaletteSeed {
                bg: self.bg,
                fg: self.ink,
                accent: self.ink,
            },
            PaletteFocus::Accent,
        );
        let knob = if self.is_dark() {
            self.soft
        } else {
            self.raised
        };
        kit.c.knob = knob;
        kit.c.knob_on = self.bg;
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
    pub const fn is_dark(&self) -> bool {
        self.ink.r > self.bg.r
    }
}

#[must_use]
pub const fn title(size: f32) -> TextStyle {
    TextStyle::new(size, 550.0)
        .lh(size * 1.38)
        .tracking(-0.011 * size)
}

#[must_use]
pub const fn display(size: f32) -> TextStyle {
    TextStyle::new(size, 500.0)
        .lh(size * 1.24)
        .tracking(-0.014 * size)
}

#[must_use]
pub const fn note(size: f32) -> TextStyle {
    TextStyle::new(size, 400.0)
        .lh(size * 1.55)
        .tracking(-0.006 * size)
}

#[must_use]
pub const fn prose() -> TextStyle {
    TextStyle::new(15.0, 400.0).lh(25.0).tracking(-0.1)
}

#[must_use]
pub const fn ui(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
        .lh(size * 1.45)
        .tracking(-0.004 * size)
}

#[must_use]
pub const fn meta() -> TextStyle {
    TextStyle::new(12.0, 450.0).lh(17.0)
}

#[must_use]
pub const fn mono(size: f32) -> TextStyle {
    TextStyle::new(size, 400.0).family(MONO).lh(size * 1.6)
}
