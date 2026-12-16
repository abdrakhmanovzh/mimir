use mimir_client_sdk::protocol::{Actor, ActorRole};
use mimir_client_sdk::{ClientAuth, ClientConfig, ClientError, MimirClient};

use crate::common::{API_TOKEN, LiveServer};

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
