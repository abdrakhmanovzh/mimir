use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mimir_plugin_rt::{
    ClientCommandAction, ClientCommandsContext, DefaultHostBridge, PluginError, PluginRegistry,
    PluginTarget, PreviewBlock, PreviewKeyValue, PreviewTone, RuntimeConfig,
};
use mimir_protocol::ItemDetail;
use serde_json::json;
use tempfile::{TempDir, tempdir};

struct Plugin {
    id: &'static str,
    priority: i32,
    permissions: &'static [&'static str],
    body: &'static str,
}

const UI: &[&str] = &["ui.commands", "ui.preview"];

fn write_plugin(root: &Path, hook: &str, plugin: &Plugin) {
    let dir = root.join(plugin.id);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = json!({
        "id": plugin.id,
        "name": plugin.id,
        "version": "0.1.0",
        "target": "client",
        "priority": plugin.priority,
        "hooks": [hook],
        "permissions": plugin.permissions,
    });
    std::fs::write(dir.join("mimir-plugin.json"), manifest.to_string()).unwrap();
    let source = format!(
        "return {{ [\"{hook}\"] = function(ctx) {} end }}",
        plugin.body
    );
    std::fs::write(dir.join("init.luau"), source).unwrap();
}

fn client_config(dir: &TempDir) -> RuntimeConfig {
    RuntimeConfig {
        plugin_dirs: vec![dir.path().to_path_buf()],
        target: PluginTarget::Client,
        sync_timeout: Duration::from_millis(100),
        ..RuntimeConfig::default()
    }
}

fn registry(hook: &str, plugins: &[Plugin]) -> (PluginRegistry, TempDir) {
    let dir = tempdir().unwrap();
    for plugin in plugins {
        write_plugin(dir.path(), hook, plugin);
    }
    let registry = PluginRegistry::load(client_config(&dir), Arc::new(DefaultHostBridge)).unwrap();
    (registry, dir)
}

fn item() -> ItemDetail {
    serde_json::from_value(json!({
        "id": "item-1",
        "owner_id": "local",
        "source_url": null,
        "raw_text": "hello",
        "user_note": null,
        "user_tags": [],
        "visibility": "private",
        "status": "ready",
        "resolved_kind": "recipe",
        "resolved_title": "Soup",
        "resolved_summary": null,
        "resolved_category": null,
        "resolved_tags": [],
        "preview_blob_id": null,
        "created_at": 0,
        "updated_at": 0,
        "blobs": [],
        "enrichments": [],
    }))
    .unwrap()
}

const fn kind(err: &PluginError) -> &'static str {
    match err {
        PluginError::PermissionDenied { .. } => "denied",
        PluginError::Timeout { .. } => "timeout",
        PluginError::Runtime { .. } => "runtime",
        PluginError::InvalidOutput { .. } => "invalid",
        _ => "other",
    }
}

fn kinds(errors: &[(String, PluginError)]) -> Vec<(&str, &'static str)> {
    errors
        .iter()
        .map(|(id, err)| (id.as_str(), kind(err)))
        .collect()
}

#[tokio::test]
async fn commands_run_in_priority_order_and_isolate_broken_plugins() {
    let (registry, _dir) = registry(
        "ui.commands",
        &[
            Plugin {
                id: "last",
                priority: 90,
                permissions: UI,
                body: r#"return {
                    { id = "save", title = "Save " .. ctx.query, action = { type = "capture", text = ctx.query, tags = {} } },
                    { id = "go", title = "Go", subtitle = "Web", action = { type = "open_url", url = "https://a.dev" } },
                }"#,
            },
            Plugin {
                id: "first",
                priority: 1,
                permissions: UI,
                body: r#"return {{ id = "copy", title = "Copy", action = {
                    type = "copy", text = ctx.selected_item.resolved_title .. ctx.selected_item.id,
                } }}"#,
            },
            Plugin {
                id: "denied",
                priority: 10,
                permissions: &["ui.preview"],
                body: "return {}",
            },
            Plugin {
                id: "endless",
                priority: 20,
                permissions: UI,
                body: "while true do end",
            },
            Plugin {
                id: "crash",
                priority: 30,
                permissions: UI,
                body: "error('boom')",
            },
            Plugin {
                id: "silent",
                priority: 40,
                permissions: UI,
                body: "return nil",
            },
            Plugin {
                id: "empty",
                priority: 50,
                permissions: UI,
                body: "return {}",
            },
        ],
    );

    let (commands, errors) = registry
        .run_ui_commands(&ClientCommandsContext {
            query: "note".into(),
            selected_item: Some(item()),
        })
        .await;

    let listed: Vec<_> = commands
        .iter()
        .map(|entry| (entry.plugin_id.as_str(), entry.command.title.as_str()))
        .collect();
    assert_eq!(
        listed,
        [("first", "Copy"), ("last", "Save note"), ("last", "Go")]
    );
    assert_eq!(
        commands[0].command.action,
        ClientCommandAction::Copy {
            text: "Soupitem-1".into()
        }
    );
    assert_eq!(
        commands[1].command.action,
        ClientCommandAction::Capture {
            text: Some("note".into()),
            note: None,
            tags: vec![],
        }
    );
    assert_eq!(
        kinds(&errors),
        [
            ("denied", "denied"),
            ("endless", "timeout"),
            ("crash", "runtime")
        ]
    );
}

#[tokio::test]
async fn malformed_command_lists_are_rejected_as_invalid_output() {
    let cases = [
        r#"return {{ id = " ", title = "T", action = { type = "copy", text = "" } }}"#,
        r#"return {{ id = "a", title = "", action = { type = "copy", text = "" } }}"#,
        r#"return {{ id = "a", title = "T", action = { type = "shell", text = "" } }}"#,
        r#"return {{ id = "a", title = "T", action = { type = "copy" } }}"#,
        r#"return {{ id = "a", title = "T" }}"#,
        r#"return { id = "a", title = "T", action = { type = "copy", text = "" } }"#,
        r#"local c = { id = "a", title = "T", action = { type = "copy", text = "" } } return { c, table.clone(c) }"#,
        r#"return "copy""#,
        "return { print }",
    ];
    for body in cases {
        let (registry, _dir) = registry(
            "ui.commands",
            &[Plugin {
                id: "malformed",
                priority: 1,
                permissions: UI,
                body,
            }],
        );
        let (commands, errors) = registry
            .run_ui_commands(&ClientCommandsContext::default())
            .await;
        assert_eq!(commands, [], "{body}");
        assert_eq!(kinds(&errors), [("malformed", "invalid")], "{body}");
    }
}

#[tokio::test]
async fn first_preview_with_blocks_wins_and_failures_fall_through() {
    let passing_over = [
        Plugin {
            id: "denied",
            priority: 1,
            permissions: &["ui.commands"],
            body: "return nil",
        },
        Plugin {
            id: "endless",
            priority: 2,
            permissions: UI,
            body: "while true do end",
        },
        Plugin {
            id: "malformed",
            priority: 3,
            permissions: UI,
            body: r#"return { blocks = { { type = "iframe" } } }"#,
        },
        Plugin {
            id: "silent",
            priority: 4,
            permissions: UI,
            body: "return nil",
        },
        Plugin {
            id: "blank",
            priority: 5,
            permissions: UI,
            body: r#"return { title = "unused", blocks = {} }"#,
        },
    ];
    let failures = [
        ("denied", "denied"),
        ("endless", "timeout"),
        ("malformed", "invalid"),
    ];
    let (fallback, _dir) = registry("ui.preview", &passing_over);
    let (preview, errors) = fallback.run_ui_preview(&item()).await;
    assert_eq!(preview, None);
    assert_eq!(kinds(&errors), failures);

    let [denied, endless, malformed, silent, blank] = passing_over;
    let winner = Plugin {
        id: "winner",
        priority: 6,
        permissions: UI,
        body: r#"return { title = ctx.resolved_title, blocks = {
            { type = "heading", text = "H" },
            { type = "text", text = ctx.raw_text },
            { type = "code", text = "x = 1" },
            { type = "key_value", pairs = { { key = "k", value = "v" } } },
            { type = "badge", label = "B", tone = "success" },
            { type = "divider" },
        } }"#,
    };
    let unreached = Plugin {
        id: "unreached",
        priority: 7,
        permissions: UI,
        body: "error('must not run')",
    };
    let (registry, _dir) = registry(
        "ui.preview",
        &[unreached, winner, blank, silent, malformed, endless, denied],
    );

    let (preview, errors) = registry.run_ui_preview(&item()).await;

    let preview = preview.unwrap();
    assert_eq!(preview.plugin_id, "winner");
    assert_eq!(preview.preview.title.as_deref(), Some("Soup"));
    assert_eq!(
        preview.preview.blocks,
        [
            PreviewBlock::Heading { text: "H".into() },
            PreviewBlock::Text {
                text: "hello".into()
            },
            PreviewBlock::Code {
                language: None,
                text: "x = 1".into()
            },
            PreviewBlock::KeyValue {
                pairs: vec![PreviewKeyValue {
                    key: "k".into(),
                    value: "v".into()
                }]
            },
            PreviewBlock::Badge {
                label: "B".into(),
                tone: Some(PreviewTone::Success)
            },
            PreviewBlock::Divider,
        ]
    );
    assert_eq!(kinds(&errors), failures);
}

#[test]
fn load_available_keeps_healthy_plugins_where_load_fails() {
    let dir = tempdir().unwrap();
    for (id, body) in [("healthy", "return nil"), ("broken", "return return")] {
        let plugin = Plugin {
            id,
            priority: 1,
            permissions: UI,
            body,
        };
        write_plugin(dir.path(), "ui.commands", &plugin);
    }
    std::fs::create_dir(dir.path().join("garbled")).unwrap();
    std::fs::write(dir.path().join("garbled/mimir-plugin.json"), "{").unwrap();

    let (registry, failures) =
        PluginRegistry::load_available(client_config(&dir), Arc::new(DefaultHostBridge));

    assert_eq!(registry.enabled_ids(), ["healthy"]);
    let failed: Vec<_> = failures.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(failed, ["broken", "garbled"]);
    assert!(PluginRegistry::load(client_config(&dir), Arc::new(DefaultHostBridge)).is_err());
}
