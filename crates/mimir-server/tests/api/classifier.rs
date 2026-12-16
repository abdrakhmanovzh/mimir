use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Html;
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mimir_protocol::{EnrichmentRecord, ItemDetail, ItemStatus, ItemSummary, Page};
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;

use crate::common::{Part, TestApp, TestAppBuilder, detail, id_of, sample_png};

const CLASSIFIER: &str = "classifier-llm";
const EXTRACTOR: &str = "extractor-web";

type Reply = (StatusCode, String);

struct Call {
    authorization: Option<String>,
    body: Value,
}

impl Call {
    fn format(&self) -> &str {
        self.body["response_format"]["type"].as_str().unwrap()
    }

    fn content(&self, role: &str) -> &Value {
        self.body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == role)
            .map(|message| &message["content"])
            .unwrap()
    }

    fn message(&self, role: &str) -> &str {
        self.content(role).as_str().unwrap()
    }
}

#[derive(Clone, Default)]
struct Script {
    replies: Arc<Mutex<VecDeque<Reply>>>,
    calls: Arc<Mutex<Vec<Call>>>,
}

struct Upstream {
    addr: SocketAddr,
    script: Script,
}

impl Upstream {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let script = Script::default();
        let router = Router::new()
            .route("/glacier", get(|| async { Html(article_page()) }))
            .route("/cover.png", get(|| async { sample_png(1200, 600) }))
            .route("/v1/chat/completions", post(complete))
            .with_state(script.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { addr, script }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    fn reply_with(&self, replies: impl IntoIterator<Item = Reply>) {
        self.script.replies.lock().unwrap().extend(replies);
    }

    fn take_calls(&self) -> Vec<Call> {
        std::mem::take(&mut *self.script.calls.lock().unwrap())
    }

    fn app(&self, overrides: &Value) -> TestAppBuilder {
        let mut config = Map::from_iter([("base_url".to_string(), json!(self.url("/v1")))]);
        config.extend(overrides.as_object().unwrap().clone());
        TestApp::builder()
            .builtin(EXTRACTOR)
            .builtin(CLASSIFIER)
            .plugin_config(CLASSIFIER, config)
            .allow_private_ips()
    }
}

async fn complete(State(script): State<Script>, headers: HeaderMap, body: String) -> Reply {
    script.calls.lock().unwrap().push(Call {
        authorization: headers
            .get(header::AUTHORIZATION)
            .map(|value| value.to_str().unwrap().to_string()),
        body: serde_json::from_str(&body).unwrap(),
    });
    script.replies.lock().unwrap().pop_front().unwrap()
}

fn completion(content: &str) -> Reply {
    let body = json!({ "choices": [{ "message": { "role": "assistant", "content": content } }] });
    (StatusCode::OK, body.to_string())
}

fn classification() -> Value {
    json!({
        "detected_kind": "paper",
        "category": "glaciology",
        "title": "Orbital Ice Survey",
        "summary": "Satellite measurements of glacier mass.",
        "auto_tags": ["cryosphere", "satellites"],
        "confidence": 0.9,
    })
}

fn article_page() -> String {
    format!(
        r#"<html><head>
            <meta property="og:title" content="Glacier Field Notes">
            <meta property="og:image" content="/cover.png">
        </head><body><article><p>The thylacine survey begins here.</p><p>{}</p></article></body></html>"#,
        "Ice cores record centuries of weather. ".repeat(20)
    )
}

async fn upload(app: &TestApp, filename: &str) -> ItemDetail {
    let file = Part::File {
        name: "file",
        filename,
        content_type: "image/png",
        bytes: &sample_png(1200, 600),
    };
    let response = app.multipart("/v1/items", &[file]).await;
    assert_eq!(response.status, StatusCode::CREATED);
    app.run_jobs().await;
    detail(app, &id_of(&response.value())).await
}

async fn capture(app: &TestApp, body: Value) -> ItemDetail {
    let response = app.post("/v1/items", body).await;
    assert_eq!(response.status, StatusCode::CREATED);
    app.run_jobs().await;
    detail(app, &id_of(&response.value())).await
}

fn enrichment<'a>(item: &'a ItemDetail, plugin_id: &str) -> &'a EnrichmentRecord {
    item.enrichments
        .iter()
        .find(|record| record.plugin_id == plugin_id)
        .unwrap()
}

#[tokio::test]
async fn extracted_article_is_classified_and_searchable_through_both_stages() {
    let upstream = Upstream::start().await;
    upstream.reply_with([completion(&classification().to_string())]);
    let app = upstream
        .app(&json!({ "api_key_env": "TEST_LLM_KEY" }))
        .env("TEST_LLM_KEY", "sk-test")
        .build()
        .await;

    let item = capture(&app, json!({ "source_url": upstream.url("/glacier") })).await;

    let calls = upstream.take_calls();
    let [call] = calls.as_slice() else {
        panic!("expected one completion call, got {}", calls.len());
    };
    assert_eq!(
        (call.authorization.as_deref(), call.format()),
        (Some("Bearer sk-test"), "json_schema")
    );
    for signal in ["Glacier Field Notes", "thylacine survey", "article"] {
        assert!(call.message("user").contains(signal), "missing {signal}");
    }

    let extracted = enrichment(&item, EXTRACTOR);
    assert!(item.summary.preview_blob_id.is_some());
    assert_eq!(
        (
            item.summary.status,
            item.summary.resolved_kind.as_str(),
            item.summary.resolved_category.as_deref(),
            item.summary.resolved_title.as_deref(),
            item.summary.resolved_summary.as_deref(),
            item.summary.resolved_tags.as_slice(),
            item.summary.preview_blob_id.as_deref(),
            extracted.detected_kind.as_deref(),
        ),
        (
            ItemStatus::Ready,
            "paper",
            Some("glaciology"),
            Some("Orbital Ice Survey"),
            Some("Satellite measurements of glacier mass."),
            ["cryosphere".to_string(), "satellites".to_string()].as_slice(),
            extracted.data["preview_blob_id"].as_str(),
            Some("article"),
        )
    );

    let found: Page<ItemSummary> = app
        .get("/v1/items?q=thylacine%20cryosphere%20category:glaciology")
        .await
        .json();
    assert_eq!(found.items, [item.summary]);
}

#[tokio::test]
async fn rejected_formats_and_invalid_output_recover_and_reprocess_is_targeted() {
    let upstream = Upstream::start().await;
    let app = upstream.app(&json!({})).build().await;

    upstream.reply_with([
        (
            StatusCode::BAD_REQUEST,
            r#"{"error":"json_schema is not supported"}"#.to_string(),
        ),
        completion(&format!("```json\n{}\n```", classification())),
    ]);
    let downgraded = capture(&app, json!({ "raw_text": "legacy backend" })).await;
    let calls = upstream.take_calls();
    assert_eq!(
        calls.iter().map(Call::format).collect::<Vec<_>>(),
        ["json_schema", "json_object"]
    );
    assert!(calls.iter().all(|call| call.authorization.is_none()));
    assert!(
        calls[1]
            .message("system")
            .contains(r#""additionalProperties":false"#)
    );
    assert_eq!(
        (
            downgraded.summary.status,
            downgraded.summary.resolved_kind.as_str()
        ),
        (ItemStatus::Ready, "paper")
    );

    let mut incomplete = classification();
    incomplete.as_object_mut().unwrap().remove("confidence");
    upstream.reply_with([
        completion(&incomplete.to_string()),
        completion(&classification().to_string()),
    ]);
    let recovered = capture(&app, json!({ "raw_text": "flaky model" })).await;
    assert_eq!(upstream.take_calls().len(), 2);
    assert_eq!(
        (
            recovered.summary.status,
            recovered.summary.resolved_kind.as_str(),
            enrichment(&recovered, CLASSIFIER).error.as_deref(),
        ),
        (ItemStatus::Ready, "paper", None)
    );

    let mut revised = classification();
    revised["detected_kind"] = json!("reference");
    upstream.reply_with([completion(&revised.to_string())]);
    let id = &recovered.summary.id;
    let response = app
        .post(
            &format!("/v1/items/{id}/reprocess"),
            json!({ "plugin_id": CLASSIFIER }),
        )
        .await;
    assert_eq!(response.status, StatusCode::ACCEPTED);
    assert_eq!(app.run_jobs().await, 1);
    let reprocessed = detail(&app, id).await;
    assert_eq!(upstream.take_calls().len(), 1);
    assert_eq!(reprocessed.summary.resolved_kind, "reference");
    assert_eq!(
        enrichment(&reprocessed, EXTRACTOR),
        enrichment(&recovered, EXTRACTOR)
    );
}

#[tokio::test]
async fn config_overrides_shape_the_request_and_model_output_is_sanitized() {
    let upstream = Upstream::start().await;
    let app = upstream
        .app(&json!({
            "model": "tiny-model",
            "taxonomy": ["recipe", "poem"],
            "max_prompt_chars": 60,
        }))
        .build()
        .await;
    let tags: Vec<String> = [" Tea ", "tea", " "]
        .into_iter()
        .map(str::to_string)
        .chain((0..10).map(|index| format!("tag-{index}")))
        .collect();
    let messy = json!({
        "detected_kind": " Poem\n",
        "category": "",
        "title": "  ",
        "summary": " Verses ",
        "auto_tags": tags,
        "confidence": 7,
    });
    upstream.reply_with([completion(&messy.to_string())]);

    let item = capture(&app, json!({ "raw_text": "é".repeat(200) })).await;

    let calls = upstream.take_calls();
    assert_eq!(calls[0].body["model"], "tiny-model");
    assert_eq!(calls[0].body["temperature"], json!(0.0));
    assert!(calls[0].message("system").contains("recipe, poem"));
    assert_eq!(calls[0].message("user").chars().count(), 60);
    assert!(calls[0].message("user").ends_with('é'));

    let record = enrichment(&item, CLASSIFIER);
    assert_eq!(
        (
            record.detected_kind.as_deref(),
            record.category.as_deref(),
            record.title.as_deref(),
            record.summary.as_deref(),
            record.confidence,
        ),
        (Some("poem"), None, None, Some("Verses"), Some(1.0))
    );
    assert_eq!(
        record.auto_tags,
        [
            "tea", "tag-0", "tag-1", "tag-2", "tag-3", "tag-4", "tag-5", "tag-6"
        ]
    );
    assert_eq!(
        item.summary.resolved_title,
        enrichment(&item, EXTRACTOR).title
    );
}

#[tokio::test]
async fn screenshot_is_read_by_the_model_and_its_text_becomes_searchable() {
    let upstream = Upstream::start().await;
    let app = upstream
        .app(&json!({ "api_key": "sk-vision" }))
        .build()
        .await;
    let mut reading = classification();
    reading["detected_kind"] = json!("screenshot");
    reading["extracted_text"] = json!(" Deploy failed: quokka pipeline \n");
    upstream.reply_with([completion(&reading.to_string())]);

    let item = upload(&app, "Screenshot 1.png").await;

    let calls = upstream.take_calls();
    let content = calls[0].content("user");
    assert_eq!(calls[0].authorization.as_deref(), Some("Bearer sk-vision"));
    assert!(
        content[0]["text"]
            .as_str()
            .unwrap()
            .contains("Screenshot 1.png")
    );
    assert_eq!(content[1]["type"], "image_url");
    let url = content[1]["image_url"]["url"].as_str().unwrap();
    let encoded = url.strip_prefix("data:image/jpeg;base64,").unwrap();
    let decoded = STANDARD.decode(encoded).unwrap();
    assert!(decoded.starts_with(&[0xFF, 0xD8, 0xFF]));
    assert_eq!(
        (
            item.summary.resolved_kind.as_str(),
            item.summary.resolved_title.as_deref(),
            enrichment(&item, CLASSIFIER).extracted_text.as_deref(),
        ),
        (
            "screenshot",
            Some("Orbital Ice Survey"),
            Some("Deploy failed: quokka pipeline"),
        )
    );
    let found: Page<ItemSummary> = app.get("/v1/items?q=quokka%20pipeline").await.json();
    assert_eq!(found.items, [item.summary]);

    let unsupported = || {
        let body = r#"{"error":{"message":"model does not support images"}}"#;
        (StatusCode::BAD_REQUEST, body.to_string())
    };
    upstream.reply_with([
        unsupported(),
        unsupported(),
        completion(&classification().to_string()),
    ]);
    let text_only = upload(&app, "Screenshot 2.png").await;
    let calls = upstream.take_calls();
    assert!(calls[2].message("user").contains("Screenshot 2.png"));
    assert_eq!(
        (
            text_only.summary.status,
            text_only.summary.resolved_kind.as_str()
        ),
        (ItemStatus::Ready, "paper")
    );
}
