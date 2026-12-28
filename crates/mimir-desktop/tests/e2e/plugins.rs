use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mimir_cli::profile::ProfileStore;
use mimir_desktop::palette::{CommandEffect, PaletteHandle, PaletteState, palette};
use mimir_desktop::plugins::ClientPlugins;
use mimir_desktop::recall::RecallCommand;
use mimir_desktop::route::{Route, SettingsSection};
use mimir_desktop::services::WindowCommand;
use mimir_platform::ClipboardContent;
use mimir_testkit::LiveServer;
use serde_json::json;
use tempfile::TempDir;

use crate::common::{FakeClipboard, select, start_recall_with_plugins, wait_for};

const BUILTINS: [&str; 10] = [
    "Capture the clipboard",
    "Capture a region",
    "Auto-tagging",
    "Profiles",
    "Gardener",
    "Plugins",
    "Trash",
    "Refresh",
    "Check for updates",
    "Quit",
];

const TOOLBOX: &str = r#"return { ["ui.commands"] = function(ctx)
    local item = ctx.selected_item
    local _, kv_error = pcall(mimir.kv.get, "key")
    return {
        { id = "copy", title = "Copy Reference", subtitle = "As Markdown", action = {
            type = "copy", text = if item then `[{item.raw_text}]` else "nothing selected" } },
        { id = "find", title = "Find Quokkas", action = { type = "set_query", query = "quokka" } },
        { id = "hello", title = "Say Hello", action = { type = "notify", message = `hello {mimir.config.name}` } },
        { id = "kv", title = "Show Storage", action = { type = "notify", message = tostring(kv_error) } },
        { id = "evil", title = "Run Script", action = { type = "open_url", url = "javascript:alert(1)" } },
        { id = "file", title = "Read Secrets", action = { type = "open_url", url = "file:///etc/passwd" } },
        { id = "save", title = `Save {ctx.query}`, action = {
            type = "capture", text = ctx.query, note = "from palette", tags = { "quick", "todo" } } },
    }
end }"#;

fn write_plugin(root: &Path, id: &str, priority: i32, source: &str) {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = json!({
        "id": id,
        "name": id,
        "version": "0.1.0",
        "target": "client",
        "priority": priority,
        "hooks": ["ui.commands", "ui.preview"],
        "permissions": ["ui.commands", "ui.preview", "kv"],
        "config_schema": { "name": { "type": "string", "default": "world" } },
    });
    std::fs::write(dir.join("mimir-plugin.json"), manifest.to_string()).unwrap();
    std::fs::write(dir.join("init.luau"), source).unwrap();
}

fn load_plugins(dir: &TempDir, settings: &str) -> ClientPlugins {
    let config = dir.path().join("desktop.toml");
    let plugins_dir = dir.path().display();
    std::fs::write(
        &config,
        format!("[plugins]\ndirs = [\"{plugins_dir}\", \"{plugins_dir}/missing\"]\n{settings}"),
    )
    .unwrap();
    ClientPlugins::load(ProfileStore::load(Some(config), None).unwrap().plugins())
}

async fn settled(palette: &PaletteHandle, query: &str) -> PaletteState {
    let mut updates = palette.subscribe();
    tokio::time::timeout(
        Duration::from_secs(5),
        updates.wait_for(|state| !state.is_loading && state.query.as_deref() == Some(query)),
    )
    .await
    .unwrap()
    .unwrap()
    .clone()
}

fn titles(state: &PaletteState) -> Vec<&str> {
    state
        .entries
        .iter()
        .map(|entry| entry.title.as_str())
        .collect()
}

fn start_palette(plugins: ClientPlugins, clipboard: &Arc<FakeClipboard>) -> PaletteHandle {
    let (palette, driver) = palette(Arc::clone(clipboard) as _, plugins);
    tokio::spawn(driver.run());
    palette
}

#[tokio::test]
async fn command_mode_lists_filters_and_navigates_despite_broken_plugins() {
    let dir = tempfile::tempdir().unwrap();
    write_plugin(dir.path(), "toolbox", 50, TOOLBOX);
    write_plugin(
        dir.path(),
        "crash",
        10,
        r#"return { ["ui.commands"] = function() error("boom") end }"#,
    );
    write_plugin(
        dir.path(),
        "endless",
        20,
        r#"return { ["ui.commands"] = function() while true do end end }"#,
    );
    let palette = start_palette(load_plugins(&dir, ""), &Arc::default());

    palette.open("", None);
    let all = settled(&palette, "").await;
    assert_eq!(titles(&all)[..BUILTINS.len()], BUILTINS);
    assert_eq!(
        titles(&all)[BUILTINS.len()..],
        [
            "Copy Reference",
            "Find Quokkas",
            "Say Hello",
            "Show Storage",
            "Run Script",
            "Read Secrets",
            "Save"
        ]
    );
    let copy = &all.entries[BUILTINS.len()];
    assert_eq!(copy.plugin_id.as_deref(), Some("toolbox"));
    assert_eq!(copy.subtitle.as_deref(), Some("As Markdown"));

    palette.open("  cApTuRe ", None);
    let filtered = settled(&palette, "cApTuRe").await;
    assert_eq!(
        titles(&filtered),
        ["Capture the clipboard", "Capture a region", "Save cApTuRe"]
    );
    palette.select_next();
    palette.select_next();
    palette.select_next();
    palette.select_previous();
    assert_eq!(
        palette.run().await.unwrap().unwrap(),
        CommandEffect::Window(WindowCommand::CaptureScreenshot)
    );

    let built_in = [
        ("clipboard", CommandEffect::Window(WindowCommand::Capture)),
        (
            "profile",
            CommandEffect::Navigate(Route::Settings(SettingsSection::Profiles)),
        ),
        (
            "ai class",
            CommandEffect::Navigate(Route::Settings(SettingsSection::Classifier)),
        ),
        ("gardener", CommandEffect::OpenGardener),
        (
            "plugins",
            CommandEffect::Navigate(Route::Settings(SettingsSection::Plugins)),
        ),
        ("trash", CommandEffect::Navigate(Route::Trash)),
        ("refresh", CommandEffect::Recall(RecallCommand::Refresh)),
        ("updates", CommandEffect::CheckForUpdates),
        ("quit", CommandEffect::Window(WindowCommand::Quit)),
    ];
    for (input, expected) in built_in {
        palette.open(input, None);
        let outcome = palette.run().await.unwrap();
        assert_eq!(outcome.unwrap(), expected, "{input}");
    }
}

#[tokio::test]
async fn plugin_commands_act_on_the_selected_item_and_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    write_plugin(dir.path(), "toolbox", 50, TOOLBOX);
    let plugins = load_plugins(&dir, "[plugins.config.toolbox]\nname = \"Ada\"\n");
    let server = LiveServer::start().await;
    let quokka = server.create_text("quokka facts").await;
    let notes = server.create_text("rust notes").await;
    let clipboard = Arc::new(FakeClipboard::default());
    let recall = start_recall_with_plugins(&server.client, Arc::clone(&clipboard), plugins.clone());
    let palette = start_palette(plugins, &clipboard);
    let detail = select(&recall, &notes).await.detail.ready().cloned();
    let run = async |input: &str| {
        palette.open(input, detail.clone());
        palette.run().await.unwrap()
    };

    let copied = run("reference").await.unwrap();
    assert_eq!(copied, CommandEffect::Notify("Copied text".into()));
    assert_eq!(
        clipboard.content(),
        Some(ClipboardContent::Text("[rust notes]".into()))
    );
    for (input, message) in [
        ("hello", "hello Ada"),
        ("storage", "only available to server plugins"),
    ] {
        let outcome = run(input).await.unwrap();
        assert!(
            matches!(&outcome, CommandEffect::Notify(shown) if shown.contains(message)),
            "{outcome:?}"
        );
    }
    for unsafe_command in ["script", "secrets"] {
        let refused = run(unsafe_command).await.unwrap_err();
        assert!(refused.to_string().contains("refusing"), "{refused}");
    }

    let CommandEffect::Search(query) = run("quokkas").await.unwrap() else {
        panic!("expected a search");
    };
    recall.send(RecallCommand::SetQuery(query));
    let found = wait_for(&recall, |state| {
        state.results_query.as_deref() == Some("quokka")
    })
    .await;
    assert_eq!(found.selected_item().unwrap().id, quokka);

    let CommandEffect::Capture(seed) = run("save milk").await.unwrap() else {
        panic!("expected a capture");
    };
    let capture = seed.draft.into_capture(&seed.note, &seed.tags).unwrap();
    recall.capture(capture).await.unwrap();
    let newest = server.client.list_items(&<_>::default()).await.unwrap();
    let saved = &newest.items[0];
    assert_eq!(saved.raw_text.as_deref(), Some("save milk"));
    assert_eq!(saved.user_note.as_deref(), Some("from palette"));
    assert_eq!(saved.user_tags, ["quick", "todo"]);
}

#[tokio::test]
async fn leaving_command_mode_cancels_a_command_that_is_still_loading() {
    let dir = tempfile::tempdir().unwrap();
    write_plugin(dir.path(), "toolbox", 50, TOOLBOX);
    let clipboard = Arc::new(FakeClipboard::default());
    let (palette, driver) = palette(Arc::clone(&clipboard) as _, load_plugins(&dir, ""));

    palette.open("reference", None);
    let abandoned = palette.run();
    palette.close();
    palette.open("no such command at all", None);
    let replaced = palette.run();
    palette.open("hello", None);
    let current = palette.run();
    tokio::spawn(driver.run());

    assert!(abandoned.await.is_none());
    assert!(replaced.await.is_none());
    assert_eq!(
        current.await.unwrap().unwrap(),
        CommandEffect::Notify("hello world".into())
    );
    assert_eq!(clipboard.content(), None);
}

#[tokio::test]
async fn custom_previews_follow_the_selection_and_fall_back_to_the_default() {
    let dir = tempfile::tempdir().unwrap();
    write_plugin(
        dir.path(),
        "broken",
        1,
        r#"return { ["ui.preview"] = function(item)
            if item.raw_text == "slow" then
                local started = os.clock()
                while os.clock() - started < 0.15 do end
                return { title = "too late", blocks = { { type = "divider" } } }
            end
            error("boom")
        end }"#,
    );
    write_plugin(
        dir.path(),
        "recipes",
        10,
        r#"return { ["ui.preview"] = function(item)
            if item.raw_text ~= "recipe" then return nil end
            return { title = "Soup", blocks = { { type = "heading", text = item.id } } }
        end }"#,
    );
    write_plugin(
        dir.path(),
        "generic",
        90,
        r#"return { ["ui.preview"] = function(item)
            if item.raw_text == "plain" then return nil end
            return { blocks = { { type = "text", text = "generic " .. item.raw_text } } }
        end }"#,
    );
    let server = LiveServer::start().await;
    let plain = server.create_text("plain").await;
    let order = server.create_text("order").await;
    let slow = server.create_text("slow").await;
    let recipe = server.create_text("recipe").await;
    let recall = start_recall_with_plugins(
        &server.client,
        Arc::new(FakeClipboard::default()),
        load_plugins(&dir, ""),
    );
    let previewed = async |id: &str| {
        select(&recall, id).await;
        let state = wait_for(&recall, |state| state.custom_preview.is_some()).await;
        assert_eq!(state.selected_item().unwrap().id, id);
        state.custom_preview.unwrap()
    };

    let soup = previewed(&recipe).await;
    assert_eq!(soup.plugin_id, "recipes");
    assert_eq!(soup.preview.title.as_deref(), Some("Soup"));
    assert_eq!(
        json!(soup.preview.blocks),
        json!([{ "type": "heading", "text": recipe }])
    );

    select(&recall, &slow).await;
    let generic = previewed(&order).await;
    assert_eq!(generic.plugin_id, "generic");
    assert_eq!(
        json!(generic.preview.blocks),
        json!([{ "type": "text", "text": "generic order" }])
    );

    select(&recall, &slow).await;
    select(&recall, &plain).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let fallback = recall.state();
    assert_eq!(fallback.selected_item().unwrap().id, plain);
    assert_eq!(fallback.custom_preview, None);
}

#[tokio::test]
async fn plugins_that_cannot_load_are_named_without_disabling_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    write_plugin(dir.path(), "toolbox", 50, TOOLBOX);
    write_plugin(dir.path(), "broken", 50, "return return");

    let (on, off, failed) = (Some(true), Some(false), None);
    let cases = [
        (
            "",
            Some("broken"),
            true,
            vec![("broken", failed), ("toolbox", on)],
        ),
        (
            "enabled = [\"toolbox\"]",
            None,
            true,
            vec![("broken", off), ("toolbox", on)],
        ),
        (
            "enabled = [\"toolbox\", \"ghost\"]",
            Some("ghost"),
            true,
            vec![("broken", off), ("ghost", failed), ("toolbox", on)],
        ),
        (
            "enabled = []",
            None,
            false,
            vec![("broken", off), ("toolbox", off)],
        ),
        (
            "enabled = [\"toolbox\"]\n[plugins.config.toolbox]\nnmae = \"Ada\"",
            Some("toolbox"),
            false,
            vec![("broken", off), ("toolbox", failed)],
        ),
    ];
    for (settings, blamed, has_commands, statuses) in cases {
        let plugins = load_plugins(&dir, settings);
        let warning = plugins.startup_warning();
        match blamed {
            Some(plugin) => assert!(warning.unwrap().contains(plugin), "{settings}"),
            None => assert_eq!(warning, None, "{settings}"),
        }
        let commands = plugins.commands(String::new(), None).await;
        assert_eq!(!commands.is_empty(), has_commands, "{settings}");
        let listed: Vec<_> = plugins
            .statuses()
            .into_iter()
            .map(|status| (status.id, status.error.is_none().then_some(status.enabled)))
            .collect();
        let expected: Vec<_> = statuses
            .into_iter()
            .map(|(id, state)| (id.to_string(), state))
            .collect();
        assert_eq!(listed, expected, "{settings}");
    }
}
