use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use mimir_protocol::{EnrichmentRecord, ItemDetail, ItemStatus, ItemSummary, Page};
use mimir_server::{WorkerSettings, spawn_worker};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::common::{
    Part, TestApp, TestAppBuilder, TestPlugin, detail, id_of, sample_png, workspace_plugins_dir,
};

const MAX_ATTEMPTS: u32 = 2;
const MAX_EXTRACTED_CHARS: usize = 100_000;

struct MockWeb {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
}

impl MockWeb {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let router = Router::new().fallback(move |method: Method, uri: Uri| {
            log.lock().unwrap().push(format!("{method} {}", uri.path()));
            let response = match uri.path().strip_prefix("/oembed/") {
                Some(provider) => respond_to_oembed(provider, uri.query().unwrap_or_default()),
                None => respond(&method, uri.path()),
            };
            async move { response }
        });
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { addr, requests }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    fn requests_to(&self, path: &str) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter_map(|entry| entry.strip_suffix(path)?.strip_suffix(' '))
            .map(str::to_string)
            .collect()
    }

    fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

fn typed(content_type: &'static str, body: impl Into<Body>) -> Response {
    ([(header::CONTENT_TYPE, content_type)], body.into()).into_response()
}

fn article_page() -> String {
    format!(
        r#"<html><head>
            <title>Ignored</title>
            <meta property="og:title" content="Glacier Field Notes">
            <meta property="og:description" content="Measuring ice from orbit">
            <meta property="og:site_name" content="Polar Review">
            <meta property="og:image" content="/media/cover.png">
            <link rel="canonical" href="/articles/glacier">
        </head><body><nav>Navigation</nav><article>
            <p>The thylacine survey begins here.</p><p>{}</p>
        </article></body></html>"#,
        "Ice cores record centuries of weather. ".repeat(20)
    )
}

fn embed(body: &Value) -> Response {
    typed("application/json", body.to_string())
}

fn respond_to_oembed(provider: &str, query: &str) -> Response {
    match (provider, query) {
        ("twitter", "url=https%3A%2F%2Fx.com%2Frobin%2Fstatus%2F20%3Fs%3D46&omit_script=true") => {
            embed(&json!({
                "author_name": "Robin",
                "thumbnail_url": null,
                "html": "<blockquote class=\"twitter-tweet\"><p lang=\"en\">Wombats &amp; <a href=\"#\">#friends</a><a href=\"https://t.co/abc\">https://t.co/abc</a><br>second line <a href=\"https://t.co/def\">pic.twitter.com/xyz123</a></p>&mdash; Robin (@robin) <a href=\"#\">May 1, 2026</a></blockquote>",
            }))
        }
        (
            "youtube",
            "url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DdQw4w9WgXcQ&format=json"
            | "url=https%3A%2F%2Fyoutu.be%2FdQw4w9WgXcQ&format=json",
        ) => embed(&json!({
            "title": "Quokka documentary",
            "author_name": "Island Films",
            "thumbnail_url": "https://i.ytimg.com/media/cover.png",
            "html": "<iframe></iframe>",
        })),
        (
            "reddit",
            "url=https%3A%2F%2Fold.reddit.com%2Fr%2Frust%2Fcomments%2Fabc123%2Fborrowing%2F",
        ) => embed(&json!({
            "title": "Borrowing explained",
            "author_name": "ferris",
            "html": "<blockquote><a href=\"#\">Borrowing explained</a><br> by\n<a href=\"#\">u/ferris</a> in\n<a href=\"#\">rust</a></blockquote><script>load()</script>",
        })),
        ("malformed", _) => typed("application/json", "<html>"),
        ("empty", _) => embed(&json!({ "html": null, "title": " " })),
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn respond(method: &Method, path: &str) -> Response {
    let is_head = *method == Method::HEAD;
    match path {
        "/robin/status/21" | "/watch" | "/r/rust/comments/abc123/" => typed(
            "text/html",
            "<title>Plain page</title><p>Server rendered</p>",
        ),
        "/articles/glacier" => typed("text/html; charset=utf-8", article_page()),
        "/media/cover.png" => typed("image/png", sample_png(1200, 600)),
        "/media/My%20Diagram.png" => typed("image/png", sample_png(640, 1280)),
        "/media/logo.svg" => typed("image/svg+xml", "<svg/>"),
        "/broken-cover" => typed(
            "text/html",
            r#"<head><title>Broken cover</title><meta property="og:image" content="/missing.png"></head>
            <body><p>Still readable</p></body>"#,
        ),
        "/papers/survey.pdf" if is_head => (
            [
                (header::CONTENT_TYPE, "application/pdf"),
                (header::CONTENT_LENGTH, "52428800"),
            ],
            Body::empty(),
        )
            .into_response(),
        "/go/data" => (
            StatusCode::FOUND,
            [(header::LOCATION, "/files/data.json?download=1")],
        )
            .into_response(),
        "/files/data.json" => typed("application/json", r#"{"marsupial":"numbat"}"#),
        "/files/latin1.txt" => typed("text/plain", b"caf\xe9 menu".as_slice()),
        "/files/long.txt" => typed("text/plain", "é".repeat(MAX_EXTRACTED_CHARS + 50)),
        "/head-rejected" if is_head => StatusCode::METHOD_NOT_ALLOWED.into_response(),
        "/head-rejected" => typed("text/html", "<title>Fallback page</title><p>Short</p>"),
        "/exploding" => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        "/rate-limited" => StatusCode::TOO_MANY_REQUESTS.into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn offline_extractor(web: &MockWeb) -> TestPlugin {
    let dir = workspace_plugins_dir().join("extractor-web");
    let manifest = std::fs::read(dir.join("mimir-plugin.json")).unwrap();
    let mut manifest: Value = serde_json::from_slice(&manifest).unwrap();
    let permissions = manifest["permissions"].as_array_mut().unwrap();
    permissions.push(json!("network.local"));
    let source = format!(
        r#"
local online = mimir
local function offline(request)
    return function(url, options)
        return request((string.gsub(url, "^https://[^/]+", "{}")), options)
    end
end
local mimir = setmetatable({{
    http = {{ get = offline(online.http.get), head = offline(online.http.head) }},
}}, {{ __index = online }})
{}"#,
        web.url(""),
        std::fs::read_to_string(dir.join("init.luau")).unwrap()
    );
    TestPlugin {
        id: "extractor-web",
        manifest,
        source: source.leak(),
    }
}

async fn start_offline_app(web: &MockWeb, oembed_base_urls: Value) -> TestApp {
    let config = [("oembed_base_urls".to_string(), oembed_base_urls)];
    let builder = TestApp::builder()
        .plugin(offline_extractor(web))
        .plugin_config("extractor-web", config.into_iter().collect());
    start_worker(builder).await
}

async fn start_app() -> TestApp {
    let builder = TestApp::builder()
        .builtin("extractor-web")
        .local_network("extractor-web");
    start_worker(builder).await
}

async fn start_worker(builder: TestAppBuilder) -> TestApp {
    let app = builder
        .worker(WorkerSettings {
            poll_interval_ms: 20,
            base_backoff_ms: 0,
            max_attempts: MAX_ATTEMPTS,
            ..WorkerSettings::default()
        })
        .build()
        .await;
    drop(spawn_worker(
        app.state.clone(),
        app.state.shutdown_receiver(),
    ));
    app
}

async fn settle(app: &TestApp, created: &Value) -> ItemDetail {
    let id = id_of(created);
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let item = detail(app, &id).await;
            if matches!(item.summary.status, ItemStatus::Ready | ItemStatus::Failed) {
                return item;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

async fn capture(app: &TestApp, body: Value) -> ItemDetail {
    let response = app.post("/v1/items", body).await;
    assert_eq!(response.status, StatusCode::CREATED);
    settle(app, &response.value()).await
}

async fn capture_url(app: &TestApp, url: &str) -> ItemDetail {
    capture(app, json!({ "source_url": url })).await
}

async fn upload(app: &TestApp, filename: &str, content_type: &str, bytes: &[u8]) -> ItemDetail {
    let file = Part::File {
        name: "file",
        filename,
        content_type,
        bytes,
    };
    let response = app.multipart("/v1/items", &[file]).await;
    assert_eq!(response.status, StatusCode::CREATED);
    settle(app, &response.value()).await
}

fn enrichment(item: &ItemDetail) -> &EnrichmentRecord {
    let [record] = item.enrichments.as_slice() else {
        panic!("expected one enrichment: {:?}", item.enrichments);
    };
    assert_eq!(record.plugin_id, "extractor-web");
    record
}

fn assert_ready(item: &ItemDetail, kind: &str, title: &str) {
    assert_eq!(
        (
            item.summary.status,
            item.summary.resolved_kind.as_str(),
            item.summary.resolved_title.as_deref(),
            enrichment(item).error.as_deref(),
        ),
        (ItemStatus::Ready, kind, Some(title), None)
    );
}

async fn assert_webp_preview(app: &TestApp, item: &ItemDetail, width: u32, height: u32) {
    let preview_id = item.summary.preview_blob_id.as_deref().unwrap();
    assert_eq!(enrichment(item).data["preview_blob_id"], json!(preview_id));

    let download = app.get(&format!("/v1/blobs/{preview_id}")).await;
    let decoded = image::load_from_memory(&download.body).unwrap();
    assert_eq!(
        (
            download.status,
            download.header(header::CONTENT_TYPE),
            decoded.width(),
            decoded.height(),
        ),
        (StatusCode::OK, Some("image/webp"), width, height)
    );
}

#[tokio::test]
async fn article_url_is_extracted_previewed_and_searchable() {
    let web = MockWeb::start().await;
    let app = start_app().await;
    let url = web.url("/articles/glacier");

    let item = capture_url(&app, &url).await;

    assert_ready(&item, "article", "Glacier Field Notes");
    assert_eq!(
        item.summary.resolved_summary.as_deref(),
        Some("Measuring ice from orbit")
    );
    assert_webp_preview(&app, &item, 768, 384).await;
    let data = &enrichment(&item).data;
    assert_eq!(
        (
            &data["final_url"],
            &data["canonical_url"],
            &data["site_name"],
            &data["og_image"],
            &data["content_type"],
        ),
        (
            &json!(url),
            &json!(url),
            &json!("Polar Review"),
            &json!(web.url("/media/cover.png")),
            &json!("text/html"),
        )
    );

    let found: Page<ItemSummary> = app.get("/v1/items?q=thylacine").await.json();
    let boilerplate: Page<ItemSummary> = app.get("/v1/items?q=navigation").await.json();
    assert_eq!(
        (
            found
                .items
                .iter()
                .map(|i| i.id.as_str())
                .collect::<Vec<_>>(),
            boilerplate.items.len(),
        ),
        (vec![item.summary.id.as_str()], 0)
    );
}

#[tokio::test]
async fn image_urls_and_uploaded_screenshots_get_previews() {
    let web = MockWeb::start().await;
    let app = start_app().await;

    let linked = capture_url(&app, &web.url("/media/My%20Diagram.png")).await;
    assert_ready(&linked, "image", "My Diagram.png");
    assert_webp_preview(&app, &linked, 384, 768).await;

    let png = sample_png(1024, 512);
    let uploaded = upload(&app, "Screenshot-2026.png", "image/png", &png).await;
    assert_ready(&uploaded, "screenshot", "Screenshot-2026.png");
    assert_webp_preview(&app, &uploaded, 768, 384).await;

    let untyped = upload(&app, "photo", "application/octet-stream", &png).await;
    assert_ready(&untyped, "image", "photo");

    for (item, width, height) in [(&linked, 640, 1280), (&uploaded, 1024, 512)] {
        let data = &enrichment(item).data;
        assert_eq!(
            (
                &data["width"],
                &data["height"],
                &data["format"],
                &data["mime_type"]
            ),
            (
                &json!(width),
                &json!(height),
                &json!("png"),
                &json!("image/png")
            )
        );
    }

    let vector = capture_url(&app, &web.url("/media/logo.svg")).await;
    assert_ready(&vector, "image", "logo.svg");
    assert_eq!(vector.summary.preview_blob_id, None);
}

#[tokio::test]
async fn non_html_sources_are_classified_by_content_type() {
    let web = MockWeb::start().await;
    let app = start_app().await;

    let pdf = capture_url(&app, &web.url("/papers/survey.pdf")).await;
    assert_ready(&pdf, "pdf", "survey.pdf");
    assert_eq!(enrichment(&pdf).data["content_length"], json!(52_428_800));
    assert_eq!(web.requests_to("/papers/survey.pdf"), ["HEAD"]);

    let redirected = capture_url(&app, &web.url("/go/data")).await;
    assert_ready(&redirected, "code", "data.json");
    assert_eq!(
        (
            enrichment(&redirected).extracted_text.as_deref(),
            &enrichment(&redirected).data["final_url"],
        ),
        (
            Some(r#"{"marsupial":"numbat"}"#),
            &json!(web.url("/files/data.json?download=1")),
        )
    );

    let fallback = capture_url(&app, &web.url("/head-rejected")).await;
    assert_ready(&fallback, "webpage", "Fallback page");
    assert_eq!(web.requests_to("/head-rejected"), ["HEAD", "GET"]);

    let legacy = capture_url(&app, &web.url("/files/latin1.txt")).await;
    assert_ready(&legacy, "note", "latin1.txt");
    assert_eq!(
        enrichment(&legacy).extracted_text.as_deref(),
        Some("café menu")
    );

    let long = capture_url(&app, &web.url("/files/long.txt")).await;
    assert_eq!(
        enrichment(&long).extracted_text,
        Some("é".repeat(MAX_EXTRACTED_CHARS))
    );
}

#[tokio::test]
async fn raw_text_and_uploaded_files_are_extracted_without_network() {
    let web = MockWeb::start().await;
    let app = start_app().await;

    let link = web.url("/articles/glacier");
    let note = capture(
        &app,
        json!({ "raw_text": format!("\n   \n  Read {link} later  \nmore") }),
    )
    .await;
    assert_ready(&note, "note", &format!("Read {link} later"));

    let source = upload(&app, "main.rs", "text/plain", b"fn wombat() {}").await;
    assert_ready(&source, "code", "main.rs");
    assert_eq!(
        enrichment(&source).extracted_text.as_deref(),
        Some("fn wombat() {}")
    );

    for (filename, content_type, kind) in [
        ("paper.pdf", "application/pdf", "pdf"),
        ("clip.mp4", "video/mp4", "video"),
        ("bundle.zip", "application/zip", "file"),
    ] {
        let item = upload(&app, filename, content_type, b"opaque").await;
        assert_ready(&item, kind, filename);
    }
    assert_eq!(web.request_count(), 0);
}

#[tokio::test]
async fn fetch_failures_preserve_the_capture_and_broken_og_images_are_ignored() {
    let web = MockWeb::start().await;
    let app = start_app().await;
    let url = web.url("/exploding");

    let failed = capture_url(&app, &url).await;
    assert_eq!(
        (
            failed.summary.status,
            failed.summary.source_url.as_deref(),
            web.requests_to("/exploding"),
        ),
        (
            ItemStatus::Failed,
            Some(url.as_str()),
            ["HEAD", "GET"]
                .repeat(MAX_ATTEMPTS as usize)
                .into_iter()
                .map(str::to_string)
                .collect(),
        )
    );
    let error = enrichment(&failed).error.as_deref().unwrap();
    assert!(error.contains("HTTP 500"), "{error}");

    let page = capture_url(&app, &web.url("/broken-cover")).await;
    assert_ready(&page, "webpage", "Broken cover");
    assert_eq!(
        (
            page.summary.preview_blob_id.as_deref(),
            enrichment(&page).extracted_text.as_deref(),
            web.requests_to("/missing.png"),
        ),
        (None, Some("Still readable"), vec!["GET".to_string()])
    );

    let gated = capture_url(&app, &web.url("/rate-limited")).await;
    assert_ready(&gated, "bookmark", "rate-limited");
    assert_eq!(enrichment(&gated).data["fetch_status"], json!(429));
}

#[tokio::test]
async fn social_links_are_extracted_through_oembed() {
    let web = MockWeb::start().await;
    let providers = json!({
        "twitter": web.url("/oembed/twitter"),
        "youtube": web.url("/oembed/youtube"),
        "reddit": web.url("/oembed/reddit"),
    });
    let app = start_offline_app(&web, providers).await;

    let tweet_url = "https://x.com/robin/status/20?s=46";
    let tweet = capture_url(&app, tweet_url).await;
    assert_ready(&tweet, "webpage", "Robin on X: Wombats & #friends");
    assert_eq!(
        (
            tweet.summary.resolved_summary.as_deref(),
            enrichment(&tweet).extracted_text.as_deref(),
            &enrichment(&tweet).data,
        ),
        (
            Some("Wombats & #friends\nsecond line"),
            Some("Wombats & #friends\nsecond line"),
            &json!({ "final_url": tweet_url, "site_name": "X", "author": "Robin" }),
        )
    );

    for url in [
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
        "https://youtu.be/dQw4w9WgXcQ",
    ] {
        let video = capture_url(&app, url).await;
        assert_ready(&video, "video", "Quokka documentary");
        assert_webp_preview(&app, &video, 768, 384).await;
        assert_eq!(
            video.summary.resolved_summary.as_deref(),
            Some("Video by Island Films on YouTube")
        );
    }

    let post = capture_url(
        &app,
        "https://old.reddit.com/r/rust/comments/abc123/borrowing/",
    )
    .await;
    assert_ready(&post, "webpage", "Borrowing explained");
    assert_eq!(
        enrichment(&post).extracted_text.as_deref(),
        Some("Borrowing explained\nby u/ferris in rust")
    );
    assert_eq!(web.requests_to("/watch"), [""; 0]);
}

#[tokio::test]
async fn oembed_failures_and_lookalike_links_fall_back_to_the_page() {
    let web = MockWeb::start().await;
    let providers = json!({
        "twitter": web.url("/oembed/exploding"),
        "youtube": web.url("/oembed/malformed"),
        "reddit": web.url("/oembed/empty"),
    });
    let app = start_offline_app(&web, providers).await;

    for (url, provider) in [
        ("https://x.com/robin/status/21", "/oembed/exploding"),
        (
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "/oembed/malformed",
        ),
        (
            "https://www.reddit.com/r/rust/comments/abc123/",
            "/oembed/empty",
        ),
    ] {
        let page = capture_url(&app, url).await;
        assert_ready(&page, "webpage", "Plain page");
        assert_eq!(
            enrichment(&page).extracted_text.as_deref(),
            Some("Server rendered")
        );
        assert_eq!(web.requests_to(provider), ["GET"], "{url}");
    }

    let oembed_requests = || {
        let requests = web.requests.lock().unwrap();
        requests.iter().filter(|r| r.contains("/oembed/")).count()
    };
    let before = oembed_requests();
    for url in [
        "https://notx.com/robin/status/21",
        "https://x.com@example.com/robin/status/21",
        "https://example.com/robin/status/21?next=https://x.com/robin/status/21",
    ] {
        assert_ready(&capture_url(&app, url).await, "webpage", "Plain page");
    }
    assert_eq!(oembed_requests(), before);
}
