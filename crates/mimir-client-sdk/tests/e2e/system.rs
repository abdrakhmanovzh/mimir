use std::time::Duration;

use mimir_client_sdk::protocol::{
    Actor, ActorRole, FacetCount, PluginActionResponse, UpdatePluginRequest, VaultFacets,
};
use mimir_client_sdk::{ClientAuth, ClientConfig, ClientError, MimirClient};
use serde_json::{Value, json};

use crate::common::{API_TOKEN, LiveServer, action_plugin, create_text, tagged_item};

async fn token_server() -> LiveServer {
    LiveServer::builder()
        .auth("auth-token")
        .env("MIMIR_API_TOKEN", API_TOKEN)
        .start()
        .await
}

#[tokio::test]
async fn health_reports_auth_none_plugin() {
    let server = LiveServer::start().await;

    let health = server.client().health().await.unwrap();

    assert_eq!(health.auth_plugin, "auth-none");
}

#[tokio::test]
async fn health_is_public_under_auth_token() {
    let server = token_server().await;

    let health = server.client().health().await.unwrap();

    assert_eq!(health.auth_plugin, "auth-token");
}

#[tokio::test]
async fn me_resolves_local_owner_under_auth_none() {
    let server = LiveServer::start().await;

    let actor = server.client().me().await.unwrap();

    assert_eq!(
        actor,
        Actor {
            id: "local".to_string(),
            role: ActorRole::Owner,
        }
    );
}

#[tokio::test]
async fn list_plugins_includes_enabled_auth_none() {
    let server = LiveServer::start().await;

    let plugins = server.client().list_plugins().await.unwrap();

    assert!(
        plugins.iter().any(|p| p.id == "auth-none" && p.enabled),
        "plugins: {plugins:?}"
    );
}

#[tokio::test]
async fn me_resolves_owner_with_valid_bearer_token() {
    let server = token_server().await;
    let client = MimirClient::new(ClientConfig::new(server.url()).with_bearer(API_TOKEN)).unwrap();

    let actor = client.me().await.unwrap();

    assert_eq!(actor.id, "local");
}

#[tokio::test]
async fn me_returns_unauthorized_api_error_without_token() {
    let server = token_server().await;

    let err = server.client().me().await.unwrap_err();

    assert!(
        matches!(
            err,
            ClientError::Api { status: 401, ref code, .. } if code == "unauthorized"
        ),
        "unexpected: {err:?}"
    );
}

#[tokio::test]
async fn list_plugins_rejects_invalid_bearer_token() {
    let server = token_server().await;
    let client = MimirClient::new(ClientConfig::new(server.url()).with_bearer("wrong")).unwrap();

    let err = client.list_plugins().await.unwrap_err();

    assert!(err.is_unauthorized(), "unexpected: {err:?}");
}

#[tokio::test]
async fn with_auth_switches_from_invalid_to_valid_token() {
    let server = token_server().await;
    let invalid = MimirClient::new(ClientConfig::new(server.url()).with_bearer("wrong")).unwrap();
    let rejected = invalid.me().await.unwrap_err();

    let valid = invalid.with_auth(ClientAuth::bearer(API_TOKEN)).unwrap();
    let actor = valid.me().await.unwrap();

    assert_eq!(
        (rejected.status_code(), actor.id.as_str()),
        (Some(401), "local")
    );
}

#[tokio::test]
async fn base_url_with_path_prefix_reports_route_not_found() {
    let server = LiveServer::start().await;
    let client = MimirClient::from_url(format!("{}prefix/", server.url())).unwrap();

    let err = client.health().await.unwrap_err();

    assert!(err.is_not_found(), "unexpected: {err:?}");
}

#[tokio::test]
async fn run_plugin_action_round_trips_input_and_encodes_path_segments() {
    let server = LiveServer::builder().plugin(action_plugin()).start().await;
    let client = server.client();
    create_text(&client, "quokka sighting").await;
    create_text(&client, "grocery list").await;

    let action = "count/all items?";
    let response = client
        .run_plugin_action("test-action", action, &json!({ "q": "quokka" }))
        .await
        .unwrap();

    assert_eq!(
        response,
        PluginActionResponse {
            plugin_id: "test-action".to_string(),
            action: action.to_string(),
            result: json!({ "action": action, "found": 1 }),
        }
    );
    let missing = client
        .run_plugin_action("not-installed", "count", &Value::Null)
        .await
        .unwrap_err();
    assert!(missing.is_not_found(), "unexpected: {missing:?}");
    for (plugin_id, action) in [("..", "count"), ("", "count"), ("test-action", "..")] {
        let err = client
            .run_plugin_action(plugin_id, action, &Value::Null)
            .await
            .unwrap_err();
        assert!(
            matches!(err, ClientError::InvalidPathSegment(_)),
            "unexpected: {err:?}"
        );
    }

    let hasty = MimirClient::new(
        ClientConfig::new(server.url()).with_request_timeout(Duration::from_nanos(1)),
    )
    .unwrap();
    assert!(hasty.list_plugins().await.is_err());
    hasty
        .run_plugin_action("test-action", "count", &json!({ "q": "quokka" }))
        .await
        .unwrap();
}

#[tokio::test]
async fn facets_round_trip_vault_counts() {
    let server = LiveServer::start().await;
    let client = server.client();
    client
        .create_item(&tagged_item("kept", &["rust"]))
        .await
        .unwrap();
    let trashed = client
        .create_item(&tagged_item("trashed", &["rust", "old"]))
        .await
        .unwrap();
    client.delete_item(&trashed.summary.id).await.unwrap();

    let facets = client.facets().await.unwrap();

    assert_eq!(
        facets,
        VaultFacets {
            total: 1,
            trash: 1,
            categories: Vec::new(),
            tags: vec![FacetCount {
                name: "rust".to_string(),
                count: 1,
            }],
            kinds: vec![FacetCount {
                name: "unknown".to_string(),
                count: 1,
            }],
        }
    );
}

#[tokio::test]
async fn update_plugin_toggles_and_configures_plugins_live() {
    let server = LiveServer::start().await;
    let client = server.client();
    let config = serde_json::Map::from_iter([
        ("model".to_string(), json!("gemini-test")),
        ("api_key".to_string(), json!("raw-gardener-key")),
    ]);

    let enabled = client
        .update_plugin(
            "taxonomy-gardener",
            &UpdatePluginRequest {
                enabled: Some(true),
                config: Some(config),
            },
        )
        .await
        .unwrap();
    let health = client.health().await.unwrap();
    let rejected = client
        .update_plugin(
            "auth-none",
            &UpdatePluginRequest {
                enabled: Some(false),
                config: None,
            },
        )
        .await
        .unwrap_err();

    assert_eq!(
        (
            enabled.enabled,
            enabled.config.get("model"),
            enabled.config.contains_key("api_key"),
            enabled.configured_secrets,
            health.plugins.contains(&"taxonomy-gardener".to_string()),
            rejected.status_code(),
        ),
        (
            true,
            Some(&json!("gemini-test")),
            false,
            vec!["api_key".to_string()],
            true,
            Some(400),
        )
    );
}
