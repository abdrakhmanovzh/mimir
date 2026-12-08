use std::fmt;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};

use crate::error::{ClientError, ClientResult};

pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Default, PartialEq, Eq)]
pub enum ClientAuth {
    #[default]
    None,
    Bearer(String),
    Header {
        name: String,
        value: String,
    },
}

impl ClientAuth {
    #[must_use]
    pub fn bearer(token: impl Into<String>) -> Self {
        Self::Bearer(token.into())
    }

    #[must_use]
    pub fn header(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Header {
            name: name.into(),
            value: value.into(),
        }
    }

    pub(crate) fn apply_to(self, headers: &mut HeaderMap) -> ClientResult<()> {
        match self {
            Self::None => Ok(()),
            Self::Bearer(token) => {
                let value = sensitive_value(AUTHORIZATION.as_str(), format!("Bearer {token}"))?;
                headers.insert(AUTHORIZATION, value);
                Ok(())
            }
            Self::Header { name, value } => {
                let header_name = parse_header_name(&name)?;
                let header_value = sensitive_value(&name, value)?;
                headers.insert(header_name, header_value);
                Ok(())
            }
        }
    }
}

impl fmt::Debug for ClientAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Bearer(_) => f.debug_tuple("Bearer").field(&"<redacted>").finish(),
            Self::Header { name, .. } => f
                .debug_struct("Header")
                .field("name", name)
                .field("value", &"<redacted>")
                .finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientConfig {
    pub base_url: String,
    pub auth: ClientAuth,
    pub extra_headers: Vec<(String, String)>,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
}

impl ClientConfig {
    #[must_use]
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            auth: ClientAuth::None,
            extra_headers: Vec::new(),
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
        }
    }

    #[must_use]
    pub fn with_bearer(mut self, token: impl Into<String>) -> Self {
        self.auth = ClientAuth::bearer(token);
        self
    }

    #[must_use]
    pub fn with_auth(mut self, auth: ClientAuth) -> Self {
        self.auth = auth;
        self
    }

    #[must_use]
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_headers.push((name.into(), value.into()));
        self
    }

    #[must_use]
    pub const fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    #[must_use]
    pub const fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }
}

pub(crate) fn build_extra_headers(pairs: Vec<(String, String)>) -> ClientResult<HeaderMap> {
    let mut headers = HeaderMap::with_capacity(pairs.len());
    for (name, value) in pairs {
        let header_name = parse_header_name(&name)?;
        let header_value =
            HeaderValue::try_from(value).map_err(|err| ClientError::InvalidHeader {
                name,
                message: err.to_string(),
            })?;
        headers.append(header_name, header_value);
    }
    Ok(headers)
}

fn parse_header_name(name: &str) -> ClientResult<HeaderName> {
    HeaderName::try_from(name).map_err(|err| ClientError::InvalidHeader {
        name: name.to_string(),
        message: err.to_string(),
    })
}

fn sensitive_value(name: &str, value: String) -> ClientResult<HeaderValue> {
    let mut header_value =
        HeaderValue::try_from(value).map_err(|err| ClientError::InvalidHeader {
            name: name.to_string(),
            message: err.to_string(),
        })?;
    header_value.set_sensitive(true);
    Ok(header_value)
}

#[cfg(test)]
mod tests {
    use super::*;

    mod client_config {
        use super::*;

        #[test]
        fn new_uses_default_timeouts() {
            let config = ClientConfig::new("http://localhost:7420");

            assert_eq!(
                (config.connect_timeout, config.request_timeout),
                (DEFAULT_CONNECT_TIMEOUT, DEFAULT_REQUEST_TIMEOUT)
            );
        }

        #[test]
        fn new_defaults_to_no_auth() {
            assert_eq!(
                ClientConfig::new("http://localhost:7420").auth,
                ClientAuth::None
            );
        }

        #[test]
        fn with_bearer_sets_bearer_auth() {
            let config = ClientConfig::new("http://localhost").with_bearer("secret");

            assert_eq!(config.auth, ClientAuth::Bearer("secret".to_string()));
        }

        #[test]
        fn with_header_appends_extra_headers_in_order() {
            let config = ClientConfig::new("http://localhost")
                .with_header("x-one", "1")
                .with_header("x-two", "2");

            assert_eq!(
                config.extra_headers,
                vec![
                    ("x-one".to_string(), "1".to_string()),
                    ("x-two".to_string(), "2".to_string()),
                ]
            );
        }

        #[test]
        fn with_timeouts_override_defaults() {
            let config = ClientConfig::new("http://localhost")
                .with_connect_timeout(Duration::from_secs(1))
                .with_request_timeout(Duration::from_secs(2));

            assert_eq!(
                (config.connect_timeout, config.request_timeout),
                (Duration::from_secs(1), Duration::from_secs(2))
            );
        }
    }

    mod client_auth {
        use super::*;

        #[test]
        fn debug_redacts_bearer_token() {
            let rendered = format!("{:?}", ClientAuth::bearer("top-secret"));

            assert_eq!(rendered, "Bearer(\"<redacted>\")");
        }

        #[test]
        fn debug_redacts_custom_header_value() {
            let rendered = format!("{:?}", ClientAuth::header("x-api-key", "top-secret"));

            assert_eq!(
                rendered,
                "Header { name: \"x-api-key\", value: \"<redacted>\" }"
            );
        }

        #[test]
        fn bearer_sets_authorization_header() {
            let mut headers = HeaderMap::new();

            ClientAuth::bearer("abc").apply_to(&mut headers).unwrap();

            assert_eq!(
                headers.get(AUTHORIZATION).map(HeaderValue::as_bytes),
                Some(b"Bearer abc".as_slice())
            );
        }

        #[test]
        fn bearer_marks_authorization_header_sensitive() {
            let mut headers = HeaderMap::new();

            ClientAuth::bearer("abc").apply_to(&mut headers).unwrap();

            assert!(
                headers
                    .get(AUTHORIZATION)
                    .is_some_and(HeaderValue::is_sensitive)
            );
        }

        #[test]
        fn custom_header_replaces_existing_value() {
            let mut headers = HeaderMap::new();
            headers.insert("x-user", HeaderValue::from_static("old"));

            ClientAuth::header("x-user", "new")
                .apply_to(&mut headers)
                .unwrap();

            assert_eq!(
                headers.get_all("x-user").iter().count(),
                1,
                "headers: {headers:?}"
            );
        }

        #[test]
        fn custom_header_rejects_invalid_name() {
            let mut headers = HeaderMap::new();

            let err = ClientAuth::header("bad header", "v")
                .apply_to(&mut headers)
                .unwrap_err();

            assert!(
                matches!(err, ClientError::InvalidHeader { ref name, .. } if name == "bad header"),
                "unexpected error: {err:?}"
            );
        }

        #[test]
        fn bearer_rejects_newlines_in_token() {
            let mut headers = HeaderMap::new();

            let err = ClientAuth::bearer("abc\r\ninjected: yes")
                .apply_to(&mut headers)
                .unwrap_err();

            assert!(
                matches!(err, ClientError::InvalidHeader { .. }),
                "unexpected error: {err:?}"
            );
        }
    }

    mod build_extra_headers {
        use super::*;

        #[test]
        fn keeps_repeated_header_names() {
            let headers = build_extra_headers(vec![
                ("x-tag".to_string(), "a".to_string()),
                ("x-tag".to_string(), "b".to_string()),
            ])
            .unwrap();

            assert_eq!(headers.get_all("x-tag").iter().count(), 2);
        }

        #[test]
        fn rejects_invalid_header_value() {
            let err = build_extra_headers(vec![("x-tag".to_string(), "line\nbreak".to_string())])
                .unwrap_err();

            assert!(
                matches!(err, ClientError::InvalidHeader { ref name, .. } if name == "x-tag"),
                "unexpected error: {err:?}"
            );
        }
    }
}
