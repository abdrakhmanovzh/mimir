use std::collections::HashMap;
use std::io::Cursor;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use serde_json::{Value, json};
use sinus_plugin_rt::{
    BlobData, BlobWriteRequest, DefaultHostBridge, HookContext, HostBridge, PluginError,
    PluginRegistry, PluginResult, RuntimeConfig,
};
use sinus_protocol::{BlobRole, BlobSummary, ItemStatus, ItemSummary, JobStage, Visibility};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const PLUGIN_ID: &str = "probe";

fn local_network_config() -> RuntimeConfig {
    RuntimeConfig {
        allow_private_ips: true,
        ..RuntimeConfig::default()
    }
}

fn hook_context() -> HookContext {
    HookContext {
        item: ItemSummary {
            id: "item-1".into(),
            owner_id: "alice".into(),
            source_url: None,
            raw_text: None,
            user_note: None,
            user_tags: vec![],
            visibility: Visibility::Private,
            status: ItemStatus::Pending,
            resolved_kind: "unknown".into(),
            resolved_title: None,
            resolved_summary: None,
            resolved_category: None,
            resolved_tags: vec![],
            preview_blob_id: None,
            created_at: 1_000,
            updated_at: 1_000,
        },
        blobs: vec![],
        enrichments: vec![],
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
        std::fs::write(plugin_dir.join("sinus-plugin.json"), manifest.to_string()).unwrap();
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

struct SecretHost;

impl HostBridge for SecretHost {
    fn env_var(&self, name: &str) -> Option<String> {
        match name {
            "LLM_KEY" => Some("sk-secret".into()),
            "BLANK_KEY" => Some("  ".into()),
            _ => None,
        }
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
async fn permissions_gate_network_blob_and_ai_apis() {
    let net_get = Probe::default()
        .run(r#"sinus.http.get("https://example.com")"#)
        .await;
    let net_req = Probe::default()
        .run(r#"sinus.http.request({ url = "https://example.com" })"#)
        .await;
    let blob_read = Probe {
        permissions: &["blobs.write"],
        ..Probe::default()
    }
    .run(r#"sinus.blobs.read("blob-1")"#)
    .await;
    let blob_write = Probe {
        permissions: &["blobs.read"],
        ..Probe::default()
    }
    .run(r#"sinus.blobs.write({ mime_type = "image/png", bytes = "x" })"#)
    .await;
    let ai_call = Probe {
        permissions: &["network", "env.read"],
        ..Probe::default()
    }
    .run("sinus.ai.structured({})")
    .await;

    assert_eq!(denied_permission(net_get), "network");
    assert_eq!(denied_permission(net_req), "network");
    assert_eq!(denied_permission(blob_read), "blobs.read");
    assert_eq!(denied_permission(blob_write), "blobs.write");
    assert_eq!(denied_permission(ai_call), "ai.call");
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
        permissions: &["network"],
        config: local_network_config(),
        ..Probe::default()
    }
    .run(&format!(
        r#"local page = sinus.http.get("{page}")
        local head = sinus.http.head("{big}")
        local bytes = {{}}
        for value = 0, 255 do
            table.insert(bytes, string.char(value))
        end
        local payload = table.concat(bytes)
        local echo = sinus.http.request({{ url = "{echo}", method = "post", body = payload }})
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
        permissions: &["network"],
        allowed_hosts: &["127.0.0.1"],
        config: local_network_config(),
        ..Probe::default()
    }
    .run(&format!(
        r#"local res = sinus.http.get("{}")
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
        permissions: &["network"],
        allowed_hosts: &["example.com"],
        config: local_network_config(),
        ..Probe::default()
    }
    .run(&format!(r#"sinus.http.get("{}")"#, blocked_target.url("/")))
    .await;
    assert!(
        runtime_message(off_list).contains("not in allowed_hosts: 127.0.0.1")
            && blocked_target.requests().is_empty()
    );

    let redir_off_list = Probe {
        permissions: &["network"],
        allowed_hosts: &["127.0.0.1"],
        config: local_network_config(),
        ..Probe::default()
    }
    .run(&format!(
        r#"sinus.http.get("{}")"#,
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
        permissions: &["network"],
        config: local_network_config(),
        ..Probe::default()
    }
    .run(&format!(
        r#"sinus.http.get("{}")"#,
        server.url("/redir-file")
    ))
    .await;
    assert!(runtime_message(bad_scheme).contains("unsupported url scheme: file"));

    let loop_err = Probe {
        permissions: &["network"],
        config: RuntimeConfig {
            http_max_redirects: 2,
            ..local_network_config()
        },
        ..Probe::default()
    }
    .run(&format!(r#"sinus.http.get("{}")"#, server.url("/loop")))
    .await;
    assert!(runtime_message(loop_err).contains("limit of 2 redirects"));

    Probe {
        permissions: &["network"],
        config: local_network_config(),
        ..Probe::default()
    }
    .run(&format!(
        r#"sinus.http.get("{}", {{ headers = {{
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
async fn http_blocks_loopback_and_obfuscated_private_targets_by_default() {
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
        .run(&format!(r#"sinus.http.get("{target}")"#))
        .await;
        assert!(
            runtime_message(result).contains("private or reserved address"),
            "failed to block {target}"
        );
    }
    assert_eq!(server.requests(), Vec::<String>::new());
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
        permissions: &["network"],
        config: RuntimeConfig {
            http_max_response_bytes: 1024,
            ..local_network_config()
        },
        ..Probe::default()
    }
    .run(&format!(
        r#"sinus.http.get("{}", {{ max_bytes = 999999 }})"#,
        server.url("/advertised")
    ))
    .await;
    assert!(runtime_message(advertised).contains("exceeds the 1024 byte limit"));

    let streamed = Probe {
        permissions: &["network"],
        config: local_network_config(),
        ..Probe::default()
    }
    .run(&format!(
        r#"sinus.http.get("{}", {{ max_bytes = 100 }})"#,
        server.url("/chunked-big")
    ))
    .await;
    assert!(runtime_message(streamed).contains("exceeds the 100 byte limit"));

    let exact = Probe {
        permissions: &["network"],
        config: local_network_config(),
        ..Probe::default()
    }
    .run(&format!(
        r#"return {{ data = #sinus.http.get("{}", {{ max_bytes = 100 }}).body }}"#,
        server.url("/chunked-exact")
    ))
    .await
    .unwrap();
    assert_eq!(exact, json!(100));

    let timed_out = Probe {
        permissions: &["network"],
        config: RuntimeConfig {
            http_timeout: Duration::from_millis(50),
            ..local_network_config()
        },
        ..Probe::default()
    }
    .run(&format!(
        r#"local ok, err = pcall(sinus.http.get, "{stalled_url}", {{ timeout_ms = 60000 }})
        return {{ data = {{ ok = ok, timed_out = string.find(tostring(err), "timed out after 50 ms", 1, true) ~= nil }} }}"#
    ))
    .await
    .unwrap();
    assert_eq!(timed_out, json!({ "ok": false, "timed_out": true }));
}

#[tokio::test]
async fn html_extract_binding_resolves_metadata_and_tolerates_invalid_utf8() {
    let data = Probe::default()
        .run(
            r#"local page = sinus.html.extract([[
                <meta property="og:title" content="Graph">
                <link rel="canonical" href="/post">
                <meta property="og:image" content="/cover.png">
                <nav>Menu</nav><p>Body text</p>
            ]], "https://example.com/a/b")
            local latin = sinus.html.extract("<p>caf\xe9</p>")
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
        r#"local missing = sinus.blobs.read("missing") == nil
        local blob = sinus.blobs.read("blob-1")
        local source = sinus.image.inspect(blob.bytes)
        local thumb = sinus.image.thumbnail(blob.bytes, {
            max_width = 30, max_height = 30, format = "webp",
        })
        local ok_bad_img = pcall(sinus.image.inspect, "not an image")
        local ok_bad_fmt = pcall(sinus.image.thumbnail, "", { format = "bmp" })
        local ok_orig = pcall(sinus.blobs.write, {
            role = "original", mime_type = "image/png", bytes = "x",
        })
        sinus.blobs.write({
            item_id = "someone-elses-item", owner_id = "mallory",
            mime_type = thumb.mime_type, bytes = thumb.bytes,
            filename = "preview.webp", width = thumb.width, height = thumb.height,
        })
        return { data = {
            missing = missing,
            source = source,
            thumb = sinus.image.inspect(thumb.bytes),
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
async fn ai_structured_guards_credentials_hosts_and_schemas_before_calling_out() {
    let redirect_target = TestServer::start(vec![]).await;
    let completion =
        json!({ "choices": [{ "message": { "content": r#"{"kind":"note"}"# } }] }).to_string();
    let server = TestServer::start(vec![
        (
            "/v1/chat/completions",
            response("200 OK", &[], completion.as_bytes()),
        ),
        (
            "/moved/chat/completions",
            response(
                "307 Temporary Redirect",
                &[("Location", &redirect_target.url("/"))],
                b"",
            ),
        ),
        (
            "/denied/chat/completions",
            response(
                "401 Unauthorized",
                &[],
                br#"{"error":{"message":"bad key sk-secret"}}"#,
            ),
        ),
    ])
    .await;
    let call = async |allowed_host: &str, path: &str, options: &str| {
        Probe {
            permissions: &["ai.call"],
            allowed_hosts: &[allowed_host],
            host: Arc::new(SecretHost),
            ..Probe::default()
        }
        .run(&format!(
            r#"return {{ data = sinus.ai.structured({{
                base_url = "{}", model = "m", prompt = "p",
                schema = {{ kind = "string" }}, {options},
            }}) }}"#,
            server.url(path)
        ))
        .await
    };
    let env_key = r#"api_key_env = "LLM_KEY""#;

    let rejected = [
        (
            "127.0.0.1",
            r#"api_key_env = "MISSING_KEY""#,
            "missing api key in environment variable MISSING_KEY",
        ),
        (
            "127.0.0.1",
            r#"api_key_env = "BLANK_KEY", api_key = "sk-direct""#,
            "missing api key in environment variable BLANK_KEY",
        ),
        (
            "api.example.com",
            env_key,
            "not in allowed_hosts: 127.0.0.1",
        ),
        ("127.0.0.1", "schema = {}", "invalid schema"),
        (
            "127.0.0.1",
            r#"schema = { "string", kind = "string" }"#,
            "invalid schema",
        ),
    ];
    for (allowed_host, options, expected) in rejected {
        let message = runtime_message(call(allowed_host, "/v1", options).await);
        assert!(message.contains(expected), "{message} vs {expected}");
    }
    assert_eq!(server.requests(), Vec::<String>::new());

    let direct_key = r#"api_key = " sk-direct ", api_key_env = """#;
    let both_keys = r#"api_key = "sk-direct", api_key_env = "LLM_KEY""#;
    for (options, sent) in [
        (env_key, "sk-secret"),
        (direct_key, "sk-direct"),
        (both_keys, "sk-secret"),
    ] {
        let output = call("127.0.0.1", "/v1/", options).await.unwrap();
        assert_eq!(output, json!({ "kind": "note" }));
        let request = server.requests().pop().unwrap();
        assert!(request.contains(&format!("authorization: bearer {sent}\r\n")));
    }

    let redirected = runtime_message(call("127.0.0.1", "/moved", env_key).await);
    assert!(redirected.contains("HTTP 307"), "{redirected}");
    assert_eq!(redirect_target.requests(), Vec::<String>::new());

    for options in [env_key, r#"api_key = "sk-secret""#] {
        let denied = runtime_message(call("127.0.0.1", "/denied", options).await);
        assert!(
            denied.contains("HTTP 401: bad key [redacted]") && !denied.contains("sk-secret"),
            "{denied}"
        );
    }
}

#[tokio::test]
async fn ai_structured_rejects_unsafe_images_before_calling_out() {
    let cases = [
        (
            r#"table.create(5, { mime_type = "image/png", data = "x" })"#,
            "at most 4 images",
        ),
        (
            r#"{ { mime_type = "text/html", data = "x" } }"#,
            "must be an image type, got `text/html`",
        ),
        (
            r#"{ { mime_type = "image/png;base64,eA==", data = "x" } }"#,
            "must be an image type",
        ),
        (
            r#"{ { mime_type = "image/png", data = "" } }"#,
            "data must not be empty",
        ),
        (
            r#"{ { mime_type = "image/png", data = string.rep("x", 8 * 1024 * 1024 + 1) } }"#,
            "data exceeds 8388608 bytes",
        ),
    ];
    for (images, expected) in cases {
        let probe = Probe {
            permissions: &["ai.call"],
            ..Probe::default()
        };
        let rejected = probe
            .run(&format!(
                r#"return {{ data = sinus.ai.structured({{
                    base_url = "http://127.0.0.1:9", model = "m", prompt = "p",
                    schema = {{ kind = "string" }}, images = {images},
                }}) }}"#
            ))
            .await;
        let message = runtime_message(rejected);
        assert!(message.contains(expected), "{message} vs {expected}");
    }
}
