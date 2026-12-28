use axum::http::StatusCode;
use mimir_protocol::PluginActionResponse;
use serde_json::{Value, json};

use crate::common::TestApp;
use crate::gardener::{API_KEY, COMPLETIONS, Model, OPENAI, failure};

const COMPLETE: &str = "/v1/plugins/llm-openai/actions/complete";

async fn provider(model: &Model) -> TestApp {
    let config = json!({
        "base_url": format!("{}/", model.base_url()),
        "model": "thinker",
        "api_key_env": "LLM_KEY",
    });
    TestApp::builder()
        .builtin(OPENAI)
        .plugin_config(OPENAI, config.as_object().unwrap().clone())
        .env("LLM_KEY", API_KEY)
        .build()
        .await
}

#[tokio::test]
async fn complete_sends_only_the_given_options_and_returns_the_text() {
    let model = Model::start().await;
    let app = provider(&model).await;
    let user = json!({ "role": "user", "content": "Say hi" });

    for (input, request, answered_by) in [
        (
            json!({ "prompt": "Say hi" }),
            json!({ "model": "thinker", "messages": [user] }),
            "thinker",
        ),
        (
            json!({
                "prompt": "Say hi",
                "system": "Be brief",
                "model": "thinker-max",
                "temperature": 0,
                "json": true,
            }),
            json!({
                "model": "thinker-max",
                "messages": [{ "role": "system", "content": "Be brief" }, user],
                "temperature": 0,
                "response_format": { "type": "json_object" },
            }),
            "thinker-max",
        ),
    ] {
        model.complete_with("hi");
        let response = app.post(COMPLETE, json!({ "input": input })).await;
        assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
        assert_eq!(
            response.json::<PluginActionResponse>().result,
            json!({ "text": "hi", "model": answered_by })
        );
        let call = model.take_calls().pop().unwrap();
        assert_eq!(
            (call.path.as_str(), call.authorization.as_deref()),
            (COMPLETIONS, Some("Bearer sk-garden"))
        );
        assert_eq!(call.body, request);
    }
}

#[tokio::test]
async fn complete_rejects_bad_requests_and_hides_the_key_in_failures() {
    let model = Model::start().await;
    let app = provider(&model).await;
    for input in [
        Value::Null,
        json!({ "prompt": " " }),
        json!({ "prompt": 7 }),
    ] {
        let message = failure(&app, COMPLETE, input).await;
        assert!(message.contains("non-empty prompt"), "{message}");
    }
    let unknown = failure(&app, "/v1/plugins/llm-openai/actions/embed", Value::Null).await;
    assert!(
        unknown.contains("unknown llm action \"embed\""),
        "{unknown}"
    );
    assert!(model.take_calls().is_empty());

    for (status, body, expected) in [
        (
            StatusCode::UNAUTHORIZED,
            json!({ "error": { "message": format!("bad key {API_KEY}") } }).to_string(),
            "the model returned HTTP 401: bad key [redacted]",
        ),
        (
            StatusCode::FOUND,
            String::new(),
            "the model returned HTTP 302",
        ),
        (
            StatusCode::OK,
            "{}".to_string(),
            "the model returned no message content",
        ),
    ] {
        model.reply_with(status, body);
        let message = failure(&app, COMPLETE, json!({ "prompt": "Say hi" })).await;
        assert!(message.contains(expected), "{message}");
        assert!(!message.contains(API_KEY), "{message}");
    }
}
