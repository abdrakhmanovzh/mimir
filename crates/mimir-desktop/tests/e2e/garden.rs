use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::routing::post;
use mimir_client_sdk::MimirClient;
use mimir_desktop::ai::commands::run_ai_command;
use mimir_desktop::cli::{Invocation, parse_args};
use mimir_desktop::error::{DesktopError, DesktopResult};
use mimir_desktop::garden::commands::run_garden_command;
use mimir_desktop::plugin_settings::{CLASSIFIER_PLUGIN, classifier_settings, find_plugin};
use mimir_desktop::profile::ProfileStore;
use mimir_platform::{AiClassifierSettings, load_ai_settings, load_gardener_settings};
use mimir_protocol::{CreateItemRequest, PluginInfo};
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;

use crate::ai::connected_since;
use crate::common::{LiveServer, ServerSetup, idle_devices, launch};

const API_KEY: &str = "sk-garden";
const TRUE_DESCRIPTION: &str = "The content is about baking bread";

async fn mimir(dir: &Path, command: &str, input: &str) -> DesktopResult<String> {
    let line = format!("{command} --config {}", dir.join("desktop.toml").display());
    match parse_args(line.split(' ').map(str::to_string)) {
        Ok(Invocation::Ai(options)) => run_ai_command(options, &mut input.as_bytes()).await,
        Ok(Invocation::Garden(options)) => run_garden_command(options, &mut input.as_bytes()).await,
        other => panic!("{command:?} is not a plugin command: {other:?}"),
    }
}

async fn garden_answer(State(prompts): State<Arc<Mutex<Vec<Value>>>>, body: String) -> String {
    let request: Value = serde_json::from_str(&body).unwrap();
    let prompt: Value =
        serde_json::from_str(request["messages"][1]["content"].as_str().unwrap()).unwrap();
    let ids: Vec<&Value> = ["untagged_items", "tagged_items"]
        .into_iter()
        .flat_map(|list| prompt[list].as_array().unwrap())
        .map(|item| &item["id"])
        .collect();
    let answer = json!({
        "new_tags": [{
            "name": "baking",
            "true_description": TRUE_DESCRIPTION,
            "false_description": "Baking is only mentioned",
            "reason": "Bread comes up often",
            "matching_item_ids": ids,
        }],
        "improved_tags": [],
        "new_collections": [{
            "name": "Kitchen",
            "reason": "A home for recipes",
            "matching_item_ids": ids,
        }],
    });
    prompts.lock().unwrap().push(prompt);
    json!({ "choices": [{ "message": { "content": answer.to_string() } }] }).to_string()
}

async fn classifier_answer(body: String) -> String {
    let request: Value = serde_json::from_str(&body).unwrap();
    let answers: Map<String, Value> = request["questions"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(id, question)| {
            let answer = match id.as_str() {
                "detected_kind" => json!({ "choice": "note", "confidence": 0.9 }),
                _ if question.to_string().contains(TRUE_DESCRIPTION)
                    || id.starts_with("collection:") =>
                {
                    json!({ "noul": 0.99 })
                }
                _ => json!({ "noul": 0.01 }),
            };
            (id.clone(), answer)
        })
        .collect();
    json!({ "answers": answers }).to_string()
}

async fn start_models() -> (String, Arc<Mutex<Vec<Value>>>) {
    let prompts = Arc::<Mutex<Vec<Value>>>::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/v1/chat/completions", post(garden_answer))
        .route("/v1/systemone", post(classifier_answer))
        .with_state(Arc::clone(&prompts));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, prompts)
}

pub fn write_config(dir: &Path, bind: &str) {
    std::fs::write(
        dir.join("test-binary"),
        std::env::current_exe().unwrap().to_str().unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("desktop.toml"),
        format!(
            r#"
            active_profile = "local"
            [profiles.local]
            mode = "local_managed"
            bind = "{bind}"
            data_dir = "{dir}"
            config_path = "{dir}/mimir.toml"
            server_bin = "{fixtures}/managed-server.sh"
            "#,
            dir = dir.display(),
            fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"),
        ),
    )
    .unwrap();
    std::fs::write(dir.join("mimir.toml"), "").unwrap();
}

async fn tags_of(client: &MimirClient, id: &str, expected: &[&str]) {
    let settled = async {
        loop {
            if let Ok(item) = client.get_item(id).await
                && item.summary.resolved_tags == expected
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), settled)
        .await
        .unwrap();
}

struct Vault {
    dir: TempDir,
    bind: String,
    client: MimirClient,
    models: String,
    prompts: Arc<Mutex<Vec<Value>>>,
}

impl Vault {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let bind = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .unwrap()
            .to_string();
        write_config(dir.path(), &bind);
        let (models, prompts) = start_models().await;
        Self {
            client: MimirClient::from_url(format!("http://{bind}")).unwrap(),
            dir,
            bind,
            models,
            prompts,
        }
    }

    fn server_config(&self) -> PathBuf {
        self.dir.path().join("mimir.toml")
    }

    fn saved_taxonomy(&self) -> AiClassifierSettings {
        load_ai_settings(&self.server_config()).unwrap()
    }

    async fn live_taxonomy(&self) -> AiClassifierSettings {
        let plugins = self.client.list_plugins().await.unwrap();
        classifier_settings(find_plugin(&plugins, CLASSIFIER_PLUGIN).unwrap()).settings
    }

    async fn run(&self, command: &str, input: &str) -> DesktopResult<String> {
        mimir(self.dir.path(), command, input).await
    }

    async fn enable_classifier(&self) {
        let command = format!("ai configure --enable --url {} --tags rust", self.models);
        self.run(&command, "").await.unwrap();
    }

    async fn enable_gardener(&self) -> String {
        let command = format!(
            "garden configure --enable --url {} --model thinker --max-items 5 --api-key-stdin",
            self.models
        );
        self.run(&command, &format!("{API_KEY}\n")).await.unwrap()
    }
}

#[test]
fn garden_run_applies_the_proposal_live_and_reclassifies_matching_items() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let vault = runtime.block_on(Vault::new());
    let profiles = ProfileStore::load(Some(vault.dir.path().join("desktop.toml")), None).unwrap();
    let launched = launch(&vault.dir.path().join("ipc.sock"), profiles, idle_devices());
    let recall = launched.recall;

    runtime.block_on(async {
        let first = connected_since(&recall, 0).await;
        let missing = recall.garden_propose().await;
        assert!(
            matches!(missing, Err(DesktopError::GardenerUnavailable)),
            "{missing:?}"
        );
        vault.enable_classifier().await;
        vault.enable_gardener().await;
        assert_eq!(recall.state().session, first);

        let request = CreateItemRequest {
            raw_text: Some("sourdough starter".into()),
            ..CreateItemRequest::default()
        };
        let created = vault.client.create_item(&request).await.unwrap();
        let item = created.summary.id;
        let proposed = vault.run("garden run", "").await.unwrap();
        for expected in [
            "1 item (1 untagged) with thinker",
            "#baking",
            "Kitchen",
            "--apply",
        ] {
            assert!(proposed.contains(expected), "{proposed}");
        }
        let json: Value =
            serde_json::from_str(&vault.run("garden run --json", "").await.unwrap()).unwrap();
        assert_eq!(
            (
                json["proposal"]["new_tags"][0]["name"].clone(),
                json["applied"].clone()
            ),
            (json!("baking"), Value::Null)
        );
        assert_eq!(vault.prompts.lock().unwrap()[0]["tags"], json!(["rust"]));
        assert_eq!(vault.live_taxonomy().await.tags, ["rust"]);
        assert_eq!(vault.client.list_collections().await.unwrap(), []);

        let applied = vault
            .run("garden run --apply --reprocess", "")
            .await
            .unwrap();
        assert!(
            applied.ends_with("Applied: 1 tag updated, 1 collection created, 1 item queued"),
            "{applied}"
        );
        let taxonomy = vault.live_taxonomy().await;
        assert_eq!(taxonomy.tags, ["rust", "baking"]);
        assert_eq!(
            taxonomy.tag_descriptions["baking"].true_description,
            TRUE_DESCRIPTION
        );
        assert_eq!(vault.saved_taxonomy().tags, taxonomy.tags);
        tags_of(&vault.client, &item, &["baking"]).await;
        assert_eq!(recall.state().session, first);

        let names = vec![" kitchen".to_string(), "Garage".to_string()];
        assert_eq!(recall.garden_apply_collections(names).await.unwrap(), 1);
        let ids = vec![item, "deleted".to_string()];
        assert_eq!(recall.reprocess_items(ids).await.unwrap(), 1);
        let proposal = recall.garden_propose().await.unwrap();
        assert!(proposal.is_empty(), "{proposal:?}");
    });
    launched.services.join();
}

#[tokio::test]
async fn garden_run_starts_and_stops_the_local_server_when_none_is_running() {
    let vault = Vault::new().await;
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
    assert!(!configured.contains(API_KEY), "{configured}");
    let saved = load_gardener_settings(&vault.server_config()).unwrap();
    assert_eq!(
        (saved.api_key.as_deref(), saved.max_items),
        (Some(API_KEY), 5)
    );
    let status = vault.run("garden status --json", "").await.unwrap();
    assert!(!status.contains(API_KEY), "{status}");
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
