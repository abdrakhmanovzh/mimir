use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::routing::post;
use mimir_protocol::{ErrorResponse, PluginActionResponse};
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;

use crate::common::{TestApp, TestAppBuilder, TestPlugin, detail, id_of};

const CLASSIFIER: &str = "classifier-system1";
const GARDENER: &str = "taxonomy-gardener";
pub const OPENAI: &str = "llm-openai";
const PROPOSE: &str = "/v1/plugins/taxonomy-gardener/actions/propose";
pub const COMPLETIONS: &str = "/v1/chat/completions";
const SYSTEM_ONE: &str = "/v1/systemone";
pub const API_KEY: &str = "sk-garden";

pub struct Call {
    pub path: String,
    pub authorization: Option<String>,
    pub body: Value,
}

#[derive(Clone)]
struct Script {
    reply: Arc<Mutex<(StatusCode, String)>>,
    calls: Arc<Mutex<Vec<Call>>>,
}

pub struct Model {
    addr: SocketAddr,
    script: Script,
}

impl Model {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let script = Script {
            reply: Arc::new(Mutex::new((StatusCode::OK, String::new()))),
            calls: Arc::default(),
        };
        let router = Router::new()
            .route(COMPLETIONS, post(answer))
            .route(SYSTEM_ONE, post(answer))
            .with_state(script.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { addr, script }
    }

    pub fn base_url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    pub fn reply_with(&self, status: StatusCode, body: impl Into<String>) {
        *self.script.reply.lock().unwrap() = (status, body.into());
    }

    pub fn complete_with(&self, content: &str) {
        let reply = json!({ "choices": [{ "message": { "content": content } }] });
        self.reply_with(StatusCode::OK, reply.to_string());
    }

    pub fn take_calls(&self) -> Vec<Call> {
        std::mem::take(&mut *self.script.calls.lock().unwrap())
    }

    fn garden(&self, overrides: &Value) -> TestAppBuilder {
        let mut config = Map::from_iter([("base_url".to_string(), json!(self.base_url()))]);
        config.extend(overrides.as_object().unwrap().clone());
        TestApp::builder()
            .builtin(GARDENER)
            .plugin_config(GARDENER, config)
    }
}

async fn answer(
    State(script): State<Script>,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> (StatusCode, String) {
    script.calls.lock().unwrap().push(Call {
        path: uri.path().to_string(),
        authorization: headers
            .get("authorization")
            .map(|value| value.to_str().unwrap().to_string()),
        body: serde_json::from_str(&body).unwrap(),
    });
    script.reply.lock().unwrap().clone()
}

async fn propose(app: &TestApp, input: Value) -> Value {
    let response = app.post(PROPOSE, json!({ "input": input })).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    response.json::<PluginActionResponse>().result
}

pub async fn failure(app: &TestApp, path: &str, input: Value) -> String {
    let response = app.post(path, json!({ "input": input })).await;
    assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
    response.json::<ErrorResponse>().message
}

fn tag(name: &str, ids: &[&str]) -> Value {
    json!({
        "name": name,
        "true_description": format!("The content is about {name}"),
        "false_description": format!("{name} is only the app it was captured from"),
        "reason": "Several items share this subject",
        "matching_item_ids": ids,
    })
}

async fn create_collections(app: &TestApp) {
    for (name, kind, query) in [
        ("Home Lab", "manual", None),
        ("Papers", "smart", Some("kind:article")),
    ] {
        let collection = json!({ "name": name, "kind": kind, "query": query });
        let created = app.post("/v1/collections", collection).await;
        assert_eq!(created.status, StatusCode::CREATED);
    }
}

#[tokio::test]
async fn propose_describes_the_latest_items_and_the_current_taxonomy() {
    let model = Model::start().await;
    let app = model
        .garden(&json!({ "model": "thinker-1", "api_key_env": "GARDEN_KEY", "max_items": 2 }))
        .env("GARDEN_KEY", API_KEY)
        .build()
        .await;
    create_collections(&app).await;
    app.create_text("older than the batch", &[]).await;
    app.create_text("borrow checker notes", &["rust"]).await;
    let newest = id_of(
        &app.create_text(&"sourdough starter ".repeat(100), &[])
            .await,
    );
    model.complete_with("{}");

    let descriptions = json!({ "web": { "true_description": "About web pages" } });
    let input = json!({
        "categories": ["work", "other"],
        "tags": ["Rust", "web"],
        "tag_descriptions": descriptions,
    });
    let proposal = propose(&app, input).await;
    assert_eq!(
        (
            &proposal["analyzed_count"],
            &proposal["untagged_count"],
            &proposal["model"]
        ),
        (&json!(2), &json!(1), &json!("thinker-1"))
    );

    let calls = model.take_calls();
    assert_eq!(calls.len(), 1);
    let Call {
        path,
        authorization,
        body,
    } = &calls[0];
    assert_eq!(
        (path.as_str(), authorization.as_deref()),
        (COMPLETIONS, Some("Bearer sk-garden"))
    );
    assert_eq!(
        json!([body["model"], body["response_format"], body["temperature"]]),
        json!(["thinker-1", { "type": "json_object" }, 0.2])
    );
    let prompt = body["messages"][1]["content"].as_str().unwrap();
    let prompt: Value = serde_json::from_str(prompt).unwrap();
    assert_eq!(
        json!([
            prompt["tags"],
            prompt["categories"],
            prompt["tag_descriptions"]
        ]),
        json!([["rust", "web"], null, descriptions])
    );
    assert_eq!(prompt["collections"].as_array().unwrap().len(), 2);
    let [untagged, tagged] =
        ["untagged_items", "tagged_items"].map(|list| prompt[list].as_array().unwrap());
    assert_eq!(
        (untagged.len(), &untagged[0]["id"], &tagged[0]["tags"]),
        (1, &json!(newest), &json!(["rust"]))
    );
    assert!(untagged[0].get("category").is_none());
    assert!(untagged[0]["snippet"].as_str().unwrap().chars().count() <= 401);
}

#[tokio::test]
async fn propose_returns_only_valid_proposals_for_the_fetched_items() {
    let model = Model::start().await;
    let app = model.garden(&json!({ "max_items": 1 })).build().await;
    create_collections(&app).await;
    let stale = id_of(&app.create_text("older than the batch", &[]).await);
    let item = id_of(&app.create_text("sourdough starter", &[]).await);

    let mut sharper = tag("Rust", &[]);
    sharper["true_description"] = json!("  The content teaches\n the Rust language ");
    let mut half_described = tag("pottery", &[]);
    half_described["false_description"] = Value::Null;
    let mut new_tags = vec![
        tag(" #Baking ", &[&item, &item, &stale, "made-up"]),
        tag("baking", &[&item]),
        tag("RUST", &[&item]),
        half_described,
        json!("not an object"),
        tag("a,b", &[]),
    ];
    new_tags.extend(["one", "two", "three", "four", "five"].map(|name| tag(name, &[])));
    let answer = json!({
        "new_tags": new_tags,
        "improved_tags": [sharper, tag("web", &[]), tag("unknown", &[])],
        "new_collections": [
            { "name": "home lab", "reason": "Exists", "matching_item_ids": [] },
            { "name": "PAPERS", "reason": "Exists", "matching_item_ids": [] },
            { "name": "Kitchen", "reason": "Recipes", "matching_item_ids": [item, 7] },
            { "name": "kitchen", "reason": "Again", "matching_item_ids": [] },
        ],
    });
    model.complete_with(&format!("```json\n{answer}\n```"));

    let mut unchanged = tag("web", &[]);
    unchanged["reason"].take();
    let input = json!({ "tags": ["rust", "web"], "tag_descriptions": { "web": unchanged } });
    let proposal = propose(&app, input).await;

    let names: Vec<&Value> = proposal["new_tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| &entry["name"])
        .collect();
    assert_eq!(names, ["baking", "one", "two", "three", "four"]);
    let matches = |index: usize| &proposal["new_tags"][index]["matching_item_ids"];
    assert_eq!((matches(0), matches(1)), (&json!([item]), &json!([])));
    assert_eq!(
        proposal["improved_tags"],
        json!([{
            "name": "rust",
            "true_description": "The content teaches the Rust language",
            "false_description": "Rust is only the app it was captured from",
            "reason": "Several items share this subject",
        }])
    );
    assert_eq!(
        proposal["new_collections"],
        json!([{ "name": "Kitchen", "reason": "Recipes", "matching_item_ids": [item] }])
    );
}

#[tokio::test]
async fn propose_skips_the_model_when_the_vault_is_empty() {
    let model = Model::start().await;
    let app = model
        .garden(&json!({ "api_key_env": "UNSET_KEY" }))
        .build()
        .await;

    assert_eq!(
        propose(&app, Value::Null).await,
        json!({
            "analyzed_count": 0,
            "untagged_count": 0,
            "model": "gemini-2.5-flash",
            "new_tags": [],
            "improved_tags": [],
            "new_collections": [],
        })
    );
    assert!(model.take_calls().is_empty());
}

#[tokio::test]
async fn propose_reports_model_failures_without_leaking_the_key() {
    let model = Model::start().await;
    let app = model.garden(&json!({ "api_key": API_KEY })).build().await;
    app.create_text("something to file", &[]).await;

    for (status, body, expected) in [
        (
            StatusCode::UNAUTHORIZED,
            json!({ "error": { "message": format!("bad key {API_KEY}") } }).to_string(),
            "gardener model returned HTTP 401: bad key [redacted]",
        ),
        (
            StatusCode::BAD_REQUEST,
            json!([{ "error": { "message": "unknown model" } }]).to_string(),
            "gardener model returned HTTP 400: unknown model",
        ),
        (
            StatusCode::FOUND,
            String::new(),
            "gardener model returned HTTP 302",
        ),
        (
            StatusCode::OK,
            "{}".to_string(),
            "gardener model returned no message content",
        ),
        (
            StatusCode::OK,
            json!({ "choices": [{ "message": { "content": "I cannot help" } }] }).to_string(),
            "gardener model did not return a JSON object",
        ),
    ] {
        model.reply_with(status, body);
        let message = failure(&app, PROPOSE, Value::Null).await;
        assert!(message.contains(expected), "{message}");
        assert!(!message.contains(API_KEY), "{message}");
    }

    let unknown = failure(
        &app,
        "/v1/plugins/taxonomy-gardener/actions/prune",
        Value::Null,
    )
    .await;
    assert!(
        unknown.contains("unknown gardener action \"prune\""),
        "{unknown}"
    );
}

#[tokio::test]
async fn applied_descriptions_drive_the_system_1_classifier() {
    let model = Model::start().await;
    let vault = model.garden(&json!({})).build().await;
    let item = id_of(&vault.create_text("sourdough starter", &[]).await);
    model.complete_with(&json!({ "new_tags": [tag("baking", &[&item])] }).to_string());
    let proposal = propose(&vault, json!({ "tags": ["rust"] })).await;
    let accepted = &proposal["new_tags"][0];
    model.take_calls();

    let descriptions = json!({
        "baking": {
            "true_description": accepted["true_description"],
            "false_description": accepted["false_description"],
        },
    });
    let classifier = json!({
        "base_url": model.base_url(),
        "tags": ["rust", accepted["name"]],
        "tag_descriptions": descriptions,
    });
    let app = TestApp::builder()
        .builtin(CLASSIFIER)
        .plugin_config(CLASSIFIER, classifier.as_object().unwrap().clone())
        .reuse_storage(&vault)
        .build()
        .await;
    let answers = json!({
        "answers": {
            "detected_kind": { "choice": "note", "confidence": 0.9 },
            "tag:rust": { "noul": 0.01 },
            "tag:baking": { "noul": 0.99 },
        },
    });
    model.reply_with(StatusCode::OK, answers.to_string());
    let queued = app
        .post(
            &format!("/v1/items/{item}/reprocess"),
            json!({ "plugin_id": CLASSIFIER }),
        )
        .await;
    assert_eq!(queued.status, StatusCode::ACCEPTED);
    app.run_jobs().await;

    let call = model.take_calls().pop().unwrap();
    assert_eq!(call.path, SYSTEM_ONE);
    assert_eq!(
        call.body["questions"]["tag:baking"]["criteria"],
        descriptions["baking"]
    );
    assert_eq!(
        detail(&app, &item).await.summary.resolved_tags,
        ["baking".to_string()]
    );
}

fn prompt_of(call: &Call) -> Value {
    serde_json::from_str(call.body["messages"][1]["content"].as_str().unwrap()).unwrap()
}

fn prompt_item<'a>(prompt: &'a Value, id: &str) -> &'a Value {
    ["untagged_items", "tagged_items"]
        .iter()
        .flat_map(|list| prompt[*list].as_array().unwrap())
        .find(|item| item["id"] == id)
        .unwrap()
}

#[tokio::test]
async fn propose_shows_the_classifier_mistakes_the_person_corrected() {
    let model = Model::start().await;
    let classifier = json!({
        "base_url": model.base_url(),
        "taxonomy": ["note"],
        "tags": ["web", "design", "rust"],
    });
    let app = model
        .garden(&json!({}))
        .builtin(CLASSIFIER)
        .plugin_config(CLASSIFIER, classifier.as_object().unwrap().clone())
        .build()
        .await;
    let answers = json!({
        "answers": {
            "detected_kind": { "choice": "note", "confidence": 0.9 },
            "tag:web": { "noul": 0.91 },
            "tag:design": { "noul": 0.42 },
            "tag:rust": { "noul": 0.05 },
        },
    });
    model.reply_with(StatusCode::OK, answers.to_string());
    let rejected = id_of(&app.create_text("kerning pairs in print", &[]).await);
    let kept = id_of(&app.create_text("css container queries", &[]).await);
    let untouched = id_of(&app.create_text("http caching headers", &[]).await);
    app.run_jobs().await;
    model.take_calls();

    let corrections = [
        (
            &rejected,
            json!({ "removed_tags": ["web"], "user_tags": ["design", "typography"] }),
        ),
        (&kept, json!({ "user_tags": ["web"] })),
    ];
    for (id, patch) in corrections {
        let response = app.patch(&format!("/v1/items/{id}"), patch).await;
        assert_eq!(response.status, StatusCode::OK);
    }
    model.complete_with("{}");

    let proposal = propose(&app, json!({ "tags": ["web", "design", "rust"] })).await;
    assert_eq!(proposal["analyzed_count"], json!(3));

    let calls = model.take_calls();
    let call = calls.iter().find(|call| call.path == COMPLETIONS).unwrap();
    let instructions = call.body["messages"][0]["content"].as_str().unwrap();
    for term in ["missed_tags", "rejected_auto_tags", "corrections"] {
        assert!(instructions.contains(term), "{term}");
    }
    let prompt = prompt_of(call);
    assert_eq!(
        prompt["corrections"],
        json!({
            "false_positives": { "web": 1 },
            "false_negatives": { "design": 1, "typography": 1 },
            "confirmed": { "web": 1 },
        })
    );
    let item = prompt_item(&prompt, &rejected);
    assert_eq!(
        json!([
            item["removed_tags"],
            item["auto_tags"],
            item["missed_tags"],
            item["rejected_auto_tags"],
            item["correction_scores"],
        ]),
        json!([
            ["web"],
            ["web"],
            ["design", "typography"],
            ["web"],
            { "web": 0.91, "design": 0.42 },
        ])
    );
    let confirmed = prompt_item(&prompt, &kept);
    assert_eq!(
        json!([
            confirmed["user_tags"],
            confirmed["missed_tags"],
            confirmed["rejected_auto_tags"]
        ]),
        json!([["web"], [], []])
    );
    let plain = prompt_item(&prompt, &untouched);
    assert_eq!(
        json!([
            plain["user_tags"],
            plain["removed_tags"],
            plain.get("auto_tags")
        ]),
        json!([[], [], null])
    );
}

fn delegate_to(llm_plugin: &str) -> TestAppBuilder {
    let config = json!({ "llm_plugin": llm_plugin, "model": "unused", "api_key_env": "UNSET" });
    TestApp::builder()
        .builtin(GARDENER)
        .plugin_config(GARDENER, config.as_object().unwrap().clone())
}

#[tokio::test]
async fn propose_asks_the_model_of_the_chosen_llm_plugin() {
    let model = Model::start().await;
    let provider = json!({
        "base_url": model.base_url(),
        "model": "thinker-2",
        "api_key": API_KEY,
    });
    let app = delegate_to(OPENAI)
        .builtin(OPENAI)
        .plugin_config(OPENAI, provider.as_object().unwrap().clone())
        .build()
        .await;
    let item = id_of(&app.create_text("sourdough starter", &[]).await);
    let answer = json!({ "new_tags": [tag("baking", &[&item])] });
    model.complete_with(&format!("<think>{{bread}}</think>\n{answer}"));

    let proposal = propose(&app, json!({ "tags": ["rust"] })).await;
    assert_eq!(
        json!([
            proposal["model"],
            proposal["new_tags"][0]["name"],
            proposal["new_tags"][0]["matching_item_ids"],
        ]),
        json!(["thinker-2", "baking", [item]])
    );
    let calls = model.take_calls();
    assert_eq!(calls.len(), 1);
    let Call {
        authorization,
        body,
        ..
    } = &calls[0];
    assert_eq!(authorization.as_deref(), Some("Bearer sk-garden"));
    assert_eq!(
        json!([body["model"], body["response_format"], body["temperature"]]),
        json!(["thinker-2", { "type": "json_object" }, 0.2])
    );
    assert_eq!(prompt_of(&calls[0])["tags"], json!(["rust"]));

    model.reply_with(StatusCode::UNAUTHORIZED, format!("bad key {API_KEY}"));
    let rejected = failure(&app, PROPOSE, Value::Null).await;
    assert!(
        rejected.contains("the model returned HTTP 401: bad key [redacted]"),
        "{rejected}"
    );
    assert!(!rejected.contains(API_KEY), "{rejected}");
}

#[tokio::test]
async fn propose_accepts_any_plugin_that_implements_complete() {
    let custom = TestPlugin {
        id: "llm-custom",
        manifest: json!({
            "id": "llm-custom",
            "name": "Test LLM",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["plugin.action"],
        }),
        source: r#"
return {
    ["plugin.action"] = function(ctx)
        assert(ctx.action == "complete" and ctx.input.json and #ctx.input.system > 0)
        local item = mimir.json.decode(ctx.input.prompt).untagged_items[1]
        if item.snippet == "stay silent" then
            return {}
        end
        return {
            text = mimir.json.encode({
                new_collections = { { name = "Kitchen", matching_item_ids = { item.id } } },
            }),
        }
    end,
}
"#,
    };
    let app = delegate_to("llm-custom").plugin(custom).build().await;
    let item = id_of(&app.create_text("sourdough starter", &[]).await);

    let proposal = propose(&app, Value::Null).await;
    assert_eq!(proposal["model"], json!("llm-custom"));
    assert_eq!(
        proposal["new_collections"],
        json!([{ "name": "Kitchen", "reason": "", "matching_item_ids": [item] }])
    );

    app.create_text("stay silent", &[]).await;
    let silent = failure(&app, PROPOSE, Value::Null).await;
    assert!(silent.contains("returned no message content"), "{silent}");

    let disabled = delegate_to(OPENAI).reuse_storage(&app).build().await;
    let unavailable = failure(&disabled, PROPOSE, Value::Null).await;
    assert!(
        unavailable.contains("plugin not found: llm-openai (disabled)"),
        "{unavailable}"
    );
}
