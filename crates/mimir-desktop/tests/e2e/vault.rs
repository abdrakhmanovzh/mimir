use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mimir_client_sdk::{ListItemsParams, MimirClient};
use mimir_core::EnrichmentInput;
use mimir_desktop::cli::{Invocation, parse_args};
use mimir_desktop::error::{DesktopError, DesktopResult};
use mimir_desktop::vault::run_vault_command;
use mimir_protocol::{
    BlobRole, BulkReprocessResponse, CollectionKind, CollectionSummary, CreateCollectionRequest,
    EmptyTrashResponse, ItemDetail, ItemStatus, ItemSummary, JobStage, PluginActionResponse,
    PluginInfo, VaultFacets, Visibility,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common::{LiveServer, ServerSetup, encoded_image};
use crate::garden::write_config;

async fn mimir(config: &Path, args: &[&str]) -> DesktopResult<String> {
    mimir_with_input(config, args, "").await
}

async fn mimir_with_input(config: &Path, args: &[&str], input: &str) -> DesktopResult<String> {
    let config = ["--config", config.to_str().unwrap()];
    let args = args.iter().chain(&config).map(|arg| (*arg).to_string());
    match parse_args(args) {
        Ok(Invocation::Vault(options)) => run_vault_command(options, &mut input.as_bytes()).await,
        other => panic!("not a vault command: {other:?}"),
    }
}

fn rejection(outcome: DesktopResult<String>) -> String {
    match outcome {
        Err(DesktopError::Rejected(message)) => message,
        other => panic!("expected a rejection, got {other:?}"),
    }
}

async fn items_in(client: &MimirClient, collection: &str) -> Vec<String> {
    let params = ListItemsParams::new().with_collection(collection);
    let page = client.list_items(&params).await.unwrap();
    page.items.into_iter().map(|item| item.id).collect()
}

#[tokio::test]
async fn collections_and_trash_are_managed_on_the_chosen_profile() {
    let server = LiveServer::start_with_token("s3cret").await;
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("desktop.toml");
    let profiles = format!(
        r#"
        active_profile = "offline"
        [profiles.offline]
        mode = "remote"
        base_url = "http://127.0.0.1:9/"
        [profiles.vps]
        mode = "remote"
        base_url = "{}"
        auth = {{ type = "bearer", token = "s3cret" }}
        "#,
        server.url
    );
    std::fs::write(&config, profiles).unwrap();
    let run = async |args: &[&str]| mimir(&config, &[args, &["--profile", "vps"]].concat()).await;
    let client = &server.client;

    assert!(mimir(&config, &["collection", "list"]).await.is_err());
    let unknown = mimir(&config, &["plugins", "--profile", "nope"]).await;
    assert!(matches!(unknown, Err(DesktopError::UnknownProfile { .. })));
    assert_eq!(
        run(&["collection", "list"]).await.unwrap(),
        "No collections yet"
    );

    run(&["collection", "create", "Reading List"])
        .await
        .unwrap();
    run(&["collection", "create", "Rust", "--smart", "tag:rust"])
        .await
        .unwrap();
    let saved = client.list_collections().await.unwrap();
    let id_of = |kind| &saved.iter().find(|found| found.kind == kind).unwrap().id;
    let (manual, smart) = (id_of(CollectionKind::Manual), id_of(CollectionKind::Smart));
    let listed = run(&["collection", "ls"]).await.unwrap();
    for line in [
        format!("{manual}  manual  Reading List"),
        format!("{smart}  smart   Rust          tag:rust"),
    ] {
        assert!(listed.lines().any(|found| found == line), "{listed}");
    }

    let item = server.create_text("sourdough starter").await;
    run(&["collection", "rename", "reading list", "Kitchen"])
        .await
        .unwrap();
    run(&["collection", "add", "KITCHEN", &item]).await.unwrap();
    assert_eq!(items_in(client, manual).await, [item.as_str()]);
    run(&["collection", "remove", manual, &item]).await.unwrap();
    assert_eq!(items_in(client, manual).await, [""; 0]);

    let filed = rejection(run(&["collection", "add", "rust", &item]).await);
    assert!(filed.contains("smart collection"), "{filed}");
    let missing = rejection(run(&["collection", "delete", "Garage"]).await);
    assert!(missing.contains("Garage"), "{missing}");
    run(&["collection", "create", "kitchen"]).await.unwrap();
    let ambiguous = rejection(run(&["collection", "delete", "Kitchen"]).await);
    assert!(ambiguous.contains(manual.as_str()), "{ambiguous}");
    run(&["collection", "delete", manual]).await.unwrap();
    run(&["collection", "rm", "Kitchen"]).await.unwrap();
    let left = client.list_collections().await.unwrap();
    assert_eq!(left.len(), 1);

    assert_eq!(run(&["trash", "ls"]).await.unwrap(), "The trash is empty");
    let active = rejection(run(&["trash", "purge", &item]).await);
    assert!(active.contains("not in the trash"), "{active}");
    client.delete_item(&item).await.unwrap();
    let trash = run(&["trash", "list"]).await.unwrap();
    assert!(trash.starts_with(&item), "{trash}");
    assert!(trash.ends_with("sourdough starter"), "{trash}");

    run(&["trash", "restore", &item]).await.unwrap();
    assert!(client.get_item(&item).await.is_ok());
    client.delete_item(&item).await.unwrap();
    run(&["trash", "purge", &item]).await.unwrap();
    let gone = rejection(run(&["trash", "restore", &item]).await);
    assert!(gone.contains("not in the trash"), "{gone}");
}

#[tokio::test]
async fn plugins_are_listed_by_a_local_server_started_for_the_command() {
    let dir = tempfile::tempdir().unwrap();
    let bind = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .to_string();
    write_config(dir.path(), &bind);

    let listed = mimir(&dir.path().join("desktop.toml"), &["plugins"])
        .await
        .unwrap();
    let line = |id: &str| {
        let found = listed.lines().find(|line| line.starts_with(id));
        let found = found.unwrap_or_else(|| panic!("{id} is missing: {listed}"));
        found.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    assert!(
        line("extractor-web").starts_with("extractor-web enabled 0.1.0 hooks: item.extract"),
        "{listed}"
    );
    assert!(line("extractor-web").contains("permissions: items.read, items.enrich"));
    assert!(line("taxonomy-gardener").starts_with("taxonomy-gardener disabled"));
    assert!(
        std::net::TcpListener::bind(&bind).is_ok(),
        "the server started for the command is still running"
    );
}

struct ItemVault {
    server: LiveServer,
    config: PathBuf,
    _dir: TempDir,
}

impl ItemVault {
    async fn start() -> Self {
        let server = LiveServer::serve(ServerSetup {
            bind: "127.0.0.1:0".to_string(),
            auth_plugin: "auth-none".to_string(),
            enabled: vec!["auth-none".to_string(), "extractor-web".to_string()],
            plugin_configs: BTreeMap::new(),
            data_dir: None,
            runs_jobs: false,
            token: None,
            config_path: None,
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("desktop.toml");
        let profiles = format!(
            r#"
            active_profile = "vps"
            [profiles.vps]
            mode = "remote"
            base_url = "{}"
            "#,
            server.url
        );
        std::fs::write(&config, profiles).unwrap();
        Self {
            server,
            config,
            _dir: dir,
        }
    }

    async fn run(&self, args: &[&str]) -> DesktopResult<String> {
        mimir(&self.config, args).await
    }

    async fn ok(&self, args: &[&str]) -> String {
        self.run(args).await.unwrap()
    }

    async fn json<T: DeserializeOwned>(&self, args: &[&str]) -> T {
        let printed = self.ok(&[args, &["--json"]].concat()).await;
        serde_json::from_str(&printed).unwrap_or_else(|err| panic!("{err}: {printed}"))
    }

    async fn piped<T: DeserializeOwned>(&self, args: &[&str], input: &str) -> T {
        let args = [args, &["--json"]].concat();
        let printed = mimir_with_input(&self.config, &args, input).await.unwrap();
        serde_json::from_str(&printed).unwrap_or_else(|err| panic!("{err}: {printed}"))
    }

    async fn text(&self, text: &str, title: &str, tag: &str) -> String {
        let id = self.server.create_text(text).await;
        self.server.enrich(&id, title, &[tag]).await;
        id
    }
}

#[tokio::test]
async fn items_are_listed_by_query_collection_and_limit() {
    let vault = ItemVault::start().await;
    let client = &vault.server.client;
    assert_eq!(vault.ok(&["item", "list"]).await, "Your vault is empty");

    let bread = vault.text("sourdough starter", "Sourdough", "baking").await;
    let notes = vault
        .text("rust ownership notes", "Ownership", "rust")
        .await;
    vault.text("tomato soup", "Soup", "cooking").await;

    let listed = vault.ok(&["item", "ls"]).await;
    assert_eq!(listed.lines().count(), 3, "{listed}");
    let bread_line = listed.lines().find(|line| line.starts_with(&bread));
    let bread_line = bread_line.unwrap_or_else(|| panic!("{bread} is missing: {listed}"));
    assert!(bread_line.contains("Sourdough"), "{listed}");
    assert!(bread_line.ends_with("#baking"), "{listed}");
    let limited = vault.ok(&["item", "list", "--limit", "1"]).await;
    assert_eq!(limited.lines().count(), 1, "{limited}");

    let searched = vault.ok(&["item", "search", "tag:rust"]).await;
    assert!(searched.starts_with(&notes), "{searched}");
    assert_eq!(searched.lines().count(), 1, "{searched}");

    let request = CreateCollectionRequest {
        name: "Kitchen".to_string(),
        kind: CollectionKind::Manual,
        query: None,
        visibility: Visibility::default(),
    };
    let kitchen = client.create_collection(&request).await.unwrap();
    client
        .add_item_to_collection(&kitchen.id, &bread)
        .await
        .unwrap();
    let filed = vault.ok(&["item", "list", "--collection", "kitchen"]).await;
    assert!(filed.starts_with(&bread), "{filed}");
    assert_eq!(filed.lines().count(), 1, "{filed}");
    let unmatched = vault
        .ok(&["item", "list", "rust", "--collection", "Kitchen"])
        .await;
    assert_eq!(unmatched, "No matching items");
    let unknown = rejection(vault.run(&["item", "list", "--collection", "Garage"]).await);
    assert!(unknown.contains("Garage"), "{unknown}");

    let json = vault.ok(&["item", "list", "--json", "--limit", "2"]).await;
    let page: Vec<ItemSummary> = serde_json::from_str(&json).unwrap();
    assert_eq!(page.len(), 2);
}

#[tokio::test]
async fn item_show_reports_blobs_and_every_enrichment() {
    let vault = ItemVault::start().await;
    let image = vault.server.create_image(40).await;
    let (blob, image) = (&image.blobs[0], image.summary.id);
    let enrichment = |plugin_id: &str, stage, error: Option<&str>| EnrichmentInput {
        item_id: image.clone(),
        plugin_id: plugin_id.to_string(),
        stage,
        detected_kind: Some("image".to_string()),
        title: None,
        summary: None,
        extracted_text: Some("first line\nsecond line".to_string()),
        category: Some("screenshots".to_string()),
        auto_tags: vec!["receipt".to_string()],
        confidence: Some(0.5),
        data: Value::Null,
        error: error.map(str::to_string),
        updated_at: 1,
    };
    for (plugin_id, stage, error) in [
        ("extractor-web", JobStage::Extract, None),
        ("ocr", JobStage::Post, Some("ocr timed out")),
    ] {
        let enrichment = enrichment(plugin_id, stage, error);
        vault.server.record_enrichment(enrichment).await;
    }

    let report = vault.ok(&["item", "show", &image]).await;
    let blob_row = report
        .lines()
        .find(|line| line.starts_with(&format!("  {}", blob.id)));
    let blob_row = blob_row.unwrap_or_else(|| panic!("the blob is missing: {report}"));
    assert_eq!(
        blob_row.split_whitespace().collect::<Vec<_>>().join(" "),
        format!(
            "{} original image/png {} B shot.png",
            blob.id, blob.byte_size
        )
    );
    for expected in [
        format!("ID              {image}"),
        "Kind            image".to_string(),
        "Category        screenshots".to_string(),
        "Auto tags       #receipt".to_string(),
        "Blobs".to_string(),
        "Enrichments".to_string(),
        "  extractor-web (extract)".to_string(),
        "    Kind            image".to_string(),
        "    Auto tags       #receipt".to_string(),
        "    Confidence      0.50".to_string(),
        "    Extracted text  first line".to_string(),
        "                    second line".to_string(),
        "  ocr (post)".to_string(),
        "    Error           ocr timed out".to_string(),
    ] {
        assert!(
            report.lines().any(|line| line == expected),
            "{expected:?} in {report}"
        );
    }

    let json = vault.ok(&["item", "get", &image, "--json"]).await;
    let detail: ItemDetail = serde_json::from_str(&json).unwrap();
    assert_eq!(detail.summary.id, image);
    assert_eq!(detail.blobs[0].id, blob.id);
    assert_eq!(detail.enrichments.len(), 2);
    let missing = rejection(vault.run(&["item", "show", "nope"]).await);
    assert!(missing.contains("item nope was not found"), "{missing}");
}

#[tokio::test]
async fn items_are_reprocessed_and_moved_to_the_trash() {
    let vault = ItemVault::start().await;
    let bread = vault.text("sourdough starter", "Sourdough", "baking").await;

    assert_eq!(
        vault.ok(&["item", "reprocess", &bread]).await,
        format!("Queued {bread} for reprocessing")
    );
    let json = vault
        .ok(&[
            "item",
            "reprocess",
            &bread,
            "--plugin",
            "extractor-web",
            "--json",
        ])
        .await;
    let queued: ItemSummary = serde_json::from_str(&json).unwrap();
    assert_eq!(
        (queued.id.as_str(), queued.status),
        (bread.as_str(), ItemStatus::Pending)
    );
    assert_eq!(
        vault
            .ok(&["item", "reprocess", &bread, "--plugin", "extractor-web"])
            .await,
        format!("Queued {bread} for reprocessing by extractor-web")
    );
    let disabled = ["item", "reprocess", &bread, "--plugin", "taxonomy-gardener"];
    let disabled = rejection(vault.run(&disabled).await);
    assert!(disabled.contains("not enabled"), "{disabled}");
    let missing = rejection(vault.run(&["item", "reprocess", "nope"]).await);
    assert!(missing.contains("item nope was not found"), "{missing}");

    assert_eq!(
        vault.ok(&["item", "delete", &bread]).await,
        format!("Moved {bread} to trash; run `mimir trash restore {bread}` to undo")
    );
    assert!(vault.ok(&["trash", "list"]).await.starts_with(&bread));
    let missing = rejection(vault.run(&["item", "rm", &bread]).await);
    assert!(missing.contains("was not found"), "{missing}");

    let soup = vault.text("tomato soup", "Soup", "cooking").await;
    let trashed: Value = vault.json(&["item", "rm", &soup]).await;
    assert_eq!(
        trashed,
        json!({ "item_id": soup, "deleted": true, "hard": false })
    );
    assert_eq!(
        vault.ok(&["item", "delete", &bread, "--hard"]).await,
        format!("Permanently deleted {bread}")
    );
    let jam = vault.text("apricot jam", "Jam", "cooking").await;
    let purged: Value = vault.json(&["item", "delete", "--hard", &jam]).await;
    assert_eq!(
        purged,
        json!({ "item_id": jam, "deleted": true, "hard": true })
    );
    let client = &vault.server.client;
    for id in [&bread, &jam] {
        assert!(client.get_item(id).await.unwrap_err().is_not_found());
    }
    let trash = vault.ok(&["trash", "list"]).await;
    assert!(
        trash.starts_with(&soup) && !trash.contains(&bread),
        "{trash}"
    );
    let gone = rejection(vault.run(&["item", "delete", &bread, "--hard"]).await);
    assert!(gone.contains("was not found"), "{gone}");
}

#[tokio::test]
async fn plugin_actions_run_with_json_input_and_print_their_result() {
    let vault = ItemVault::start().await;
    vault.ok(&["plugins", "enable", "taxonomy-gardener"]).await;
    vault
        .ok(&["plugins", "set", "taxonomy-gardener", "model=thinker"])
        .await;

    let printed = vault
        .ok(&["plugins", "run", "taxonomy-gardener", "propose"])
        .await;
    let result: Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(result["analyzed_count"], 0);
    assert_eq!(result["model"], "thinker");
    assert_eq!(result["new_tags"], json!([]));

    let response: PluginActionResponse = vault
        .json(&[
            "plugins",
            "run",
            "taxonomy-gardener",
            "propose",
            "--input",
            r#"{"tags":["rust"],"tag_descriptions":{}}"#,
        ])
        .await;
    assert_eq!(
        (response.plugin_id.as_str(), response.action.as_str()),
        ("taxonomy-gardener", "propose")
    );
    assert_eq!(response.result["analyzed_count"], 0);

    let unknown = vault
        .run(&["plugins", "run", "taxonomy-gardener", "nope"])
        .await
        .unwrap_err()
        .to_string();
    assert!(unknown.contains("unknown gardener action"), "{unknown}");
    let passive = vault
        .run(&["plugins", "run", "extractor-web", "go"])
        .await
        .unwrap_err()
        .to_string();
    assert!(passive.contains("does not provide actions"), "{passive}");
}

#[tokio::test]
async fn items_are_added_from_words_flags_standard_input_and_files() {
    let vault = ItemVault::start().await;
    let client = &vault.server.client;

    let saved = vault
        .ok(&[
            "item",
            "add",
            "https://example.com/post",
            "--tag",
            "Rust,cli",
            "--tag",
            "#rust",
            "--note",
            "read later",
        ])
        .await;
    let id = saved
        .strip_prefix("Saved ")
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("{saved}"));
    assert_eq!(saved, format!("Saved {id} (https://example.com/post)"));
    let link = client.get_item(id).await.unwrap().summary;
    assert_eq!(link.source_url.as_deref(), Some("https://example.com/post"));
    assert_eq!(link.raw_text, None);
    assert_eq!(link.user_tags, ["rust", "cli"]);
    assert_eq!(link.user_note.as_deref(), Some("read later"));

    let words: ItemDetail = vault.json(&["item", "new", "sourdough", "starter"]).await;
    assert_eq!(words.summary.raw_text.as_deref(), Some("sourdough starter"));
    let flagged: ItemDetail = vault
        .json(&[
            "item",
            "create",
            "--text",
            "https://a.dev",
            "--url",
            "https://b.dev",
        ])
        .await;
    assert_eq!(
        (
            flagged.summary.raw_text.as_deref(),
            flagged.summary.source_url.as_deref()
        ),
        (Some("https://a.dev"), Some("https://b.dev"))
    );

    let piped_link: ItemDetail = vault
        .piped(&["item", "add", "--stdin"], "  https://a.dev/x \n")
        .await;
    assert_eq!(
        piped_link.summary.source_url.as_deref(),
        Some("https://a.dev/x")
    );
    let piped_text: ItemDetail = vault
        .piped(&["item", "add", "--stdin"], "line one\nline two\n")
        .await;
    assert_eq!(
        piped_text.summary.raw_text.as_deref(),
        Some("line one\nline two\n")
    );
    let empty = mimir_with_input(&vault.config, &["item", "add", "--stdin"], " \n").await;
    assert!(rejection(empty).contains("nothing to save"));

    let dir = tempfile::tempdir().unwrap();
    let png = encoded_image(90, image::ImageFormat::Png);
    let path = dir.path().join("receipt.png");
    std::fs::write(&path, &png).unwrap();
    let path = path.to_str().unwrap();
    let upload: ItemDetail = vault
        .json(&[
            "item", "add", "--file", path, "--note", "lunch", "--tag", "receipt",
        ])
        .await;
    let blob = &upload.blobs[0];
    assert_eq!(
        (blob.role, blob.mime_type.as_str(), blob.filename.as_deref()),
        (BlobRole::Original, "image/png", Some("receipt.png"))
    );
    assert_eq!(upload.summary.user_note.as_deref(), Some("lunch"));
    assert_eq!(upload.summary.user_tags, ["receipt"]);
    let missing = dir.path().join("missing.png");
    let unreadable = vault
        .run(&["item", "add", "--file", missing.to_str().unwrap()])
        .await;
    assert!(
        matches!(unreadable, Err(DesktopError::Capture(_))),
        "{unreadable:?}"
    );
}

#[tokio::test]
async fn item_blobs_are_downloaded_into_files_and_folders() {
    let vault = ItemVault::start().await;
    let image = vault.server.create_image(120).await;
    let (blob, id) = (&image.blobs[0], image.summary.id.as_str());
    let expected = encoded_image(120, image::ImageFormat::Png);
    let dir = tempfile::tempdir().unwrap();

    let folder = dir.path().to_str().unwrap();
    let saved = vault.ok(&["item", "blob", id, "--out", folder]).await;
    let in_folder = dir.path().join("shot.png");
    assert_eq!(
        saved,
        format!("Saved {} ({} B)", in_folder.display(), expected.len())
    );
    assert_eq!(std::fs::read(&in_folder).unwrap(), expected);

    let named = dir.path().join("copy.png");
    vault
        .ok(&[
            "item",
            "blob",
            id,
            &blob.id,
            "--out",
            named.to_str().unwrap(),
        ])
        .await;
    assert_eq!(std::fs::read(&named).unwrap(), expected);

    let unknown = rejection(vault.run(&["item", "blob", id, "nope"]).await);
    assert!(unknown.contains("has no blob nope"), "{unknown}");
    let text = vault.server.create_text("no files here").await;
    let bare = rejection(vault.run(&["item", "blob", &text]).await);
    assert!(bare.contains("has no files"), "{bare}");
    let missing = rejection(vault.run(&["item", "blob", "nope"]).await);
    assert!(missing.contains("item nope was not found"), "{missing}");
}

#[tokio::test]
async fn item_edit_changes_titles_notes_and_tags_like_the_launcher() {
    let vault = ItemVault::start().await;
    let client = &vault.server.client;
    let bread = vault.text("sourdough starter", "Sourdough", "baking").await;

    let edited: ItemSummary = vault
        .json(&[
            "item",
            "edit",
            &bread,
            "--title",
            "Bread",
            "--note",
            "feed daily",
            "--add-tag",
            "Rust,cli",
            "--remove-tag",
            "baking",
        ])
        .await;
    assert_eq!(edited.user_title.as_deref(), Some("Bread"));
    assert_eq!(edited.user_note.as_deref(), Some("feed daily"));
    assert_eq!(edited.user_tags, ["rust", "cli"]);
    assert_eq!(edited.removed_tags, ["baking"]);
    assert!(!edited.resolved_tags.contains(&"baking".to_string()));

    assert_eq!(
        vault
            .ok(&[
                "item",
                "edit",
                &bread,
                "--clear-title",
                "--clear-note",
                "--remove-tag",
                "cli"
            ])
            .await,
        format!("Updated {bread}")
    );
    let cleared = client.get_item(&bread).await.unwrap().summary;
    assert_eq!((cleared.user_title, cleared.user_note), (None, None));
    assert_eq!(cleared.user_tags, ["rust"]);

    let restored: ItemSummary = vault
        .json(&["item", "edit", &bread, "--add-tag", "baking"])
        .await;
    assert!(restored.removed_tags.iter().all(|tag| tag != "baking"));
    assert!(restored.resolved_tags.contains(&"baking".to_string()));
    let unchanged: ItemSummary = vault
        .json(&["item", "edit", &bread, "--add-tag", "rust"])
        .await;
    assert_eq!(unchanged.updated_at, restored.updated_at);

    let missing = rejection(vault.run(&["item", "edit", "nope", "--title", "x"]).await);
    assert!(missing.contains("item nope was not found"), "{missing}");
}

#[tokio::test]
async fn vault_maintenance_commands_print_text_or_json() {
    let vault = ItemVault::start().await;
    let client = &vault.server.client;
    let bread = vault.text("sourdough starter", "Sourdough", "baking").await;
    let notes = vault
        .text("rust ownership notes", "Ownership", "rust")
        .await;
    let soup = vault.text("tomato soup", "Soup", "cooking").await;

    let queued: BulkReprocessResponse = vault
        .json(&["item", "reprocess", "--query", "tag:rust"])
        .await;
    assert_eq!(queued.queued_ids, [notes.as_str()]);
    assert_eq!(
        vault
            .ok(&["item", "reprocess", "--all", "--limit", "2"])
            .await,
        "Queued 2 item(s) for reprocessing"
    );
    let kitchen: CollectionSummary = vault.json(&["collection", "create", "Kitchen"]).await;
    vault.ok(&["collection", "add", "kitchen", &soup]).await;
    let filed: BulkReprocessResponse = vault
        .json(&[
            "item",
            "reprocess",
            "--all",
            "--collection",
            &kitchen.id,
            "--plugin",
            "extractor-web",
        ])
        .await;
    assert_eq!(filed.queued_ids, [soup.as_str()]);
    let disabled = [
        "item",
        "reprocess",
        "--all",
        "--plugin",
        "taxonomy-gardener",
    ];
    let disabled = rejection(vault.run(&disabled).await);
    assert!(disabled.contains("not enabled"), "{disabled}");

    let renamed: CollectionSummary = vault
        .json(&["collection", "rename", "kitchen", "Pantry"])
        .await;
    assert_eq!(renamed.name, "Pantry");
    let collections: Vec<CollectionSummary> = vault.json(&["collection", "list"]).await;
    assert_eq!(collections.len(), 1);

    vault
        .ok(&["item", "edit", &notes, "--add-tag", "rust"])
        .await;
    client.delete_item(&bread).await.unwrap();
    let facets: VaultFacets = vault.json(&["facets"]).await;
    assert_eq!((facets.total, facets.trash), (2, 1));
    assert!(
        facets
            .tags
            .iter()
            .any(|tag| tag.name == "rust" && tag.count == 1),
        "{facets:?}"
    );
    let report = vault.ok(&["facets"]).await;
    for expected in ["Total  2", "Trash  1", "Types", "Tags"] {
        assert!(
            report.lines().any(|line| line == expected),
            "{expected:?} in {report}"
        );
    }
    assert!(
        report.lines().any(|line| line.starts_with("  #rust")),
        "{report}"
    );

    let trash: Vec<ItemSummary> = vault.json(&["trash", "list"]).await;
    assert_eq!(trash[0].id, bread);
    let restored: ItemSummary = vault.json(&["trash", "restore", &bread]).await;
    assert_eq!(restored.id, bread);
    client.delete_item(&bread).await.unwrap();
    client.delete_item(&notes).await.unwrap();
    let emptied: EmptyTrashResponse = vault.json(&["trash", "empty"]).await;
    assert_eq!(emptied.purged, 2);
    assert_eq!(
        vault.ok(&["trash", "empty"]).await,
        "The trash is already empty"
    );
    client.delete_item(&soup).await.unwrap();
    assert_eq!(
        vault.ok(&["trash", "empty"]).await,
        "Permanently deleted 1 item(s)"
    );
}

#[tokio::test]
async fn plugins_are_enabled_disabled_and_configured_by_their_schema() {
    let vault = ItemVault::start().await;
    let plugins: Vec<PluginInfo> = vault.json(&["plugins"]).await;
    assert!(
        plugins
            .iter()
            .any(|plugin| plugin.id == "classifier-system1")
    );

    let enabled: PluginInfo = vault
        .json(&["plugins", "enable", "classifier-system1"])
        .await;
    assert!(enabled.enabled);
    let configured: PluginInfo = vault
        .json(&[
            "plugins",
            "set",
            "classifier-system1",
            "model=jev-test",
            "tag_threshold=0.9",
            "timeout_ms=2500",
            "tags=rust, ai ,",
            "categories=",
            r#"tag_descriptions={"rust":"Rust code"}"#,
            "api_key=sk-test",
        ])
        .await;
    let config = &configured.config;
    assert_eq!(config["model"], json!("jev-test"));
    assert_eq!(config["tag_threshold"], json!(0.9));
    assert_eq!(config["timeout_ms"], json!(2500));
    assert_eq!(config["tags"], json!(["rust", "ai"]));
    assert_eq!(config["categories"], json!([]));
    assert_eq!(config["tag_descriptions"], json!({ "rust": "Rust code" }));
    assert!(
        configured
            .configured_secrets
            .contains(&"api_key".to_string())
    );

    assert_eq!(
        vault
            .ok(&["plugins", "set", "classifier-system1", "--unset", "model"])
            .await,
        "Saved the settings of classifier-system1"
    );
    let plugins = vault.server.client.list_plugins().await.unwrap();
    let classifier = plugins
        .iter()
        .find(|plugin| plugin.id == "classifier-system1")
        .unwrap();
    assert_eq!(classifier.config["model"], json!("jev-latest"));
    assert_eq!(classifier.config["timeout_ms"], json!(2500));

    let unknown = rejection(
        vault
            .run(&["plugins", "set", "classifier-system1", "nope=1"])
            .await,
    );
    assert!(unknown.contains("no setting \"nope\""), "{unknown}");
    assert!(unknown.contains("tag_threshold"), "{unknown}");
    let mistyped = ["plugins", "set", "classifier-system1", "tag_threshold=high"];
    let mistyped = rejection(vault.run(&mistyped).await);
    assert!(
        mistyped.contains("tag_threshold needs a number"),
        "{mistyped}"
    );
    let object = [
        "plugins",
        "set",
        "classifier-system1",
        "tag_descriptions=[1]",
    ];
    let object = rejection(vault.run(&object).await);
    assert!(object.contains("JSON object"), "{object}");
    let missing = rejection(vault.run(&["plugins", "enable", "nope"]).await);
    assert!(
        missing.contains("plugin nope is not installed"),
        "{missing}"
    );

    assert_eq!(
        vault
            .ok(&["plugins", "disable", "classifier-system1"])
            .await,
        "Disabled classifier-system1"
    );
    let disabled: PluginInfo = vault
        .json(&["plugins", "disable", "classifier-system1"])
        .await;
    assert!(!disabled.enabled);
}
