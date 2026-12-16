use std::collections::BTreeMap;

use axum::extract::{FromRequestParts, OriginalUri};
use axum::http::request::Parts;
use mimir_plugin_rt::AuthRequest;
use mimir_protocol::Actor;

use crate::error::ApiError;
use crate::state::AppState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedActor(pub Actor);

impl FromRequestParts<AppState> for AuthenticatedActor {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(cached) = parts.extensions.get::<Self>() {
            return Ok(cached.clone());
        }

        let request = auth_request_from_parts(parts);
        let registry = state.registry();

        match registry.resolve_auth(&state.auth_plugin, &request).await {
            Ok(Some(actor)) => {
                let authenticated = Self(actor);
                parts.extensions.insert(authenticated.clone());
                Ok(authenticated)
            }
            Ok(None) => Err(ApiError::unauthorized("authentication required")),
            Err(err) => {
                tracing::error!(plugin = %state.auth_plugin, error = %err, "auth plugin failed");
                Err(ApiError::internal("authentication backend failure"))
            }
        }
    }
}

fn auth_request_from_parts(parts: &Parts) -> AuthRequest {
    let path = parts
        .extensions
        .get::<OriginalUri>()
        .map_or_else(|| parts.uri.path(), |uri| uri.0.path())
        .to_string();

    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in &parts.headers {
        let Ok(value) = value.to_str() else {
            continue;
        };
        headers
            .entry(name.as_str().to_ascii_lowercase())
            .and_modify(|existing| {
                existing.push_str(", ");
                existing.push_str(value);
            })
            .or_insert_with(|| value.to_string());
    }

    AuthRequest {
        method: parts.method.as_str().to_string(),
        path,
        headers,
    }
}
