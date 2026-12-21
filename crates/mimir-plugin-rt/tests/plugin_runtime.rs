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
use mimir_protocol::{Actor, ActorRole, ItemStatus, ItemSummary, JobStage, Visibility};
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
