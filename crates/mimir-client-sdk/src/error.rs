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

    mod from_api_response {
        use super::*;

        #[test]
        fn parses_structured_error_body() {
            let err = ClientError::from_api_response(
                StatusCode::NOT_FOUND,
                br#"{"code":"not_found","message":"item abc"}"#,
            );

            assert_eq!(
                err.to_string(),
                "api error 404 (not_found): item abc".to_string()
            );
        }

        #[test]
        fn falls_back_to_plain_text_body() {
            let err =
                ClientError::from_api_response(StatusCode::BAD_GATEWAY, b"  upstream down \n");

            assert_eq!(
                err.to_string(),
                "api error 502 (http_error): upstream down".to_string()
            );
        }

        #[test]
        fn falls_back_to_canonical_reason_for_empty_body() {
            let err = ClientError::from_api_response(StatusCode::SERVICE_UNAVAILABLE, b"");

            assert_eq!(
                err.to_string(),
                "api error 503 (http_error): Service Unavailable".to_string()
            );
        }
    }

    mod predicates {
        use super::*;

        fn api_error(status: u16) -> ClientError {
            ClientError::Api {
                status,
                code: "code".to_string(),
                message: "message".to_string(),
            }
        }

        #[test]
        fn is_not_found_matches_404_api_errors() {
            assert!(api_error(404).is_not_found());
        }

        #[test]
        fn is_unauthorized_matches_401_api_errors() {
            assert!(api_error(401).is_unauthorized());
        }

        #[test]
        fn is_bad_request_matches_400_api_errors() {
            assert!(api_error(400).is_bad_request());
        }

        #[test]
        fn is_not_found_ignores_other_statuses() {
            assert!(!api_error(500).is_not_found());
        }

        #[test]
        fn status_code_is_absent_for_local_errors() {
            assert_eq!(
                ClientError::InvalidBaseUrl("nope".to_string()).status_code(),
                None
            );
        }

        #[test]
        fn api_code_exposes_server_error_code() {
            assert_eq!(api_error(400).api_code(), Some("code"));
        }
    }

    #[test]
    fn client_error_is_send_sync_and_static() {
        const fn assert_thread_safe<T: Send + Sync + 'static>() {}
        assert_thread_safe::<ClientError>();
    }
}
