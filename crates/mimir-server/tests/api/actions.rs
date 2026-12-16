use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use mimir_protocol::{ErrorResponse, PluginActionResponse};
use serde_json::{Value, json};

use crate::common::{TestApp, TestPlugin, filing_plugin, id_of, multi_user_auth};

const ACTIONS: &str = "/v1/plugins/test-librarian/actions";

fn librarian_plugin() -> TestPlugin {
    TestPlugin {
        id: "test-librarian",
        manifest: json!({
            "id": "test-librarian",
            "name": "Test Librarian",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["plugin.action"],
            "permissions": ["items.read"]
        }),
        source: r#"
local actions = {}

function actions.list(ctx)
    local texts = {}
    local pages = 0
    local cursor = nil
    repeat
        local page = mimir.items.search({ q = ctx.input.q, limit = 1, cursor = cursor })
        for _, item in page.items do
            table.insert(texts, item.raw_text)
        end
        pages += 1
        cursor = page.next_cursor
    until cursor == nil
    table.sort(texts)
    local names = {}
    for _, collection in ctx.collections do
        table.insert(names, collection.name)
    end
    return { texts = texts, pages = pages, collections = table.concat(names, ",") }
end

function actions.read(ctx)
    local item = mimir.items.get(ctx.input.id)
    return item and item.raw_text
end

function actions.count(ctx)
    return { count = #mimir.items.search().items, has_input = ctx.input ~= nil }
end

return {
    ["plugin.action"] = function(ctx)
        local action = actions[ctx.action] or error(`unknown action {ctx.action}`)
        return action(ctx)
    end,
}
"#,
    }
}

async fn librarian_app() -> TestApp {
    TestApp::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .plugin(librarian_plugin())
        .plugin(filing_plugin())
        .build()
        .await
}

async fn run(app: &TestApp, action: &str, input: Value) -> Value {
    let response = app
        .post(&format!("{ACTIONS}/{action}"), json!({ "input": input }))
        .await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let reply: PluginActionResponse = response.json();
    assert_eq!(
        (reply.plugin_id.as_str(), reply.action.as_str()),
        ("test-librarian", action)
    );
    reply.result
}

#[tokio::test]
async fn plugin_action_searches_only_the_items_of_the_calling_actor() {
    let app = librarian_app().await;
    let alice = app.as_user("alice");
    let bob = app.as_user("bob");
    let first = alice.create_text("alice one", &["shared"]).await;
    alice.create_text("alice two", &["shared"]).await;
    alice.create_text("alice untagged", &[]).await;
    bob.create_text("bob one", &["shared"]).await;
    let collection = alice
        .post(
            "/v1/collections",
            json!({ "name": "Shelf", "kind": "manual" }),
        )
        .await;
    assert_eq!(collection.status, StatusCode::CREATED);

    let query = json!({ "q": "tag:shared" });
    assert_eq!(
        run(&alice, "list", query.clone()).await,
        json!({ "texts": ["alice one", "alice two"], "pages": 2, "collections": "Shelf" })
    );
    assert_eq!(
        run(&bob, "list", query).await,
        json!({ "texts": ["bob one"], "pages": 1, "collections": "" })
    );

    let target = json!({ "id": id_of(&first) });
    assert_eq!(
        run(&alice, "read", target.clone()).await,
        json!("alice one")
    );
    assert_eq!(run(&bob, "read", target).await, Value::Null);
}

#[tokio::test]
async fn plugin_action_accepts_an_empty_body() {
    let app = librarian_app().await.as_user("alice");
    let path = format!("{ACTIONS}/count");
    let empty_json = Request::builder()
        .method(Method::POST)
        .uri(&path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::empty())
        .unwrap();

    for response in [
        app.request(Method::POST, &path, None).await,
        app.send(empty_json).await,
        app.post(&path, json!({})).await,
    ] {
        assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
        assert_eq!(
            response.json::<PluginActionResponse>().result,
            json!({ "count": 0, "has_input": false })
        );
    }
}

#[tokio::test]
async fn plugin_action_reports_invalid_requests_and_plugin_failures() {
    let app = librarian_app().await;
    let alice = app.as_user("alice");
    let list = format!("{ACTIONS}/list");

    for (client, path, body, status, code) in [
        (&app, list.as_str(), json!({}), 401, "unauthorized"),
        (
            &alice,
            &format!("{ACTIONS}/%20"),
            json!({}),
            400,
            "bad_request",
        ),
        (&alice, list.as_str(), json!([1, 2]), 400, "bad_request"),
        (
            &alice,
            "/v1/plugins/ghost/actions/list",
            json!({}),
            404,
            "not_found",
        ),
        (
            &alice,
            "/v1/plugins/test-filing/actions/list",
            json!({}),
            404,
            "not_found",
        ),
        (
            &alice,
            "/v1/plugins/auth-token/actions/list",
            json!({}),
            404,
            "not_found",
        ),
        (
            &alice,
            &format!("{ACTIONS}/explode"),
            json!({}),
            500,
            "plugin_error",
        ),
    ] {
        let response = client.post(path, body).await;
        let error: ErrorResponse = response.json();
        assert_eq!(
            (response.status.as_u16(), error.code.as_str()),
            (status, code),
            "{path}: {}",
            error.message
        );
    }
}
