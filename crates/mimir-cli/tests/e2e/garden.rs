use std::collections::BTreeMap;

use mimir_platform::load_gardener_settings;
use mimir_protocol::PluginInfo;
use mimir_testkit::{GARDEN_API_KEY, GardenVault, LiveServer, ServerSetup};

#[tokio::test]
async fn garden_run_starts_and_stops_the_local_server_when_none_is_running() {
    let vault = GardenVault::new().await;
    let seed = LiveServer::serve(ServerSetup {
        bind: "127.0.0.1:0".into(),
        auth_plugin: "auth-none".into(),
        enabled: vec!["auth-none".into()],
        plugin_configs: BTreeMap::new(),
        data_dir: Some(vault.dir.path().to_path_buf()),
        runs_jobs: false,
        token: None,
        config_path: None,
    })
    .await;
    seed.create_text("sourdough starter").await;
    drop(seed);

    let disabled = vault.run("garden run", "").await.unwrap_err();
    assert!(disabled.to_string().contains("garden enable"), "{disabled}");
    vault.enable_classifier().await;
    let configured = vault.enable_gardener().await;
    for expected in ["enabled", "thinker", "saved", vault.models.as_str()] {
        assert!(configured.contains(expected), "{configured}");
    }
    assert!(!configured.contains(GARDEN_API_KEY), "{configured}");
    let saved = load_gardener_settings(&vault.server_config()).unwrap();
    assert_eq!(
        (saved.api_key.as_deref(), saved.max_items),
        (Some(GARDEN_API_KEY), 5)
    );
    let status = vault.run("garden status --json", "").await.unwrap();
    assert!(!status.contains(GARDEN_API_KEY), "{status}");
    let status: PluginInfo = serde_json::from_str(&status).unwrap();
    assert_eq!(
        (status.enabled, status.configured_secrets),
        (true, vec!["api_key".to_string()])
    );

    let applied = vault
        .run("garden run --apply --reprocess", "")
        .await
        .unwrap();
    for expected in [
        "Applied: 1 tag updated, 1 collection created, 1 item queued",
        "the next time the local server runs",
    ] {
        assert!(applied.contains(expected), "{applied}");
    }
    let taxonomy = vault.saved_taxonomy();
    assert_eq!(taxonomy.tags, ["rust", "baking"]);
    vault
        .run("ai configure --tag-threshold 0.5", "")
        .await
        .unwrap();
    let retuned = vault.saved_taxonomy();
    assert_eq!(
        (retuned.tag_threshold, retuned.tag_descriptions),
        (0.5, taxonomy.tag_descriptions)
    );

    let unchanged = vault.run("garden run --apply", "").await.unwrap();
    assert!(unchanged.contains("no changes suggested"), "{unchanged}");
    assert!(
        std::net::TcpListener::bind(&vault.bind).is_ok(),
        "the server started for the command is still running"
    );
}

#[tokio::test]
async fn garden_run_uses_the_llm_plugin_until_it_is_cleared() {
    let vault = GardenVault::new().await;
    vault.enable_classifier().await;
    let direct = vault.enable_gardener().await;
    let server = LiveServer::serve(ServerSetup {
        bind: vault.bind.clone(),
        auth_plugin: "auth-none".into(),
        enabled: vec![
            "auth-none".into(),
            "classifier-system1".into(),
            "taxonomy-gardener".into(),
            "llm-openai".into(),
        ],
        plugin_configs: BTreeMap::from([(
            "llm-openai".to_string(),
            serde_json::Map::from_iter([
                ("base_url".to_string(), vault.models.clone().into()),
                ("model".to_string(), "delegate".into()),
            ]),
        )]),
        data_dir: None,
        runs_jobs: false,
        token: None,
        config_path: Some(vault.server_config()),
    })
    .await;
    server.create_text("sourdough starter").await;

    let delegated = vault
        .run("garden configure --enable --llm-plugin llm-openai", "")
        .await
        .unwrap();
    assert!(delegated.contains("LLM plugin llm-openai"), "{delegated}");
    for unused in ["Base URL", "Model", "API key"] {
        assert!(!delegated.contains(unused), "{delegated}");
    }
    let saved = load_gardener_settings(&vault.server_config()).unwrap();
    assert_eq!(saved.llm_plugin.as_deref(), Some("llm-openai"));
    let proposed = vault.run("garden run", "").await.unwrap();
    assert!(proposed.contains("with delegate"), "{proposed}");

    let command = format!(
        "garden configure --llm-plugin= --url {} --model thinker",
        vault.models
    );
    let restored = vault.run(&command, "").await.unwrap();
    assert!(!restored.contains("LLM plugin"), "{restored}");
    assert!(direct.contains("Base URL") && restored.contains("Base URL"));
    let saved = load_gardener_settings(&vault.server_config()).unwrap();
    assert_eq!(saved.llm_plugin, None);
    let proposed = vault.run("garden run", "").await.unwrap();
    assert!(proposed.contains("with thinker"), "{proposed}");
}
