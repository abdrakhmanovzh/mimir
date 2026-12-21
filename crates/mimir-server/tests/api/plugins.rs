use std::path::Path;
use std::time::Duration;

use axum::http::StatusCode;
use mimir_protocol::{HealthResponse, PluginInfo, ServerEvent};
use mimir_server::{ServerConfig, spawn_plugin_watcher};
use serde_json::{Map, Value, json};

use crate::common::{TestApp, TestPlugin, classify_plugin, id_of, multi_user_auth};

const CLASSIFIER: &str = "classifier-system1";
const GARDENER: &str = "taxonomy-gardener";
const CLASSIFIER_KEY: &str = "sk-classifier-raw-secret";
const GARDENER_KEY: &str = "gk-gardener-raw-secret";

fn config(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), value.clone()))
        .collect()
}

fn plugin_named(plugins: &[PluginInfo], id: &str) -> PluginInfo {
    plugins
        .iter()
        .find(|plugin| plugin.id == id)
        .cloned()
        .unwrap_or_else(|| panic!("plugin {id} missing from {plugins:?}"))
}

async fn enabled_plugins(app: &TestApp) -> Vec<String> {
    app.get("/v1/health").await.json::<HealthResponse>().plugins
}

async fn patch_plugin(app: &TestApp, id: &str, body: Value) -> (StatusCode, Value) {
    let response = app.patch(&format!("/v1/plugins/{id}"), body).await;
    (response.status, response.value())
}

#[tokio::test]
async fn plugin_listing_exposes_schema_and_config_without_leaking_secrets() {
    let app = TestApp::builder()
        .builtin(CLASSIFIER)
        .plugin_config(
            CLASSIFIER,
            config(&[
                ("api_key", json!(CLASSIFIER_KEY)),
                ("api_key_env", json!("MIMIR_CLASSIFIER_KEY")),
                ("model", json!("jev-test")),
            ]),
        )
        .build()
        .await;

    let response = app.get("/v1/plugins").await;
    assert_eq!(response.status, StatusCode::OK);
    assert!(!String::from_utf8_lossy(&response.body).contains(CLASSIFIER_KEY));

    let plugins: Vec<PluginInfo> = response.json();
    let classifier = plugin_named(&plugins, CLASSIFIER);
    let gardener = plugin_named(&plugins, GARDENER);
    let token = plugin_named(&plugins, "auth-token");

    assert_eq!(
        (
            classifier.enabled,
            classifier.config_schema["api_key"].secret,
            classifier.config_schema["api_key_env"].secret,
            classifier.config_schema["model"].secret,
            token.config_schema["token_env"].secret,
            classifier.config.get("api_key"),
            classifier.config.get("api_key_env"),
            classifier.config.get("model"),
            classifier.configured_secrets.clone(),
        ),
        (
            true,
            true,
            false,
            false,
            false,
            None,
            Some(&json!("MIMIR_CLASSIFIER_KEY")),
            Some(&json!("jev-test")),
            vec!["api_key".to_string()],
        )
    );
    assert_eq!(
        (
            gardener.enabled,
            gardener.config.get("model"),
            gardener.configured_secrets.clone(),
        ),
        (
            false,
            Some(&json!("gemini-2.5-flash")),
            Vec::<String>::new()
        )
    );
}

const INITIAL_TOML: &str = "[server]\nmax_upload_bytes = 4096\n\n[worker]\nmax_attempts = 7\n\n[plugins]\nhot_reload = true\n";

async fn configured_app(config_path: &Path) -> TestApp {
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    std::fs::write(config_path, INITIAL_TOML).unwrap();
    TestApp::builder()
        .builtin(CLASSIFIER)
        .plugin_config(
            CLASSIFIER,
            config(&[("api_key", json!(CLASSIFIER_KEY)), ("model", json!("m1"))]),
        )
        .config_path(config_path.to_path_buf())
        .build()
        .await
}

#[tokio::test]
async fn patching_plugins_reloads_live_and_persists_settings_to_mimir_toml() {
    let config_dir = tempfile::tempdir().unwrap();
    let config_path = config_dir.path().join("nested").join("mimir.toml");
    let app = configured_app(&config_path).await;
    assert!(!enabled_plugins(&app).await.contains(&GARDENER.to_string()));

    let (status, body) = patch_plugin(
        &app,
        GARDENER,
        json!({ "enabled": true, "config": { "model": "gemini-x", "api_key": GARDENER_KEY } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains(GARDENER_KEY));
    let gardener: PluginInfo = serde_json::from_value(body).unwrap();
    assert_eq!(
        (
            gardener.enabled,
            gardener.config.get("model"),
            gardener.configured_secrets,
        ),
        (true, Some(&json!("gemini-x")), vec!["api_key".to_string()])
    );
    assert!(enabled_plugins(&app).await.contains(&GARDENER.to_string()));

    let (status, body) =
        patch_plugin(&app, CLASSIFIER, json!({ "config": { "model": "m2" } })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (
            body["config"]["model"].clone(),
            body["configured_secrets"].clone()
        ),
        (json!("m2"), json!(["api_key"]))
    );
    assert_eq!(
        app.state.registry().runtime_config().plugin_configs[CLASSIFIER]["api_key"],
        json!(CLASSIFIER_KEY)
    );

    let (status, body) =
        patch_plugin(&app, CLASSIFIER, json!({ "config": { "api_key": null } })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["configured_secrets"], json!([]));

    let (status, body) = patch_plugin(&app, GARDENER, json!({ "enabled": false })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], json!(false));
    assert!(!enabled_plugins(&app).await.contains(&GARDENER.to_string()));

    let raw = std::fs::read_to_string(&config_path).unwrap();
    assert!(!raw.contains(CLASSIFIER_KEY));
    let persisted = ServerConfig::from_toml_str(&raw).unwrap();
    assert_eq!(
        (
            persisted.server.max_upload_bytes,
            persisted.worker.max_attempts,
            persisted.plugins.hot_reload,
            persisted.plugins.enabled,
            persisted.plugins.config.get(CLASSIFIER).cloned(),
            persisted.plugins.config.get(GARDENER).cloned(),
        ),
        (
            4096,
            7,
            true,
            Some(vec!["auth-none".to_string(), CLASSIFIER.to_string()]),
            Some(config(&[("model", json!("m2"))])),
            Some(config(&[
                ("api_key", json!(GARDENER_KEY)),
                ("model", json!("gemini-x")),
            ])),
        )
    );
    assert_private(&config_path);
}

#[tokio::test]
async fn patching_plugins_rejects_invalid_changes_without_touching_live_state_or_disk() {
    let config_dir = tempfile::tempdir().unwrap();
    let config_path = config_dir.path().join("mimir.toml");
    let app = configured_app(&config_path).await;

    for (id, request, expected) in [
        (
            "auth-none",
            json!({ "enabled": false }),
            StatusCode::BAD_REQUEST,
        ),
        (
            "ghost-plugin",
            json!({ "enabled": true }),
            StatusCode::NOT_FOUND,
        ),
        (
            CLASSIFIER,
            json!({ "config": { "bogus": 1 } }),
            StatusCode::BAD_REQUEST,
        ),
        (
            CLASSIFIER,
            json!({ "config": { "model": 5 } }),
            StatusCode::BAD_REQUEST,
        ),
        (
            GARDENER,
            json!({ "config": { "max_items": "many" } }),
            StatusCode::BAD_REQUEST,
        ),
        (
            "auth-token",
            json!({ "config": { "bogus": true } }),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, body) = patch_plugin(&app, id, request.clone()).await;
        assert_eq!(status, expected, "{id} {request} -> {body}");
    }
    assert_eq!(
        app.state.registry().plugin_info(CLASSIFIER).unwrap().config["model"],
        json!("m1")
    );

    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), INITIAL_TOML);
    assert!(!enabled_plugins(&app).await.contains(&GARDENER.to_string()));
}

#[cfg(unix)]
fn assert_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[cfg(not(unix))]
fn assert_private(_path: &Path) {}

fn writer_plugin(id: &'static str, permissions: &[&str]) -> TestPlugin {
    TestPlugin {
        id,
        manifest: json!({
            "id": id,
            "name": "Test Writer",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["plugin.action"],
            "permissions": permissions,
        }),
        source: r#"
local actions = {}

function actions.create(ctx)
    return mimir.items.create({
        raw_text = ctx.input.text,
        user_note = "from plugin",
        user_tags = { "Robot" },
    })
end

function actions.update(ctx)
    return mimir.items.update(ctx.input.id, ctx.input.patch)
end

function actions.reprocess(ctx)
    return mimir.items.reprocess(ctx.input.id, ctx.input.plugin_id)
end

function actions.invalid(ctx)
    return mimir.items.create({ user_note = "nothing to capture" })
end

return {
    ["plugin.action"] = function(ctx)
        return actions[ctx.action](ctx)
    end,
}
"#,
    }
}

fn titler_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-titler",
        manifest: json!({
            "id": "test-titler",
            "name": "Test Titler",
            "version": "0.1.0",
            "target": "server",
            "priority": 20,
            "hooks": ["item.extract"],
            "permissions": ["items.enrich"],
        }),
        source: r#"
return {
    ["item.extract"] = function(ctx)
        return { title = "Auto " .. ctx.item.raw_text, auto_tags = { "auto" } }
    end,
}
"#,
    }
}

async fn run_action(
    app: &TestApp,
    plugin: &str,
    action: &str,
    input: Value,
) -> (StatusCode, Value) {
    let response = app
        .post(
            &format!("/v1/plugins/{plugin}/actions/{action}"),
            json!({ "input": input }),
        )
        .await;
    (response.status, response.value())
}

async fn writer_app() -> TestApp {
    TestApp::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .plugin(titler_plugin())
        .plugin(writer_plugin("test-writer", &["items.read", "items.write"]))
        .plugin(writer_plugin("test-reader", &["items.read"]))
        .build()
        .await
}

async fn create_via_plugin(app: &TestApp, text: &str) -> String {
    let (status, created) = run_action(app, "test-writer", "create", json!({ "text": text })).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    created["result"]["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn items_write_lets_actions_create_update_and_reprocess_owned_items() {
    let app = writer_app().await;
    let alice = app.as_user("alice");
    let mut events = app.state.events.subscribe();

    let (status, created) =
        run_action(&alice, "test-writer", "create", json!({ "text": "quokka" })).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let item = created["result"].clone();
    let id = item["id"].as_str().unwrap().to_string();
    assert_eq!(
        (
            item["owner_id"].clone(),
            item["status"].clone(),
            item["user_tags"].clone(),
            item["user_note"].clone(),
        ),
        (
            json!("alice"),
            json!("pending"),
            json!(["robot"]),
            json!("from plugin")
        )
    );
    let announced = events.try_recv().unwrap();
    assert_eq!(
        (announced.owner_id.as_str(), announced.event),
        (
            "alice",
            ServerEvent::ItemCreated {
                item_id: id.clone(),
                status: mimir_protocol::ItemStatus::Pending,
            }
        )
    );
    assert!(alice.run_jobs().await > 0);
    let processed = alice.get(&format!("/v1/items/{id}")).await.value();
    assert_eq!(processed["resolved_title"], json!("Auto quokka"));

    let (status, updated) = run_action(
        &alice,
        "test-writer",
        "update",
        json!({ "id": id, "patch": { "user_title": "Renamed", "user_tags": ["Robot", "Edited"], "removed_tags": ["auto"] } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(
        (
            updated["result"]["resolved_title"].clone(),
            updated["result"]["resolved_tags"].clone(),
        ),
        (json!("Renamed"), json!(["robot", "edited"]))
    );

    let (status, cleared) = run_action(
        &alice,
        "test-writer",
        "update",
        json!({ "id": id, "patch": { "user_title": null } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert_eq!(
        (
            cleared["result"]["user_title"].clone(),
            cleared["result"]["resolved_title"].clone(),
        ),
        (Value::Null, json!("Auto quokka"))
    );

    let (status, reprocessed) = run_action(
        &alice,
        "test-writer",
        "reprocess",
        json!({ "id": id, "plugin_id": "test-titler" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reprocessed}");
    assert_eq!(reprocessed["result"]["status"], json!("pending"));
    assert!(alice.run_jobs().await > 0);
    assert_eq!(
        alice.get(&format!("/v1/items/{id}")).await.value()["status"],
        json!("ready")
    );
}

#[tokio::test]
async fn items_write_is_owner_scoped_validated_and_permission_checked() {
    let app = writer_app().await;
    let alice = app.as_user("alice");
    let bob = app.as_user("bob");
    let id = create_via_plugin(&alice, "quokka").await;

    for (actor, plugin, action, input, needle) in [
        (
            &bob,
            "test-writer",
            "update",
            json!({ "id": id, "patch": { "user_title": "Hijacked" } }),
            "not found",
        ),
        (
            &bob,
            "test-writer",
            "reprocess",
            json!({ "id": id }),
            "not found",
        ),
        (
            &alice,
            "test-writer",
            "invalid",
            json!({}),
            "requires source_url or raw_text",
        ),
        (
            &alice,
            "test-reader",
            "create",
            json!({ "text": "denied" }),
            "missing items.write",
        ),
    ] {
        let (status, body) = run_action(actor, plugin, action, input).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        assert!(
            body["message"].as_str().unwrap().contains(needle),
            "{action}: {body}"
        );
    }
    assert_eq!(
        alice.get(&format!("/v1/items/{id}")).await.value()["user_title"],
        Value::Null
    );
    assert_eq!(
        alice.get("/v1/items").await.value()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

fn write_hot_plugin(root: &Path, source: &str) {
    let dir = root.join("test-hot");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("mimir-plugin.json"),
        json!({
            "id": "test-hot",
            "name": "Hot Reload Probe",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["plugin.action"],
            "permissions": [],
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("init.luau"), source).unwrap();
}

fn hot_source(version: &str) -> String {
    format!(r#"return {{ ["plugin.action"] = function(ctx) return "{version}" end }}"#)
}

async fn hot_version(app: &TestApp) -> Value {
    let (status, body) = run_action(app, "test-hot", "probe", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["result"].clone()
}

#[tokio::test]
async fn hot_reload_watcher_swaps_edited_scripts_and_keeps_healthy_plugins_on_errors() {
    let root = tempfile::tempdir().unwrap();
    write_hot_plugin(root.path(), &hot_source("v1"));
    let app = TestApp::builder()
        .plugin_dir(root.path().to_path_buf())
        .builtin("test-hot")
        .build()
        .await;
    let watcher = spawn_plugin_watcher(
        app.state.clone(),
        vec![root.path().to_path_buf()],
        app.state.shutdown_receiver(),
    );
    assert_eq!(hot_version(&app).await, json!("v1"));
    tokio::time::sleep(Duration::from_millis(300)).await;

    write_hot_plugin(root.path(), &hot_source("v2-reloaded"));
    let mut reloaded = false;
    for _ in 0..100 {
        if hot_version(&app).await == json!("v2-reloaded") {
            reloaded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(reloaded, "watcher never reloaded the edited script");

    write_hot_plugin(root.path(), "return {{{ broken syntax");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(hot_version(&app).await, json!("v2-reloaded"));

    app.state.begin_shutdown();
    tokio::time::timeout(Duration::from_secs(5), watcher)
        .await
        .unwrap()
        .unwrap();
}

fn update_watcher() -> TestPlugin {
    TestPlugin {
        id: "test-updated",
        manifest: json!({
            "id": "test-updated",
            "name": "Test Update Watcher",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["item.updated"],
            "permissions": ["kv"]
        }),
        source: r#"
return {
    ["item.updated"] = function(ctx)
        local seen = mimir.kv.get("seen") or {}
        local plugins = {}
        for _, enrichment in ctx.enrichments do
            table.insert(plugins, enrichment.plugin_id)
        end
        table.insert(seen, {
            item_id = ctx.item.id,
            previous = ctx.previous,
            user_title = ctx.item.user_title,
            user_tags = ctx.item.user_tags,
            removed_tags = ctx.item.removed_tags,
            enrichment_plugins = plugins,
        })
        mimir.kv.set("seen", seen)
        return nil
    end,
}
"#,
    }
}

async fn seen_updates(app: &TestApp, count: usize) -> Vec<Value> {
    for _ in 0..100 {
        if let Some(Value::Array(seen)) = app.kv("test-updated", "local", "seen").await
            && seen.len() >= count
        {
            return seen;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("item.updated hook did not run {count} times");
}

#[tokio::test]
async fn item_updated_hooks_see_the_previous_values_and_current_enrichments() {
    let app = TestApp::builder()
        .plugin(classify_plugin())
        .plugin(update_watcher())
        .build()
        .await;
    let created = app.create_text("watched edits", &["first"]).await;
    let id = id_of(&created);
    app.run_jobs().await;

    let path = format!("/v1/items/{id}");
    let response = app
        .patch(
            &path,
            json!({ "user_title": "Renamed", "user_tags": ["second"], "removed_tags": ["classified"] }),
        )
        .await;
    assert_eq!(response.status, StatusCode::OK);
    let seen = seen_updates(&app, 1).await;
    assert_eq!(
        seen[0],
        json!({
            "item_id": id,
            "previous": {
                "user_tags": ["first"],
                "removed_tags": [],
                "visibility": "private",
            },
            "user_title": "Renamed",
            "user_tags": ["second"],
            "removed_tags": ["classified"],
            "enrichment_plugins": ["test-classify"],
        })
    );

    app.patch(&path, json!({ "user_note": "later" })).await;
    let seen = seen_updates(&app, 2).await;
    assert_eq!(
        (
            &seen[1]["previous"]["user_title"],
            &seen[1]["previous"]["removed_tags"],
        ),
        (&json!("Renamed"), &json!(["classified"]))
    );
}
