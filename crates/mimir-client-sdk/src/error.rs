use mimir_protocol::ErrorResponse;
use reqwest::StatusCode;
use thiserror::Error;

pub type ClientResult<T> = Result<T, ClientError>;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("invalid base url: {0}")]
    InvalidBaseUrl(String),
    #[error("invalid header `{name}`: {message}")]
    InvalidHeader { name: String, message: String },
    #[error("invalid path segment `{0}`")]
    InvalidPathSegment(String),
    #[error("http transport error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("api error {status} ({code}): {message}")]
    Api {
        status: u16,
        code: String,
        message: String,
    },
    #[error("failed to decode response: {0}")]
    Decode(String),
    #[error("event stream error: {0}")]
    Stream(String),
}

const FALLBACK_API_CODE: &str = "http_error";

impl ClientError {
    pub(crate) fn from_api_response(status: StatusCode, body: &[u8]) -> Self {
        if let Ok(parsed) = serde_json::from_slice::<ErrorResponse>(body) {
            return Self::Api {
                status: status.as_u16(),
                code: parsed.code,
                message: parsed.message,
            };
        }

        let text = String::from_utf8_lossy(body);
        let trimmed = text.trim();
        let message = if trimmed.is_empty() {
            status
                .canonical_reason()
                .map_or_else(|| format!("HTTP {}", status.as_u16()), str::to_string)
        } else {
            trimmed.to_string()
        };

        Self::Api {
            status: status.as_u16(),
            code: FALLBACK_API_CODE.to_string(),
            message,
        }
    }

    #[must_use]
    pub fn status_code(&self) -> Option<u16> {
        match self {
            Self::Api { status, .. } => Some(*status),
            Self::Http(err) => err.status().map(|status| status.as_u16()),
            _ => None,
        }
    }

    #[must_use]
    pub fn api_code(&self) -> Option<&str> {
        match self {
            Self::Api { code, .. } => Some(code),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_not_found(&self) -> bool {
        self.status_code() == Some(StatusCode::NOT_FOUND.as_u16())
    }

    #[must_use]
    pub fn is_unauthorized(&self) -> bool {
        self.status_code() == Some(StatusCode::UNAUTHORIZED.as_u16())
    }

    #[must_use]
    pub fn is_bad_request(&self) -> bool {
        self.status_code() == Some(StatusCode::BAD_REQUEST.as_u16())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_bodies_fall_back_from_json_to_text_to_the_status_reason() {
        let cases: [(u16, &[u8], &str); 5] = [
            (
                404,
                br#"{"code":"not_found","message":"item abc"}"#,
                "api error 404 (not_found): item abc",
            ),
            (
                400,
                br#"{"error":"nope"}"#,
                r#"api error 400 (http_error): {"error":"nope"}"#,
            ),
            (
                502,
                b"  upstream down \n",
                "api error 502 (http_error): upstream down",
            ),
            (503, b"", "api error 503 (http_error): Service Unavailable"),
            (599, b" ", "api error 599 (http_error): HTTP 599"),
        ];
        for (status, body, expected) in cases {
            let status = StatusCode::from_u16(status).unwrap();
            let err = ClientError::from_api_response(status, body);
            assert_eq!(err.to_string(), expected);
        }
    }
}
