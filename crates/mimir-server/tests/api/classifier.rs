use std::collections::{HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, StatusCode, Uri, header};
use axum::response::Html;
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mimir_protocol::{
    CollectionSummary, EnrichmentRecord, ItemDetail, ItemStatus, ItemSummary, Page,
};
use mimir_server::WorkerSettings;
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;

use crate::common::{Part, TestApp, TestAppBuilder, detail, id_of, sample_png};

const CLASSIFIER: &str = "classifier-system1";
const EXTRACTOR: &str = "extractor-web";
const IMPROBABLE: f64 = 0.01;
const GENERIC_TAG_DESCRIPTION: &str =
    "The core topic or purpose of the saved content itself is about";

enum Reply {
    Decide(Value),
    DecideByName(Value),
    Raw(StatusCode, &'static str),
}

struct Call {
    path: String,
    headers: HeaderMap,
    body: Value,
}

impl Call {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|value| value.to_str().unwrap())
    }

    fn question_ids(&self) -> Vec<&str> {
        self.body["questions"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect()
    }

    fn options(&self, question: &str) -> Vec<&str> {
        self.body["questions"][question]["criteria"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect()
    }

    fn assert_web_kinds(&self) {
        let kinds = self.options("detected_kind");
        for excluded in ["screenshot", "image", "file", "note"] {
            assert!(!kinds.contains(&excluded), "{kinds:?}");
        }
        for included in ["article", "bookmark", "reference"] {
            assert!(kinds.contains(&included), "{kinds:?}");
        }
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
            .route("/v1/systemone", post(answer))
            .route("/v1/decisions", post(answer))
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
            .local_network(EXTRACTOR)
    }
}

async fn answer(
    State(script): State<Script>,
    uri: Uri,
    headers: HeaderMap,
    body: String,
) -> (StatusCode, [(HeaderName, &'static str); 1], String) {
    let body: Value = serde_json::from_str(&body).unwrap();
    let reply = script.replies.lock().unwrap().pop_front().unwrap();
    let (status, message) = match reply {
        Reply::Raw(status, message) => (status, message.to_string()),
        Reply::Decide(decided) => {
            let answers: Map<String, Value> = complete_answers(&body, &decided).collect();
            (StatusCode::OK, json!({ "answers": answers }).to_string())
        }
        Reply::DecideByName(decided) => {
            let answers: Value = complete_answers(&body, &decided)
                .map(|(id, mut answer)| {
                    answer["name"] = json!(id);
                    answer
                })
                .collect();
            (StatusCode::OK, json!({ "answers": answers }).to_string())
        }
    };
    script.calls.lock().unwrap().push(Call {
        path: uri.path().to_string(),
        headers,
        body,
    });
    (status, [(header::LOCATION, "/v1/systemone")], message)
}

fn complete_answers<'a>(
    body: &'a Value,
    decided: &'a Value,
) -> impl Iterator<Item = (String, Value)> + 'a {
    body["questions"].as_object().unwrap().keys().map(|id| {
        let improbable = json!({ "noul": IMPROBABLE });
        (id.clone(), decided.get(id).cloned().unwrap_or(improbable))
    })
}

fn decision(kind: &str) -> Value {
    json!({ "detected_kind": { "choice": kind, "confidence": 0.875 } })
}

async fn create_collection(app: &TestApp, body: Value) -> String {
    let response = app.post("/v1/collections", body).await;
    assert_eq!(response.status, StatusCode::CREATED);
    response.json::<CollectionSummary>().id
}

fn decision_with<const N: usize>(kind: &str, probabilities: [(String, f64); N]) -> Value {
    let mut decided = decision(kind);
    for (id, probability) in probabilities {
        decided[id] = json!({ "noul": probability });
    }
    decided
}

fn only_call(upstream: &Upstream) -> Call {
    let mut calls = upstream.take_calls();
    assert_eq!(calls.len(), 1);
    calls.remove(0)
}

async fn collection_items(app: &TestApp, id: &str) -> Vec<String> {
    let page: Page<ItemSummary> = app.get(&format!("/v1/items?collection={id}")).await.json();
    page.items.into_iter().map(|item| item.id).collect()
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

fn assert_jpeg_asset(call: &Call) {
    assert_eq!(call.body["state"]["images"], json!(["image-1"]));
    let asset = &call.body["assets"]["image-1"];
    assert_eq!(asset["format"], "jpg");
    let bytes = STANDARD
        .decode(asset["data_base64"].as_str().unwrap())
        .unwrap();
    assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
}

fn enrichment<'a>(item: &'a ItemDetail, plugin_id: &str) -> &'a EnrichmentRecord {
    item.enrichments
        .iter()
        .find(|record| record.plugin_id == plugin_id)
        .unwrap()
}

#[tokio::test]
async fn extracted_article_is_decided_in_one_call_and_filed_into_matching_collections() {
    let upstream = Upstream::start().await;
    let app = upstream
        .app(&json!({ "api_key_env": "TEST_AI_KEY" }))
        .env("TEST_AI_KEY", "sk-test")
        .build()
        .await;
    let ice = create_collection(&app, json!({ "name": "Ice", "kind": "manual" })).await;
    let recipes = create_collection(&app, json!({ "name": "Recipes", "kind": "manual" })).await;
    let smart = create_collection(
        &app,
        json!({ "name": "Papers", "kind": "smart", "query": "kind:snippet" }),
    )
    .await;
    let probabilities = [
        ("tag:docs".to_string(), 0.8),
        ("tag:ai".to_string(), 0.85),
        ("tag:reading".to_string(), 0.95),
        ("tag:cli".to_string(), 0.79),
        (format!("collection:{ice}"), 0.75),
        (format!("collection:{recipes}"), 0.74),
    ];
    upstream.reply_with([Reply::Decide(decision_with("reference", probabilities))]);

    let item = capture(&app, json!({ "source_url": upstream.url("/glacier") })).await;

    let call = only_call(&upstream);
    assert_eq!(
        (
            call.path.as_str(),
            call.header("authorization"),
            call.header("typesafe-danger-zone-images"),
            &call.body["model"],
        ),
        (
            "/v1/systemone",
            Some("Bearer sk-test"),
            Some("true"),
            &json!("jev-latest")
        )
    );
    assert_jpeg_asset(&call);
    let state = call.body["state"]["text"].as_str().unwrap();
    for signal in ["Glacier Field Notes", "thylacine survey", "article"] {
        assert!(state.contains(signal), "missing {signal}");
    }
    let questions = call.question_ids();
    assert_eq!(questions.len(), 23);
    assert!(!questions.contains(&"category"));
    assert!(!questions.contains(&format!("collection:{smart}").as_str()));
    call.assert_web_kinds();
    let question = &call.body["questions"][format!("collection:{ice}")];
    assert!(question["instructions"].to_string().contains("Ice"));

    let record = enrichment(&item, CLASSIFIER);
    assert_eq!(
        (&record.title, &record.summary, &record.extracted_text),
        (&None, &None, &None)
    );
    assert_eq!(record.confidence, Some(0.875));
    assert_eq!(
        (
            &record.data["model"],
            &record.data["protocol"],
            &record.data["scores"]["detected_kind"],
            &record.data["scores"]["tag:cli"],
            record.data["scores"].as_object().unwrap().len(),
        ),
        (
            &json!("jev-latest"),
            &json!("systemone"),
            &json!(0.875),
            &json!(0.79),
            23,
        )
    );
    assert_eq!(
        (
            item.summary.status,
            item.summary.resolved_kind.as_str(),
            item.summary.resolved_category.as_deref(),
            item.summary.resolved_title.as_deref(),
            item.summary.resolved_tags.as_slice(),
        ),
        (
            ItemStatus::Ready,
            "reference",
            None,
            Some("Glacier Field Notes"),
            ["reading", "ai", "docs"].map(String::from).as_slice(),
        )
    );
    let filed = [
        collection_items(&app, &ice).await,
        collection_items(&app, &recipes).await,
    ];
    assert_eq!(filed, [vec![item.summary.id.clone()], vec![]]);

    let found: Page<ItemSummary> = app
        .get("/v1/items?q=thylacine%20tag:reading%20kind:reference")
        .await
        .json();
    assert_eq!(found.items, [item.summary]);
}

#[tokio::test]
async fn default_tags_are_described_by_subject_rather_than_by_container() {
    let upstream = Upstream::start().await;
    let app = upstream.app(&json!({})).build().await;
    upstream.reply_with([Reply::Decide(decision("note"))]);
    capture(&app, json!({ "raw_text": "a note" })).await;
    let call = only_call(&upstream);

    for (tag, subject, container) in [
        ("ui", "user interfaces", "merely a screenshot of an app"),
        ("web", "web development", "merely came from a website"),
    ] {
        let criteria = &call.body["questions"][format!("tag:{tag}")]["criteria"];
        let described =
            |key: &str, text: &str| criteria[key].as_str().is_some_and(|it| it.contains(text));
        assert!(described("true_description", subject), "{criteria}");
        assert!(described("false_description", container), "{criteria}");
    }
    let described_tags: HashSet<&str> = call
        .question_ids()
        .into_iter()
        .filter(|id| id.starts_with("tag:"))
        .filter_map(|id| call.body["questions"][id]["criteria"]["true_description"].as_str())
        .filter(|description| !description.starts_with(GENERIC_TAG_DESCRIPTION))
        .collect();
    assert_eq!(described_tags.len(), 20);
}

#[tokio::test]
async fn configured_tag_descriptions_override_the_defaults_field_by_field() {
    let upstream = Upstream::start().await;
    let app = upstream
        .app(&json!({
            "tags": ["rust", "ai", "tea", "coffee", "web"],
            "tag_descriptions": {
                "rust": { "true_description": "Ferris", "false_description": "Iron oxide" },
                "ai": { "true_description": "Neural networks", "false_description": "  " },
                "tea": { "true_description": "Brewed leaves", "false_description": 7 },
                "web": "not a table",
            },
        }))
        .build()
        .await;
    upstream.reply_with([Reply::Decide(decision("note"))]);
    capture(&app, json!({ "raw_text": "a note" })).await;
    let call = only_call(&upstream);

    for (tag, when_true, when_false) in [
        ("rust", "Ferris", "Iron oxide"),
        ("ai", "Neural networks", "merely mentions AI in passing"),
        ("tea", "Brewed leaves", "\"tea\" is unrelated"),
        ("coffee", GENERIC_TAG_DESCRIPTION, "\"coffee\" is unrelated"),
        ("web", "web development", "merely came from a website"),
    ] {
        let criteria = &call.body["questions"][format!("tag:{tag}")]["criteria"];
        let described =
            |key: &str, text: &str| criteria[key].as_str().is_some_and(|it| it.contains(text));
        assert!(described("true_description", when_true), "{criteria}");
        assert!(described("false_description", when_false), "{criteria}");
    }
}

#[tokio::test]
async fn failed_decisions_are_retried_and_reprocess_is_targeted() {
    let upstream = Upstream::start().await;
    let app = upstream.app(&json!({})).build().await;
    let list = create_collection(&app, json!({ "name": "Later", "kind": "manual" })).await;

    let invented = decision_with("poem", [("tag:todo".into(), 0.9)]);
    let mut valid = decision_with("note", [(format!("collection:{list}"), 0.9)]);
    upstream.reply_with([
        Reply::Decide(invented),
        Reply::Raw(StatusCode::BAD_REQUEST, r#"{"error":"try again"}"#),
        Reply::Decide(valid.clone()),
    ]);
    let recovered = capture(&app, json!({ "raw_text": "flaky model" })).await;
    let calls = upstream.take_calls();
    assert_eq!(calls.len(), 3);
    assert!(
        calls
            .iter()
            .all(|call| call.header("authorization").is_none())
    );
    assert_eq!(
        (
            recovered.summary.status,
            recovered.summary.resolved_kind.as_str(),
            enrichment(&recovered, CLASSIFIER).error.as_deref(),
            recovered.summary.resolved_tags.len(),
        ),
        (ItemStatus::Ready, "note", None, 0)
    );

    valid["detected_kind"]["choice"] = json!("snippet");
    upstream.reply_with([Reply::Decide(valid)]);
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
    assert_eq!(reprocessed.summary.resolved_kind, "snippet");
    assert_eq!(
        enrichment(&reprocessed, EXTRACTOR),
        enrichment(&recovered, EXTRACTOR)
    );
    assert_eq!(collection_items(&app, &list).await, [id.as_str()]);
}

#[tokio::test]
async fn config_overrides_shape_the_questions_and_the_accepted_tags() {
    let upstream = Upstream::start().await;
    let tags: Vec<String> = [" Tea ", "tea", " "]
        .into_iter()
        .map(str::to_string)
        .chain((0..10).map(|index| format!("tag-{index}")))
        .collect();
    let app = upstream
        .app(&json!({
            "protocol": "gemini",
            "model": "gemini-decision-2",
            "api_key": "g-key",
            "taxonomy": ["Recipe", "poem"],
            "tags": tags,
            "tag_threshold": 0.3,
            "max_prompt_chars": 60,
        }))
        .build()
        .await;
    let mut decided = json!({
        "detected_kind": { "selected": "poem", "probabilities": { "poem": 0.75, "recipe": 0.25 } },
        "tag:tea": { "probability": 0.5 },
    });
    for index in 0..10 {
        decided[format!("tag:tag-{index}")] =
            json!({ "probability": 0.5 + f64::from(index % 5) / 10.0 });
    }
    upstream.reply_with([Reply::Decide(decided)]);

    let item = capture(&app, json!({ "raw_text": "é".repeat(200) })).await;

    let call = only_call(&upstream);
    assert_eq!(
        (
            call.path.as_str(),
            call.header("x-goog-api-key"),
            call.header("authorization"),
            &call.body["model"],
        ),
        (
            "/v1/decisions",
            Some("g-key"),
            None,
            &json!("gemini-decision-2")
        )
    );
    let input = call.body["input"].as_str().unwrap();
    assert_eq!(input.chars().count(), 60);
    assert!(input.ends_with('é'));
    assert_eq!(call.question_ids().len(), 12);
    assert_eq!(call.options("detected_kind"), ["poem", "recipe"]);
    let custom = &call.body["questions"]["tag:tea"]["criteria"]["true_description"];
    assert_eq!(custom, &format!("{GENERIC_TAG_DESCRIPTION} \"tea\""));

    let record = enrichment(&item, CLASSIFIER);
    assert_eq!(
        (
            record.detected_kind.as_deref(),
            record.category.as_deref(),
            record.confidence,
        ),
        (Some("poem"), None, Some(0.75))
    );
    assert_eq!(
        record.auto_tags,
        [
            "tag-4", "tag-9", "tag-3", "tag-8", "tag-2", "tag-7", "tag-1", "tag-6"
        ]
    );
}

#[tokio::test]
async fn screenshot_is_attached_and_rejected_images_fall_back_to_text() {
    let upstream = Upstream::start().await;
    let app = upstream
        .app(&json!({ "api_key": "sk-vision" }))
        .build()
        .await;
    upstream.reply_with([Reply::Decide(decision("screenshot"))]);

    let item = upload(&app, "Screenshot 1.png").await;

    let calls = upstream.take_calls();
    let call = &calls[0];
    assert_eq!(call.header("authorization"), Some("Bearer sk-vision"));
    assert_eq!(call.header("typesafe-danger-zone-images"), Some("true"));
    assert_jpeg_asset(call);
    let text = call.body["state"]["text"].as_str().unwrap();
    assert!(text.contains("Screenshot 1.png"));
    assert_eq!(item.summary.resolved_kind, "screenshot");

    for status in [
        StatusCode::BAD_REQUEST,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        StatusCode::UNPROCESSABLE_ENTITY,
    ] {
        upstream.reply_with([
            Reply::Raw(status, r#"{"error":{"message":"no image input"}}"#),
            Reply::Decide(decision("image")),
        ]);
        let text_only = upload(&app, &format!("Screenshot {status}.png")).await;
        let calls = upstream.take_calls();
        assert_eq!(calls.len(), 2, "{status}");
        assert!(calls[0].body.get("assets").is_some(), "{status}");
        assert!(calls[1].body.get("assets").is_none(), "{status}");
        assert!(calls[1].body["state"].is_string(), "{status}");
        assert_eq!(
            (
                text_only.summary.status,
                text_only.summary.resolved_kind.as_str()
            ),
            (ItemStatus::Ready, "image"),
            "{status}"
        );
        let fallback = enrichment(&text_only, CLASSIFIER).data["image_fallback"]
            .as_str()
            .unwrap();
        assert!(fallback.contains("no image input"), "{fallback}");
    }

    upstream.reply_with([
        Reply::Raw(StatusCode::SERVICE_UNAVAILABLE, "model returned HTTP 400"),
        Reply::Decide(decision("image")),
    ]);
    upload(&app, "Screenshot 9.png").await;
    let calls = upstream.take_calls();
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|call| call.body.get("assets").is_some()));
}

#[tokio::test]
async fn gemini_and_openai_receive_the_image_in_their_own_input_format() {
    let upstream = Upstream::start().await;
    let named = json!({
        "detected_kind": { "selected": "screenshot", "probabilities": { "screenshot": 0.875 } },
        "category": { "selected": "design", "probability": 0.5, "confidence": null },
        "tag:ui": { "type": "predicate", "probability": 0.9 },
    });
    let by_id = json!({
        "detected_kind": { "choice": "screenshot", "confidence": 0.875 },
        "category": { "choice": "design" },
        "tag:ui": { "noul": 0.9 },
    });
    let cases = [
        (
            "gemini",
            "/v1/",
            "x-goog-api-key",
            "sk-vision",
            Reply::Decide(by_id.clone()),
        ),
        (
            "openai",
            "/v1/decisions",
            "authorization",
            "Bearer sk-vision",
            Reply::DecideByName(named),
        ),
        (
            "openai",
            "/v1",
            "authorization",
            "Bearer sk-vision",
            Reply::Decide(by_id),
        ),
    ];
    for (protocol, base_path, key_header, credential, reply) in cases {
        let app = upstream
            .app(&json!({
                "protocol": protocol,
                "base_url": upstream.url(base_path),
                "api_key": "sk-vision",
                "api_key_env": "UNUSED_KEY",
                "categories": ["Design", "engineering"],
            }))
            .build()
            .await;
        upstream.reply_with([reply]);

        let item = upload(&app, "Screenshot 1.png").await;

        let call = only_call(&upstream);
        assert_eq!(call.path, "/v1/decisions");
        assert_eq!(call.header("content-type"), Some("application/json"));
        assert_eq!(call.header(key_header), Some(credential));
        assert_eq!(
            call.header("authorization").is_some(),
            protocol == "openai",
            "{protocol}"
        );
        assert_eq!(call.header("typesafe-danger-zone-images"), None);
        assert_eq!(call.options("category"), ["design", "engineering"]);

        let input = &call.body["input"];
        let (text, image) = if protocol == "gemini" {
            assert_eq!(
                (&input[0]["type"], &input[1]["type"], &input[1]["mime_type"]),
                (&json!("text"), &json!("image"), &json!("image/jpeg"))
            );
            (&input[0]["text"], input[1]["data"].as_str().unwrap())
        } else {
            let content = &input[0]["content"];
            assert_eq!(
                (&input[0]["role"], &content[0]["type"], &content[1]["type"]),
                (&json!("user"), &json!("input_text"), &json!("input_image"))
            );
            let url = content[1]["image_url"]["url"].as_str().unwrap();
            let image = url.strip_prefix("data:image/jpeg;base64,").unwrap();
            (&content[0]["text"], image)
        };
        assert!(text.as_str().unwrap().contains("Screenshot 1.png"));
        let jpeg = STANDARD.decode(image).unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));

        assert_eq!(
            (
                item.summary.resolved_kind.as_str(),
                item.summary.resolved_category.as_deref(),
                item.summary.resolved_tags.as_slice(),
                enrichment(&item, CLASSIFIER).confidence,
            ),
            (
                "screenshot",
                Some("design"),
                ["ui".to_string()].as_slice(),
                Some(0.875)
            ),
            "{protocol}"
        );
    }
}

async fn failed_classification(upstream: &Upstream, config: &Value) -> (String, usize) {
    let app = upstream
        .app(config)
        .env("TEST_AI_KEY", "sk-secret")
        .worker(WorkerSettings {
            poll_interval_ms: 50,
            base_backoff_ms: 0,
            max_attempts: 1,
            ..WorkerSettings::default()
        })
        .build()
        .await;
    let item = capture(&app, json!({ "raw_text": "a note" })).await;
    assert_eq!(item.summary.status, ItemStatus::Failed);
    let error = enrichment(&item, CLASSIFIER).error.clone().unwrap();
    (error, upstream.take_calls().len())
}

#[tokio::test]
async fn unusable_replies_are_reported_without_redirecting_or_leaking_the_key() {
    let upstream = Upstream::start().await;
    let replies = [
        (StatusCode::TEMPORARY_REDIRECT, "", "limit of 0 redirects"),
        (
            StatusCode::UNAUTHORIZED,
            r#"{"error":{"message":"bad key sk-secret"}}"#,
            "HTTP 401: bad key [redacted]",
        ),
        (
            StatusCode::FORBIDDEN,
            r#"{"error":"sk-secret is blocked"}"#,
            "HTTP 403: [redacted] is blocked",
        ),
        (
            StatusCode::BAD_GATEWAY,
            "proxy saw Bearer sk-secret",
            "HTTP 502: proxy saw Bearer [redacted]",
        ),
        (StatusCode::OK, "sk-secret", "a reply without answers"),
        (
            StatusCode::OK,
            r#"{"answers":"sk-secret"}"#,
            "a reply without answers",
        ),
        (
            StatusCode::OK,
            r#"{"answers":{}}"#,
            "did not answer question \"detected_kind\"",
        ),
        (
            StatusCode::OK,
            r#"{"answers":{"detected_kind":{"choice":"sk-secret"}}}"#,
            "\"[redacted]\" is not one of the options",
        ),
        (
            StatusCode::OK,
            r#"{"answers":{"detected_kind":{"confidence":0.9}}}"#,
            "it has no choice",
        ),
        (
            StatusCode::OK,
            r#"{"answers":{"detected_kind":{"choice":"note","confidence":7}}}"#,
            "confidence must be a number between 0 and 1, got 7",
        ),
        (
            StatusCode::OK,
            r#"{"answers":[{"name":"detected_kind","choice":"note","probabilities":{"file":-1}}]}"#,
            "file must be a number between 0 and 1, got -1",
        ),
    ];
    for (status, body, expected) in replies {
        for key in [
            json!({ "api_key": " sk-secret " }),
            json!({ "api_key_env": "TEST_AI_KEY" }),
        ] {
            let mut config = json!({ "tags": [] });
            config
                .as_object_mut()
                .unwrap()
                .extend(key.as_object().unwrap().clone());
            upstream.reply_with([Reply::Raw(status, body)]);
            let (error, calls) = failed_classification(&upstream, &config).await;
            assert!(
                error.contains(expected) && !error.contains("sk-secret"),
                "{error} vs {expected}"
            );
            assert_eq!(calls, 1, "{expected}");
        }
    }
}

#[tokio::test]
async fn bad_tag_answers_and_unusable_config_fail_with_a_clear_reason() {
    let upstream = Upstream::start().await;
    let only_tags = json!({ "taxonomy": [], "tags": ["rust"] });
    for (answer, expected) in [
        (
            r#"{"answers":{"tag:rust":{"choice":"yes"}}}"#,
            "it has no probability",
        ),
        (
            r#"{"answers":{"tag:rust":{"noul":1.2}}}"#,
            "noul must be a number between 0 and 1, got 1.2",
        ),
        (
            r#"{"answers":{"tag:rust":{"probability":"high"}}}"#,
            "probability must be a number between 0 and 1, got high",
        ),
    ] {
        upstream.reply_with([Reply::Raw(StatusCode::OK, answer)]);
        let (error, _) = failed_classification(&upstream, &only_tags).await;
        assert!(error.contains(expected), "{error} vs {expected}");
    }

    for (config, expected) in [
        (
            json!({ "protocol": "chat" }),
            "unknown decision protocol \"chat\"",
        ),
        (
            json!({ "api_key_env": "MISSING_KEY" }),
            "missing api key in environment variable MISSING_KEY",
        ),
    ] {
        let (error, calls) = failed_classification(&upstream, &config).await;
        assert!(error.contains(expected), "{error} vs {expected}");
        assert_eq!(calls, 0);
    }
}

#[tokio::test]
async fn url_cover_images_and_kind_descriptions_follow_the_config() {
    let upstream = Upstream::start().await;
    let app = upstream
        .app(&json!({
            "send_url_preview_image": false,
            "kind_descriptions": {
                " Bookmark ": "A saved product homepage",
                "article": "  ",
                "reference": 3,
            },
        }))
        .build()
        .await;
    upstream.reply_with([Reply::Decide(decision("bookmark"))]);

    let item = capture(&app, json!({ "source_url": upstream.url("/glacier") })).await;

    let call = only_call(&upstream);
    assert!(item.summary.preview_blob_id.is_some());
    assert_eq!(call.header("typesafe-danger-zone-images"), None);
    assert!(call.body.get("assets").is_none());
    assert!(call.body["state"].is_string());
    let criteria = &call.body["questions"]["detected_kind"]["criteria"];
    assert_eq!(criteria["bookmark"], "A saved product homepage");
    assert!(
        criteria["article"]
            .as_str()
            .unwrap()
            .starts_with("A long-form written piece")
    );
    assert!(
        criteria["reference"]
            .as_str()
            .unwrap()
            .starts_with("Documentation")
    );
}

const LEARNED_TAGS: [(&str, f64); 2] = [("web", 0.84), ("design", 0.70)];

fn learned_scores() -> Value {
    decision_with(
        "note",
        LEARNED_TAGS.map(|(tag, score)| (format!("tag:{tag}"), score)),
    )
}

async fn classified_tags(app: &TestApp, upstream: &Upstream, text: &str) -> (String, Vec<String>) {
    upstream.reply_with([Reply::Decide(learned_scores())]);
    let item = capture(app, json!({ "raw_text": text })).await;
    upstream.take_calls();
    let tags = enrichment(&item, CLASSIFIER).auto_tags.clone();
    (item.summary.id, tags)
}

async fn classifier_action(app: &TestApp, action: &str, input: Value) -> Value {
    let response = app
        .post(
            &format!("/v1/plugins/{CLASSIFIER}/actions/{action}"),
            json!({ "input": input }),
        )
        .await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.value());
    response.value()["result"].clone()
}

async fn feedback_once(app: &TestApp, recorded: usize) -> Value {
    for _ in 0..100 {
        let status = classifier_action(app, "feedback_status", Value::Null).await;
        if status["recent"]
            .as_array()
            .is_some_and(|recent| recent.len() >= recorded)
        {
            return status;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("classifier never recorded {recorded} feedback events");
}

async fn configure_classifier(app: &TestApp, config: Value) {
    let response = app
        .patch(
            &format!("/v1/plugins/{CLASSIFIER}"),
            json!({ "config": config }),
        )
        .await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.value());
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap()
}

fn is_empty(value: &Value) -> bool {
    value.as_object().is_some_and(Map::is_empty) || value.as_array().is_some_and(Vec::is_empty)
}

async fn learn_from_a_first_correction(app: &TestApp, upstream: &Upstream) {
    let (first, tags) = classified_tags(app, upstream, "first visit").await;
    assert_eq!(tags, ["web"]);

    let patched = app
        .patch(
            &format!("/v1/items/{first}"),
            json!({ "removed_tags": ["web"], "user_tags": ["design"] }),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK);
    let status = feedback_once(app, 2).await;
    let learned = &status["learned_thresholds"];
    assert!(number(&learned["web"]) > 0.84, "{status}");
    assert!(number(&learned["design"]) < 0.70, "{status}");
    assert_eq!(
        (
            number(&status["stats"]["web"]["fp"]),
            number(&status["stats"]["design"]["fn"]),
            &status["learn_from_feedback"],
            number(&status["default_threshold"]),
        ),
        (1.0, 1.0, &json!(true), 0.8)
    );
    assert_eq!(
        status["recent"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| (
                entry["tag"].as_str().unwrap(),
                entry["outcome"].as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        [("web", "fp"), ("design", "fn")]
    );
}

#[tokio::test]
async fn user_corrections_tune_the_tag_thresholds_until_reset() {
    let upstream = Upstream::start().await;
    let app = upstream
        .app(&json!({ "taxonomy": ["note"], "tags": ["web", "design"] }))
        .build()
        .await;

    learn_from_a_first_correction(&app, &upstream).await;

    let (second, tags) = classified_tags(&app, &upstream, "second visit").await;
    assert_eq!(tags, ["design"]);
    app.patch(
        &format!("/v1/items/{second}"),
        json!({ "user_note": "only a note" }),
    )
    .await;
    app.patch(
        &format!("/v1/items/{second}"),
        json!({ "user_tags": ["design"] }),
    )
    .await;
    let status = feedback_once(&app, 3).await;
    assert_eq!(
        (
            number(&status["stats"]["design"]["tp"]),
            status["recent"].as_array().unwrap().len(),
        ),
        (1.0, 3)
    );

    manual_pins_and_the_learning_switch_override_what_was_learned(&app, &upstream).await;

    let reset = classifier_action(&app, "reset_feedback", json!({ "tag": "Web" })).await;
    assert_eq!(reset, json!({ "reset": "web" }));
    let status = classifier_action(&app, "feedback_status", Value::Null).await;
    assert!(
        status["learned_thresholds"].get("web").is_none(),
        "{status}"
    );
    assert!(
        status["learned_thresholds"].get("design").is_some(),
        "{status}"
    );
    assert!(
        status["recent"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["tag"] == "design")
    );

    let reset = classifier_action(&app, "reset_feedback", Value::Null).await;
    assert_eq!(reset, json!({ "reset": "all" }));
    let status = classifier_action(&app, "feedback_status", Value::Null).await;
    assert!(is_empty(&status["learned_thresholds"]), "{status}");
    assert!(is_empty(&status["stats"]), "{status}");
    let (_, tags) = classified_tags(&app, &upstream, "fresh start").await;
    assert_eq!(tags, ["web"]);

    let unknown = app
        .post(
            &format!("/v1/plugins/{CLASSIFIER}/actions/retrain"),
            json!({}),
        )
        .await;
    assert!(
        unknown.value().to_string().contains("unknown action"),
        "{:?}",
        unknown.value()
    );
}

async fn manual_pins_and_the_learning_switch_override_what_was_learned(
    app: &TestApp,
    upstream: &Upstream,
) {
    configure_classifier(app, json!({ "tag_thresholds": { "Web": 0.5 } })).await;
    let (_, tags) = classified_tags(app, upstream, "pinned web").await;
    assert_eq!(tags, ["web", "design"]);

    configure_classifier(
        app,
        json!({ "tag_thresholds": null, "learn_from_feedback": false }),
    )
    .await;
    let (ignored, tags) = classified_tags(app, upstream, "learning off").await;
    assert_eq!(tags, ["web"]);
    app.patch(
        &format!("/v1/items/{ignored}"),
        json!({ "removed_tags": ["web"] }),
    )
    .await;
    configure_classifier(app, json!({ "learn_from_feedback": null })).await;
    let status = classifier_action(app, "feedback_status", Value::Null).await;
    assert_eq!(number(&status["stats"]["web"]["fp"]), 1.0);
}
