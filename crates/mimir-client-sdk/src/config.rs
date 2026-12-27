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
    use crate::MimirClient;

    #[test]
    fn credentials_never_reach_debug_output() {
        for auth in [
            ClientAuth::bearer("top-secret"),
            ClientAuth::header("x-api-key", "top-secret"),
        ] {
            let mut headers = HeaderMap::new();
            auth.clone().apply_to(&mut headers).unwrap();
            assert!(
                !headers.is_empty() && headers.values().all(HeaderValue::is_sensitive),
                "{auth:?}"
            );

            let config = ClientConfig::new("http://localhost").with_auth(auth.clone());
            let client = MimirClient::new(config.clone()).unwrap();
            for rendered in [
                format!("{auth:?}"),
                format!("{config:?}"),
                format!("{client:?}"),
                format!("{headers:?}"),
            ] {
                assert!(!rendered.contains("top-secret"), "{rendered}");
            }
        }
    }

    #[test]
    fn malformed_or_injected_headers_are_rejected_by_name() {
        let config = || ClientConfig::new("http://localhost");
        let cases = [
            (
                config().with_bearer("abc\r\ninjected: yes"),
                "authorization",
            ),
            (
                config().with_auth(ClientAuth::header("bad header", "v")),
                "bad header",
            ),
            (
                config().with_auth(ClientAuth::header("x-key", "v\nx: y")),
                "x-key",
            ),
            (config().with_header("bad name", "v"), "bad name"),
            (config().with_header("x-tag", "line\nbreak"), "x-tag"),
        ];
        for (config, expected) in cases {
            let err = MimirClient::new(config).unwrap_err();
            assert!(
                matches!(&err, ClientError::InvalidHeader { name, .. } if name == expected),
                "{expected:?}: {err:?}"
            );
        }
    }
}
