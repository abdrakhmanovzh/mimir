use std::collections::BTreeMap;

use axum::extract::{FromRequestParts, OriginalUri};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, Uri, header};
use mimir_plugin_rt::AuthRequest;
use mimir_protocol::Actor;
use url::Url;

use crate::error::ApiError;
use crate::state::AppState;

pub const SESSION_COOKIE: &str = "mimir_session";

const AUTHORIZATION: &str = "authorization";
const COOKIE: &str = "cookie";
const SEC_FETCH_SITE: &str = "sec-fetch-site";
const X_FORWARDED_HOST: &str = "x-forwarded-host";
const X_FORWARDED_PROTO: &str = "x-forwarded-proto";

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

        let state_changing = is_state_changing(&parts.method);
        if state_changing {
            enforce_same_origin(&parts.headers)?;
        }

        let path = parts
            .extensions
            .get::<OriginalUri>()
            .map_or_else(|| parts.uri.path(), |uri| uri.0.path())
            .to_string();
        let mut request = auth_request(&parts.method, path, &parts.headers);

        if !parts.headers.contains_key(header::AUTHORIZATION)
            && let Some(token) = session_cookie(&parts.headers)
        {
            if state_changing && !has_browser_provenance(&parts.headers) {
                return Err(ApiError::forbidden(
                    "cookie-authenticated requests must carry Origin or Sec-Fetch-Site",
                ));
            }
            bridge_bearer(&mut request, token);
        }

        match resolve_actor(state, &request).await? {
            Some(actor) => {
                let authenticated = Self(actor);
                parts.extensions.insert(authenticated.clone());
                Ok(authenticated)
            }
            None => Err(ApiError::unauthorized("authentication required")),
        }
    }
}

pub async fn resolve_actor(
    state: &AppState,
    request: &AuthRequest,
) -> Result<Option<Actor>, ApiError> {
    state
        .registry()
        .resolve_auth(&state.auth_plugin, request)
        .await
        .map_err(|err| {
            tracing::error!(plugin = %state.auth_plugin, error = %err, "auth plugin failed");
            ApiError::internal("authentication backend failure")
        })
}

#[must_use]
pub fn auth_request(method: &Method, path: String, headers: &HeaderMap) -> AuthRequest {
    let mut collected: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in headers {
        let Ok(value) = value.to_str() else {
            continue;
        };
        collected
            .entry(name.as_str().to_ascii_lowercase())
            .and_modify(|existing| {
                existing.push_str(", ");
                existing.push_str(value);
            })
            .or_insert_with(|| value.to_string());
    }

    AuthRequest {
        method: method.as_str().to_string(),
        path,
        headers: collected,
    }
}

pub fn bridge_bearer(request: &mut AuthRequest, token: &str) {
    request.headers.remove(COOKIE);
    request
        .headers
        .insert(AUTHORIZATION.to_string(), format!("Bearer {token}"));
}

pub fn enforce_same_origin(headers: &HeaderMap) -> Result<(), ApiError> {
    if let Some(site) = header_str(headers, SEC_FETCH_SITE)
        && !site.eq_ignore_ascii_case("same-origin")
        && !site.eq_ignore_ascii_case("none")
    {
        return Err(ApiError::forbidden("cross-site request rejected"));
    }

    if headers.contains_key(header::ORIGIN) && !origin_matches_target(headers) {
        return Err(ApiError::forbidden("cross-origin request rejected"));
    }

    Ok(())
}

#[must_use]
pub fn is_secure_request(headers: &HeaderMap, uri: &Uri) -> bool {
    let forwarded_https = header_str(headers, X_FORWARDED_PROTO)
        .and_then(|value| value.split(',').next())
        .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"));
    forwarded_https || uri.scheme_str() == Some("https")
}

#[must_use]
pub fn is_valid_cookie_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|b| matches!(b, 0x21 | 0x23..=0x2B | 0x2D..=0x3A | 0x3C..=0x5B | 0x5D..=0x7E))
}

const fn is_state_changing(method: &Method) -> bool {
    !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

fn has_browser_provenance(headers: &HeaderMap) -> bool {
    headers.contains_key(header::ORIGIN)
        || header_str(headers, SEC_FETCH_SITE)
            .is_some_and(|site| site.eq_ignore_ascii_case("same-origin"))
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.split_once('='))
        .filter(|(name, _)| name.trim() == SESSION_COOKIE)
        .map(|(_, value)| {
            let value = value.trim();
            value
                .strip_prefix('"')
                .and_then(|inner| inner.strip_suffix('"'))
                .unwrap_or(value)
        })
        .find(|value| is_valid_cookie_token(value))
}

fn origin_matches_target(headers: &HeaderMap) -> bool {
    let Some(origin) = header_str(headers, header::ORIGIN.as_str()).and_then(parse_origin) else {
        return false;
    };
    let target = header_str(headers, X_FORWARDED_HOST)
        .and_then(|value| value.split(',').next())
        .or_else(|| header_str(headers, header::HOST.as_str()))
        .map(str::trim)
        .and_then(|host| parse_authority(origin.scheme(), host));
    target.is_some_and(|target| {
        origin.host_str() == target.host_str()
            && origin.port_or_known_default() == target.port_or_known_default()
    })
}

fn parse_origin(raw: &str) -> Option<Url> {
    let url = Url::parse(raw.trim()).ok()?;
    let plain = matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.host_str().is_some();
    plain.then_some(url)
}

fn parse_authority(scheme: &str, host: &str) -> Option<Url> {
    if host.is_empty() || host.contains(['/', '@', '?', '#', '\\']) {
        return None;
    }
    parse_origin(&format!("{scheme}://{host}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    type Pairs<'a> = &'a [(&'a str, &'a str)];

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    #[test]
    fn origin_matching_normalizes_case_default_ports_and_forwarded_host() {
        let cases: &[(Pairs, bool)] = &[
            (
                &[("origin", "http://Example.com"), ("host", "example.COM:80")],
                true,
            ),
            (
                &[
                    ("origin", "https://example.com"),
                    ("host", "example.com:443"),
                ],
                true,
            ),
            (
                &[
                    ("origin", "http://127.0.0.1:7878"),
                    ("host", "127.0.0.1:7878"),
                ],
                true,
            ),
            (
                &[("origin", "http://[::1]:7878"), ("host", "[::1]:7878")],
                true,
            ),
            (
                &[
                    ("origin", "https://mimir.example"),
                    ("x-forwarded-host", "mimir.example, internal:9000"),
                    ("host", "internal:9000"),
                ],
                true,
            ),
            (
                &[
                    ("origin", "https://example.com"),
                    ("host", "example.com:80"),
                ],
                false,
            ),
            (
                &[
                    ("origin", "http://127.0.0.1:7878"),
                    ("host", "127.0.0.1:7879"),
                ],
                false,
            ),
            (
                &[("origin", "http://evil.example"), ("host", "example.com")],
                false,
            ),
            (&[("origin", "null"), ("host", "example.com")], false),
            (&[("origin", "http://example.com")], false),
            (
                &[("origin", "http://a@example.com"), ("host", "example.com")],
                false,
            ),
            (
                &[
                    ("origin", "http://example.com"),
                    ("host", "evil@example.com"),
                ],
                false,
            ),
            (
                &[("origin", "file://example.com"), ("host", "example.com")],
                false,
            ),
        ];
        for (pairs, expected) in cases {
            assert_eq!(
                origin_matches_target(&headers(pairs)),
                *expected,
                "{pairs:?}"
            );
        }
    }

    #[test]
    fn session_cookie_parsing_scans_every_header_and_rejects_invalid_values() {
        let cases: &[(Pairs, Option<&str>)] = &[
            (
                &[("cookie", "a=1; mimir_session=tok-1; b=2")],
                Some("tok-1"),
            ),
            (
                &[("cookie", "a=1"), ("cookie", "mimir_session=tok-2")],
                Some("tok-2"),
            ),
            (&[("cookie", "mimir_session=\"tok-3\"")], Some("tok-3")),
            (
                &[("cookie", "mimir_session=; mimir_session=tok-4")],
                Some("tok-4"),
            ),
            (
                &[("cookie", "xmimir_session=nope; mimir_sessionx=nope")],
                None,
            ),
            (&[("cookie", "mimir_session=a\\b")], None),
            (&[("cookie", "mimir_session=")], None),
            (&[], None),
        ];
        for (pairs, expected) in cases {
            assert_eq!(session_cookie(&headers(pairs)), *expected, "{pairs:?}");
        }
    }
}
