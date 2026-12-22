use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use image::{ImageFormat, Rgb, RgbImage};
use mimir_cli::garden::{
    GardenProposal, GardenSelection, ImprovedTag, ProposedCollection, ProposedTag,
};
use mimir_cli::plugin_settings::Saved;
use mimir_cli::profile::ProfileSummary;
use mimir_client_sdk::UploadFile;
use mimir_platform::{AiClassifierSettings, GardenerSettings};
use mimir_plugin_rt::{
    ClientPreviewOutput, PluginPreview, PreviewBlock, PreviewKeyValue, PreviewTone,
};
use mimir_protocol::{
    BlobRole, BlobSummary, CollectionKind, CollectionSummary, FacetCount, ItemDetail, ItemStatus,
    ItemSummary, PluginConfigFieldSpec, PluginConfigFieldType, PluginInfo, VaultFacets, Visibility,
};
use rune::TextEdit;
use serde_json::json;

use super::capture::CaptureForm;
use super::settings::classifier::AiForm;
use super::settings::gardener::{Garden, GardenerForm, Review};
use super::settings::plugins::PluginForm;
use super::state::{Menu, Ui};
use super::theme::Appearance;
use crate::capture::{CaptureDraft, CaptureSeed};
use crate::palette::{PaletteAction, PaletteEntry, PaletteState};
use crate::picture::{Picture, PictureFormat};
use crate::plugins::ClientPluginStatus;
use crate::recall::{
    ConnectionStatus, Loadable, RecallCommand, RecallState, Toast, Tone, TrashState,
};
use crate::route::{Route, SettingsSection};
use crate::services::WindowCommand;
use crate::ui::widgets::pixels;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

type Scene = (&'static str, fn(&mut Ui));

pub const SCENES: &[Scene] = &[
    ("browse", |ui| stage(ui, Appearance::Dark)),
    ("browse-light", |ui| stage(ui, Appearance::Light)),
    ("detail", |ui| {
        stage(ui, Appearance::Dark);
        open(ui, "fjord");
    }),
    ("detail-light", |ui| {
        stage(ui, Appearance::Light);
        open(ui, "local-first");
    }),
    ("lightbox", |ui| {
        stage(ui, Appearance::Dark);
        open(ui, "fjord");
        ui.lightbox = Some(false);
    }),
    ("palette", |ui| {
        stage(ui, Appearance::Dark);
        ui.search = TextEdit::new(">");
        ui.palette = commands();
    }),
    ("filters", |ui| {
        stage(ui, Appearance::Dark);
        ui.recall.active_tag = Some("design".to_string());
        ui.menu = Some(Menu::Tags);
    }),
    ("capture", |ui| {
        stage(ui, Appearance::Dark);
        capture(ui);
    }),
    ("trash", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Trash;
    }),
    ("settings", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Settings(SettingsSection::Classifier);
    }),
    ("settings-light", |ui| {
        stage(ui, Appearance::Light);
        ui.route = Route::Settings(SettingsSection::Classifier);
    }),
    ("gardener", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Settings(SettingsSection::Gardener);
        ui.settings.garden = review();
    }),
    ("profiles", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Settings(SettingsSection::Profiles);
    }),
    ("plugins", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Settings(SettingsSection::Plugins);
    }),
    ("plugin-form", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Settings(SettingsSection::Plugins);
        ui.settings.plugin_form = plugins().get(2).map(PluginForm::new);
    }),
];

#[must_use]
pub fn empty() -> Ui {
    Ui::new(None, Vec::new())
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn shade(from: [f32; 3], to: [f32; 3], mix: f32) -> [f32; 3] {
    let mix = mix.clamp(0.0, 1.0);
    [0, 1, 2].map(|channel| from[channel] + (to[channel] - from[channel]) * mix)
}

fn grain(x: u32, y: u32) -> f32 {
    let seed = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    let mixed = (seed ^ (seed >> 13)).wrapping_mul(1_274_126_177);
    f32::from(u8::try_from((mixed >> 16) & 0xff).unwrap_or(0)) / 255.0 - 0.5
}

fn byte(level: f32) -> u8 {
    (0..8u8).rev().fold(0, |found, bit| {
        let trial = found | (1 << bit);
        if f32::from(trial) <= level {
            trial
        } else {
            found
        }
    })
}

fn encode(width: u32, height: u32, paint: impl Fn(f32, f32, u32, u32) -> [f32; 3]) -> Arc<Picture> {
    let mut canvas = RgbImage::new(width, height);
    for (x, y, pixel) in canvas.enumerate_pixels_mut() {
        let color = paint(pixels(x) / pixels(width), pixels(y) / pixels(height), x, y);
        *pixel = Rgb(color.map(byte));
    }
    let mut bytes = Vec::new();
    if let Err(err) = canvas.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png) {
        tracing::warn!(error = %err, "sample picture was not encoded");
    }
    Arc::new(Picture::new(PictureFormat::Png, bytes))
}

fn fjord() -> Arc<Picture> {
    encode(960, 620, |u, v, x, y| {
        let ridge = |scale: f32, phase: f32, base: f32| {
            base + 0.07 * (u * scale + phase).sin() + 0.035 * (u * scale * 2.7 + phase * 1.9).sin()
        };
        let noise = grain(x, y) * 7.0;
        let sky = shade(
            [22.0, 38.0, 58.0],
            [226.0, 168.0, 104.0],
            (v / 0.56).powf(1.7),
        );
        let aurora = (0.5 + 0.5 * (u * 9.0 + v * 14.0).sin()) * (1.0 - v / 0.4).max(0.0);
        let sky = shade(sky, [96.0, 196.0, 170.0], aurora * 0.45);
        let color = if v > 0.6 {
            let depth = (v - 0.6) / 0.4;
            let ripple = 0.5 + 0.5 * (v * 210.0 + (u * 22.0).sin() * 2.0).sin();
            shade(
                [196.0, 150.0, 104.0],
                [14.0, 26.0, 38.0],
                depth * 0.9 + ripple * 0.12,
            )
        } else if v > ridge(7.0, 0.4, 0.47) {
            [26.0, 34.0, 44.0]
        } else if v > ridge(4.2, 2.1, 0.38) {
            [58.0, 66.0, 84.0]
        } else {
            sky
        };
        color.map(|channel| channel + noise)
    })
}

fn smooth(edge: f32, value: f32) -> f32 {
    let t = (value / edge).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn facade() -> Arc<Picture> {
    encode(760, 980, |u, v, x, y| {
        let noise = grain(x, y) * 6.0;
        if v < 0.2 + 0.05 * u {
            let sky = shade([196.0, 206.0, 212.0], [228.0, 230.0, 226.0], v / 0.25);
            return sky.map(|channel| channel + noise * 0.5);
        }
        if v > 0.9 {
            return [150.0, 148.0, 142.0].map(|channel| channel + noise);
        }
        let slat = (u * 46.0).fract();
        let index = (u * 46.0).floor();
        let tone = 0.5 + 0.5 * (index * 12.9898).sin();
        let wood = shade([150.0, 104.0, 66.0], [196.0, 150.0, 104.0], tone);
        let streak = grain(x / 3, y / 40) * 18.0;
        let lit = if v > 0.35 + u * 0.55 { 0.58 } else { 1.0 };
        let window = (0.56..0.84).contains(&u) && (0.46..0.74).contains(&v);
        if window {
            let glass = shade([34.0, 44.0, 52.0], [92.0, 108.0, 118.0], (v - 0.46) / 0.28);
            let glint = if (u - v * 0.4).rem_euclid(0.18) < 0.02 {
                26.0
            } else {
                0.0
            };
            return glass.map(|channel| channel + glint + noise);
        }
        if slat < 0.14 {
            return [38.0, 30.0, 24.0].map(|channel| channel * lit + noise);
        }
        wood.map(|channel| (channel + streak) * lit + noise)
    })
}

fn color_field() -> Arc<Picture> {
    encode(780, 1000, |u, v, x, y| {
        let noise = grain(x, y) * 5.0 + grain(x / 9, y / 9) * 7.0;
        let ground = shade([176.0, 118.0, 62.0], [150.0, 92.0, 52.0], v);
        let field = |left: f32, top: f32, right: f32, bottom: f32| {
            let wobble = 0.006 * (v * 40.0).sin() + 0.004 * (u * 31.0).cos();
            let inside = (u - left - wobble)
                .min(right - u + wobble)
                .min(v - top)
                .min(bottom - v);
            smooth(0.035, inside)
        };
        let upper = field(0.1, 0.07, 0.9, 0.52);
        let lower = field(0.1, 0.58, 0.9, 0.93);
        let color = shade(ground, [128.0, 38.0, 32.0], upper);
        let color = shade(color, [214.0, 132.0, 72.0], lower);
        color.map(|channel| channel + noise)
    })
}

fn ceramics() -> Arc<Picture> {
    encode(1000, 680, |u, v, x, y| {
        let noise = grain(x, y) * 5.0;
        let wall = shade(
            [212.0, 206.0, 196.0],
            [182.0, 176.0, 166.0],
            u * 0.6 + v * 0.4,
        );
        let table = shade([150.0, 120.0, 92.0], [118.0, 92.0, 70.0], (v - 0.72) / 0.28);
        let base = if v > 0.72 { table } else { wall };
        let vessel = |center: f32, top: f32, bottom: f32, width: &dyn Fn(f32) -> f32| {
            if v < top || v > bottom {
                return None;
            }
            let along = (v - top) / (bottom - top);
            let half = width(along);
            let offset = (u - center) / half;
            (offset.abs() < 1.0).then_some(offset)
        };
        let shadow_cast = v > 0.7 && v < 0.76 && (u > 0.26 && u < 0.78);
        let lambert = |offset: f32| 0.62 + 0.38 * (1.0 - (offset + 0.35).powi(2)).max(0.0).sqrt();
        if let Some(offset) = vessel(0.34, 0.2, 0.72, &|t| {
            0.05 + 0.06 * (t * 3.0).sin().abs() + 0.02 * t
        }) {
            return [232.0, 226.0, 212.0].map(|channel| channel * lambert(offset) + noise);
        }
        if let Some(offset) = vessel(0.56, 0.5, 0.72, &|t| 0.05 + 0.035 * t) {
            return [126.0, 150.0, 132.0].map(|channel| channel * lambert(offset) + noise);
        }
        if let Some(offset) = vessel(0.72, 0.56, 0.72, &|t| 0.1 - 0.035 * t * t) {
            return [52.0, 50.0, 48.0].map(|channel| channel * lambert(offset) + noise);
        }
        let shade_factor = if shadow_cast { 0.82 } else { 1.0 };
        base.map(|channel| channel * shade_factor + noise)
    })
}

fn swatches() -> Arc<Picture> {
    encode(1000, 640, |u, v, x, y| {
        let noise = grain(x, y) * 4.0;
        let paper = [236.0, 232.0, 224.0];
        let colors = [
            [222.0, 216.0, 204.0],
            [184.0, 172.0, 152.0],
            [122.0, 128.0, 116.0],
            [64.0, 78.0, 88.0],
            [160.0, 94.0, 66.0],
            [36.0, 37.0, 38.0],
        ];
        let column = (u * 3.0).floor();
        let row = (v * 2.0).floor();
        let (cu, cv) = ((u * 3.0).fract(), (v * 2.0).fract());
        let inside = cu > 0.08 && cu < 0.92 && cv > 0.1 && cv < 0.78;
        if !inside {
            let label = cu > 0.08 && cu < 0.5 && cv > 0.84 && cv < 0.88;
            let ink = if label { [120.0, 116.0, 110.0] } else { paper };
            return ink.map(|channel| channel + noise);
        }
        let index = (row * 3.0 + column).clamp(0.0, 5.0);
        let pick = colors[if index < 0.5 {
            0
        } else if index < 1.5 {
            1
        } else if index < 2.5 {
            2
        } else if index < 3.5 {
            3
        } else if index < 4.5 {
            4
        } else {
            5
        }];
        pick.map(|channel| channel + noise)
    })
}

fn terminal() -> Arc<Picture> {
    encode(1100, 640, |u, v, x, _| {
        if v < 0.07 {
            return [34.0, 38.0, 44.0];
        }
        let row = ((v - 0.1) * 24.0).floor();
        let within = (v - 0.1) * 24.0 - row;
        let length = 0.2 + 0.6 * (0.5 + 0.5 * (row * 12.9898).sin()).abs();
        let indent = 0.04 + 0.03 * row.rem_euclid(3.0);
        let is_text = (0.0..20.0).contains(&row) && within > 0.3 && within < 0.62;
        let is_gap = x % 86 < 9;
        if is_text && u > indent && u < indent + length && !is_gap {
            let phase = row.rem_euclid(5.0);
            return if phase < 0.5 {
                [210.0, 162.0, 100.0]
            } else if phase < 2.5 {
                [198.0, 196.0, 186.0]
            } else if phase < 3.5 {
                [114.0, 181.0, 176.0]
            } else {
                [148.0, 184.0, 120.0]
            };
        }
        [19.0, 22.0, 26.0]
    })
}

struct Sketch<'a> {
    id: &'a str,
    kind: &'a str,
    title: &'a str,
    url: Option<&'a str>,
    text: Option<&'a str>,
    summary: Option<&'a str>,
    note: Option<&'a str>,
    tags: &'a [&'a str],
    auto_tags: &'a [&'a str],
    picture: Option<(u32, u32)>,
    age: i64,
}

fn item(sketch: &Sketch<'_>) -> ItemSummary {
    let owned = |names: &[&str]| names.iter().map(|name| (*name).to_string()).collect();
    ItemSummary {
        id: sketch.id.to_string(),
        owner_id: "local".to_string(),
        source_url: sketch.url.map(str::to_string),
        raw_text: sketch.text.map(str::to_string),
        user_note: sketch.note.map(str::to_string),
        user_title: None,
        user_category: None,
        user_tags: owned(sketch.tags),
        removed_tags: Vec::new(),
        visibility: Visibility::Private,
        status: ItemStatus::Ready,
        resolved_kind: sketch.kind.to_string(),
        resolved_title: Some(sketch.title.to_string()),
        resolved_summary: sketch.summary.map(str::to_string),
        resolved_category: None,
        resolved_tags: owned(sketch.auto_tags),
        preview_blob_id: sketch.picture.map(|_| format!("{}-preview", sketch.id)),
        preview_width: sketch.picture.map(|(width, _)| width),
        preview_height: sketch.picture.map(|(_, height)| height),
        created_at: now() - sketch.age,
        updated_at: now() - sketch.age,
    }
}

const BLANK: Sketch<'static> = Sketch {
    id: "",
    kind: "note",
    title: "",
    url: None,
    text: None,
    summary: None,
    note: None,
    tags: &[],
    auto_tags: &[],
    picture: None,
    age: 0,
};

const fn earlier_sketches() -> [Sketch<'static>; 7] {
    [
        Sketch {
            id: "fjord",
            kind: "image",
            title: "Nærøyfjord from the morning ferry",
            summary: Some(
                "Low sun over the ridge line, shot from the deck just after leaving Gudvangen.",
            ),
            note: Some("Candidate for the cabin website header."),
            tags: &["photography", "travel"],
            auto_tags: &["landscape", "norway"],
            picture: Some((960, 620)),
            age: 2 * HOUR,
            ..BLANK
        },
        Sketch {
            id: "local-first",
            kind: "article",
            title: "Local-first software: you own your data, in spite of the cloud",
            url: Some("https://www.inkandswitch.com/local-first/"),
            summary: Some(
                "Seven ideals for software that keeps working offline, syncs across devices and still lets people collaborate in real time, with CRDTs as the most promising foundation.",
            ),
            note: Some("Good framing for the sync chapter. Compare with the Automerge paper."),
            tags: &["reading", "software"],
            auto_tags: &["local-first", "sync"],
            age: 5 * HOUR,
            ..BLANK
        },
        Sketch {
            id: "quote",
            kind: "note",
            title: "Simplicity is not the goal",
            text: Some(
                "Simplicity is not the goal. It is the by-product of a good idea and modest expectations.\n\nPaul Rand",
            ),
            tags: &["design", "quotes"],
            age: 9 * HOUR,
            ..BLANK
        },
        Sketch {
            id: "facade",
            kind: "image",
            title: "Timber facade, Bjørvika",
            summary: Some("Vertical pine slats with a deep window reveal, late afternoon."),
            tags: &["architecture"],
            auto_tags: &["timber", "oslo"],
            picture: Some((760, 980)),
            age: 20 * HOUR,
            ..BLANK
        },
        Sketch {
            id: "snippet",
            kind: "snippet",
            title: "Forward a tokio watch channel into the UI",
            text: Some(
                "let mut states = handle.subscribe();\nwhile states.changed().await.is_ok() {\n    let state = states.borrow_and_update().clone();\n    app.update(move |ui, tx| ui.apply(state, tx));\n}",
            ),
            tags: &["rust"],
            auto_tags: &["tokio"],
            age: DAY,
            ..BLANK
        },
        Sketch {
            id: "packing",
            kind: "note",
            title: "Packing for the cabin weekend",
            text: Some(
                "Wool layers, headlamp, the good coffee grinder. Film camera with two rolls of Portra 400. The Tove Jansson book for the train.\n\nCheck the Friday ferry times from Bergen.",
            ),
            tags: &["travel"],
            age: DAY + 3 * HOUR,
            ..BLANK
        },
        Sketch {
            id: "color-field",
            kind: "image",
            title: "Colour field study, oil on linen",
            summary: Some("Two soft-edged bands over an ochre ground."),
            tags: &["art"],
            auto_tags: &["painting"],
            picture: Some((780, 1000)),
            age: 2 * DAY,
            ..BLANK
        },
    ]
}

const fn later_sketches() -> [Sketch<'static>; 7] {
    [
        Sketch {
            id: "rune-docs",
            kind: "bookmark",
            title: "Rune, a retained-mode UI toolkit for Rust",
            url: Some("https://github.com/anomalyco/rune"),
            summary: Some(
                "Views are plain functions from state to elements; the runtime owns layout, text and painting.",
            ),
            tags: &["rust", "ui"],
            age: 2 * DAY + 4 * HOUR,
            ..BLANK
        },
        Sketch {
            id: "ceramics",
            kind: "image",
            title: "Stoneware on the studio table",
            summary: Some("Three pieces from the spring firing, ash glaze and celadon."),
            tags: &["photography", "craft"],
            picture: Some((1000, 680)),
            age: 3 * DAY,
            ..BLANK
        },
        Sketch {
            id: "paper",
            kind: "file",
            title: "Spaced repetition and the forgetting curve.pdf",
            summary: Some(
                "Survey of forty years of retention studies. Spaced review beats re-reading by a wide margin once the gap passes a week.",
            ),
            tags: &["reading", "memory"],
            age: 4 * DAY,
            ..BLANK
        },
        Sketch {
            id: "sourdough",
            kind: "reference",
            title: "Sourdough at 75% hydration",
            text: Some(
                "Flour 500 g, water 375 g, levain 100 g, salt 10 g. Bulk 4–5 h at 24 °C, folding every 30 min for the first two hours. Cold proof overnight; bake at 250 °C, 20 min lid on, 25 min lid off.",
            ),
            tags: &["cooking"],
            age: 5 * DAY,
            ..BLANK
        },
        Sketch {
            id: "screenshot",
            kind: "screenshot",
            title: "Failing migration on staging",
            summary: Some(
                "sqlx reports a checksum mismatch for 0042_add_collections after the squash.",
            ),
            tags: &["work"],
            auto_tags: &["postgres", "bug"],
            picture: Some((1100, 640)),
            age: 6 * DAY,
            ..BLANK
        },
        Sketch {
            id: "swatches",
            kind: "image",
            title: "Stone, lichen and fjord palette",
            tags: &["design"],
            auto_tags: &["color"],
            picture: Some((1000, 640)),
            age: 8 * DAY,
            ..BLANK
        },
        Sketch {
            id: "shadows",
            kind: "bookmark",
            title: "In Praise of Shadows",
            url: Some("https://en.wikipedia.org/wiki/In_Praise_of_Shadows"),
            summary: Some(
                "Tanizaki's 1933 essay on dim rooms, lacquer, patina and the beauty of what is only half seen.",
            ),
            tags: &["reading", "design"],
            age: 11 * DAY,
            ..BLANK
        },
    ]
}

fn items() -> Vec<ItemSummary> {
    earlier_sketches()
        .iter()
        .chain(later_sketches().iter())
        .map(item)
        .collect()
}

fn count(name: &str, count: u64) -> FacetCount {
    FacetCount {
        name: name.to_string(),
        count,
    }
}

fn collection(id: &str, name: &str) -> CollectionSummary {
    CollectionSummary {
        id: id.to_string(),
        owner_id: "local".to_string(),
        name: name.to_string(),
        kind: CollectionKind::Manual,
        query: None,
        visibility: Visibility::Private,
        created_at: 0,
        updated_at: 0,
    }
}

const fn field(field_type: PluginConfigFieldType, secret: bool) -> PluginConfigFieldSpec {
    PluginConfigFieldSpec {
        field_type,
        default: None,
        required: false,
        secret,
    }
}

fn plugins() -> Vec<PluginInfo> {
    let plugin =
        |id: &str, name: &str, enabled: bool, hooks: &[&str], permissions: &[&str]| PluginInfo {
            id: id.to_string(),
            name: name.to_string(),
            version: "0.4.1".to_string(),
            target: "server".to_string(),
            enabled,
            hooks: hooks.iter().map(|hook| (*hook).to_string()).collect(),
            permissions: permissions
                .iter()
                .map(|permission| (*permission).to_string())
                .collect(),
            config_schema: std::collections::BTreeMap::new(),
            config: serde_json::Map::new(),
            configured_secrets: Vec::new(),
        };
    let mut archiver = plugin(
        "page-archiver",
        "Page archiver",
        true,
        &["item.enrich"],
        &["net.fetch", "blobs.write"],
    );
    archiver.config_schema = [
        (
            "user_agent".to_string(),
            field(PluginConfigFieldType::String, false),
        ),
        (
            "timeout_seconds".to_string(),
            field(PluginConfigFieldType::Number, false),
        ),
        (
            "follow_redirects".to_string(),
            field(PluginConfigFieldType::Boolean, false),
        ),
        (
            "blocked_hosts".to_string(),
            field(PluginConfigFieldType::StringArray, false),
        ),
        (
            "proxy_token".to_string(),
            field(PluginConfigFieldType::String, true),
        ),
    ]
    .into();
    if let serde_json::Value::Object(config) = json!({
        "user_agent": "mimir-archiver/0.4",
        "timeout_seconds": 20,
        "follow_redirects": true,
        "blocked_hosts": ["tracker.example", "ads.example"],
    }) {
        archiver.config = config;
    }
    archiver.configured_secrets = vec!["proxy_token".to_string()];
    vec![
        plugin(
            "classifier-system1",
            "System 1 classifier",
            true,
            &["item.classify"],
            &["net.fetch"],
        ),
        plugin(
            "taxonomy-gardener",
            "Taxonomy gardener",
            true,
            &["vault.garden"],
            &["net.fetch", "items.read"],
        ),
        archiver,
        plugin(
            "thumbnailer",
            "Thumbnailer",
            true,
            &["item.enrich"],
            &["blobs.write"],
        ),
        plugin(
            "ocr-tesseract",
            "Screenshot OCR",
            false,
            &["item.enrich"],
            &["blobs.read"],
        ),
    ]
}

fn detail(item: &ItemSummary) -> ItemDetail {
    let mut blobs = Vec::new();
    if let Some(blob_id) = &item.preview_blob_id {
        blobs.push(BlobSummary {
            id: blob_id.clone(),
            item_id: item.id.clone(),
            role: BlobRole::Original,
            mime_type: "image/png".to_string(),
            byte_size: 1_482_300,
            sha256: String::new(),
            width: item.preview_width,
            height: item.preview_height,
            filename: Some(format!("{}.png", item.id)),
            created_at: item.created_at,
        });
        blobs.push(BlobSummary {
            id: format!("{}-raw", item.id),
            item_id: item.id.clone(),
            role: BlobRole::Attachment,
            mime_type: "image/x-adobe-dng".to_string(),
            byte_size: 24_117_248,
            sha256: String::new(),
            width: None,
            height: None,
            filename: Some("DSC_0412.dng".to_string()),
            created_at: item.created_at,
        });
    }
    if item.source_url.is_some() {
        blobs.push(BlobSummary {
            id: format!("{}-archive", item.id),
            item_id: item.id.clone(),
            role: BlobRole::Archive,
            mime_type: "text/html".to_string(),
            byte_size: 184_320,
            sha256: String::new(),
            width: None,
            height: None,
            filename: Some("archived-page.html".to_string()),
            created_at: item.created_at,
        });
    }
    ItemDetail {
        summary: item.clone(),
        blobs,
        enrichments: Vec::new(),
    }
}

fn exif() -> PluginPreview {
    let pair = |key: &str, value: &str| PreviewKeyValue {
        key: key.to_string(),
        value: value.to_string(),
    };
    PluginPreview {
        plugin_id: "exif-reader".to_string(),
        preview: ClientPreviewOutput {
            title: Some("Exposure".to_string()),
            blocks: vec![
                PreviewBlock::Badge {
                    label: "RAW + PNG".to_string(),
                    tone: Some(PreviewTone::Accent),
                },
                PreviewBlock::Badge {
                    label: "Geotagged".to_string(),
                    tone: Some(PreviewTone::Success),
                },
                PreviewBlock::KeyValue {
                    pairs: vec![
                        pair("Camera", "Nikon Z6 II with a 24–70 mm f/4"),
                        pair("Exposure", "1/125 s at f/8, ISO 200"),
                        pair("Taken", "60.9281° N, 6.9020° E"),
                    ],
                },
            ],
        },
    }
}

fn pictures() -> HashMap<String, Arc<Picture>> {
    [
        ("fjord", fjord()),
        ("facade", facade()),
        ("color-field", color_field()),
        ("ceramics", ceramics()),
        ("screenshot", terminal()),
        ("swatches", swatches()),
    ]
    .into_iter()
    .map(|(id, picture)| (format!("{id}-preview"), picture))
    .collect()
}

fn recall() -> RecallState {
    let items = items();
    let trash: Vec<ItemSummary> = items
        .iter()
        .filter(|item| ["paper", "screenshot", "packing", "shadows"].contains(&item.id.as_str()))
        .cloned()
        .collect();
    RecallState {
        session: 1,
        profile: "home".to_string(),
        collections: Arc::new(vec![
            collection("c-cabin", "Cabin trip"),
            collection("c-studio", "Studio references"),
            collection("c-reading", "Reading list"),
        ]),
        results_query: Some(String::new()),
        items: Arc::new(items),
        next_cursor: Some("next".to_string()),
        facets: VaultFacets {
            total: 248,
            trash: 3,
            categories: Vec::new(),
            tags: vec![
                count("design", 41),
                count("reading", 37),
                count("photography", 29),
                count("rust", 22),
                count("architecture", 18),
                count("travel", 15),
                count("art", 12),
                count("cooking", 9),
                count("quotes", 8),
                count("work", 7),
                count("memory", 5),
                count("craft", 4),
            ],
            kinds: vec![
                count("article", 64),
                count("bookmark", 52),
                count("image", 47),
                count("note", 38),
                count("snippet", 21),
                count("screenshot", 14),
                count("file", 9),
                count("reference", 3),
            ],
        },
        thumbnails: Arc::new(pictures()),
        connection: ConnectionStatus::Connected,
        trash: TrashState {
            items: Loadable::Ready(Arc::new(trash)),
            pending_purge: Some("paper".to_string()),
            pending_empty: false,
        },
        plugins: Loadable::Ready(Arc::new(plugins())),
        ..RecallState::default()
    }
}

fn stage(ui: &mut Ui, appearance: Appearance) {
    ui.appearance = appearance;
    ui.recall = recall();
    ui.profiles = vec![
        ProfileSummary {
            name: "home".to_string(),
            mode: "local",
            url: "http://127.0.0.1:7420".to_string(),
            auth: "no sign-in".to_string(),
        },
        ProfileSummary {
            name: "work".to_string(),
            mode: "remote",
            url: "https://mimir.corp.example".to_string(),
            auth: "token from $MIMIR_WORK_TOKEN".to_string(),
        },
        ProfileSummary {
            name: "studio-nas".to_string(),
            mode: "remote",
            url: "https://nas.lan:7420".to_string(),
            auth: "saved token".to_string(),
        },
    ];
    ui.client_plugins = vec![
        ClientPluginStatus {
            id: "exif-reader".to_string(),
            name: "EXIF reader".to_string(),
            version: "1.2.0".to_string(),
            enabled: true,
            hooks: vec!["ui.preview".to_string()],
            permissions: vec!["blobs.read".to_string()],
            error: None,
        },
        ClientPluginStatus {
            id: "quick-actions".to_string(),
            name: "Quick actions".to_string(),
            version: "0.3.0".to_string(),
            enabled: true,
            hooks: vec!["ui.commands".to_string()],
            permissions: vec!["clipboard.write".to_string()],
            error: None,
        },
    ];
    ui.settings.classifier = Some(AiForm::new(Saved {
        settings: AiClassifierSettings {
            enabled: true,
            tags: [
                "design",
                "reading",
                "photography",
                "rust",
                "architecture",
                "travel",
            ]
            .map(str::to_string)
            .to_vec(),
            tag_threshold: 0.8,
            ..AiClassifierSettings::default()
        },
        has_saved_api_key: true,
    }));
    ui.settings.gardener = Some(GardenerForm::new(Saved {
        settings: GardenerSettings {
            enabled: true,
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-6-luna".to_string(),
            api_key: None,
            api_key_env: Some("MIMIR_GARDENER_KEY".to_string()),
            max_items: 60,
        },
        has_saved_api_key: false,
    }));
    ui.images.attach(Arc::new(|| {}));
    let state = ui.recall.clone();
    ui.images.sync(&state);
    ui.images.wait();
}

fn open(ui: &mut Ui, item_id: &str) {
    let Some(index) = ui.recall.items.iter().position(|item| item.id == item_id) else {
        return;
    };
    let shown = detail(&ui.recall.items[index]);
    ui.recall.selected = Some(index);
    ui.recall.preview = ui
        .recall
        .thumbnail(&shown.summary)
        .cloned()
        .map_or(Loadable::Empty, Loadable::Ready);
    ui.recall.custom_preview = shown
        .summary
        .preview_blob_id
        .is_some()
        .then(|| Arc::new(exif()));
    ui.reading.show(Some(&shown));
    ui.recall.detail = Loadable::Ready(Arc::new(shown));
    ui.sheet_open = true;
    let state = ui.recall.clone();
    ui.images.sync(&state);
    ui.images.wait();
}

fn commands() -> PaletteState {
    let entry =
        |id: &str, title: &str, subtitle: Option<&str>, plugin: Option<&str>| PaletteEntry {
            id: id.to_string(),
            title: title.to_string(),
            subtitle: subtitle.map(str::to_string),
            plugin_id: plugin.map(str::to_string),
            action: PaletteAction::Window(WindowCommand::Show),
        };
    PaletteState {
        query: Some(String::new()),
        entries: Arc::new(vec![
            entry(
                "capture",
                "Capture the clipboard",
                Some("Ctrl+Shift+N"),
                None,
            ),
            entry(
                "screenshot",
                "Capture a screen region",
                Some("Ctrl+Shift+S"),
                None,
            ),
            entry(
                "garden",
                "Run the gardener",
                Some("Review tags and collections"),
                None,
            ),
            entry("classifier", "Auto-tagging settings", None, None),
            entry(
                "profiles",
                "Switch profile",
                Some("home, work or studio-nas"),
                None,
            ),
            entry(
                "copy-md",
                "Copy as Markdown link",
                Some("For the selected item"),
                Some("quick-actions"),
            ),
            entry("trash", "Open the trash", None, None),
        ]),
        selected: 2,
        is_loading: false,
    }
}

fn capture(ui: &mut Ui) {
    let picture = swatches();
    let file =
        UploadFile::new("image/png", picture.bytes().to_vec()).with_filename("moodboard.png");
    ui.images.set_draft(Some(&picture));
    ui.images.wait();
    ui.capture = Some(CaptureForm::new(CaptureSeed {
        draft: CaptureDraft::Files {
            files: vec![file],
            preview: Some(picture),
        },
        note: "Palette for the cabin website: stone, lichen and fjord blue.".to_string(),
        tags: "design, color".to_string(),
    }));
    ui.toast = Some((0, Toast::new(Tone::Success, "Saved")));
    ui.recall.pending_delete = None;
    ui.send(RecallCommand::Refresh);
}

fn review() -> Garden {
    let proposal = GardenProposal {
        analyzed_count: 60,
        untagged_count: 17,
        model: "gpt-6-luna".to_string(),
        new_tags: vec![
            ProposedTag {
                name: "typography".to_string(),
                true_description: "Typefaces, type specimens, typesetting and lettering"
                    .to_string(),
                false_description: "General graphic design without a focus on type".to_string(),
                reason: "Nine untagged items are type specimens or articles about typefaces."
                    .to_string(),
                matching_item_ids: (0..9).map(|index| format!("item-{index}")).collect(),
            },
            ProposedTag {
                name: "local-first".to_string(),
                true_description: "Software that keeps data on the device and syncs later"
                    .to_string(),
                false_description: "General cloud or database material".to_string(),
                reason: "Recurs across your reading list and two design notes.".to_string(),
                matching_item_ids: (0..5).map(|index| format!("sync-{index}")).collect(),
            },
        ],
        improved_tags: vec![ImprovedTag {
            name: "design".to_string(),
            true_description: "Interface, typography and product design decisions".to_string(),
            false_description: "System architecture or API design".to_string(),
            reason: "The classifier keeps filing architecture notes under design.".to_string(),
        }],
        new_collections: vec![ProposedCollection {
            name: "Nordic architecture".to_string(),
            reason: "Facades, interiors and timber details saved across the last three months."
                .to_string(),
            matching_item_ids: (0..14).map(|index| format!("arch-{index}")).collect(),
        }],
    };
    let mut selection = GardenSelection::all(&proposal);
    selection.toggle(mimir_cli::garden::Suggestion::NewTag(1));
    Garden::Ready(Box::new(Review {
        proposal,
        selection,
        is_applying: false,
        problem: None,
    }))
}
