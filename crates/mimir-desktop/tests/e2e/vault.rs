use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mimir_client_sdk::{ListItemsParams, MimirClient};
use mimir_core::EnrichmentInput;
use mimir_desktop::cli::{Invocation, parse_args};
use mimir_desktop::error::{DesktopError, DesktopResult};
use mimir_desktop::vault::run_vault_command;
use mimir_protocol::{
    CollectionKind, CreateCollectionRequest, ItemDetail, ItemStatus, ItemSummary, JobStage,
    Visibility,
};
use serde_json::Value;
use tempfile::TempDir;

use crate::common::{LiveServer, ServerSetup};
use crate::garden::write_config;

async fn mimir(config: &Path, args: &[&str]) -> DesktopResult<String> {
    let config = ["--config", config.to_str().unwrap()];
    let args = args.iter().chain(&config).map(|arg| (*arg).to_string());
    match parse_args(args) {
        Ok(Invocation::Vault(options)) => run_vault_command(options).await,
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
}
