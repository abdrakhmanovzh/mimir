use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use bytes::Bytes;
use reqwest::header::{
    AUTHORIZATION, CONNECTION, CONTENT_ENCODING, CONTENT_LANGUAGE, CONTENT_LENGTH,
    CONTENT_LOCATION, CONTENT_TYPE, COOKIE, HOST, HeaderMap, HeaderName, HeaderValue, LOCATION,
    PROXY_AUTHORIZATION, TE, TRAILER, TRANSFER_ENCODING, UPGRADE,
};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, Response, StatusCode};
use thiserror::Error;
use url::{Host, Url};

use crate::error::{PluginError, PluginResult};
use crate::host::{HttpPolicy, HttpRequest, HttpResponse};

const USER_AGENT: &str = concat!("mimir/", env!("CARGO_PKG_VERSION"));

const SUPPORTED_METHODS: [Method; 7] = [
    Method::GET,
    Method::HEAD,
    Method::POST,
    Method::PUT,
    Method::PATCH,
    Method::DELETE,
    Method::OPTIONS,
];

const CONNECTION_HEADERS: [HeaderName; 7] = [
    HOST,
    CONNECTION,
    CONTENT_LENGTH,
    TE,
    TRAILER,
    TRANSFER_ENCODING,
    UPGRADE,
];

const CREDENTIAL_HEADERS: [HeaderName; 3] = [AUTHORIZATION, COOKIE, PROXY_AUTHORIZATION];

const ENTITY_HEADERS: [HeaderName; 4] = [
    CONTENT_TYPE,
    CONTENT_ENCODING,
    CONTENT_LANGUAGE,
    CONTENT_LOCATION,
];

#[derive(Debug, Error)]
enum HttpError {
    #[error("unsupported http method: {0}")]
    UnsupportedMethod(String),
    #[error("invalid url: {0}")]
    InvalidUrl(#[from] url::ParseError),
    #[error("unsupported url scheme: {0}")]
    UnsupportedScheme(String),
    #[error("url has no host")]
    MissingHost,
    #[error("host is not in allowed_hosts: {0}")]
    HostNotAllowed(String),
    #[error("host resolves to a private or reserved address: {0}")]
    PrivateAddress(String),
    #[error("failed to resolve host {host}: {source}")]
    Resolve {
        host: String,
        source: std::io::Error,
    },
    #[error("host has no addresses: {0}")]
    NoAddresses(String),
    #[error("invalid request header: {0}")]
    InvalidHeader(String),
    #[error("request header is managed by the host: {0}")]
    ManagedHeader(HeaderName),
    #[error("exceeded the limit of {0} redirects")]
    TooManyRedirects(usize),
    #[error("response body exceeds the {0} byte limit")]
    BodyTooLarge(usize),
    #[error("http request timed out after {} ms", .0.as_millis())]
    Timeout(Duration),
    #[error("http transport error: {}", describe_chain(.0))]
    Transport(reqwest::Error),
}

impl From<reqwest::Error> for HttpError {
    fn from(err: reqwest::Error) -> Self {
        Self::Transport(err.without_url())
    }
}

impl From<HttpError> for PluginError {
    fn from(err: HttpError) -> Self {
        Self::Host(err.to_string())
    }
}

fn describe_chain(err: &reqwest::Error) -> String {
    let mut message = err.to_string();
    let mut cause = err.source();
    while let Some(current) = cause {
        message.push_str(": ");
        message.push_str(&current.to_string());
        cause = current.source();
    }
    message
}

pub async fn execute(request: HttpRequest, policy: &HttpPolicy) -> PluginResult<HttpResponse> {
    let timeout = request.timeout;
    let response = tokio::time::timeout(timeout, follow_redirects(request, policy))
        .await
        .map_err(|_| HttpError::Timeout(timeout))??;
    Ok(response)
}

async fn follow_redirects(
    request: HttpRequest,
    policy: &HttpPolicy,
) -> Result<HttpResponse, HttpError> {
    let max_bytes = request.max_bytes;
    let max_redirects = if request.follow_redirects.unwrap_or(true) {
        policy.max_redirects
    } else {
        0
    };
    let mut hop = Hop::from_request(request)?;

    for _ in 0..=max_redirects {
        let response = hop.send(policy).await?;
        let Some(target) = redirect_target(&hop.url, &response)? else {
            return read_response(response, max_bytes).await;
        };
        hop = hop.redirected(response.status(), target);
    }

    Err(HttpError::TooManyRedirects(max_redirects))
}

struct Hop {
    method: Method,
    url: Url,
    headers: HeaderMap,
    body: Option<Bytes>,
}

impl Hop {
    fn from_request(request: HttpRequest) -> Result<Self, HttpError> {
        Ok(Self {
            method: parse_method(&request.method)?,
            url: Url::parse(&request.url)?,
            headers: parse_headers(&request.headers)?,
            body: request.body.map(Bytes::from),
        })
    }

    async fn send(&self, policy: &HttpPolicy) -> Result<Response, HttpError> {
        let client = client_for(&self.url, policy).await?;
        let mut builder = client
            .request(self.method.clone(), self.url.clone())
            .headers(self.headers.clone());
        if let Some(body) = &self.body {
            builder = builder.body(body.clone());
        }
        Ok(builder.send().await?)
    }

    fn redirected(mut self, status: StatusCode, target: Url) -> Self {
        if redirect_drops_body(status, &self.method) {
            self.method = Method::GET;
            self.body = None;
            for name in &ENTITY_HEADERS {
                self.headers.remove(name);
            }
        }
        if target.origin() != self.url.origin() {
            for name in &CREDENTIAL_HEADERS {
                self.headers.remove(name);
            }
        }
        self.url = target;
        self
    }
}

fn parse_method(raw: &str) -> Result<Method, HttpError> {
    SUPPORTED_METHODS
        .into_iter()
        .find(|method| method.as_str().eq_ignore_ascii_case(raw))
        .ok_or_else(|| HttpError::UnsupportedMethod(raw.to_string()))
}

fn parse_headers(raw: &BTreeMap<String, String>) -> Result<HeaderMap, HttpError> {
    let mut headers = HeaderMap::with_capacity(raw.len());
    for (key, value) in raw {
        let name = HeaderName::from_bytes(key.as_bytes())
            .map_err(|_| HttpError::InvalidHeader(key.clone()))?;
        if CONNECTION_HEADERS.contains(&name) {
            return Err(HttpError::ManagedHeader(name));
        }
        let value =
            HeaderValue::from_str(value).map_err(|_| HttpError::InvalidHeader(key.clone()))?;
        headers.append(name, value);
    }
    Ok(headers)
}

fn redirect_drops_body(status: StatusCode, method: &Method) -> bool {
    match status {
        StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND => *method == Method::POST,
        StatusCode::SEE_OTHER => *method != Method::GET && *method != Method::HEAD,
        _ => false,
    }
}

fn redirect_target(current: &Url, response: &Response) -> Result<Option<Url>, HttpError> {
    let is_redirect = matches!(
        response.status(),
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    );
    if !is_redirect {
        return Ok(None);
    }
    let Some(location) = response.headers().get(LOCATION) else {
        return Ok(None);
    };
    let target = current.join(&String::from_utf8_lossy(location.as_bytes()))?;
    Ok(Some(target))
}

fn ensure_allowed_url<'a>(
    url: &'a Url,
    allowed_hosts: &[String],
) -> Result<Host<&'a str>, HttpError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(HttpError::UnsupportedScheme(url.scheme().to_string()));
    }
    let host = url.host().ok_or(HttpError::MissingHost)?;
    if !allowed_hosts.is_empty() && !is_allowed_host(&host, allowed_hosts) {
        return Err(HttpError::HostNotAllowed(host.to_string()));
    }
    Ok(host)
}

async fn client_for(url: &Url, policy: &HttpPolicy) -> Result<Client, HttpError> {
    let host = ensure_allowed_url(url, &policy.allowed_hosts)?;

    let mut builder = Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .user_agent(USER_AGENT);

    if !policy.allow_private_ips {
        match host {
            Host::Domain(domain) => {
                let port = url.port_or_known_default().unwrap_or_default();
                let addrs = resolve_public(domain, port).await?;
                builder = builder.resolve_to_addrs(domain, &addrs);
            }
            Host::Ipv4(ip) => ensure_public(IpAddr::V4(ip), &host)?,
            Host::Ipv6(ip) => ensure_public(IpAddr::V6(ip), &host)?,
        }
    }

    Ok(builder.build()?)
}

async fn resolve_public(domain: &str, port: u16) -> Result<Vec<SocketAddr>, HttpError> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((domain, port))
        .await
        .map_err(|source| HttpError::Resolve {
            host: domain.to_string(),
            source,
        })?
        .collect();

    if addrs.is_empty() {
        return Err(HttpError::NoAddresses(domain.to_string()));
    }
    for addr in &addrs {
        ensure_public(addr.ip(), &Host::Domain(domain))?;
    }
    Ok(addrs)
}

fn ensure_public(ip: IpAddr, host: &Host<&str>) -> Result<(), HttpError> {
    let public = match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    };
    if public {
        Ok(())
    } else {
        Err(HttpError::PrivateAddress(host.to_string()))
    }
}

const fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let is_this_network = a == 0;
    let is_carrier_grade_nat = a == 100 && b & 0xc0 == 64;
    let is_protocol_assignment = a == 192 && b == 0 && c == 0;
    let is_benchmarking = a == 198 && b & 0xfe == 18;
    let is_reserved = a >= 240;

    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_documentation()
        || is_this_network
        || is_carrier_grade_nat
        || is_protocol_assignment
        || is_benchmarking
        || is_reserved)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = embedded_ipv4(ip) {
        return is_public_v4(v4);
    }
    let [first, second, ..] = ip.segments();
    let is_global_unicast = first & 0xe000 == 0x2000;
    let is_protocol_assignment = first == 0x2001 && second < 0x0200;
    let is_documentation =
        (first == 0x2001 && second == 0x0db8) || (first == 0x3fff && second < 0x1000);

    is_global_unicast && !is_protocol_assignment && !is_documentation
}

fn embedded_ipv4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let ([0, 0, 0, 0, 0, 0 | 0xffff, high, low]
    | [0x0064, 0xff9b, 0, 0, 0, 0, high, low]
    | [0x2002, high, low, ..]) = ip.segments()
    else {
        return None;
    };
    Some(Ipv4Addr::from(u32::from(high) << 16 | u32::from(low)))
}

fn is_allowed_host(host: &Host<&str>, patterns: &[String]) -> bool {
    patterns
        .iter()
        .any(|pattern| matches_pattern(host, pattern.trim()))
}

fn matches_pattern(host: &Host<&str>, pattern: &str) -> bool {
    let subdomain_only = pattern
        .strip_prefix("*.")
        .or_else(|| pattern.strip_prefix('.'));
    let Ok(expected) = Host::parse(subdomain_only.unwrap_or(pattern)) else {
        return false;
    };

    match (host, &expected) {
        (Host::Domain(domain), Host::Domain(parent)) => {
            let domain = domain.trim_end_matches('.');
            let parent = parent.trim_end_matches('.');
            let is_subdomain = domain
                .strip_suffix(parent)
                .is_some_and(|prefix| prefix.ends_with('.'));
            is_subdomain || (subdomain_only.is_none() && domain == parent)
        }
        (Host::Ipv4(ip), Host::Ipv4(allowed)) => ip == allowed,
        (Host::Ipv6(ip), Host::Ipv6(allowed)) => ip == allowed,
        _ => false,
    }
}

async fn read_response(response: Response, max_bytes: usize) -> Result<HttpResponse, HttpError> {
    let status = response.status().as_u16();
    let url = response.url().to_string();
    let headers = collect_headers(response.headers());
    let body = read_body(response, max_bytes).await?;

    Ok(HttpResponse {
        status,
        url,
        headers,
        body,
    })
}

async fn read_body(mut response: Response, max_bytes: usize) -> Result<Vec<u8>, HttpError> {
    let advertised_too_large = response
        .content_length()
        .is_some_and(|length| usize::try_from(length).map_or(true, |length| length > max_bytes));
    if advertised_too_large {
        return Err(HttpError::BodyTooLarge(max_bytes));
    }

    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > max_bytes - body.len() {
            return Err(HttpError::BodyTooLarge(max_bytes));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn collect_headers(headers: &HeaderMap) -> BTreeMap<String, String> {
    let mut collected: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in headers {
        let value = String::from_utf8_lossy(value.as_bytes());
        collected
            .entry(name.as_str().to_string())
            .and_modify(|existing| {
                existing.push_str(", ");
                existing.push_str(&value);
            })
            .or_insert_with(|| value.into_owned());
    }
    collected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip_is_public(raw: &str) -> bool {
        match raw.parse().unwrap() {
            IpAddr::V4(ip) => is_public_v4(ip),
            IpAddr::V6(ip) => is_public_v6(ip),
        }
    }

    fn host_allowed(url: &str, patterns: &[&str]) -> bool {
        let url = Url::parse(url).unwrap();
        let patterns: Vec<String> = patterns.iter().map(|p| (*p).to_string()).collect();
        is_allowed_host(&url.host().unwrap(), &patterns)
    }

    #[test]
    fn public_ip_classification_blocks_non_public_and_allows_public_ranges() {
        let blocked = [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "127.255.255.254",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "2001::1",
            "2001:db8::1",
            "64:ff9b:1::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::10.0.0.1",
            "64:ff9b::192.168.0.1",
            "2002:7f00:1::1",
        ];
        for ip in blocked {
            assert!(!ip_is_public(ip), "expected non-public: {ip}");
        }

        let public = [
            "1.1.1.1",
            "100.128.0.1",
            "172.32.0.1",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
        ];
        for ip in public {
            assert!(ip_is_public(ip), "expected public: {ip}");
        }
    }

    #[test]
    fn allowed_hosts_matching_invariants() {
        let cases = [
            ("https://EXAMPLE.com/", &["Example.COM"][..], true),
            ("https://api.example.com/", &["example.com"][..], true),
            ("https://evilexample.com/", &["example.com"][..], false),
            ("https://a.b.example.com/", &["*.example.com"][..], true),
            ("https://example.com/", &["*.example.com"][..], false),
            ("https://api.example.com/", &[".example.com"][..], true),
            ("https://example.com./", &["example.com"][..], true),
            ("http://110.0.0.1/", &["10.0.0.1"][..], false),
            ("https://example.com/", &["", "*."][..], false),
        ];
        for (url, patterns, expected) in cases {
            assert_eq!(
                host_allowed(url, patterns),
                expected,
                "{url} vs {patterns:?}"
            );
        }
    }

    #[test]
    fn redirect_transitions_strip_cross_origin_credentials_and_apply_method_rules() {
        let make_hop = |method: Method, url: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer secret"));
            headers.insert(COOKIE, HeaderValue::from_static("sid=1"));
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
            Hop {
                method,
                url: Url::parse(url).unwrap(),
                headers,
                body: Some(Bytes::from_static(b"payload")),
            }
        };

        let cross_host = make_hop(Method::GET, "https://a.example/")
            .redirected(StatusCode::FOUND, Url::parse("https://b.example/").unwrap());
        assert!(!cross_host.headers.contains_key(AUTHORIZATION));
        assert!(!cross_host.headers.contains_key(COOKIE));

        let downgraded = make_hop(Method::GET, "https://a.example/")
            .redirected(StatusCode::FOUND, Url::parse("http://a.example/").unwrap());
        assert!(!downgraded.headers.contains_key(AUTHORIZATION));

        let same_origin = make_hop(Method::GET, "https://a.example/one").redirected(
            StatusCode::FOUND,
            Url::parse("https://a.example/two").unwrap(),
        );
        assert!(same_origin.headers.contains_key(AUTHORIZATION));

        let see_other = make_hop(Method::POST, "https://a.example/").redirected(
            StatusCode::SEE_OTHER,
            Url::parse("https://a.example/done").unwrap(),
        );
        assert_eq!(
            (
                see_other.method,
                see_other.body,
                see_other.headers.contains_key(CONTENT_TYPE)
            ),
            (Method::GET, None, false)
        );

        let temp = make_hop(Method::POST, "https://a.example/").redirected(
            StatusCode::TEMPORARY_REDIRECT,
            Url::parse("https://a.example/retry").unwrap(),
        );
        assert_eq!(
            (temp.method, temp.body),
            (Method::POST, Some(Bytes::from_static(b"payload")))
        );
    }

    #[test]
    fn parse_headers_rejects_managed_and_crlf_headers() {
        let managed = BTreeMap::from([("Host".to_string(), "internal".to_string())]);
        assert!(matches!(
            parse_headers(&managed),
            Err(HttpError::ManagedHeader(_))
        ));

        let injected = BTreeMap::from([("x-note".to_string(), "a\r\nb: c".to_string())]);
        assert!(matches!(
            parse_headers(&injected),
            Err(HttpError::InvalidHeader(_))
        ));
    }
}
