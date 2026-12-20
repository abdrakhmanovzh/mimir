use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde::Deserialize;

use crate::auth::{
    SESSION_COOKIE, auth_request, bridge_bearer, enforce_same_origin, is_secure_request,
    is_valid_cookie_token, resolve_actor,
};
use crate::error::ApiError;
use crate::state::AppState;

const SESSION_PATH: &str = "/v1/session";

#[derive(Deserialize)]
struct SessionRequest {
    token: String,
}

pub async fn create(
    State(state): State<AppState>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    enforce_same_origin(&headers)?;

    let request: SessionRequest = serde_json::from_slice(&body)
        .map_err(|e| ApiError::bad_request(format!("invalid session request: {e}")))?;
    if !is_valid_cookie_token(&request.token) {
        return Err(ApiError::bad_request(
            "token must be non-empty and contain only cookie-safe characters",
        ));
    }

    let mut auth = auth_request(&Method::POST, SESSION_PATH.to_string(), &headers);
    bridge_bearer(&mut auth, &request.token);
    let Some(actor) = resolve_actor(&state, &auth).await? else {
        return Err(ApiError::unauthorized("invalid token"));
    };

    let cookie = session_cookie(&request.token, false, is_secure_request(&headers, &uri))?;
    Ok((session_headers(cookie), Json(actor)).into_response())
}

pub async fn remove(uri: Uri, headers: HeaderMap) -> Result<Response, ApiError> {
    enforce_same_origin(&headers)?;

    let cookie = session_cookie("", true, is_secure_request(&headers, &uri))?;
    Ok((StatusCode::NO_CONTENT, session_headers(cookie)).into_response())
}

fn session_cookie(value: &str, expire: bool, secure: bool) -> Result<HeaderValue, ApiError> {
    let mut cookie = format!("{SESSION_COOKIE}={value}; HttpOnly; SameSite=Strict; Path=/v1");
    if expire {
        cookie.push_str("; Max-Age=0");
    }
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).map_err(|_| ApiError::internal("invalid session cookie"))
}

const fn session_headers(cookie: HeaderValue) -> [(header::HeaderName, HeaderValue); 2] {
    [
        (header::SET_COOKIE, cookie),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
    ]
}
