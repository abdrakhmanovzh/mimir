use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write};
use std::path::Path;
use std::thread::JoinHandle;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::ImageFormat;
use mimir_client_sdk::MimirClient;
use mimir_desktop::error::DesktopResult;
use mimir_desktop::mcp::serve_stdio;
use serde_json::{Value, json};

use crate::common::{LiveServer, ServerSetup, encoded_image};

struct Session {
    requests: PipeWriter,
    responses: BufReader<PipeReader>,
    server: JoinHandle<DesktopResult<()>>,
    next_id: u64,
}

impl Session {
    fn start(url: &str) -> Self {
        let (request_reader, requests) = std::io::pipe().unwrap();
        let (response_reader, response_writer) = std::io::pipe().unwrap();
        let client = MimirClient::from_url(url).unwrap();
        let server = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(serve_stdio(
                    &client,
                    BufReader::new(request_reader),
                    response_writer,
                ))
        });
        Self {
            requests,
            responses: BufReader::new(response_reader),
            server,
            next_id: 0,
        }
    }

    fn send(&mut self, line: &str) {
        writeln!(self.requests, "{line}").unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.responses.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|err| panic!("{err}: {line:?}"))
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let mut request = json!({ "jsonrpc": "2.0", "id": id, "method": method });
        request["params"] = params;
        self.send(&request.to_string());
        let response = self.receive();
        assert_eq!(response["jsonrpc"], "2.0", "{response}");
        assert_eq!(response["id"], id, "{response}");
        response
    }

    fn result(&mut self, tool: &str, arguments: Value) -> Value {
        let mut params = json!({ "name": tool });
        params["arguments"] = arguments;
        let mut response = self.request("tools/call", params);
        let result = response["result"].take();
        assert_eq!(result["content"][0]["type"], "text", "{result}");
        result
    }

    fn outcome(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        let result = self.result(tool, arguments);
        let text = result["content"][0]["text"].as_str().unwrap().to_string();
        (text, result["isError"].as_bool().unwrap())
    }

    fn structured(&mut self, tool: &str, arguments: Value) -> Value {
        let mut result = self.result(tool, arguments);
        assert_eq!(result["isError"], false, "{tool} failed: {result}");
        let structured = result["structuredContent"].take();
        assert!(structured.is_object(), "{tool}: {result}");
        structured
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let result = self.result(tool, arguments);
        let text = result["content"][0]["text"].as_str().unwrap();
        assert_eq!(result["isError"], false, "{tool} failed: {text}");
        let printed: Value = serde_json::from_str(text).unwrap();
        let structured = result["structuredContent"].as_object().unwrap();
        if printed.is_object() {
            assert_eq!(&printed, &result["structuredContent"], "{tool}");
        } else {
            let wrapped: Vec<_> = structured.values().collect();
            assert_eq!(wrapped, [&printed], "{tool}");
        }
        printed
    }

    fn fail(&mut self, tool: &str, arguments: Value) -> String {
        let (text, is_error) = self.outcome(tool, arguments);
        assert!(is_error, "{tool} should fail: {text}");
        text
    }

    fn finish(self) {
        drop(self.requests);
        self.server.join().unwrap().unwrap();
    }
}

async fn start_server() -> LiveServer {
    LiveServer::serve(ServerSetup {
        bind: "127.0.0.1:0".to_string(),
        auth_plugin: "auth-none".to_string(),
        enabled: vec!["auth-none".to_string(), "extractor-web".to_string()],
        plugin_configs: BTreeMap::new(),
        data_dir: None,
        runs_jobs: false,
        token: None,
        config_path: None,
    })
    .await
}

const TOOLS: [&str; 19] = [
    "search_items",
    "get_item",
    "get_blob",
    "save_item",
    "update_item",
    "delete_item",
    "restore_item",
    "empty_trash",
    "reprocess_items",
    "list_facets",
    "list_collections",
    "create_collection",
    "update_collection",
    "delete_collection",
    "add_to_collection",
    "remove_from_collection",
    "list_plugins",
    "update_plugin",
    "run_plugin_action",
];
const READ_ONLY: [&str; 6] = [
    "search_items",
    "get_item",
    "get_blob",
    "list_facets",
    "list_collections",
    "list_plugins",
];
const DESTRUCTIVE: [&str; 3] = ["delete_item", "empty_trash", "delete_collection"];
const OPEN_WORLD: [&str; 2] = ["reprocess_items", "run_plugin_action"];

fn handshake(session: &mut Session) {
    let initialized = session.request("initialize", json!({ "protocolVersion": "2025-11-25" }));
    let result = &initialized["result"];
    assert_eq!(result["protocolVersion"], "2025-11-25");
    assert_eq!(result["serverInfo"]["name"], "mimir");
    assert_eq!(result["capabilities"]["tools"], json!({}));
    let instructions = result["instructions"].as_str().unwrap();
    for syntax in [
        "kind:",
        "tag:",
        "status:failed",
        "is:untagged",
        "has:note",
        "has:blob",
        "domain:",
        "-tag:archive",
        "restore_item",
        "empty_trash",
    ] {
        assert!(instructions.contains(syntax), "{syntax}: {instructions}");
    }
    session.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);

    let listed = session.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, TOOLS);
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object", "{tool}");
        assert_eq!(schema["additionalProperties"], false, "{tool}");
        for text in [&tool["description"], &tool["title"]] {
            assert!(text.as_str().is_some_and(|text| !text.is_empty()), "{tool}");
        }
        let hints = &tool["annotations"];
        let hint = |key: &str| {
            hints[key]
                .as_bool()
                .unwrap_or_else(|| panic!("{key}: {tool}"))
        };
        let read_only = READ_ONLY.contains(&name);
        assert_eq!(hint("readOnlyHint"), read_only, "{tool}");
        assert_eq!(
            hint("destructiveHint"),
            DESTRUCTIVE.contains(&name),
            "{tool}"
        );
        assert_eq!(hint("openWorldHint"), OPEN_WORLD.contains(&name), "{tool}");
        if read_only {
            assert!(hint("idempotentHint"), "{tool}");
        }
    }
    let description = |name: &str| {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        tool["description"].as_str().unwrap().to_string()
    };
    for filter in ["status:", "is:untagged", "has:note"] {
        assert!(description("search_items").contains(filter), "{filter}");
    }
    assert!(description("run_plugin_action").contains("propose"));
    assert!(!description("run_plugin_action").contains("suggest"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn initialize_negotiates_the_protocol_version() {
    let server = start_server().await;
    let mut session = Session::start(&server.url);
    for (requested, expected) in [
        (json!("2025-11-25"), "2025-11-25"),
        (json!("2025-06-18"), "2025-06-18"),
        (json!("2025-03-26"), "2025-03-26"),
        (json!("2024-11-05"), "2024-11-05"),
        (json!("2099-01-01"), "2025-11-25"),
        (json!(7), "2025-11-25"),
        (Value::Null, "2025-11-25"),
    ] {
        let initialized = session.request("initialize", json!({ "protocolVersion": requested }));
        assert_eq!(
            initialized["result"]["protocolVersion"], expected,
            "{requested}: {initialized}"
        );
    }
    session.finish();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agents_manage_the_vault_through_one_stdio_session() {
    let server = start_server().await;
    let mut session = Session::start(&server.url);
    handshake(&mut session);

    let saved = session.call(
        "save_item",
        json!({ "raw_text": "rust ownership notes", "user_note": "chapter 4", "user_tags": ["#Rust"] }),
    );
    let id = saved["id"].as_str().unwrap().to_string();
    assert_eq!(saved["user_tags"], json!(["rust"]));
    let link = session.call(
        "save_item",
        json!({ "source_url": "https://example.com/a" }),
    );
    assert_eq!(link["source_url"], "https://example.com/a");

    let found = session.call("search_items", json!({ "query": "tag:rust", "limit": 5 }));
    let found: Vec<_> = found["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["id"])
        .collect();
    assert_eq!(found, [&json!(id)]);
    let everything = session.call("search_items", json!({}));
    assert_eq!(everything["items"].as_array().unwrap().len(), 2);

    let detail = session.call("get_item", json!({ "item_id": id }));
    assert_eq!(detail["user_note"], "chapter 4");
    assert!(detail["blobs"].as_array().is_some());

    let updated = session.call(
        "update_item",
        json!({ "item_id": id, "user_title": "Ownership", "add_tags": ["cli"], "remove_tags": ["rust"] }),
    );
    assert_eq!(updated["user_title"], "Ownership");
    assert_eq!(updated["user_tags"], json!(["cli"]));
    assert_eq!(updated["removed_tags"], json!(["rust"]));
    let cleared = session.call("update_item", json!({ "item_id": id, "user_title": null }));
    assert_eq!(cleared["user_title"], Value::Null);

    let facets = session.call("list_facets", json!({}));
    assert_eq!(facets["total"], 2);
    let collections = session.call("list_collections", json!({}));
    assert_eq!(collections, json!([]));
    let collections = session.structured("list_collections", json!({}));
    assert_eq!(collections, json!({ "collections": [] }));
    let plugins = session.structured("list_plugins", json!({}));
    let plugins = plugins["plugins"].as_array().unwrap();
    assert!(plugins.iter().any(|plugin| plugin["id"] == "extractor-web"));

    let queued = session.call("reprocess_items", json!({ "item_id": id }));
    assert_eq!(queued["status"], "pending");
    let bulk = session.call("reprocess_items", json!({ "query": "", "limit": 1 }));
    assert_eq!(bulk["queued_ids"].as_array().unwrap().len(), 1);

    let deleted = session.call("delete_item", json!({ "item_id": id }));
    assert_eq!(
        (&deleted["deleted"], &deleted["hard"], &deleted["in_trash"]),
        (&json!(true), &json!(false), &json!(true))
    );
    let trash = session.call("search_items", json!({ "deleted": true }));
    assert_eq!(trash["items"][0]["id"], json!(id));

    rejects_bad_calls(&mut session, &id);
    let pong = session.request("ping", Value::Null);
    assert_eq!(pong["result"], json!({}));
    assert!(server.client.get_item(&id).await.is_err());
    session.finish();
}

fn rejects_bad_calls(session: &mut Session, id: &str) {
    let missing = session.fail("get_item", json!({ "item_id": "nope" }));
    assert!(missing.contains("404"), "{missing}");
    let unnamed = session.fail("get_item", json!({}));
    assert!(unnamed.contains("missing field `item_id`"), "{unnamed}");
    let extra = session.fail("list_facets", json!({ "verbose": true }));
    assert!(extra.contains("unknown field"), "{extra}");
    let empty = session.fail("save_item", json!({ "raw_text": "  " }));
    assert!(empty.contains("source_url or raw_text"), "{empty}");
    let missing_file = session.fail("save_item", json!({ "file_paths": ["/nope/shot.png"] }));
    assert!(
        missing_file.contains("shot.png could not be read"),
        "{missing_file}"
    );
    let idle = session.fail("update_item", json!({ "item_id": id }));
    assert!(idle.contains("nothing to change"), "{idle}");
    let both = session.fail("reprocess_items", json!({ "item_id": id, "query": "" }));
    assert!(both.contains("not both"), "{both}");
    let action = session.fail(
        "run_plugin_action",
        json!({ "plugin_id": "extractor-web", "action": "go" }),
    );
    assert!(action.contains("does not provide actions"), "{action}");

    let unknown_tool = session.request("tools/call", json!({ "name": "nope", "arguments": {} }));
    assert_eq!(unknown_tool["error"]["code"], -32602, "{unknown_tool}");
    let unknown_method = session.request("resources/list", json!({}));
    assert_eq!(unknown_method["error"]["code"], -32601, "{unknown_method}");
    session.send("{not json");
    let garbled = session.receive();
    assert_eq!(
        (&garbled["id"], &garbled["error"]["code"]),
        (&Value::Null, &json!(-32700))
    );
    session.send("");
    session
        .send(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#);
}

fn blob_of(session: &mut Session, path: &Path) -> String {
    let saved = session.call(
        "save_item",
        json!({ "file_paths": [path], "user_note": "uploaded" }),
    );
    assert_eq!(saved["blobs"].as_array().unwrap().len(), 1, "{saved}");
    saved["id"].as_str().unwrap().to_string()
}

fn reads_blobs_inline_or_into_files(session: &mut Session, dir: &Path) -> [String; 3] {
    let png = encoded_image(120, ImageFormat::Png);
    let shot = dir.join("shot.png");
    std::fs::write(&shot, &png).unwrap();
    let image = blob_of(session, &shot);

    let result = session.result("get_blob", json!({ "item_id": image }));
    assert_eq!(result["isError"], false, "{result}");
    let content = result["content"].as_array().unwrap();
    let metadata: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(metadata, result["structuredContent"]);
    assert_eq!(metadata["mime_type"], "image/png");
    assert_eq!(metadata["byte_size"], png.len());
    assert_eq!(metadata["filename"], "shot.png");
    assert_eq!(metadata["inline_image"], true);
    assert!(
        metadata["blob_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
    let inline = &content[1];
    assert_eq!(
        (&inline["type"], &inline["mimeType"]),
        (&json!("image"), &json!("image/png"))
    );
    let decoded = STANDARD.decode(inline["data"].as_str().unwrap()).unwrap();
    assert_eq!(decoded, png);

    let folder = dir.join("downloads");
    std::fs::create_dir(&folder).unwrap();
    let saved = session.call("get_blob", json!({ "item_id": image, "save_to": folder }));
    assert_eq!(std::fs::read(folder.join("shot.png")).unwrap(), png);
    assert_eq!(
        saved["saved_to"],
        folder.join("shot.png").display().to_string()
    );
    let copy = dir.join("copy.png");
    let named = json!({ "item_id": image, "blob_id": metadata["blob_id"], "save_to": copy });
    session.call("get_blob", named);
    assert_eq!(std::fs::read(&copy).unwrap(), png);

    let notes = dir.join("notes.txt");
    std::fs::write(&notes, "ownership and borrowing\n").unwrap();
    let text = blob_of(session, &notes);
    let result = session.result("get_blob", json!({ "item_id": text }));
    assert_eq!(result["content"][0]["text"], "ownership and borrowing\n");
    assert_eq!(result["structuredContent"]["inline_text"], true);
    assert_eq!(result["structuredContent"]["mime_type"], "text/plain");

    let archive = dir.join("data.bin");
    std::fs::write(&archive, [0_u8, 159, 146, 150]).unwrap();
    let binary = blob_of(session, &archive);
    let hinted = session.call("get_blob", json!({ "item_id": binary }));
    assert_eq!(hinted["mime_type"], "application/octet-stream");
    assert!(
        hinted["hint"].as_str().unwrap().contains("save_to"),
        "{hinted}"
    );

    let wrong = session.fail("get_blob", json!({ "item_id": image, "blob_id": "nope" }));
    assert!(wrong.contains("has no blob nope"), "{wrong}");
    [image, text, binary]
}

fn manages_collections(session: &mut Session, item: &str) {
    let manual = session.call("create_collection", json!({ "name": "Screens" }));
    assert_eq!(manual["kind"], "manual");
    let smart = session.call(
        "create_collection",
        json!({ "name": "Rusty", "query": "tag:rust" }),
    );
    assert_eq!(
        (&smart["kind"], &smart["query"]),
        (&json!("smart"), &json!("tag:rust"))
    );

    let added = session.call(
        "add_to_collection",
        json!({ "collection": "screens", "item_id": item }),
    );
    assert_eq!(
        (&added["collection"], &added["member"]),
        (&json!("Screens"), &json!(true))
    );
    let inside = session.call("search_items", json!({ "collection": "Screens" }));
    assert_eq!(inside["items"][0]["id"], item);
    let removed = session.call(
        "remove_from_collection",
        json!({ "collection": manual["id"], "item_id": item }),
    );
    assert_eq!(removed["member"], false);
    let inside = session.call("search_items", json!({ "collection": "Screens" }));
    assert_eq!(inside["items"], json!([]));
    let smart_add = session.fail(
        "add_to_collection",
        json!({ "collection": "Rusty", "item_id": item }),
    );
    assert!(smart_add.contains("smart collection"), "{smart_add}");

    let renamed = session.call(
        "update_collection",
        json!({ "collection": "Screens", "name": "Shots" }),
    );
    assert_eq!(renamed["name"], "Shots");
    let requeried = session.call(
        "update_collection",
        json!({ "collection": "Rusty", "query": "tag:cli" }),
    );
    assert_eq!(requeried["query"], "tag:cli");
    let idle = session.fail("update_collection", json!({ "collection": "Rusty" }));
    assert!(idle.contains("nothing to change"), "{idle}");
    let queued = session.call("reprocess_items", json!({ "collection": "Rusty" }));
    assert_eq!(queued["queued_ids"], json!([]));

    let deleted = session.call("delete_collection", json!({ "collection": "Shots" }));
    assert_eq!(
        (&deleted["name"], &deleted["deleted"]),
        (&json!("Shots"), &json!(true))
    );
    let listed = session.structured("list_collections", json!({}));
    let names: Vec<_> = listed["collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|collection| &collection["name"])
        .collect();
    assert_eq!(names, [&json!("Rusty")]);
    let gone = session.fail("delete_collection", json!({ "collection": "Shots" }));
    assert!(gone.contains("no collection"), "{gone}");
}

fn restores_and_purges_items(session: &mut Session, items: &[String; 3]) {
    let [image, text, binary] = items;
    session.call("delete_item", json!({ "item_id": image }));
    let restored = session.call("restore_item", json!({ "item_id": image }));
    assert_eq!(restored["id"], json!(image));
    let trash = session.call("search_items", json!({ "deleted": true }));
    assert_eq!(trash["items"], json!([]));

    session.call("delete_item", json!({ "item_id": text }));
    let emptied = session.call("empty_trash", json!({}));
    assert_eq!(emptied["purged"], 1);
    let purged = session.fail("get_item", json!({ "item_id": text }));
    assert!(purged.contains("404"), "{purged}");

    for id in [image, binary] {
        let hard = session.call("delete_item", json!({ "item_id": id, "hard": true }));
        assert_eq!(
            (&hard["hard"], &hard["in_trash"]),
            (&json!(true), &json!(false))
        );
    }
    let facets = session.call("list_facets", json!({}));
    assert_eq!((&facets["total"], &facets["trash"]), (&json!(0), &json!(0)));
    let none = session.fail("restore_item", json!({ "item_id": image }));
    assert!(none.contains("404"), "{none}");
}

fn configures_and_runs_plugins_live(session: &mut Session) {
    let gardener = |enabled: Value, config: Value| {
        let mut arguments = json!({ "plugin_id": "taxonomy-gardener" });
        if !enabled.is_null() {
            arguments["enabled"] = enabled;
        }
        if !config.is_null() {
            arguments["config"] = config;
        }
        arguments
    };
    let enabled = session.call("update_plugin", gardener(json!(true), Value::Null));
    assert_eq!(enabled["enabled"], true);
    let configured = session.call(
        "update_plugin",
        gardener(Value::Null, json!({ "model": "thinker", "max_items": 5 })),
    );
    assert_eq!(configured["config"]["model"], "thinker");
    assert_eq!(configured["config"]["max_items"], 5);
    let proposal = session.call(
        "run_plugin_action",
        json!({ "plugin_id": "taxonomy-gardener", "action": "propose", "input": { "tags": ["rust"] } }),
    );
    assert_eq!(proposal["action"], "propose");
    assert_eq!(proposal["result"]["analyzed_count"], 0);
    assert_eq!(proposal["result"]["model"], "thinker");

    let reset = session.call(
        "update_plugin",
        gardener(Value::Null, json!({ "model": null })),
    );
    assert_eq!(reset["config"]["model"], "gemini-2.5-flash");
    assert_eq!(reset["config"]["max_items"], 5);
    let disabled = session.call("update_plugin", gardener(json!(false), Value::Null));
    assert_eq!(disabled["enabled"], false);
    let idle = session.fail("update_plugin", gardener(Value::Null, json!({})));
    assert!(idle.contains("nothing to change"), "{idle}");
    let unknown = session.fail(
        "update_plugin",
        json!({ "plugin_id": "nope", "enabled": true }),
    );
    assert!(unknown.contains("404"), "{unknown}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agents_read_blobs_and_manage_collections_trash_and_plugins() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::start(&server.url);
    handshake(&mut session);

    let items = reads_blobs_inline_or_into_files(&mut session, dir.path());
    let note = session.call("save_item", json!({ "raw_text": "no files here" }));
    let note = note["id"].as_str().unwrap().to_string();
    let bare = session.fail("get_blob", json!({ "item_id": note }));
    assert!(bare.contains("has no blobs"), "{bare}");
    session.call("delete_item", json!({ "item_id": note, "hard": true }));

    manages_collections(&mut session, &items[0]);
    restores_and_purges_items(&mut session, &items);
    configures_and_runs_plugins_live(&mut session);
    session.finish();
}
