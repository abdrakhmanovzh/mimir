use std::path::Path;

use mimir_client_sdk::{ListItemsParams, MimirClient};
use mimir_desktop::cli::{Invocation, parse_args};
use mimir_desktop::error::{DesktopError, DesktopResult};
use mimir_desktop::vault::run_vault_command;
use mimir_protocol::CollectionKind;

use crate::common::LiveServer;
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
