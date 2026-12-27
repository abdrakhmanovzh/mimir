use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use mimir_protocol::{
    Actor, AddCollectionItemRequest, BulkReprocessRequest, BulkReprocessResponse,
    CollectionSummary, CreateCollectionRequest, CreateItemRequest, EmptyTrashResponse,
    HealthResponse, ItemDetail, ItemSummary, Page, PluginActionRequest, PluginActionResponse,
    PluginInfo, ReprocessRequest, UpdateCollectionRequest, UpdateItemRequest, UpdatePluginRequest,
    VaultFacets,
};
use reqwest::header::{
    ACCEPT, CONTENT_DISPOSITION, CONTENT_TYPE, ETAG, HeaderMap, HeaderValue, IF_NONE_MATCH,
};
use reqwest::multipart::{Form, Part};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use url::Url;

use crate::config::{ClientAuth, ClientConfig, build_extra_headers};
use crate::error::{ClientError, ClientResult};
use crate::sse::EventStream;
use crate::types::{
    BlobDownload, BlobResponse, ListItemsParams, UploadFile, filename_from_content_disposition,
};

const EVENT_STREAM_MIME: &str = "text/event-stream";
const JSON_MIME: &str = "application/json";
const DEFAULT_BLOB_MIME: &str = "application/octet-stream";
const MIN_ACTION_TIMEOUT: Duration = Duration::from_secs(95);

#[derive(Clone)]
pub struct MimirClient {
    http: reqwest::Client,
    base_url: Arc<Url>,
    extra_headers: Arc<HeaderMap>,
    headers: Arc<HeaderMap>,
    request_timeout: Duration,
}

impl fmt::Debug for MimirClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MimirClient")
            .field("base_url", &self.base_url.as_str())
            .field("request_timeout", &self.request_timeout)
            .finish_non_exhaustive()
    }
}

impl MimirClient {
    pub fn new(config: ClientConfig) -> ClientResult<Self> {
        let ClientConfig {
            base_url,
            auth,
            extra_headers,
            connect_timeout,
            request_timeout,
        } = config;

        let base_url = parse_base_url(&base_url)?;
        let extra_headers = build_extra_headers(extra_headers)?;
        let headers = merge_auth(&extra_headers, auth)?;
        let http = reqwest::Client::builder()
            .connect_timeout(connect_timeout)
            .build()?;

        Ok(Self {
            http,
            base_url: Arc::new(base_url),
            extra_headers: Arc::new(extra_headers),
            headers: Arc::new(headers),
            request_timeout,
        })
    }

    pub fn from_url(base_url: impl Into<String>) -> ClientResult<Self> {
        Self::new(ClientConfig::new(base_url))
    }

    pub fn with_auth(&self, auth: ClientAuth) -> ClientResult<Self> {
        Ok(Self {
            http: self.http.clone(),
            base_url: Arc::clone(&self.base_url),
            extra_headers: Arc::clone(&self.extra_headers),
            headers: Arc::new(merge_auth(&self.extra_headers, auth)?),
            request_timeout: self.request_timeout,
        })
    }

    #[must_use]
    pub fn base_url(&self) -> &Url {
        &self.base_url
    }

    pub async fn health(&self) -> ClientResult<HealthResponse> {
        let url = self.endpoint(&["v1", "health"])?;
        send_json(self.request(Method::GET, url)).await
    }

    pub async fn me(&self) -> ClientResult<Actor> {
        let url = self.endpoint(&["v1", "me"])?;
        send_json(self.request(Method::GET, url)).await
    }

    pub async fn facets(&self) -> ClientResult<VaultFacets> {
        let url = self.endpoint(&["v1", "facets"])?;
        send_json(self.request(Method::GET, url)).await
    }

    pub async fn list_plugins(&self) -> ClientResult<Vec<PluginInfo>> {
        let url = self.endpoint(&["v1", "plugins"])?;
        send_json(self.request(Method::GET, url)).await
    }

    pub async fn update_plugin(
        &self,
        plugin_id: &str,
        request: &UpdatePluginRequest,
    ) -> ClientResult<PluginInfo> {
        let url = self.endpoint(&["v1", "plugins", plugin_id])?;
        send_json(self.request(Method::PATCH, url).json(request)).await
    }

    pub async fn run_plugin_action(
        &self,
        plugin_id: &str,
        action: &str,
        input: &serde_json::Value,
    ) -> ClientResult<PluginActionResponse> {
        let url = self.endpoint(&["v1", "plugins", plugin_id, "actions", action])?;
        let body = PluginActionRequest {
            input: input.clone(),
        };
        let request = self
            .request(Method::POST, url)
            .timeout(self.request_timeout.max(MIN_ACTION_TIMEOUT));
        send_json(request.json(&body)).await
    }

    pub async fn create_item(&self, req: &CreateItemRequest) -> ClientResult<ItemDetail> {
        let url = self.endpoint(&["v1", "items"])?;
        send_json(self.request(Method::POST, url).json(req)).await
    }

    pub async fn create_item_with_files(
        &self,
        req: &CreateItemRequest,
        files: Vec<UploadFile>,
    ) -> ClientResult<ItemDetail> {
        let url = self.endpoint(&["v1", "items"])?;
        let form = multipart_form(req, files)?;
        send_json(self.request(Method::POST, url).multipart(form)).await
    }

    pub async fn list_items(&self, params: &ListItemsParams) -> ClientResult<Page<ItemSummary>> {
        let mut url = self.endpoint(&["v1", "items"])?;
        params.append_to(&mut url);
        send_json(self.request(Method::GET, url)).await
    }

    pub async fn get_item(&self, id: &str) -> ClientResult<ItemDetail> {
        let url = self.endpoint(&["v1", "items", id])?;
        send_json(self.request(Method::GET, url)).await
    }

    pub async fn update_item(
        &self,
        id: &str,
        req: &UpdateItemRequest,
    ) -> ClientResult<ItemSummary> {
        let url = self.endpoint(&["v1", "items", id])?;
        send_json(self.request(Method::PATCH, url).json(req)).await
    }

    pub async fn delete_item(&self, id: &str) -> ClientResult<()> {
        let url = self.endpoint(&["v1", "items", id])?;
        send_empty(self.request(Method::DELETE, url)).await
    }

    pub async fn hard_delete_item(&self, id: &str) -> ClientResult<()> {
        let mut url = self.endpoint(&["v1", "items", id])?;
        url.query_pairs_mut().append_pair("hard", "true");
        send_empty(self.request(Method::DELETE, url)).await
    }

    pub async fn empty_trash(&self) -> ClientResult<EmptyTrashResponse> {
        let url = self.endpoint(&["v1", "trash"])?;
        send_json(self.request(Method::DELETE, url)).await
    }

    pub async fn restore_item(&self, id: &str) -> ClientResult<ItemSummary> {
        let url = self.endpoint(&["v1", "items", id, "restore"])?;
        send_json(self.request(Method::POST, url)).await
    }

    pub async fn reprocess_item(
        &self,
        id: &str,
        plugin_id: Option<&str>,
    ) -> ClientResult<ItemSummary> {
        let url = self.endpoint(&["v1", "items", id, "reprocess"])?;
        let body = ReprocessRequest {
            plugin_id: plugin_id.map(str::to_string),
        };
        send_json(self.request(Method::POST, url).json(&body)).await
    }

    pub async fn bulk_reprocess_items(
        &self,
        request: &BulkReprocessRequest,
    ) -> ClientResult<BulkReprocessResponse> {
        let url = self.endpoint(&["v1", "items", "reprocess"])?;
        send_json(self.request(Method::POST, url).json(request)).await
    }

    pub async fn get_blob(
        &self,
        id: &str,
        if_none_match: Option<&str>,
    ) -> ClientResult<BlobResponse> {
        let url = self.endpoint(&["v1", "blobs", id])?;
        let mut builder = self.request(Method::GET, url);
        if let Some(etag) = if_none_match {
            let value = HeaderValue::from_str(etag).map_err(|err| ClientError::InvalidHeader {
                name: IF_NONE_MATCH.as_str().to_string(),
                message: err.to_string(),
            })?;
            builder = builder.header(IF_NONE_MATCH, value);
        }

        let response = builder.send().await?;
        let etag = header_string(&response, &ETAG);
        if response.status() == StatusCode::NOT_MODIFIED {
            return Ok(BlobResponse::NotModified { etag });
        }

        let response = ensure_success(response).await?;
        let content_type = header_string(&response, &CONTENT_TYPE)
            .unwrap_or_else(|| DEFAULT_BLOB_MIME.to_string());
        let filename = response
            .headers()
            .get(CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok())
            .and_then(filename_from_content_disposition);
        let bytes = response.bytes().await?;

        Ok(BlobResponse::Found(BlobDownload {
            bytes,
            content_type,
            etag,
            filename,
        }))
    }

    pub async fn list_collections(&self) -> ClientResult<Vec<CollectionSummary>> {
        let url = self.endpoint(&["v1", "collections"])?;
        send_json(self.request(Method::GET, url)).await
    }

    pub async fn create_collection(
        &self,
        req: &CreateCollectionRequest,
    ) -> ClientResult<CollectionSummary> {
        let url = self.endpoint(&["v1", "collections"])?;
        send_json(self.request(Method::POST, url).json(req)).await
    }

    pub async fn update_collection(
        &self,
        id: &str,
        req: &UpdateCollectionRequest,
    ) -> ClientResult<CollectionSummary> {
        let url = self.endpoint(&["v1", "collections", id])?;
        send_json(self.request(Method::PATCH, url).json(req)).await
    }

    pub async fn delete_collection(&self, id: &str) -> ClientResult<()> {
        let url = self.endpoint(&["v1", "collections", id])?;
        send_empty(self.request(Method::DELETE, url)).await
    }

    pub async fn add_item_to_collection(
        &self,
        collection_id: &str,
        item_id: &str,
    ) -> ClientResult<()> {
        let url = self.endpoint(&["v1", "collections", collection_id, "items"])?;
        let body = AddCollectionItemRequest {
            item_id: item_id.to_string(),
        };
        send_empty(self.request(Method::POST, url).json(&body)).await
    }

    pub async fn remove_item_from_collection(
        &self,
        collection_id: &str,
        item_id: &str,
    ) -> ClientResult<()> {
        let url = self.endpoint(&["v1", "collections", collection_id, "items", item_id])?;
        send_empty(self.request(Method::DELETE, url)).await
    }

    pub async fn subscribe_events(&self) -> ClientResult<EventStream> {
        let url = self.endpoint(&["v1", "events"])?;
        let response = self
            .http
            .get(url)
            .headers(HeaderMap::clone(&self.headers))
            .header(ACCEPT, EVENT_STREAM_MIME)
            .send()
            .await?;
        let response = ensure_success(response).await?;

        let content_type = header_string(&response, &CONTENT_TYPE).unwrap_or_default();
        if !content_type
            .to_ascii_lowercase()
            .starts_with(EVENT_STREAM_MIME)
        {
            return Err(ClientError::Stream(format!(
                "expected `{EVENT_STREAM_MIME}` response, got `{content_type}`"
            )));
        }

        Ok(EventStream::new(response.bytes_stream()))
    }

    fn endpoint(&self, segments: &[&str]) -> ClientResult<Url> {
        build_endpoint(&self.base_url, segments)
    }

    fn request(&self, method: Method, url: Url) -> RequestBuilder {
        self.http
            .request(method, url)
            .headers(HeaderMap::clone(&self.headers))
            .timeout(self.request_timeout)
    }
}

fn parse_base_url(raw: &str) -> ClientResult<Url> {
    let mut url = Url::parse(raw.trim())
        .map_err(|err| ClientError::InvalidBaseUrl(format!("{raw}: {err}")))?;

    if !matches!(url.scheme(), "http" | "https") {
        return Err(ClientError::InvalidBaseUrl(format!(
            "{raw}: unsupported scheme `{}`, expected http or https",
            url.scheme()
        )));
    }
    if url.cannot_be_a_base() || url.host().is_none() {
        return Err(ClientError::InvalidBaseUrl(format!("{raw}: missing host")));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(ClientError::InvalidBaseUrl(format!(
            "{raw}: base url must not contain a query or fragment"
        )));
    }

    let trimmed = url.path().trim_end_matches('/').to_string();
    url.set_path(&trimmed);
    Ok(url)
}

fn build_endpoint(base: &Url, segments: &[&str]) -> ClientResult<Url> {
    if let Some(invalid) = segments
        .iter()
        .find(|segment| matches!(**segment, "" | "." | ".."))
    {
        return Err(ClientError::InvalidPathSegment((*invalid).to_string()));
    }

    let mut url = base.clone();
    url.path_segments_mut()
        .map_err(|()| ClientError::InvalidBaseUrl(format!("{base}: cannot be a base url")))?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

fn merge_auth(extra_headers: &HeaderMap, auth: ClientAuth) -> ClientResult<HeaderMap> {
    let mut headers = extra_headers.clone();
    auth.apply_to(&mut headers)?;
    Ok(headers)
}

fn multipart_form(req: &CreateItemRequest, files: Vec<UploadFile>) -> ClientResult<Form> {
    let metadata = serde_json::to_string(req)
        .map_err(|err| ClientError::Decode(format!("failed to encode metadata: {err}")))?;
    let mut form = Form::new().part("metadata", Part::text(metadata).mime_str(JSON_MIME)?);

    for file in files {
        let length = file.bytes.len() as u64;
        let mut part = Part::stream_with_length(file.bytes, length)
            .mime_str(&file.mime_type)
            .map_err(|err| ClientError::InvalidHeader {
                name: CONTENT_TYPE.as_str().to_string(),
                message: format!("invalid mime type `{}`: {err}", file.mime_type),
            })?;
        if let Some(filename) = file.filename {
            part = part.file_name(filename);
        }
        form = form.part("file", part);
    }

    Ok(form)
}

fn header_string(response: &Response, name: &reqwest::header::HeaderName) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

async fn ensure_success(response: Response) -> ClientResult<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.bytes().await?;
    Err(ClientError::from_api_response(status, &body))
}

async fn send_json<T: DeserializeOwned>(builder: RequestBuilder) -> ClientResult<T> {
    let response = ensure_success(builder.send().await?).await?;
    let body = response.bytes().await?;
    serde_json::from_slice(&body).map_err(|err| ClientError::Decode(err.to_string()))
}

async fn send_empty(builder: RequestBuilder) -> ClientResult<()> {
    ensure_success(builder.send().await?).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_never_leave_the_normalized_base_url() {
        let cases = [
            ("http://localhost:7420", "http://localhost:7420"),
            ("http://localhost:7420/api//", "http://localhost:7420/api"),
            (" https://vault.example.com/ ", "https://vault.example.com"),
        ];
        for (raw, expected) in cases {
            let base = parse_base_url(raw).unwrap();
            assert_eq!(
                build_endpoint(&base, &["v1", "items", "../a%2f?b#c"])
                    .unwrap()
                    .as_str(),
                format!("{expected}/v1/items/..%2Fa%252f%3Fb%23c")
            );
            for segment in ["", ".", ".."] {
                let err = build_endpoint(&base, &["v1", "items", segment]).unwrap_err();
                assert!(
                    matches!(&err, ClientError::InvalidPathSegment(s) if s == segment),
                    "{segment:?}: {err:?}"
                );
            }
        }
    }

    #[test]
    fn unusable_base_urls_are_rejected() {
        for raw in [
            "not a url",
            "localhost:7420",
            "ftp://localhost",
            "http://localhost/?token=x",
            "http://localhost/#top",
        ] {
            let err = MimirClient::from_url(raw).unwrap_err();
            assert!(
                matches!(err, ClientError::InvalidBaseUrl(_)),
                "{raw:?}: {err:?}"
            );
        }
    }

    #[test]
    fn switching_auth_replaces_credentials_and_keeps_extra_headers() {
        let values = |client: &MimirClient, name: &str| {
            client
                .headers
                .get_all(name)
                .iter()
                .map(|value| value.to_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        let alice = MimirClient::new(
            ClientConfig::new("http://localhost")
                .with_header("x-tag", "a")
                .with_header("x-tag", "b")
                .with_header("x-user", "guest")
                .with_auth(ClientAuth::header("x-user", "alice")),
        )
        .unwrap();
        let bearer = alice.with_auth(ClientAuth::bearer("t")).unwrap();
        let anonymous = bearer.with_auth(ClientAuth::None).unwrap();

        for (client, user, authorization) in [
            (&alice, "alice", None),
            (&bearer, "guest", Some("Bearer t")),
            (&anonymous, "guest", None),
        ] {
            assert_eq!(values(client, "x-tag"), ["a", "b"]);
            assert_eq!(values(client, "x-user"), [user]);
            assert_eq!(
                values(client, "authorization"),
                authorization.into_iter().collect::<Vec<_>>()
            );
        }
    }
}
