use axum::body::Body;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::auth::AuthenticatedActor;
use crate::error::ApiError;
use crate::state::AppState;

const CACHE_CONTROL: &str = "private, max-age=31536000, immutable";

pub async fn download(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    request_headers: HeaderMap,
) -> Result<Response, ApiError> {
    let disposition = disposition_from_query(query.as_deref())?;
    let Some(stored) = state.items.get_blob_meta(&actor.id, &id).await? else {
        return Err(ApiError::not_found(format!("blob {id}")));
    };

    let etag = format!("\"{}\"", stored.summary.sha256);
    let etag_value = HeaderValue::from_str(&etag)
        .map_err(|_| ApiError::internal("blob has an invalid checksum"))?;

    if etag_matches(&request_headers, &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        let headers = response.headers_mut();
        headers.insert(header::ETAG, etag_value);
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(CACHE_CONTROL),
        );
        return Ok(response);
    }

    let Some(bytes) = state.blobs.get(&stored.storage_key).await? else {
        tracing::warn!(blob = %id, key = %stored.storage_key, "blob bytes missing from store");
        return Err(ApiError::not_found(format!("blob {id}")));
    };

    let content_type = HeaderValue::from_str(&stored.summary.mime_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));

    let mut response = Response::new(Body::from(bytes));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type);
    headers.insert(header::ETAG, etag_value);
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    if let Some(value) = content_disposition(disposition, stored.summary.filename.as_deref()) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }

    Ok(response)
}

fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|candidate| {
            candidate == "*" || candidate.strip_prefix("W/").unwrap_or(candidate) == etag
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Disposition {
    Inline,
    Attachment,
}

fn disposition_from_query(query: Option<&str>) -> Result<Disposition, ApiError> {
    let Some(query) = query else {
        return Ok(Disposition::Inline);
    };
    url::form_urlencoded::parse(query.as_bytes())
        .filter(|(key, _)| key == "download")
        .last()
        .map_or(Ok(Disposition::Inline), |(_, value)| match value.as_ref() {
            "1" | "true" => Ok(Disposition::Attachment),
            "0" | "false" => Ok(Disposition::Inline),
            other => Err(ApiError::bad_request(format!(
                "download must be 1, true, 0, or false, got {other:?}"
            ))),
        })
}

fn content_disposition(disposition: Disposition, filename: Option<&str>) -> Option<HeaderValue> {
    let sanitized = filename.and_then(sanitize_filename);
    let value = match (disposition, sanitized) {
        (Disposition::Inline, None) => return None,
        (Disposition::Inline, Some(name)) => format!("inline; filename=\"{name}\""),
        (Disposition::Attachment, name) => {
            format!(
                "attachment; filename=\"{}\"",
                name.as_deref().unwrap_or("blob")
            )
        }
    };
    HeaderValue::from_str(&value).ok()
}

fn sanitize_filename(filename: &str) -> Option<String> {
    let sanitized: String = filename
        .chars()
        .map(|c| {
            if (c.is_ascii_graphic() && c != '"' && c != '\\') || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_disposition_replaces_quotes_and_non_ascii() {
        let value =
            content_disposition(Disposition::Inline, Some("my \"shot\"\r\n\u{e9}.png")).unwrap();
        assert_eq!(
            value.to_str().unwrap(),
            "inline; filename=\"my _shot____.png\""
        );
    }

    #[test]
    fn etag_matches_lists_and_weak_validators() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("\"other\", W/\"abc\""),
        );
        assert!(etag_matches(&headers, "\"abc\""));
    }
}
