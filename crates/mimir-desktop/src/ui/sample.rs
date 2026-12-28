use std::collections::HashMap;
use std::sync::Arc;

use chrono::{Local, TimeZone};
use mimir_cli::garden::{
    GardenProposal, GardenSelection, ImprovedTag, ProposedCollection, ProposedTag,
};
use mimir_cli::plugin_settings::Saved;
use mimir_cli::presentation;
use mimir_cli::profile::ProfileSummary;
use mimir_cli::profile::draft::AuthKind;
use mimir_client_sdk::UploadFile;
use mimir_platform::{AiClassifierSettings, GardenerSettings, Release, UpdateCheck};
use mimir_plugin_rt::{
    ClientPreviewOutput, PluginPreview, PreviewBlock, PreviewKeyValue, PreviewTone,
};
use mimir_protocol::{
    BlobRole, BlobSummary, CollectionKind, CollectionSummary, EnrichmentRecord, FacetCount,
    ItemDetail, ItemStatus, ItemSummary, JobStage, PluginConfigFieldSpec, PluginConfigFieldType,
    PluginInfo, VaultFacets, Visibility,
};
use rune::TextEdit;
use serde_json::json;

use super::capture::CaptureForm;
use super::content;
use super::settings::classifier::AiForm;
use super::settings::gardener::{Garden, GardenerForm, Review};
use super::settings::plugins::PluginForm;
use super::settings::profiles::{Check, ProfileForm};
use super::state::{Menu, Ui};
use super::theme::Appearance;
use crate::capture::{CaptureDraft, CaptureSeed};
use crate::palette::{PaletteAction, PaletteEntry, PaletteState, builtins};
use crate::picture::{Picture, PictureFormat};
use crate::plugins::ClientPluginStatus;
use crate::recall::{
    ConnectionStatus, Loadable, RecallCommand, RecallState, Toast, Tone, TrashState,
};
use crate::route::{Route, SettingsSection};
use crate::services::WindowCommand;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

type Scene = (&'static str, fn(&mut Ui));

pub const SCENES: &[Scene] = &[
    ("links", |ui| links(ui, Appearance::Dark)),
    ("links-light", |ui| links(ui, Appearance::Light)),
    ("browse", |ui| stage(ui, Appearance::Dark)),
    ("browse-light", |ui| stage(ui, Appearance::Light)),
    ("detail", |ui| {
        stage(ui, Appearance::Dark);
        open(ui, "concrete");
    }),
    ("detail-light", |ui| {
        stage(ui, Appearance::Light);
        open(ui, "local-first");
    }),
    ("lightbox", |ui| {
        stage(ui, Appearance::Dark);
        open(ui, "concrete");
        ui.lightbox = Some(false);
    }),
    ("focus-note", |ui| {
        stage(ui, Appearance::Dark);
        open(ui, "packing");
    }),
    ("focus-code", |ui| {
        stage(ui, Appearance::Dark);
        open(ui, "snippet");
    }),
    ("focus-portrait", |ui| {
        stage(ui, Appearance::Dark);
        open(ui, "door");
    }),
    ("focus-file", |ui| {
        stage(ui, Appearance::Light);
        open(ui, "paper");
    }),
    ("focus-link-thumb", |ui| {
        links(ui, Appearance::Dark);
        open(ui, "link-2");
    }),
    ("focus-failed", |ui| {
        links(ui, Appearance::Dark);
        open(ui, "link-9");
    }),
    ("palette", |ui| {
        stage(ui, Appearance::Dark);
        ui.search = TextEdit::new(">");
        ui.palette = commands();
    }),
    ("search", |ui| {
        stage(ui, Appearance::Dark);
        search(ui, "design");
    }),
    ("nothing", |ui| {
        stage(ui, Appearance::Light);
        search(ui, "lighthouse keeper");
    }),
    ("filters", |ui| {
        stage(ui, Appearance::Dark);
        ui.recall.active_tag = Some("design".to_string());
        ui.menu = Some(Menu::Filters);
    }),
    ("menu", |ui| {
        stage(ui, Appearance::Dark);
        ui.menu = Some(Menu::App);
    }),
    ("menu-update", |ui| {
        stage(ui, Appearance::Dark);
        ui.updates.available = Some(update());
        ui.menu = Some(Menu::App);
    }),
    ("menu-updating", |ui| {
        stage(ui, Appearance::Light);
        ui.updates.available = Some(update());
        ui.updates.is_installing = true;
        ui.menu = Some(Menu::App);
    }),
    ("focus-menu", |ui| {
        stage(ui, Appearance::Dark);
        open(ui, "packing");
        ui.menu = Some(Menu::Item);
    }),
    ("capture", |ui| {
        stage(ui, Appearance::Dark);
        capture(ui);
    }),
    ("capture-light", |ui| {
        stage(ui, Appearance::Light);
        capture(ui);
    }),
    ("trash", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Trash;
        ui.recall.trash.pending_purge = Some("paper".to_string());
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
    ("profile-form", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Settings(SettingsSection::Profiles);
        ui.settings.profile_form = Some(ProfileForm::new(None));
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
    ("capture-text", |ui| {
        stage(ui, Appearance::Dark);
        ui.capture = Some(CaptureForm::new(CaptureDraft::Text(String::new()).into()));
    }),
    ("focus-delete", |ui| {
        stage(ui, Appearance::Dark);
        open(ui, "local-first");
        ui.recall.pending_delete = Some("local-first".to_string());
    }),
    ("focus-link", |ui| {
        stage(ui, Appearance::Dark);
        open(ui, "local-first");
    }),
    ("profile-delete", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Settings(SettingsSection::Profiles);
        ui.settings.profile_delete = Some("work".to_string());
    }),
    ("gardener-failed", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Settings(SettingsSection::Gardener);
        ui.settings.garden = Garden::Failed(unbroken(300));
    }),
    ("gardener-idle", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Settings(SettingsSection::Gardener);
    }),
    ("gardener-llm", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Settings(SettingsSection::Gardener);
        ui.settings.gardener = Some(gardener(Some("llm-openai")));
    }),
    ("gardener-working", |ui| {
        stage(ui, Appearance::Light);
        ui.route = Route::Settings(SettingsSection::Gardener);
        ui.settings.garden = Garden::Analyzing;
    }),
    ("trash-empty", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Trash;
        ui.recall.trash.items = Loadable::Ready(Arc::default());
    }),
    ("trash-emptying", |ui| {
        stage(ui, Appearance::Dark);
        ui.route = Route::Trash;
        ui.recall.trash.pending_empty = true;
    }),
    ("empty", |ui| {
        stage(ui, Appearance::Dark);
        ui.recall.items = Arc::default();
        ui.recall.facets = VaultFacets::default();
        ui.recall.collections = Arc::default();
        ui.recall.trash.items = Loadable::Ready(Arc::default());
    }),
    ("offline", |ui| {
        stage(ui, Appearance::Dark);
        ui.recall = RecallState {
            profile: "home".to_string(),
            connection: ConnectionStatus::Error(
                "The server at 127.0.0.1:7420 refused the connection.".to_string(),
            ),
            ..RecallState::default()
        };
        ui.settings.forget_server();
    }),
    ("long-focus-delete", |ui| overfill(ui, "focus-delete")),
    ("long-focus-link", |ui| overfill(ui, "focus-link")),
    ("long-browse", |ui| overfill(ui, "browse")),
    ("long-browse-light", |ui| overfill(ui, "browse-light")),
    ("long-detail", |ui| overfill(ui, "detail")),
    ("long-lightbox", |ui| overfill(ui, "lightbox")),
    ("long-focus-note", |ui| overfill(ui, "focus-note")),
    ("long-focus-code", |ui| overfill(ui, "focus-code")),
    ("long-focus-portrait", |ui| overfill(ui, "focus-portrait")),
    ("long-focus-file", |ui| overfill(ui, "focus-file")),
    ("long-focus-link-thumb", |ui| {
        overfill(ui, "focus-link-thumb");
    }),
    ("long-focus-failed", |ui| overfill(ui, "focus-failed")),
    ("long-palette", |ui| overfill(ui, "palette")),
    ("long-search", |ui| overfill(ui, "search")),
    ("long-filters", |ui| overfill(ui, "filters")),
    ("long-menu", |ui| overfill(ui, "menu")),
    ("long-focus-menu", |ui| overfill(ui, "focus-menu")),
    ("long-capture", |ui| overfill(ui, "capture")),
    ("long-capture-text", |ui| overfill(ui, "capture-text")),
    ("long-trash", |ui| overfill(ui, "trash")),
    ("long-settings", |ui| overfill(ui, "settings")),
    ("long-gardener", |ui| overfill(ui, "gardener")),
    ("long-gardener-llm", |ui| overfill(ui, "gardener-llm")),
    ("long-profiles", |ui| overfill(ui, "profiles")),
    ("long-profile-form", |ui| overfill(ui, "profile-form")),
    ("long-plugins", |ui| overfill(ui, "plugins")),
    ("long-plugin-form", |ui| overfill(ui, "plugin-form")),
];

#[must_use]
pub fn empty() -> Ui {
    Ui::new(None, Vec::new())
}

fn update() -> UpdateCheck {
    UpdateCheck {
        current_version: "0.3.0".to_string(),
        latest_version: "0.4.0".to_string(),
        is_available: true,
        release: Release {
            latest_tag: "v0.4.0".to_string(),
            release_url: String::new(),
            asset_name: String::new(),
            asset_url: String::new(),
            checksums_url: String::new(),
        },
    }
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
    let saved = Local
        .with_ymd_and_hms(2026, 12, 24, 19, 37, 0)
        .earliest()
        .map_or(0, |time| time.timestamp_millis())
        - sketch.age;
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
        resolved_title: presentation::present(Some(sketch.title)).map(str::to_string),
        resolved_summary: sketch.summary.map(str::to_string),
        resolved_category: None,
        resolved_tags: owned(sketch.auto_tags),
        preview_blob_id: sketch.picture.map(|_| format!("{}-preview", sketch.id)),
        preview_width: sketch.picture.map(|(width, _)| width),
        preview_height: sketch.picture.map(|(_, height)| height),
        created_at: saved,
        updated_at: saved,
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

const SKETCHES: [Sketch<'static>; 26] = [
    Sketch {
        id: "record",
        kind: "bookmark",
        title: "Restoring a 1974 direct-drive turntable",
        url: Some("https://www.youtube.com/watch?v=dQ3x7Rk2m1c"),
        summary: Some(
            "A full strip-down: new capacitors, a cleaned pitch slider and a re-lubricated spindle bearing.",
        ),
        tags: &["audio", "repair"],
        picture: Some((640, 427)),
        age: HOUR,
        ..BLANK
    },
    Sketch {
        id: "concrete",
        kind: "image",
        title: "Observation tower, late sun",
        summary: Some("Weathered concrete against a pale green sky."),
        note: Some("Candidate for the cabin website header."),
        tags: &["photography", "architecture"],
        auto_tags: &["brutalism", "concrete"],
        picture: Some((640, 427)),
        age: 2 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "shelf",
        kind: "note",
        title: "Workshop shelf",
        text: Some(
            "Workshop shelf\nWidth: 1840 mm\nDepth: 320 mm\nUprights: 4 × 22 mm ply\nSpan: 580 mm\nLoad: 45 kg per bay",
        ),
        tags: &["workshop"],
        age: 3 * HOUR,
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
        picture: Some((1040, 620)),
        age: 4 * HOUR,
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
        id: "street",
        kind: "image",
        title: "IMG_2041.jpg",
        tags: &["travel"],
        picture: Some((560, 747)),
        age: 6 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "snippet",
        kind: "snippet",
        title: "Retry with backoff and jitter",
        text: Some(
            "async fn retry<T, F, Fut>(attempts: u32, mut call: F) -> Result<T>\nwhere\n    F: FnMut() -> Fut,\n    Fut: Future<Output = Result<T>>,\n{\n    let mut delay = Duration::from_millis(200);\n    for attempt in 1..attempts {\n        match call().await {\n            Ok(value) => return Ok(value),\n            // jitter keeps clients apart\n            Err(err) => warn!(attempt, %err, \"retrying\"),\n        }\n        sleep(delay + jitter(delay)).await;\n        delay *= 2;\n    }\n    call().await\n}",
        ),
        tags: &["rust"],
        auto_tags: &["tokio"],
        age: 7 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "objects",
        kind: "bookmark",
        title: "A desk, taken apart and laid out by size",
        url: Some("https://www.thingsorganizedneatly.com/"),
        summary: Some("Every object from one drawer, photographed from above."),
        tags: &["design"],
        picture: Some((640, 427)),
        age: 8 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "quote",
        kind: "note",
        title: "Simplicity is not the goal.",
        text: Some(
            "Simplicity is not the goal. It is the by-product of a good idea and modest expectations.\n\nPaul Rand",
        ),
        tags: &["design", "quotes"],
        age: 9 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "mist",
        kind: "image",
        title: "Avenue in fog",
        tags: &["photography"],
        auto_tags: &["landscape"],
        picture: Some((640, 425)),
        age: 10 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "long-link",
        kind: "bookmark",
        title: "",
        url: Some(
            "https://registry.example.org/packages/@internal/design-tokens/versions/4.18.0-beta.2/artifacts/a81f0c9d77e34b6f?signature=9f8e7d6c5b4a",
        ),
        age: 11 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "door",
        kind: "image",
        title: "Doorway, old town",
        summary: Some("Carved stone surround with an oak double door."),
        tags: &["architecture"],
        auto_tags: &["stone", "entrance"],
        picture: Some((560, 840)),
        age: 21 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "packing",
        kind: "note",
        title: "Packing for the cabin weekend",
        text: Some(
            "Packing for the cabin weekend\n\nWool layers, headlamp, the good coffee grinder. Film camera with two rolls of Portra 400. The Tove Jansson book for the train.\n\nCheck the Friday ferry times from Bergen.",
        ),
        tags: &["travel"],
        age: DAY,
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
        age: DAY + HOUR,
        ..BLANK
    },
    Sketch {
        id: "cafe",
        kind: "image",
        title: "Long table by the window",
        tags: &["photography"],
        picture: Some((640, 427)),
        age: DAY + 3 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "counts",
        kind: "snippet",
        title: "Items by kind",
        text: Some(
            "SELECT kind, count(*) AS total\nFROM items\nWHERE deleted_at IS NULL\nGROUP BY kind\nORDER BY total DESC;",
        ),
        tags: &["work"],
        auto_tags: &["sql"],
        age: DAY + 5 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "rune-docs",
        kind: "bookmark",
        title: "Rune, a retained-mode UI toolkit for Rust",
        url: Some("https://github.com/anomalyco/rune"),
        summary: Some(
            "Views are plain functions from state to elements; the runtime owns layout, text and painting.",
        ),
        tags: &["rust", "ui"],
        age: DAY + 8 * HOUR,
        ..BLANK
    },
    Sketch {
        id: "tree",
        kind: "image",
        title: "Two bare trees",
        tags: &["photography"],
        picture: Some((520, 520)),
        age: DAY + 9 * HOUR,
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
        age: 2 * DAY,
        ..BLANK
    },
    Sketch {
        id: "book",
        kind: "bookmark",
        title: "In Praise of Shadows",
        url: Some("https://en.wikipedia.org/wiki/In_Praise_of_Shadows"),
        summary: Some(
            "Tanizaki's 1933 essay on dim rooms, lacquer, patina and the beauty of what is only half seen.",
        ),
        tags: &["reading", "design"],
        picture: Some((640, 238)),
        age: 3 * DAY,
        ..BLANK
    },
    Sketch {
        id: "post",
        kind: "bookmark",
        title: "Ines Marlow on X: the best interface is the one you stop noticing",
        url: Some("https://x.com/inesmarlow/status/1790000000000000000"),
        summary: Some("The best interface is the one you stop noticing by Wednesday."),
        tags: &["design"],
        age: 4 * DAY,
        ..BLANK
    },
    Sketch {
        id: "badge",
        kind: "bookmark",
        title: "Open badge set for small print runs",
        url: Some("https://badges.example.org/sets/orange"),
        tags: &["design"],
        picture: Some((96, 96)),
        age: 5 * DAY,
        ..BLANK
    },
    Sketch {
        id: "missing",
        kind: "bookmark",
        title: "The second resize",
        url: Some("https://example.org/notes/resize"),
        tags: &["work"],
        age: 6 * DAY,
        ..BLANK
    },
    Sketch {
        id: "pier",
        kind: "image",
        title: "Nærøyfjord ferry pier",
        summary: Some("Shot just before the morning boat left."),
        tags: &["travel"],
        picture: Some((640, 432)),
        age: 8 * DAY,
        ..BLANK
    },
    Sketch {
        id: "idea",
        kind: "note",
        title: "Ask Jonas about the kiln",
        text: Some("Ask Jonas about the kiln"),
        tags: &["craft"],
        age: 9 * DAY,
        ..BLANK
    },
    Sketch {
        id: "shadows",
        kind: "bookmark",
        title: "SQLite FTS5 Extension",
        url: Some("https://sqlite.org/fts5.html"),
        summary: Some("Full-text search, tokenizers and ranking."),
        tags: &["software"],
        age: 25 * DAY,
        ..BLANK
    },
];

pub(super) fn items() -> Vec<ItemSummary> {
    let mut items: Vec<ItemSummary> = SKETCHES.iter().map(item).collect();
    for item in &mut items {
        if item.id == "missing" {
            item.status = ItemStatus::Failed;
        }
    }
    items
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
        &["network", "blobs.write"],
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
            &["network"],
        ),
        plugin(
            "taxonomy-gardener",
            "Taxonomy gardener",
            true,
            &["vault.garden"],
            &["network", "items.read"],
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
        plugin(
            "llm-openai",
            "OpenAI-Compatible LLM",
            true,
            &["plugin.action"],
            &["env.read", "network"],
        ),
        plugin(
            "llm-local",
            "Local LLM",
            false,
            &["plugin.action"],
            &["network.local"],
        ),
    ]
}

fn blob(item: &ItemSummary, id: String, role: BlobRole, file: (&str, String, u64)) -> BlobSummary {
    let (mime_type, filename, byte_size) = file;
    BlobSummary {
        id,
        item_id: item.id.clone(),
        role,
        mime_type: mime_type.to_string(),
        byte_size,
        sha256: String::new(),
        width: None,
        height: None,
        filename: Some(filename),
        created_at: item.created_at,
    }
}

fn blobs(item: &ItemSummary) -> Vec<BlobSummary> {
    let mut blobs = Vec::new();
    if let Some(blob_id) = &item.preview_blob_id {
        let role = if content::is_picture(item) {
            BlobRole::Original
        } else {
            BlobRole::Preview
        };
        blobs.push(BlobSummary {
            width: item.preview_width,
            height: item.preview_height,
            ..blob(
                item,
                blob_id.clone(),
                role,
                ("image/jpeg", format!("{}.jpg", item.id), 1_482_300),
            )
        });
    }
    let id = |suffix: &str| format!("{}-{suffix}", item.id);
    if item.preview_blob_id.is_some() && item.resolved_kind == "image" {
        let raw = ("image/x-adobe-dng", "DSC_0412.dng".to_string(), 24_117_248);
        blobs.push(blob(item, id("raw"), BlobRole::Attachment, raw));
    }
    if item.resolved_kind == "file" {
        let paper = ("application/pdf", presentation::title(item), 2_318_336);
        blobs.push(blob(item, id("file"), BlobRole::Original, paper));
    }
    if item.source_url.is_some() && item.status == ItemStatus::Ready {
        let page = ("text/html", "archived-page.html".to_string(), 184_320);
        blobs.push(blob(item, id("archive"), BlobRole::Archive, page));
    }
    blobs
}

fn detail(item: &ItemSummary) -> ItemDetail {
    let failure = (item.status == ItemStatus::Failed).then(|| EnrichmentRecord {
        item_id: item.id.clone(),
        plugin_id: "page-archiver".to_string(),
        stage: JobStage::Extract,
        detected_kind: None,
        title: None,
        summary: None,
        extracted_text: None,
        category: None,
        auto_tags: Vec::new(),
        confidence: None,
        data: serde_json::Value::Null,
        error: Some("The page answered 404 Not Found, so nothing was archived.".to_string()),
        updated_at: item.updated_at,
    });
    ItemDetail {
        summary: item.clone(),
        blobs: blobs(item),
        enrichments: failure.into_iter().collect(),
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
                    label: "RAW + JPEG".to_string(),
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

fn links(ui: &mut Ui, appearance: Appearance) {
    let bookmarks = [
        (
            "https://github.com/tokio-rs/axum",
            "tokio-rs / axum",
            "Ergonomic and modular web framework for Rust.",
        ),
        (
            "https://docs.rs/axum/latest/axum/struct.Router.html",
            "Struct Router in axum",
            "",
        ),
        (
            "https://example.org/theme",
            "Contrast and colour in a dense interface",
            "Check the palette against the light theme.",
        ),
        (
            "https://github.com/example/shell/issues/2831",
            "Window size changes after dragging across two monitors with different scale factors",
            "",
        ),
        (
            "https://wayland.app/protocols/ext-data-control-v1?view=full#events",
            "",
            "",
        ),
        (
            "https://sqlite.org/fts5.html",
            "SQLite FTS5 Extension",
            "Full-text search, tokenizers and ranking.",
        ),
        ("https://saaspo.com/", "saaspo.com", ""),
        (
            "https://docs.rs/tokio/latest/tokio/sync/watch",
            "Module tokio::sync::watch",
            "Watch a channel for changes to a value.",
        ),
        (
            "https://example.org/notes/resize",
            "The second resize",
            "The bug only shows up after switching back to the external display.",
        ),
        (
            "https://example.org/missing",
            "Waiting for the compositor",
            "",
        ),
        (
            "https://example.org/build",
            "Tracking a failed migration",
            "Inspect the output before retrying the migration.",
        ),
        ("https://example.org/queue", "", ""),
    ];
    let mut entries: Vec<_> = bookmarks
        .iter()
        .enumerate()
        .map(|(index, &(url, title, summary))| {
            item(&Sketch {
                id: &format!("link-{index}"),
                kind: "bookmark",
                url: Some(url),
                title,
                summary: presentation::present(Some(summary)),
                age: i64::try_from(index).unwrap_or_default() * 15 * 60_000,
                ..BLANK
            })
        })
        .collect();
    entries[2].preview_blob_id = Some("objects-preview".to_string());
    entries[9].status = ItemStatus::Failed;
    entries[10].preview_blob_id = Some("screenshot-preview".to_string());
    entries[11].status = ItemStatus::Processing;
    stage(ui, appearance);
    ui.recall.items = Arc::new(entries);
    ui.recall.selected = Some(3);
    ui.recall.next_cursor = None;
    ui.recall.facets = VaultFacets {
        total: 12,
        kinds: vec![count("bookmark", 12)],
        ..VaultFacets::default()
    };
}

fn picture(format: PictureFormat, bytes: &[u8]) -> Arc<Picture> {
    Arc::new(Picture::new(format, bytes.to_vec()))
}

fn pictures() -> HashMap<String, Arc<Picture>> {
    let photographs: [(&str, &[u8]); 10] = [
        ("record", include_bytes!("../../assets/samples/record.jpg")),
        (
            "concrete",
            include_bytes!("../../assets/samples/concrete.jpg"),
        ),
        ("street", include_bytes!("../../assets/samples/street.jpg")),
        (
            "objects",
            include_bytes!("../../assets/samples/objects.jpg"),
        ),
        ("mist", include_bytes!("../../assets/samples/mist.jpg")),
        ("door", include_bytes!("../../assets/samples/door.jpg")),
        ("cafe", include_bytes!("../../assets/samples/cafe.jpg")),
        ("tree", include_bytes!("../../assets/samples/tree.jpg")),
        ("book", include_bytes!("../../assets/samples/book.jpg")),
        ("pier", include_bytes!("../../assets/samples/pier.jpg")),
    ];
    let drawings: [(&str, &[u8]); 2] = [
        (
            "screenshot",
            include_bytes!("../../assets/samples/terminal.png"),
        ),
        ("badge", include_bytes!("../../assets/samples/badge.png")),
    ];
    let photographs = photographs.map(|(id, bytes)| (id, PictureFormat::Jpeg, bytes));
    let drawings = drawings.map(|(id, bytes)| (id, PictureFormat::Png, bytes));
    photographs
        .into_iter()
        .chain(drawings)
        .map(|(id, format, bytes)| (format!("{id}-preview"), picture(format, bytes)))
        .collect()
}

fn recall() -> RecallState {
    let items = items();
    let trash: Vec<ItemSummary> = items
        .iter()
        .filter(|item| ["paper", "screenshot", "packing", "book"].contains(&item.id.as_str()))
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
        selected: Some(4),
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
            pending_purge: None,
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
            permissions: vec!["ui.commands".to_string()],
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
    ui.settings.gardener = Some(gardener(None));
    ui.images.attach(Arc::new(|| {}));
    let state = ui.recall.clone();
    ui.images.sync(&state);
    ui.images.wait();
}

pub(super) fn select_item(ui: &mut Ui, index: usize) {
    let Some(item) = ui.recall.items.get(index) else {
        return;
    };
    let shown = detail(item);
    ui.recall.selected = Some(index);
    ui.recall.preview = ui
        .recall
        .thumbnail(&shown.summary)
        .cloned()
        .map_or(Loadable::Empty, Loadable::Ready);
    ui.recall.custom_preview = (content::is_picture(&shown.summary)
        && shown.summary.resolved_kind == "image")
        .then(|| Arc::new(exif()));
    ui.reading.show(&shown.summary);
    ui.recall.detail = Loadable::Ready(Arc::new(shown));
    let state = ui.recall.clone();
    ui.images.sync(&state);
    ui.images.wait();
}

fn open(ui: &mut Ui, item_id: &str) {
    if let Some(index) = ui.recall.items.iter().position(|item| item.id == item_id) {
        select_item(ui, index);
        ui.focus_open = true;
    }
}

fn search(ui: &mut Ui, query: &str) {
    ui.search = TextEdit::new(query);
    ui.recall.query = query.to_string();
    ui.recall.results_query = Some(query.to_string());
    ui.recall.next_cursor = None;
    ui.recall.items = Arc::new(
        items()
            .into_iter()
            .filter(|item| item.user_tags.iter().any(|tag| tag == query))
            .collect(),
    );
}

fn commands() -> PaletteState {
    let plugin = PaletteEntry {
        id: "quick-actions/copy-md".to_string(),
        title: "Copy as Markdown link".to_string(),
        subtitle: Some("For the selected save".to_string()),
        shortcut: None,
        plugin_id: Some("quick-actions".to_string()),
        action: PaletteAction::Window(WindowCommand::Show),
    };
    PaletteState {
        query: Some(String::new()),
        entries: Arc::new(builtins().into_iter().chain([plugin]).collect()),
        selected: 2,
        is_loading: false,
    }
}

fn capture(ui: &mut Ui) {
    let picture = picture(
        PictureFormat::Jpeg,
        include_bytes!("../../assets/samples/objects.jpg"),
    );
    let file =
        UploadFile::new("image/jpeg", picture.bytes().to_vec()).with_filename("moodboard.jpg");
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

fn gardener(llm_plugin: Option<&str>) -> GardenerForm {
    GardenerForm::new(Saved {
        settings: GardenerSettings {
            enabled: true,
            llm_plugin: llm_plugin.map(str::to_string),
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-6-luna".to_string(),
            api_key: None,
            api_key_env: Some("MIMIR_GARDENER_KEY".to_string()),
            max_items: 60,
        },
        has_saved_api_key: false,
    })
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

fn paragraphs(count: usize) -> String {
    let paragraph = "The working tree contains substantial uncommitted changes, so understand them before editing and keep unrelated work.\n\n- crates/mimir-desktop/src/ui/\n- docs/design-system.md\n\n";
    paragraph.repeat(count)
}

fn unbroken(length: usize) -> String {
    "/home/you/generated_images/01a2b691"
        .chars()
        .cycle()
        .take(length)
        .collect()
}

fn overfill_item(item: &mut ItemSummary) {
    let title = format!(
        "{} {}",
        unbroken(90),
        "and then a title that keeps going".repeat(6)
    );
    let tags = (0..40).map(|index| format!("tag-number-{index}"));
    item.resolved_title = Some(title.clone());
    item.user_title = Some(title);
    item.raw_text = Some(format!("{}\n{}", unbroken(400), paragraphs(30)));
    item.resolved_summary = Some(format!("{} {}", unbroken(200), paragraphs(6)));
    item.user_note = Some(paragraphs(12));
    item.user_tags = tags.chain([unbroken(120)]).collect();
    if item.source_url.is_some() {
        let host = "a-very-long-subdomain.".repeat(6);
        item.source_url = Some(format!("https://{host}example.org{}", unbroken(300)));
    }
}

fn overfill_plugin(plugin: &mut PluginInfo) {
    plugin.name = format!("{} {}", plugin.name, unbroken(160));
    plugin.permissions = (0..20).map(|index| format!("permission.{index}")).collect();
    for value in plugin.config.values_mut().filter(|value| value.is_string()) {
        *value = json!(unbroken(400));
    }
}

fn overfill_garden(review: &mut Review) {
    let proposal = &mut review.proposal;
    proposal.model = unbroken(120);
    for tag in &mut proposal.new_tags {
        tag.name = unbroken(140);
        tag.reason = paragraphs(2);
        tag.true_description = unbroken(300);
    }
    review.problem = Some(paragraphs(2));
}

fn overfill_forms(ui: &mut Ui) {
    let settings = &mut ui.settings;
    let mut fields = Vec::new();
    if let Some(form) = &mut settings.classifier {
        form.problem = Some(paragraphs(3));
        fields.extend([&mut form.base_url, &mut form.model, &mut form.tags]);
    }
    if let Some(form) = &mut settings.gardener {
        form.problem = Some(unbroken(400));
        fields.extend([&mut form.base_url, &mut form.model]);
    }
    if let Some(form) = &mut settings.profile_form {
        form.auth = AuthKind::HeaderEnv;
        form.check = Check::Failed(paragraphs(3));
        fields.extend([&mut form.name, &mut form.url, &mut form.header_name]);
    }
    if let Some(form) = &mut ui.capture {
        if let CaptureDraft::Files { files, .. } = &mut form.draft
            && let Some(file) = files.pop()
        {
            files.extend((0..14).map(|index| {
                file.clone()
                    .with_filename(format!("{index}-{}.jpg", unbroken(200)))
            }));
        }
        if matches!(form.draft, CaptureDraft::Text(_)) {
            *form = CaptureForm::new(CaptureDraft::Text(paragraphs(40)).into());
        }
        form.note.replace_text(paragraphs(20));
        form.problem = Some(paragraphs(3));
        fields.push(&mut form.tags);
    }
    for field in fields {
        field.replace_text(unbroken(500));
    }
}

fn overfill(ui: &mut Ui, scene: &str) {
    if let Some((_, prepare)) = SCENES.iter().find(|(name, _)| *name == scene) {
        prepare(ui);
    }
    Arc::make_mut(&mut ui.recall.items)
        .iter_mut()
        .for_each(overfill_item);
    if let Loadable::Ready(items) = &mut ui.recall.trash.items {
        Arc::make_mut(items).iter_mut().for_each(overfill_item);
    }
    if let Loadable::Ready(plugins) = &mut ui.recall.plugins {
        Arc::make_mut(plugins).iter_mut().for_each(overfill_plugin);
        ui.settings.plugin_form = ui
            .settings
            .plugin_form
            .take()
            .and_then(|_| plugins.get(2).map(PluginForm::new));
    }
    for plugin in &mut ui.client_plugins {
        plugin.name = unbroken(200);
        plugin.error = Some(paragraphs(2));
    }
    ui.recall.collections = Arc::new(
        (0..60)
            .map(|index| collection(&format!("c-{index}"), &format!("{index} {}", unbroken(90))))
            .collect(),
    );
    ui.recall.facets.tags = (0..200)
        .map(|index| count(&format!("{index}-{}", unbroken(70)), u64::MAX))
        .collect();
    ui.recall.profile = unbroken(120);
    ui.recall.connection = ConnectionStatus::Error(paragraphs(4));
    ui.recall.toast = None;
    ui.toast = Some((0, Toast::new(Tone::Error, paragraphs(4))));
    ui.profiles = (0..16)
        .map(|index| ProfileSummary {
            name: format!("{index}-{}", unbroken(120)),
            mode: "remote",
            url: format!("https://{}", unbroken(200)),
            auth: unbroken(120),
        })
        .collect();
    let entries = Arc::make_mut(&mut ui.palette.entries);
    for index in 0..30 {
        entries.push(PaletteEntry {
            id: format!("extra-{index}"),
            title: unbroken(120),
            subtitle: Some(unbroken(120)),
            shortcut: None,
            plugin_id: Some(unbroken(60)),
            action: PaletteAction::Window(WindowCommand::Show),
        });
    }
    if let Garden::Ready(review) = &mut ui.settings.garden {
        overfill_garden(review);
    }
    overfill_forms(ui);
    if ui.focus_open
        && let Some(index) = ui.recall.selected
    {
        select_item(ui, index);
    }
}
