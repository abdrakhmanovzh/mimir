use std::collections::HashMap;
use std::io::Cursor;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use mimir_plugin_rt::{
    BlobData, BlobWriteRequest, DefaultHostBridge, HookContext, HostBridge, ItemsSearchRequest,
    PluginActionContext, PluginError, PluginRegistry, PluginResult, RuntimeConfig,
};
use mimir_protocol::{
    BlobRole, BlobSummary, ItemDetail, ItemStatus, ItemSummary, JobStage, Page, Visibility,
};
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const PLUGIN_ID: &str = "probe";

fn hook_context() -> HookContext {
    HookContext {
        item: ItemSummary {
            id: "item-1".into(),
            owner_id: "alice".into(),
            source_url: None,
            raw_text: None,
            user_note: None,
            user_title: None,
            user_category: None,
            user_tags: vec![],
            removed_tags: vec![],
            visibility: Visibility::Private,
            status: ItemStatus::Pending,
            resolved_kind: "unknown".into(),
            resolved_title: None,
            resolved_summary: None,
            resolved_category: None,
            resolved_tags: vec![],
            preview_blob_id: None,
            preview_width: None,
            preview_height: None,
            created_at: 1_000,
            updated_at: 1_000,
        },
        blobs: vec![],
        enrichments: vec![],
        collections: vec![],
    }
}

struct Probe<'a> {
    permissions: &'a [&'a str],
    allowed_hosts: &'a [&'a str],
    config: RuntimeConfig,
    host: Arc<dyn HostBridge>,
}

impl Default for Probe<'_> {
    fn default() -> Self {
        Self {
            permissions: &[],
            allowed_hosts: &[],
            config: RuntimeConfig::default(),
            host: Arc::new(DefaultHostBridge),
        }
    }
}

impl Probe<'_> {
    async fn run(self, body: &str) -> PluginResult<Value> {
        let dir = tempdir().unwrap();
        let plugin_dir = dir.path().join(PLUGIN_ID);
        std::fs::create_dir_all(&plugin_dir).unwrap();
        let mut permissions = vec!["items.enrich"];
        permissions.extend(self.permissions);
        let manifest = json!({
            "id": PLUGIN_ID,
            "name": "Probe",
            "version": "0.1.0",
            "target": "server",
            "hooks": ["item.extract"],
            "permissions": permissions,
            "allowed_hosts": self.allowed_hosts,
        });
        std::fs::write(plugin_dir.join("mimir-plugin.json"), manifest.to_string()).unwrap();
        std::fs::write(
            plugin_dir.join("init.luau"),
            format!("return {{ [\"item.extract\"] = function(ctx)\n{body}\nend }}"),
        )
        .unwrap();

        let registry = PluginRegistry::load(
            RuntimeConfig {
                plugin_dirs: vec![dir.path().to_path_buf()],
                ..self.config
            },
            self.host,
        )?;
        let output = registry
            .run_enrichment_hook(PLUGIN_ID, JobStage::Extract, &hook_context())
            .await?;
        Ok(output.unwrap_or_default().data)
    }
}

struct TestServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
}

impl TestServer {
    async fn start(routes: Vec<(&'static str, Vec<u8>)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let routes: HashMap<&'static str, Vec<u8>> = routes.into_iter().collect();

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (head, body) = read_request(&mut stream).await;
                let path = head.split(' ').nth(1).unwrap_or_default().to_string();
                log.lock().unwrap().push(head.to_ascii_lowercase());
                let reply = if path == "/echo" {
                    response("200 OK", &[], &body)
                } else {
                    routes
                        .get(path.as_str())
                        .cloned()
                        .unwrap_or_else(|| response("404 Not Found", &[], b""))
                };
                let _ = stream.write_all(&reply).await;
                let _ = stream.shutdown().await;
            }
        });

        Self { addr, requests }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

async fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let mut received = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        if let Some(end) = received.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&received[..end]).into_owned();
            let length = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, value)| value.trim().parse().unwrap());
            if received.len() >= end + 4 + length {
                return (head, received[end + 4..].to_vec());
            }
        }
        let read = stream.read(&mut buffer).await.unwrap();
        if read == 0 {
            return (String::new(), Vec::new());
        }
        received.extend_from_slice(&buffer[..read]);
    }
}

fn response(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

fn chunked_response(chunk: &[u8], count: usize) -> Vec<u8> {
    let mut bytes =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
    for _ in 0..count {
        bytes.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
        bytes.extend_from_slice(chunk);
        bytes.extend_from_slice(b"\r\n");
    }
    bytes.extend_from_slice(b"0\r\n\r\n");
    bytes
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, Rgb([10, 200, 90])))
        .write_to(&mut output, ImageFormat::Png)
        .unwrap();
    output.into_inner()
}

#[derive(Default)]
struct BlobHost {
    stored: Option<BlobData>,
    reads: Mutex<Vec<(String, String)>>,
    writes: Mutex<Vec<(String, BlobWriteRequest)>>,
}

impl BlobHost {
    fn with_blob(bytes: Vec<u8>) -> Self {
        Self {
            stored: Some(BlobData {
                summary: BlobSummary {
                    id: "blob-1".into(),
                    item_id: "item-1".into(),
                    role: BlobRole::Original,
                    mime_type: "image/png".into(),
                    byte_size: bytes.len() as u64,
                    sha256: "abc".into(),
                    filename: None,
                    width: None,
                    height: None,
                    created_at: 1_000,
                },
                bytes,
            }),
            ..Self::default()
        }
    }
}

#[async_trait]
impl HostBridge for BlobHost {
    async fn blob_read(&self, owner_id: &str, blob_id: &str) -> PluginResult<Option<BlobData>> {
        self.reads
            .lock()
            .unwrap()
            .push((owner_id.to_string(), blob_id.to_string()));
        Ok(self
            .stored
            .as_ref()
            .filter(|blob| blob.summary.id == blob_id)
            .cloned())
    }

    async fn blob_write(&self, owner_id: &str, req: BlobWriteRequest) -> PluginResult<BlobSummary> {
        let summary = BlobSummary {
            id: "blob-2".into(),
            item_id: req.item_id.clone(),
            role: req.role,
            mime_type: req.mime_type.clone(),
            byte_size: req.bytes.len() as u64,
            sha256: "def".into(),
            filename: req.filename.clone(),
            width: req.width,
            height: req.height,
            created_at: 2_000,
        };
        self.writes
            .lock()
            .unwrap()
            .push((owner_id.to_string(), req));
        Ok(summary)
    }
}

#[derive(Default)]
struct ItemsHost {
    searches: Mutex<Vec<(String, ItemsSearchRequest)>>,
}

#[async_trait]
impl HostBridge for ItemsHost {
    async fn items_search(
        &self,
        owner_id: &str,
        req: ItemsSearchRequest,
    ) -> PluginResult<Page<ItemSummary>> {
        let is_last = req.cursor.is_some();
        self.searches
            .lock()
            .unwrap()
            .push((owner_id.to_string(), req));
        Ok(Page {
            items: vec![hook_context().item],
            next_cursor: (!is_last).then(|| "next".to_string()),
        })
    }

    async fn items_get(&self, owner_id: &str, item_id: &str) -> PluginResult<Option<ItemDetail>> {
        let summary = hook_context().item;
        let is_found = summary.owner_id == owner_id && summary.id == item_id;
        Ok(is_found.then_some(ItemDetail {
            summary,
            blobs: vec![],
            enrichments: vec![],
        }))
    }
}

fn denied_permission(result: PluginResult<Value>) -> String {
    match result {
        Err(PluginError::PermissionDenied { permission, .. }) => permission,
        other => panic!("expected a permission error, got {other:?}"),
    }
}

fn runtime_message(result: PluginResult<Value>) -> String {
    match result {
        Err(PluginError::Runtime { message, .. }) => message,
        other => panic!("expected a runtime error, got {other:?}"),
    }
}

#[tokio::test]
async fn permissions_gate_network_blob_and_item_apis() {
    let net_get = Probe::default()
        .run(r#"mimir.http.get("https://example.com")"#)
        .await;
    let net_req = Probe::default()
        .run(r#"mimir.http.request({ url = "https://example.com" })"#)
        .await;
    let blob_read = Probe {
        permissions: &["blobs.write"],
        ..Probe::default()
    }
    .run(r#"mimir.blobs.read("blob-1")"#)
    .await;
    let blob_write = Probe {
        permissions: &["blobs.read"],
        ..Probe::default()
    }
    .run(r#"mimir.blobs.write({ mime_type = "image/png", bytes = "x" })"#)
    .await;

    assert_eq!(denied_permission(net_get), "network");
    assert_eq!(denied_permission(net_req), "network");
    assert_eq!(denied_permission(blob_read), "blobs.read");
    assert_eq!(denied_permission(blob_write), "blobs.write");
    for call in ["mimir.items.search()", r#"mimir.items.get("item-1")"#] {
        let denied = Probe {
            permissions: &["items.write"],
            host: Arc::new(ItemsHost::default()),
            ..Probe::default()
        }
        .run(call)
        .await;
        assert_eq!(denied_permission(denied), "items.read", "{call}");
    }
}

#[tokio::test]
async fn items_search_and_get_are_bound_to_the_owner_and_clamp_the_limit() {
    let host = Arc::new(ItemsHost::default());
    let data = Probe {
        permissions: &["items.read"],
        host: Arc::clone(&host) as Arc<dyn HostBridge>,
        ..Probe::default()
    }
    .run(
        r#"local first = mimir.items.search()
        local last = mimir.items.search({ q = "tag:rust", limit = 500, cursor = first.next_cursor })
        mimir.items.search({ limit = 0 })
        local item = mimir.items.get("item-1")
        return { data = {
            ids = { first.items[1].id, last.items[1].id },
            is_last = last.next_cursor == nil,
            item = { id = item.id, enrichments = item.enrichments },
            is_missing = mimir.items.get("item-2") == nil,
        } }"#,
    )
    .await
    .unwrap();

    assert_eq!(
        data,
        json!({
            "ids": ["item-1", "item-1"],
            "is_last": true,
            "item": { "id": "item-1", "enrichments": [] },
            "is_missing": true,
        })
    );
    let search = |query: &str, limit: u32, cursor: Option<&str>| {
        let request = ItemsSearchRequest {
            query: query.to_string(),
            limit,
            cursor: cursor.map(str::to_string),
        };
        ("alice".to_string(), request)
    };
    assert_eq!(
        *host.searches.lock().unwrap(),
        [
            search("", 50, None),
            search("tag:rust", 100, Some("next")),
            search("", 1, None),
        ]
    );
}

#[tokio::test]
async fn http_round_trips_headers_head_and_arbitrary_binary_bodies() {
    let server = TestServer::start(vec![
        (
            "/page",
            response("201 Created", &[("X-Custom-Header", "Value")], b"hello"),
        ),
        (
            "/big",
            b"HTTP/1.1 200 OK\r\nContent-Length: 99999999\r\nConnection: close\r\n\r\n".to_vec(),
        ),
    ])
    .await;

    let data = Probe {
        permissions: &["network.local"],
        ..Probe::default()
    }
    .run(&format!(
        r#"local page = mimir.http.get("{page}")
        local head = mimir.http.head("{big}")
        local bytes = {{}}
        for value = 0, 255 do
            table.insert(bytes, string.char(value))
        end
        local payload = table.concat(bytes)
        local echo = mimir.http.request({{ url = "{echo}", method = "post", body = payload }})
        return {{ data = {{
            status = page.status,
            url = page.url,
            header = page.headers["x-custom-header"],
            head_len = head.headers["content-length"],
            head_body = head.body,
            binary_len = #echo.body,
            binary_eq = echo.body == payload,
        }} }}"#,
        page = server.url("/page"),
        big = server.url("/big"),
        echo = server.url("/echo"),
    ))
    .await
    .unwrap();

    assert_eq!(
        data,
        json!({
            "status": 201,
            "url": server.url("/page"),
            "header": "Value",
            "head_len": "99999999",
            "head_body": "",
            "binary_len": 256,
            "binary_eq": true,
        })
    );
}

#[tokio::test]
async fn http_enforces_allowed_hosts_including_redirects() {
    let blocked_target = TestServer::start(vec![("/", response("200 OK", &[], b"secret"))]).await;
    let localhost_location = format!("http://localhost:{}/", blocked_target.addr.port());
    let server = TestServer::start(vec![
        (
            "/start",
            response("301 Moved", &[("Location", "/end")], b""),
        ),
        ("/end", response("200 OK", &[], b"arrived")),
        (
            "/redir-host",
            response("302 Found", &[("Location", &localhost_location)], b""),
        ),
    ])
    .await;

    let ok_redirect = Probe {
        permissions: &["network.local"],
        allowed_hosts: &["127.0.0.1"],
        ..Probe::default()
    }
    .run(&format!(
        r#"local res = mimir.http.get("{}")
        return {{ data = {{ url = res.url, body = res.body }} }}"#,
        server.url("/start")
    ))
    .await
    .unwrap();
    assert_eq!(
        ok_redirect,
        json!({ "url": server.url("/end"), "body": "arrived" })
    );

    let off_list = Probe {
        permissions: &["network.local"],
        allowed_hosts: &["example.com"],
        ..Probe::default()
    }
    .run(&format!(r#"mimir.http.get("{}")"#, blocked_target.url("/")))
    .await;
    assert!(
        runtime_message(off_list).contains("not in allowed_hosts: 127.0.0.1")
            && blocked_target.requests().is_empty()
    );

    let redir_off_list = Probe {
        permissions: &["network.local"],
        allowed_hosts: &["127.0.0.1"],
        ..Probe::default()
    }
    .run(&format!(
        r#"mimir.http.get("{}")"#,
        server.url("/redir-host")
    ))
    .await;
    assert!(
        runtime_message(redir_off_list).contains("not in allowed_hosts: localhost")
            && blocked_target.requests().is_empty()
    );
}

#[tokio::test]
async fn http_enforces_redirect_schemes_limits_and_credential_stripping() {
    let target = TestServer::start(vec![("/", response("200 OK", &[], b"ok"))]).await;
    let server = TestServer::start(vec![
        (
            "/redir-file",
            response("302 Found", &[("Location", "file:///etc/passwd")], b""),
        ),
        (
            "/loop",
            response("302 Found", &[("Location", "/loop")], b""),
        ),
        (
            "/cross",
            response("302 Found", &[("Location", &target.url("/"))], b""),
        ),
    ])
    .await;

    let bad_scheme = Probe {
        permissions: &["network.local"],
        ..Probe::default()
    }
    .run(&format!(
        r#"mimir.http.get("{}")"#,
        server.url("/redir-file")
    ))
    .await;
    assert!(runtime_message(bad_scheme).contains("unsupported url scheme: file"));

    let loop_err = Probe {
        permissions: &["network.local"],
        config: RuntimeConfig {
            http_max_redirects: 2,
            ..RuntimeConfig::default()
        },
        ..Probe::default()
    }
    .run(&format!(r#"mimir.http.get("{}")"#, server.url("/loop")))
    .await;
    assert!(runtime_message(loop_err).contains("limit of 2 redirects"));

    Probe {
        permissions: &["network.local"],
        ..Probe::default()
    }
    .run(&format!(
        r#"mimir.http.get("{}", {{ headers = {{
            Authorization = "Bearer secret", Cookie = "sid=1", ["X-Trace"] = "keep",
        }} }})"#,
        server.url("/cross")
    ))
    .await
    .unwrap();
    let forwarded = target.requests().remove(0);
    assert!(
        !forwarded.contains("bearer secret")
            && !forwarded.contains("sid=1")
            && forwarded.contains("x-trace: keep")
    );
}

#[tokio::test]
async fn http_sends_nothing_to_the_redirect_target_when_redirects_are_off() {
    let target = TestServer::start(vec![("/", response("200 OK", &[], b"ok"))]).await;
    let server = TestServer::start(vec![(
        "/moved",
        response(
            "307 Temporary Redirect",
            &[("Location", &target.url("/"))],
            b"",
        ),
    )])
    .await;
    let post = |follow_redirects: &str| {
        let script = format!(
            r#"return {{ data = mimir.http.request({{
                url = "{}", method = "POST", body = "private", {follow_redirects}
                headers = {{ ["x-goog-api-key"] = "sk-secret" }},
            }}).status }}"#,
            server.url("/moved")
        );
        async move {
            Probe {
                permissions: &["network.local"],
                ..Probe::default()
            }
            .run(&script)
            .await
        }
    };

    let stopped = post("follow_redirects = false,").await;
    assert!(runtime_message(stopped).contains("limit of 0 redirects"));
    assert_eq!(target.requests(), Vec::<String>::new());

    for follow_redirects in ["", "follow_redirects = true,"] {
        assert_eq!(post(follow_redirects).await.unwrap(), json!(200));
    }
    assert_eq!(target.requests().len(), 2);
}

#[tokio::test]
async fn http_reaches_private_targets_only_with_the_local_network_permission() {
    let server = TestServer::start(vec![("/", response("200 OK", &[], b"ok"))]).await;
    let targets = [
        server.url("/"),
        "http://localhost:9/".to_string(),
        "http://[::ffff:127.0.0.1]/".to_string(),
        "http://2130706433/".to_string(),
    ];

    for target in targets {
        let result = Probe {
            permissions: &["network"],
            ..Probe::default()
        }
        .run(&format!(r#"mimir.http.get("{target}")"#))
        .await;
        assert!(
            runtime_message(result).contains("private or reserved address"),
            "failed to block {target}"
        );
    }
    assert_eq!(server.requests(), Vec::<String>::new());

    for permissions in [&["network.local"][..], &["network", "network.local"]] {
        let status = Probe {
            permissions,
            ..Probe::default()
        }
        .run(&format!(
            r#"return {{ data = mimir.http.get("{}").status }}"#,
            server.url("/")
        ))
        .await
        .unwrap();
        assert_eq!(status, json!(200), "{permissions:?}");
    }
}

#[tokio::test]
async fn http_enforces_response_size_limits_and_timeouts() {
    let server = TestServer::start(vec![
        ("/advertised", response("200 OK", &[], &vec![b'x'; 2048])),
        ("/chunked-big", chunked_response(&[b'x'; 64], 32)),
        ("/chunked-exact", chunked_response(&[b'x'; 50], 2)),
    ])
    .await;
    let stalled = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stalled_url = format!("http://{}/", stalled.local_addr().unwrap());

    let advertised = Probe {
        permissions: &["network.local"],
        config: RuntimeConfig {
            http_max_response_bytes: 1024,
            ..RuntimeConfig::default()
        },
        ..Probe::default()
    }
    .run(&format!(
        r#"mimir.http.get("{}", {{ max_bytes = 999999 }})"#,
        server.url("/advertised")
    ))
    .await;
    assert!(runtime_message(advertised).contains("exceeds the 1024 byte limit"));

    let streamed = Probe {
        permissions: &["network.local"],
        ..Probe::default()
    }
    .run(&format!(
        r#"mimir.http.get("{}", {{ max_bytes = 100 }})"#,
        server.url("/chunked-big")
    ))
    .await;
    assert!(runtime_message(streamed).contains("exceeds the 100 byte limit"));

    let exact = Probe {
        permissions: &["network.local"],
        ..Probe::default()
    }
    .run(&format!(
        r#"return {{ data = #mimir.http.get("{}", {{ max_bytes = 100 }}).body }}"#,
        server.url("/chunked-exact")
    ))
    .await
    .unwrap();
    assert_eq!(exact, json!(100));

    let timed_out = Probe {
        permissions: &["network.local"],
        config: RuntimeConfig {
            http_timeout: Duration::from_millis(50),
            ..RuntimeConfig::default()
        },
        ..Probe::default()
    }
    .run(&format!(
        r#"local ok, err = pcall(mimir.http.get, "{stalled_url}", {{ timeout_ms = 60000 }})
        return {{ data = {{ ok = ok, timed_out = string.find(tostring(err), "timed out after 50 ms", 1, true) ~= nil }} }}"#
    ))
    .await
    .unwrap();
    assert_eq!(timed_out, json!({ "ok": false, "timed_out": true }));
}

#[tokio::test]
async fn plugin_actions_may_wait_longer_for_http_than_item_hooks() {
    let stalled = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dir = tempdir().unwrap();
    let plugin_dir = dir.path().join(PLUGIN_ID);
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let manifest = json!({
        "id": PLUGIN_ID,
        "name": "Probe",
        "version": "0.1.0",
        "target": "server",
        "hooks": ["plugin.action"],
        "permissions": ["network.local"],
    });
    std::fs::write(plugin_dir.join("mimir-plugin.json"), manifest.to_string()).unwrap();
    std::fs::write(
        plugin_dir.join("init.luau"),
        format!(
            r#"return {{ ["plugin.action"] = function(ctx)
                local _, err = pcall(mimir.http.get, "http://{}/", {{ timeout_ms = ctx.input }})
                return string.match(tostring(err), "timed out after %d+ ms")
            end }}"#,
            stalled.local_addr().unwrap()
        ),
    )
    .unwrap();
    let registry = PluginRegistry::load(
        RuntimeConfig {
            plugin_dirs: vec![dir.path().to_path_buf()],
            async_timeout: Duration::from_millis(10),
            http_timeout: Duration::from_millis(10),
            ..RuntimeConfig::default()
        },
        Arc::new(DefaultHostBridge),
    )
    .unwrap();

    let context = PluginActionContext {
        action: "wait".into(),
        input: json!(60),
        collections: vec![],
    };
    let waited = registry
        .run_action_hook(PLUGIN_ID, "alice", &context)
        .await
        .unwrap();
    assert_eq!(waited, json!("timed out after 60 ms"));
}

#[tokio::test]
async fn html_extract_binding_resolves_metadata_and_tolerates_invalid_utf8() {
    let data = Probe::default()
        .run(
            r#"local page = mimir.html.extract([[
                <meta property="og:title" content="Graph">
                <link rel="canonical" href="/post">
                <meta property="og:image" content="/cover.png">
                <nav>Menu</nav><p>Body text</p>
            ]], "https://example.com/a/b")
            local latin = mimir.html.extract("<p>caf\xe9</p>")
            return { data = {
                title = page.title, canonical_url = page.canonical_url,
                og_image = page.og_image, text = page.text,
                author_is_nil = page.author == nil,
                latin = latin.text,
            } }"#,
        )
        .await
        .unwrap();

    assert_eq!(
        data,
        json!({
            "title": "Graph",
            "canonical_url": "https://example.com/post",
            "og_image": "https://example.com/cover.png",
            "text": "Body text",
            "author_is_nil": true,
            "latin": "caf\u{fffd}",
        })
    );
}

#[tokio::test]
async fn image_and_blob_bindings_enforce_scope_reject_original_and_preserve_binary() {
    let host = Arc::new(BlobHost::with_blob(png(300, 150)));

    let data = Probe {
        permissions: &["blobs.read", "blobs.write"],
        host: Arc::clone(&host) as Arc<dyn HostBridge>,
        ..Probe::default()
    }
    .run(
        r#"local missing = mimir.blobs.read("missing") == nil
        local blob = mimir.blobs.read("blob-1")
        local source = mimir.image.inspect(blob.bytes)
        local thumb = mimir.image.thumbnail(blob.bytes, {
            max_width = 30, max_height = 30, format = "webp",
        })
        local ok_bad_img = pcall(mimir.image.inspect, "not an image")
        local ok_bad_fmt = pcall(mimir.image.thumbnail, "", { format = "bmp" })
        local ok_orig = pcall(mimir.blobs.write, {
            role = "original", mime_type = "image/png", bytes = "x",
        })
        mimir.blobs.write({
            item_id = "someone-elses-item", owner_id = "mallory",
            mime_type = thumb.mime_type, bytes = thumb.bytes,
            filename = "preview.webp", width = thumb.width, height = thumb.height,
        })
        return { data = {
            missing = missing,
            source = source,
            thumb = mimir.image.inspect(thumb.bytes),
            ok_bad_img = ok_bad_img,
            ok_bad_fmt = ok_bad_fmt,
            ok_orig = ok_orig,
        } }"#,
    )
    .await
    .unwrap();

    assert_eq!(
        data,
        json!({
            "missing": true,
            "source": { "format": "png", "mime_type": "image/png", "width": 300, "height": 150 },
            "thumb": { "format": "webp", "mime_type": "image/webp", "width": 30, "height": 15 },
            "ok_bad_img": false,
            "ok_bad_fmt": false,
            "ok_orig": false,
        })
    );
    assert_eq!(
        *host.reads.lock().unwrap(),
        vec![
            ("alice".to_string(), "missing".to_string()),
            ("alice".to_string(), "blob-1".to_string()),
        ]
    );
    let writes = host.writes.lock().unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, "alice");
    assert_eq!(writes[0].1.item_id, "item-1");
    assert_eq!(writes[0].1.role, BlobRole::Preview);
    assert_eq!(
        (writes[0].1.width, writes[0].1.height),
        (Some(30), Some(15))
    );
}

#[tokio::test]
async fn json_round_trips_values_and_reports_what_it_cannot_convert() {
    let document = json!({
        "text": "caf\u{e9} \"quoted\"\n",
        "whole": 3,
        "fraction": 0.25,
        "flag": false,
        "nothing": null,
        "list": [1, [], { "deep": ["x"] }],
        "empty_list": [],
        "empty_map": {},
    });
    let data = Probe::default()
        .run(&format!(
            r#"local decoded = mimir.json.decode([==[{document}]==])
            local function failure(work, value)
                local ok, message = pcall(work, value)
                return if ok then "no error" else tostring(message)
            end
            local cycle = {{}}
            cycle.self = cycle
            return {{ data = {{
                round_trip = mimir.json.encode(decoded),
                whole = decoded.whole + 1,
                list_length = #decoded.list,
                scalars = mimir.json.encode({{ 1, 2.5, true, "x" }}),
                truncated = failure(mimir.json.decode, '{{"a": '),
                trailing = failure(mimir.json.decode, "1 2"),
                empty = failure(mimir.json.decode, ""),
                callback = failure(mimir.json.encode, {{ work = print }}),
                fresh_empty = mimir.json.encode({{}}),
                sorted = mimir.json.encode({{ b = 1, c = {{ z = 1, y = 2 }}, a = 3 }}),
                binary = failure(mimir.json.encode, "\xff"),
                cycle = failure(mimir.json.encode, cycle),
            }} }}"#
        ))
        .await
        .unwrap();

    let text = |field: &str| data[field].as_str().unwrap();
    let parsed = |field: &str| serde_json::from_str::<Value>(text(field)).unwrap();
    assert_eq!(parsed("round_trip"), document);
    assert_eq!(
        (&data["whole"], &data["list_length"]),
        (&json!(4), &json!(3))
    );
    assert_eq!(parsed("scalars"), json!([1, 2.5, true, "x"]));
    assert_eq!(text("fresh_empty"), "{}");
    assert_eq!(text("sorted"), r#"{"a":3,"b":1,"c":{"y":2,"z":1}}"#);
    for (field, expected) in [
        ("truncated", "invalid json"),
        ("trailing", "invalid json"),
        ("empty", "invalid json"),
        ("callback", "cannot encode as json"),
        ("binary", "cannot encode as json"),
        ("cycle", "cannot encode as json"),
    ] {
        assert!(text(field).contains(expected), "{field}: {}", text(field));
    }
}

#[tokio::test]
async fn base64_round_trips_binary_and_rejects_malformed_text() {
    let data = Probe::default()
        .run(
            r#"local bytes = {}
            for value = 0, 255 do
                table.insert(bytes, string.char(value))
            end
            local binary = table.concat(bytes)
            local encoded = mimir.base64.encode(binary)
            local rejected = {}
            for _, text in { "a", "a===", "_-==", "YQ", "Y Q==" } do
                local ok, message = pcall(mimir.base64.decode, text)
                table.insert(rejected, not ok and string.find(tostring(message), "invalid base64", 1, true) ~= nil)
            end
            return { data = {
                known = mimir.base64.encode("\xff\xd8+"),
                empty = mimir.base64.decode(mimir.base64.encode("")),
                length = #encoded,
                is_equal = mimir.base64.decode(encoded) == binary,
                rejected = rejected,
            } }"#,
        )
        .await
        .unwrap();

    assert_eq!(
        data,
        json!({
            "known": "/9gr",
            "empty": "",
            "length": 344,
            "is_equal": true,
            "rejected": [true, true, true, true, true],
        })
    );
}
