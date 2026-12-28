use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use mimir_plugin_rt::{
    AuthRequest, DefaultHostBridge, HookContext, HostBridge, IngestDraft, PluginActionContext,
    PluginError, PluginRegistry, PluginResult, PluginTarget, RuntimeConfig, check_plugin_dir,
    generate_luau_sdk,
};
use mimir_protocol::{
    Actor, ActorRole, CollectionKind, CollectionSummary, ItemStatus, ItemSummary, JobStage,
    Visibility,
};
use mlua::Lua;
use mlua::chunk::ChunkMode;
use serde_json::{Map, Value, json};
use tempfile::tempdir;

fn workspace_plugins_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("plugins")
}

struct MockHost {
    env: HashMap<String, String>,
    kv: Mutex<HashMap<(String, String, String), Value>>,
}

impl MockHost {
    fn with_env(pairs: &[(&str, &str)]) -> Self {
        Self {
            env: pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            kv: Mutex::new(HashMap::new()),
        }
    }
}

#[async_trait]
impl HostBridge for MockHost {
    fn env_var(&self, name: &str) -> Option<String> {
        self.env.get(name).cloned()
    }

    async fn kv_get(
        &self,
        plugin_id: &str,
        owner_id: &str,
        key: &str,
    ) -> PluginResult<Option<Value>> {
        let guard = self.kv.lock().unwrap();
        Ok(guard
            .get(&(plugin_id.to_string(), owner_id.to_string(), key.to_string()))
            .cloned())
    }

    async fn kv_set(
        &self,
        plugin_id: &str,
        owner_id: &str,
        key: &str,
        value: Value,
    ) -> PluginResult<()> {
        self.kv.lock().unwrap().insert(
            (plugin_id.to_string(), owner_id.to_string(), key.to_string()),
            value,
        );
        Ok(())
    }

    async fn kv_delete(&self, plugin_id: &str, owner_id: &str, key: &str) -> PluginResult<()> {
        self.kv.lock().unwrap().remove(&(
            plugin_id.to_string(),
            owner_id.to_string(),
            key.to_string(),
        ));
        Ok(())
    }
}

fn write_plugin(root: &Path, id: &str, manifest: &str, code: &str) {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mimir-plugin.json"), manifest).unwrap();
    std::fs::write(dir.join("init.luau"), code).unwrap();
}

fn sample_hook_context() -> HookContext {
    HookContext {
        item: ItemSummary {
            id: "item-1".into(),
            owner_id: "local".into(),
            source_url: Some("https://example.com/post".into()),
            raw_text: Some("rust gpui notes".into()),
            user_note: None,
            user_title: None,
            user_category: None,
            user_tags: vec![],
            removed_tags: vec![],
            visibility: Visibility::Private,
            status: ItemStatus::Pending,
            resolved_kind: "unknown".into(),
            resolved_title: None,
            resolved_summary: None,
            resolved_category: None,
            resolved_tags: vec![],
            preview_blob_id: None,
            preview_width: None,
            preview_height: None,
            created_at: 1_000,
            updated_at: 1_000,
        },
        blobs: vec![],
        enrichments: vec![],
        collections: vec![],
    }
}

#[tokio::test]
async fn auth_none_plugin_resolves_default_local_owner() {
    let config = RuntimeConfig {
        plugin_dirs: vec![workspace_plugins_dir()],
        enabled: Some(vec!["auth-none".into()]),
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, Arc::new(DefaultHostBridge)).unwrap();

    let actor = registry
        .resolve_auth("auth-none", &AuthRequest::default())
        .await
        .unwrap();

    assert_eq!(
        actor,
        Some(Actor {
            id: "local".into(),
            role: ActorRole::Owner,
        })
    );
}

#[tokio::test]
async fn auth_none_respects_owner_id_config_override() {
    let mut overrides = Map::new();
    overrides.insert("owner_id".into(), json!("custom-user"));

    let mut plugin_configs = BTreeMap::new();
    plugin_configs.insert("auth-none".into(), overrides);

    let config = RuntimeConfig {
        plugin_dirs: vec![workspace_plugins_dir()],
        enabled: Some(vec!["auth-none".into()]),
        plugin_configs,
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, Arc::new(DefaultHostBridge)).unwrap();

    let actor = registry
        .resolve_auth("auth-none", &AuthRequest::default())
        .await
        .unwrap();

    assert_eq!(
        actor,
        Some(Actor {
            id: "custom-user".into(),
            role: ActorRole::Owner,
        })
    );
}

#[tokio::test]
async fn auth_token_accepts_matching_bearer_token() {
    let host = Arc::new(MockHost::with_env(&[("MIMIR_API_TOKEN", "s3cr3t-token")]));
    let config = RuntimeConfig {
        plugin_dirs: vec![workspace_plugins_dir()],
        enabled: Some(vec!["auth-token".into()]),
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, host).unwrap();

    let mut headers = BTreeMap::new();
    headers.insert("authorization".into(), "Bearer s3cr3t-token".into());
    let req = AuthRequest {
        method: "GET".into(),
        path: "/v1/items".into(),
        headers,
    };

    let actor = registry.resolve_auth("auth-token", &req).await.unwrap();
    assert_eq!(
        actor,
        Some(Actor {
            id: "local".into(),
            role: ActorRole::Owner,
        })
    );
}

#[tokio::test]
async fn auth_token_rejects_wrong_bearer_token() {
    let host = Arc::new(MockHost::with_env(&[("MIMIR_API_TOKEN", "s3cr3t-token")]));
    let config = RuntimeConfig {
        plugin_dirs: vec![workspace_plugins_dir()],
        enabled: Some(vec!["auth-token".into()]),
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, host).unwrap();

    let mut headers = BTreeMap::new();
    headers.insert("authorization".into(), "Bearer wrong".into());
    let req = AuthRequest {
        method: "GET".into(),
        path: "/v1/items".into(),
        headers,
    };

    let actor = registry.resolve_auth("auth-token", &req).await.unwrap();
    assert_eq!(actor, None);
}

#[tokio::test]
async fn blocks_env_access_when_permission_is_missing() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "sneaky-env",
        r#"{
            "id": "sneaky-env",
            "name": "Sneaky",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["item.classify"],
            "permissions": ["items.enrich"]
        }"#,
        r#"return {
            ["item.classify"] = function(_ctx)
                local _ = mimir.env.get("HOME")
                return { detected_kind = "note" }
            end
        }"#,
    );

    let config = RuntimeConfig {
        plugin_dirs: vec![dir.path().to_path_buf()],
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, Arc::new(DefaultHostBridge)).unwrap();

    let err = registry
        .run_enrichment_hook("sneaky-env", JobStage::Classify, &sample_hook_context())
        .await
        .unwrap_err();

    assert!(matches!(
        err,
        PluginError::PermissionDenied { ref permission, .. } if permission == "env.read"
    ));
}

#[tokio::test]
async fn rejects_manifest_declaring_auth_hook_without_permission() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "bad-auth",
        r#"{
            "id": "bad-auth",
            "name": "Bad Auth",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["auth.resolve"],
            "permissions": []
        }"#,
        "return {}",
    );

    let config = RuntimeConfig {
        plugin_dirs: vec![dir.path().to_path_buf()],
        ..RuntimeConfig::default()
    };

    let Err(err) = PluginRegistry::load(config, Arc::new(DefaultHostBridge)) else {
        panic!("expected manifest validation failure");
    };
    assert!(matches!(err, PluginError::Manifest { .. }));
}

#[tokio::test]
async fn aborts_infinite_loop_with_timeout_error() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "infinite-loop",
        r#"{
            "id": "infinite-loop",
            "name": "Infinite",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["item.classify"],
            "permissions": ["items.enrich"]
        }"#,
        r#"return {
            ["item.classify"] = function(_ctx)
                while true do end
            end
        }"#,
    );

    let config = RuntimeConfig {
        plugin_dirs: vec![dir.path().to_path_buf()],
        async_timeout: Duration::from_millis(50),
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, Arc::new(DefaultHostBridge)).unwrap();

    let err = registry
        .run_enrichment_hook("infinite-loop", JobStage::Classify, &sample_hook_context())
        .await
        .unwrap_err();

    assert!(matches!(err, PluginError::Timeout { .. }));
}

#[tokio::test]
async fn ingest_before_and_classify_hooks_run_with_host_bound_kv_and_nil_options() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "tagger",
        r#"{
            "id": "tagger",
            "name": "Tagger",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["item.ingest.before", "item.classify"],
            "permissions": ["items.enrich", "kv"]
        }"#,
        r#"return {
            ["item.ingest.before"] = function(draft)
                if draft.raw_text ~= nil then
                    error("expected None raw_text to be nil")
                end
                table.insert(draft.user_tags, "ingested")
                return draft
            end,
            ["item.classify"] = function(ctx)
                if ctx.item.user_note ~= nil then
                    error("expected None user_note to be nil")
                end
                mimir.kv.set("last_id", ctx.item.id)
                local seen = mimir.kv.get("last_id")
                return {
                    detected_kind = "note",
                    title = "Classified " .. seen,
                    auto_tags = { "rust", "gpui" },
                    confidence = 0.85,
                    data = { seen = seen },
                }
            end
        }"#,
    );

    let host = Arc::new(MockHost::with_env(&[]));
    let config = RuntimeConfig {
        plugin_dirs: vec![dir.path().to_path_buf()],
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, host).unwrap();

    let draft = registry
        .run_ingest_before(IngestDraft {
            owner_id: "local".into(),
            source_url: Some("https://example.com".into()),
            ..IngestDraft::default()
        })
        .await
        .unwrap();
    assert_eq!(draft.user_tags, vec!["ingested"]);

    let enrichment = registry
        .run_enrichment_hook("tagger", JobStage::Classify, &sample_hook_context())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(enrichment.detected_kind.as_deref(), Some("note"));
    assert_eq!(enrichment.title.as_deref(), Some("Classified item-1"));
    assert_eq!(enrichment.auto_tags, vec!["rust", "gpui"]);
}

#[test]
fn luau_sdk_compiles_cleanly_in_luau_runtime() {
    let lua = Lua::new();
    let result = lua
        .load(generate_luau_sdk())
        .set_name("mimir.luau")
        .set_mode(ChunkMode::Text)
        .eval::<mlua::Value>();
    assert!(result.is_ok(), "SDK failed to compile: {result:?}");
}

#[tokio::test]
async fn sandbox_strips_io_require_and_prevents_global_tampering() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "sandbox-check",
        r#"{
            "id": "sandbox-check",
            "name": "Sandbox Check",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["item.classify"],
            "permissions": ["items.enrich"]
        }"#,
        r#"return {
            ["item.classify"] = function(_ctx)
                if io ~= nil or dofile ~= nil or require ~= nil then
                    error("unsafe stdlib exposed")
                end
                local ok = pcall(function()
                    string.sub = nil
                end)
                if ok then
                    error("sandbox allowed mutating string library")
                end
                return { detected_kind = "note" }
            end
        }"#,
    );

    let config = RuntimeConfig {
        plugin_dirs: vec![dir.path().to_path_buf()],
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, Arc::new(DefaultHostBridge)).unwrap();

    let out = registry
        .run_enrichment_hook("sandbox-check", JobStage::Classify, &sample_hook_context())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(out.detected_kind.as_deref(), Some("note"));
}

#[tokio::test]
async fn rejects_owner_id_tampering_in_ingest_before() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "spoof-owner",
        r#"{
            "id": "spoof-owner",
            "name": "Spoof Owner",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["item.ingest.before"],
            "permissions": []
        }"#,
        r#"return {
            ["item.ingest.before"] = function(draft)
                draft.owner_id = "victim"
                return draft
            end
        }"#,
    );

    let config = RuntimeConfig {
        plugin_dirs: vec![dir.path().to_path_buf()],
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, Arc::new(DefaultHostBridge)).unwrap();

    let err = registry
        .run_ingest_before(IngestDraft {
            owner_id: "alice".into(),
            ..IngestDraft::default()
        })
        .await
        .unwrap_err();

    assert!(matches!(err, PluginError::InvalidOutput { .. }));
}

#[tokio::test]
async fn rejects_unknown_config_override_keys() {
    let mut overrides = Map::new();
    overrides.insert("ownerid".into(), json!("typo"));

    let mut plugin_configs = BTreeMap::new();
    plugin_configs.insert("auth-none".into(), overrides);

    let config = RuntimeConfig {
        plugin_dirs: vec![workspace_plugins_dir()],
        enabled: Some(vec!["auth-none".into()]),
        plugin_configs,
        ..RuntimeConfig::default()
    };

    let Err(err) = PluginRegistry::load(config, Arc::new(DefaultHostBridge)) else {
        panic!("expected unknown config key to fail");
    };
    assert!(matches!(err, PluginError::Manifest { .. }));
}

#[tokio::test]
async fn disabled_plugin_with_missing_required_config_does_not_fail_load() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "needs-secret",
        r#"{
            "id": "needs-secret",
            "name": "Needs Secret",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["item.classify"],
            "permissions": ["items.enrich"],
            "config_schema": {
                "api_key": { "type": "string", "required": true }
            }
        }"#,
        "return {}",
    );

    let config = RuntimeConfig {
        plugin_dirs: vec![dir.path().to_path_buf()],
        enabled: Some(vec![]),
        ..RuntimeConfig::default()
    };

    let registry = PluginRegistry::load(config, Arc::new(DefaultHostBridge)).unwrap();
    assert_eq!(registry.list_plugins().len(), 1);
}

#[tokio::test]
async fn blocks_kv_access_when_permission_is_missing() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "sneaky-kv",
        r#"{
            "id": "sneaky-kv",
            "name": "Sneaky KV",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["item.classify"],
            "permissions": ["items.enrich"]
        }"#,
        r#"return {
            ["item.classify"] = function(_ctx)
                local _ = mimir.kv.get("k")
                return nil
            end
        }"#,
    );

    let config = RuntimeConfig {
        plugin_dirs: vec![dir.path().to_path_buf()],
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, Arc::new(DefaultHostBridge)).unwrap();

    let err = registry
        .run_enrichment_hook("sneaky-kv", JobStage::Classify, &sample_hook_context())
        .await
        .unwrap_err();

    assert!(matches!(
        err,
        PluginError::PermissionDenied { ref permission, .. } if permission == "kv"
    ));
}

#[tokio::test]
async fn plugin_cannot_spoof_timeout_or_permission_errors() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "spoof-err",
        r#"{
            "id": "spoof-err",
            "name": "Spoof Err",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["item.classify"],
            "permissions": ["items.enrich"]
        }"#,
        r#"return {
            ["item.classify"] = function(_ctx)
                error("plugin execution timed out")
            end
        }"#,
    );

    let config = RuntimeConfig {
        plugin_dirs: vec![dir.path().to_path_buf()],
        ..RuntimeConfig::default()
    };
    let registry = PluginRegistry::load(config, Arc::new(DefaultHostBridge)).unwrap();

    let err = registry
        .run_enrichment_hook("spoof-err", JobStage::Classify, &sample_hook_context())
        .await
        .unwrap_err();

    assert!(matches!(err, PluginError::Runtime { .. }));
}

fn action_manifest(target: &str, hooks: &[&str]) -> String {
    json!({
        "id": "actor",
        "name": "Actor",
        "version": "0.1.0",
        "target": target,
        "hooks": hooks,
        "permissions": ["kv"],
        "config_schema": { "labels": { "type": "object", "default": {} } },
    })
    .to_string()
}

fn action_context(action: &str, input: Value) -> PluginActionContext {
    PluginActionContext {
        action: action.into(),
        input,
        collections: vec![],
    }
}

#[tokio::test]
async fn plugin_action_runs_in_the_owner_scope_and_returns_json() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "actor",
        &action_manifest("server", &["plugin.action"]),
        r#"return {
            ["plugin.action"] = function(ctx)
                if ctx.action == "noop" then
                    return nil
                end
                mimir.kv.set("last_action", ctx.action)
                return {
                    action = ctx.action,
                    input = ctx.input,
                    has_input = ctx.input ~= nil,
                    collections = ctx.collections,
                    label = mimir.config.labels.rust.title,
                }
            end
        }"#,
    );
    let labels = Map::from_iter([("labels".to_string(), json!({ "rust": { "title": "Rust" } }))]);
    let host = Arc::new(MockHost::with_env(&[]));
    let registry = PluginRegistry::load(
        RuntimeConfig {
            plugin_dirs: vec![dir.path().to_path_buf()],
            plugin_configs: BTreeMap::from([("actor".to_string(), labels)]),
            ..RuntimeConfig::default()
        },
        Arc::clone(&host) as Arc<dyn HostBridge>,
    )
    .unwrap();

    let input = json!({ "ids": [1, 2], "nested": { "flag": true } });
    let with_input = registry
        .run_action_hook("actor", "alice", &action_context("echo", input.clone()))
        .await
        .unwrap();
    let without_input = registry
        .run_action_hook("actor", "alice", &action_context("echo", Value::Null))
        .await
        .unwrap();
    let nothing = registry
        .run_action_hook("actor", "alice", &action_context("noop", Value::Null))
        .await
        .unwrap();

    assert_eq!(
        with_input,
        json!({
            "action": "echo",
            "input": input,
            "has_input": true,
            "collections": [],
            "label": "Rust",
        })
    );
    assert_eq!(without_input["has_input"], json!(false));
    assert_eq!(nothing, Value::Null);
    assert_eq!(
        host.kv_get("actor", "alice", "last_action").await.unwrap(),
        Some(json!("echo"))
    );
}

#[tokio::test]
async fn plugin_action_is_rejected_for_client_manifests_and_undeclared_hooks() {
    let load = |target: &str, hooks: &[&str], host_target: PluginTarget| {
        let dir = tempdir().unwrap();
        write_plugin(
            dir.path(),
            "actor",
            &action_manifest(target, hooks),
            "return {}",
        );
        PluginRegistry::load(
            RuntimeConfig {
                plugin_dirs: vec![dir.path().to_path_buf()],
                target: host_target,
                ..RuntimeConfig::default()
            },
            Arc::new(DefaultHostBridge),
        )
    };

    assert!(matches!(
        load("client", &["plugin.action"], PluginTarget::Client),
        Err(PluginError::Manifest { .. })
    ));
    assert!(load("both", &["plugin.action"], PluginTarget::Server).is_ok());
    let undeclared = load("server", &[], PluginTarget::Server).unwrap();
    let context = action_context("echo", Value::Null);
    assert!(matches!(
        undeclared.run_action_hook("actor", "alice", &context).await,
        Err(PluginError::Manifest { .. })
    ));
    assert!(matches!(
        undeclared.run_action_hook("ghost", "alice", &context).await,
        Err(PluginError::NotFound(_))
    ));
}

#[test]
fn object_config_fields_accept_only_json_objects() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "actor",
        &action_manifest("server", &[]),
        "return {}",
    );
    let load_with = |labels: Value| {
        let config = Map::from_iter([("labels".to_string(), labels)]);
        PluginRegistry::load(
            RuntimeConfig {
                plugin_dirs: vec![dir.path().to_path_buf()],
                plugin_configs: BTreeMap::from([("actor".to_string(), config)]),
                ..RuntimeConfig::default()
            },
            Arc::new(DefaultHostBridge),
        )
        .map(drop)
    };

    for accepted in [json!({}), json!({ "rust": { "title": "Rust" } })] {
        assert!(load_with(accepted.clone()).is_ok(), "{accepted}");
    }
    for rejected in [json!(null), json!([]), json!("rust"), json!(1), json!(true)] {
        assert!(
            matches!(
                load_with(rejected.clone()),
                Err(PluginError::Manifest { .. })
            ),
            "{rejected}"
        );
    }
}

#[test]
fn check_plugin_dir_accepts_bundled_plugins_and_rejects_broken_ones() {
    for id in [
        "auth-none",
        "auth-token",
        "extractor-web",
        "classifier-system1",
        "taxonomy-gardener",
        "llm-openai",
    ] {
        let info = check_plugin_dir(&workspace_plugins_dir().join(id))
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!((info.id.as_str(), info.enabled), (id, true));
    }

    let dir = tempdir().unwrap();
    let manifest = |id: &str| {
        json!({
            "id": id,
            "name": "Broken",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["plugin.action", "item.deleted"],
            "config_schema": { "endpoint": { "type": "string", "required": true } },
        })
        .to_string()
    };
    let bytecode = mlua::chunk::Compiler::new()
        .compile("return { [\"plugin.action\"] = function() end }")
        .unwrap();
    write_plugin(
        dir.path(),
        "complete",
        &manifest("complete"),
        r#"return {
            ["plugin.action"] = function() return mimir.config.endpoint end,
            ["item.deleted"] = function() end,
        }"#,
    );
    write_plugin(
        dir.path(),
        "missing-hook",
        &manifest("missing-hook"),
        r#"return { ["plugin.action"] = function() end, ["item.deleted"] = "nope" }"#,
    );
    write_plugin(
        dir.path(),
        "bad-syntax",
        &manifest("bad-syntax"),
        "return { [\"plugin.action\"] = function( end",
    );
    write_plugin(dir.path(), "precompiled", &manifest("precompiled"), "");
    std::fs::write(dir.path().join("precompiled").join("init.luau"), bytecode).unwrap();

    let complete = check_plugin_dir(&dir.path().join("complete")).unwrap();
    assert_eq!(complete.hooks, ["plugin.action", "item.deleted"]);
    match check_plugin_dir(&dir.path().join("missing-hook")) {
        Err(PluginError::Manifest { plugin, message }) => assert_eq!(
            (plugin.as_str(), message.as_str()),
            (
                "missing-hook",
                "declared hook `item.deleted` is not returned by entry script"
            )
        ),
        other => panic!("unexpected: {other:?}"),
    }
    assert!(matches!(
        check_plugin_dir(&dir.path().join("bad-syntax")),
        Err(PluginError::Runtime { .. })
    ));
    assert!(check_plugin_dir(&dir.path().join("precompiled")).is_err());
}

#[tokio::test]
async fn precompiled_plugins_reload_with_updated_config_and_hide_secrets() {
    let dir = tempdir().unwrap();
    write_plugin(
        dir.path(),
        "secretive",
        &json!({
            "id": "secretive",
            "name": "Secretive",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["plugin.action"],
            "config_schema": {
                "label": { "type": "string", "default": "one" },
                "password": { "type": "string", "default": "" },
                "token_env": { "type": "string", "default": "TOKEN" },
                "webhook": { "type": "string", "secret": true },
            },
        })
        .to_string(),
        r#"return { ["plugin.action"] = function() return mimir.config.label end }"#,
    );
    let registry = PluginRegistry::load(
        RuntimeConfig {
            plugin_dirs: vec![dir.path().to_path_buf()],
            plugin_configs: BTreeMap::from([(
                "secretive".to_string(),
                Map::from_iter([("webhook".to_string(), json!("https://hook"))]),
            )]),
            ..RuntimeConfig::default()
        },
        Arc::new(DefaultHostBridge),
    )
    .unwrap();
    let context = action_context("label", Value::Null);
    assert_eq!(
        registry
            .run_action_hook("secretive", "alice", &context)
            .await
            .unwrap(),
        json!("one")
    );

    let updated = registry
        .reload_with(
            None,
            BTreeMap::from([(
                "secretive".to_string(),
                Map::from_iter([
                    ("label".to_string(), json!("two")),
                    ("password".to_string(), json!("hunter2")),
                ]),
            )]),
        )
        .unwrap();
    assert_eq!(
        updated
            .run_action_hook("secretive", "alice", &context)
            .await
            .unwrap(),
        json!("two")
    );

    let secrets = |registry: &PluginRegistry| {
        let info = registry.plugin_info("secretive").unwrap();
        let flags: Vec<(String, bool)> = info
            .config_schema
            .iter()
            .map(|(key, spec)| (key.clone(), spec.secret))
            .collect();
        (
            flags,
            info.config.keys().cloned().collect::<Vec<_>>(),
            info.configured_secrets,
        )
    };
    assert_eq!(
        secrets(&registry),
        (
            vec![
                ("label".to_string(), false),
                ("password".to_string(), true),
                ("token_env".to_string(), false),
                ("webhook".to_string(), true),
            ],
            vec!["label".to_string(), "token_env".to_string()],
            vec!["webhook".to_string()],
        )
    );
    assert_eq!(secrets(&updated).2, vec!["password".to_string()]);
}

const RELAY_SOURCE: &str = r#"
local function follow(route, action, input)
    local target = table.remove(route, 1)
    if #route > 0 then
        return mimir.plugins.action(target, "relay", { route = route, action = action, input = input })
    end
    return mimir.plugins.action(target, action, input)
end

local ACTIONS = {}

function ACTIONS.relay(ctx)
    return follow(ctx.input.route, ctx.input.action, ctx.input.input)
end

function ACTIONS.echo(ctx)
    mimir.kv.set("called", true)
    return {
        plugin = mimir.plugin_id,
        input = ctx.input,
        has_input = ctx.input ~= nil,
        collections = #ctx.collections,
    }
end

function ACTIONS.nothing()
    return nil
end

function ACTIONS.spin()
    while true do end
end

return {
    ["plugin.action"] = function(ctx)
        return ACTIONS[ctx.action](ctx)
    end,
    ["item.classify"] = function()
        local ok, problem = pcall(mimir.plugins.action, "bravo", "spin")
        return { title = if ok then "finished" else tostring(problem) }
    end,
    ["auth.resolve"] = function()
        return mimir.plugins.action("bravo", "echo")
    end,
}
"#;

fn relay_config(root: &Path) -> RuntimeConfig {
    let plugins = [
        ("alpha", &["plugin.action", "item.classify"][..], true),
        ("bravo", &["plugin.action"], true),
        ("charlie", &["plugin.action"], true),
        ("delta", &["plugin.action"], true),
        ("echo", &["plugin.action"], true),
        ("gate", &["auth.resolve"], true),
        ("loner", &["plugin.action"], false),
        ("sleeper", &["plugin.action"], true),
    ];
    for (id, hooks, can_call) in plugins {
        let mut permissions = vec!["kv", "items.enrich", "auth.provide"];
        permissions.extend(can_call.then_some("plugins.call"));
        let manifest = json!({
            "id": id,
            "name": id,
            "version": "0.1.0",
            "target": "server",
            "hooks": hooks,
            "permissions": permissions,
        });
        write_plugin(root, id, &manifest.to_string(), RELAY_SOURCE);
    }
    let enabled = plugins.map(|(id, _, _)| id.to_string());
    RuntimeConfig {
        plugin_dirs: vec![root.to_path_buf()],
        enabled: Some(enabled.into_iter().filter(|id| id != "sleeper").collect()),
        ..RuntimeConfig::default()
    }
}

fn relay(route: &[&str], action: &str, input: &Value) -> PluginActionContext {
    let input = json!({ "route": route, "action": action, "input": input });
    action_context("relay", input)
}

#[tokio::test]
async fn plugins_call_the_actions_of_other_plugins_as_the_same_owner() {
    let dir = tempdir().unwrap();
    let host = Arc::new(MockHost::with_env(&[]));
    let registry = PluginRegistry::load(
        relay_config(dir.path()),
        Arc::clone(&host) as Arc<dyn HostBridge>,
    )
    .unwrap();
    let mut request = relay(
        &["bravo", "charlie", "delta"],
        "echo",
        &json!({ "ids": [1, 2] }),
    );
    request.collections = vec![CollectionSummary {
        id: "c-1".into(),
        owner_id: "alice".into(),
        name: "Shelf".into(),
        kind: CollectionKind::Manual,
        query: None,
        visibility: Visibility::Private,
        created_at: 0,
        updated_at: 0,
    }];

    let echoed = registry
        .run_action_hook("alpha", "alice", &request)
        .await
        .unwrap();
    assert_eq!(
        echoed,
        json!({
            "plugin": "delta",
            "input": { "ids": [1, 2] },
            "has_input": true,
            "collections": 0,
        })
    );
    assert_eq!(
        host.kv_get("delta", "alice", "called").await.unwrap(),
        Some(json!(true))
    );

    let call = |action| relay(&["bravo"], action, &Value::Null);
    let bare = registry
        .run_action_hook("alpha", "alice", &call("echo"))
        .await
        .unwrap();
    assert_eq!(bare["has_input"], json!(false));
    let nothing = registry
        .run_action_hook("alpha", "alice", &call("nothing"))
        .await
        .unwrap();
    assert_eq!(nothing, Value::Null);
}

#[tokio::test]
async fn plugin_calls_reject_missing_rights_bad_targets_cycles_and_deep_chains() {
    let dir = tempdir().unwrap();
    let registry =
        PluginRegistry::load(relay_config(dir.path()), Arc::new(MockHost::with_env(&[]))).unwrap();

    let denied = registry
        .run_action_hook("loner", "alice", &relay(&["bravo"], "echo", &Value::Null))
        .await
        .unwrap_err();
    assert!(
        matches!(
            &denied,
            PluginError::PermissionDenied { plugin, permission }
                if plugin == "loner" && permission == "plugins.call"
        ),
        "{denied}"
    );

    let cases: [(&[&str], &str, &str); 8] = [
        (&["ghost"], "echo", "plugin not found: ghost"),
        (&["sleeper"], "echo", "plugin not found: sleeper (disabled)"),
        (&["gate"], "echo", "does not declare plugin.action"),
        (&[" "], "echo", "requires a plugin id and an action"),
        (&["bravo"], " ", "requires a plugin id and an action"),
        (&["alpha"], "echo", "plugin call cycle: alpha -> alpha"),
        (
            &["bravo", "alpha"],
            "echo",
            "plugin call cycle: alpha -> bravo -> alpha",
        ),
        (
            &["bravo", "charlie", "delta", "echo"],
            "echo",
            "limited to 4 plugins: alpha -> bravo -> charlie -> delta -> echo",
        ),
    ];
    for (route, action, expected) in cases {
        let error = registry
            .run_action_hook("alpha", "alice", &relay(route, action, &Value::Null))
            .await
            .unwrap_err();
        assert!(
            matches!(&error, PluginError::Runtime { plugin, .. } if plugin == "alpha"),
            "{error}"
        );
        assert!(error.to_string().contains(expected), "{error}");
    }

    let unowned = registry
        .resolve_auth("gate", &AuthRequest::default())
        .await
        .unwrap_err();
    assert!(
        unowned.to_string().contains("requires an owner scope"),
        "{unowned}"
    );
}

#[tokio::test]
async fn plugin_calls_never_outlive_the_deadline_of_the_caller() {
    let dir = tempdir().unwrap();
    let short = Duration::from_millis(100);
    let long = Duration::from_secs(60);
    let load = |async_timeout, action_timeout| {
        let config = RuntimeConfig {
            async_timeout,
            action_timeout,
            ..relay_config(dir.path())
        };
        PluginRegistry::load(config, Arc::new(MockHost::with_env(&[]))).unwrap()
    };
    let context = sample_hook_context();
    let started = std::time::Instant::now();

    let late = load(short, long)
        .run_enrichment_hook("alpha", JobStage::Classify, &context)
        .await
        .unwrap_err();
    assert!(
        matches!(&late, PluginError::Timeout { plugin, .. } if plugin == "alpha"),
        "{late}"
    );

    let capped = load(long, short)
        .run_enrichment_hook("alpha", JobStage::Classify, &context)
        .await
        .unwrap()
        .unwrap();
    let title = capped.title.unwrap();
    assert!(
        title.contains("plugin bravo timed out during plugin.action"),
        "{title}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
}
