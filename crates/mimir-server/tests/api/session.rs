use crate::common::{API_TOKEN, Part, TestApp};
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use mimir_protocol::{Actor, ErrorResponse, ItemDetail};
use serde_json::json;
use tower::ServiceExt;

const ORIGIN: &str = "http://mimir.test:7878";
const HOST: &str = "mimir.test:7878";

async fn token_app() -> TestApp {
    TestApp::builder()
        .auth("auth-token")
        .env("MIMIR_API_TOKEN", API_TOKEN)
        .build()
        .await
}

fn cookie_client(app: &TestApp) -> TestApp {
    app.with_header("cookie", &format!("theme=dark; mimir_session={API_TOKEN}"))
        .with_header("host", HOST)
}

#[tokio::test]
async fn login_sets_strict_http_only_cookie_and_returns_actor() {
    let app = token_app().await;

    let plain = app.post("/v1/session", json!({ "token": API_TOKEN })).await;
    let proxied = app
        .with_header("x-forwarded-proto", "https")
        .post("/v1/session", json!({ "token": API_TOKEN }))
        .await;

    assert_eq!(
        (
            plain.status,
            plain.json::<Actor>().id,
            plain.header(header::SET_COOKIE).map(str::to_string),
            plain.header(header::CACHE_CONTROL),
            proxied.header(header::SET_COOKIE).map(str::to_string),
        ),
        (
            StatusCode::OK,
            "local".to_string(),
            Some(format!(
                "mimir_session={API_TOKEN}; HttpOnly; SameSite=Strict; Path=/v1"
            )),
            Some("no-store"),
            Some(format!(
                "mimir_session={API_TOKEN}; HttpOnly; SameSite=Strict; Path=/v1; Secure"
            )),
        )
    );
}

#[tokio::test]
async fn login_rejects_wrong_and_malformed_tokens() {
    let app = token_app().await;

    let mut statuses = Vec::new();
    for body in [
        json!({ "token": "not-the-token" }),
        json!({ "token": "" }),
        json!({ "token": "   " }),
        json!({ "token": "a;b" }),
        json!({ "token": "a b" }),
        json!({ "token": "a,b" }),
        json!({ "token": "a\"b" }),
        json!({ "token": "a\u{1}b" }),
        json!({ "nope": API_TOKEN }),
    ] {
        let response = app.post("/v1/session", body).await;
        statuses.push((
            response.status,
            response.headers.contains_key(header::SET_COOKIE),
        ));
    }

    let mut expected = vec![(StatusCode::UNAUTHORIZED, false)];
    expected.extend([(StatusCode::BAD_REQUEST, false); 8]);
    assert_eq!(statuses, expected);
}

#[tokio::test]
async fn login_blocks_cross_origin_requests() {
    let app = token_app().await;
    let body = json!({ "token": API_TOKEN });

    let cross_origin = app
        .with_header("origin", "http://evil.test")
        .with_header("host", HOST)
        .post("/v1/session", body.clone())
        .await;
    let cross_site = app
        .with_header("sec-fetch-site", "cross-site")
        .post("/v1/session", body.clone())
        .await;
    let same_origin = app
        .with_header("origin", ORIGIN)
        .with_header("host", HOST)
        .with_header("sec-fetch-site", "same-origin")
        .post("/v1/session", body)
        .await;

    assert_eq!(
        (
            cross_origin.status,
            cross_origin.headers.contains_key(header::SET_COOKIE),
            cross_site.status,
            same_origin.status,
        ),
        (
            StatusCode::FORBIDDEN,
            false,
            StatusCode::FORBIDDEN,
            StatusCode::OK
        )
    );
}

#[tokio::test]
async fn cookie_authenticates_safe_reads_including_blobs_and_events() {
    let app = token_app().await;
    let uploaded: ItemDetail = app
        .with_header("authorization", &format!("Bearer {API_TOKEN}"))
        .multipart(
            "/v1/items",
            &[Part::File {
                name: "file",
                filename: "shot.png",
                content_type: "image/png",
                bytes: b"png",
            }],
        )
        .await
        .json();
    let client = cookie_client(&app);

    let me = client.get("/v1/me").await;
    let blob = client
        .get(&format!("/v1/blobs/{}", uploaded.blobs[0].id))
        .await;
    let mut events_request = Request::builder()
        .uri("/v1/events")
        .body(Body::empty())
        .unwrap();
    events_request.headers_mut().insert(
        header::COOKIE,
        format!("mimir_session={API_TOKEN}").parse().unwrap(),
    );
    let events = app.router.clone().oneshot(events_request).await.unwrap();
    let anonymous = app.get("/v1/me").await.status;

    assert_eq!(
        (
            me.status,
            me.json::<Actor>().id,
            blob.status,
            blob.body.as_ref(),
            events.status(),
            anonymous,
        ),
        (
            StatusCode::OK,
            "local".to_string(),
            StatusCode::OK,
            b"png".as_slice(),
            StatusCode::OK,
            StatusCode::UNAUTHORIZED,
        )
    );
}

#[tokio::test]
async fn cookie_with_wrong_token_is_unauthorized() {
    let app = token_app().await;

    let response = app
        .with_header("cookie", "mimir_session=not-the-token")
        .get("/v1/me")
        .await;

    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn cookie_writes_require_same_origin_provenance() {
    let app = token_app().await;
    let client = cookie_client(&app);
    let body = json!({ "raw_text": "from the browser" });

    let same_origin = client
        .with_header("origin", ORIGIN)
        .post("/v1/items", body.clone())
        .await
        .status;
    let fetch_metadata_only = client
        .with_header("sec-fetch-site", "same-origin")
        .post("/v1/items", body.clone())
        .await
        .status;
    let mismatched_origin = client
        .with_header("origin", "http://evil.test")
        .post("/v1/items", body.clone())
        .await;
    let cross_site = client
        .with_header("origin", ORIGIN)
        .with_header("sec-fetch-site", "cross-site")
        .post("/v1/items", body.clone())
        .await
        .status;
    let no_provenance = client.post("/v1/items", body).await.status;

    assert_eq!(
        (
            same_origin,
            fetch_metadata_only,
            mismatched_origin.status,
            mismatched_origin.json::<ErrorResponse>().code,
            cross_site,
            no_provenance,
        ),
        (
            StatusCode::CREATED,
            StatusCode::CREATED,
            StatusCode::FORBIDDEN,
            "forbidden".to_string(),
            StatusCode::FORBIDDEN,
            StatusCode::FORBIDDEN,
        )
    );
}

#[tokio::test]
async fn forwarded_host_is_the_effective_target_for_origin_checks() {
    let app = token_app().await;
    let client = app
        .with_header("cookie", &format!("mimir_session={API_TOKEN}"))
        .with_header("host", "127.0.0.1:7878")
        .with_header("x-forwarded-host", "mimir.example")
        .with_header("x-forwarded-proto", "https");
    let body = json!({ "raw_text": "proxied" });

    let proxied = client
        .with_header("origin", "https://mimir.example")
        .post("/v1/items", body.clone())
        .await
        .status;
    let direct = client
        .with_header("origin", "http://127.0.0.1:7878")
        .post("/v1/items", body)
        .await
        .status;

    assert_eq!(
        (proxied, direct),
        (StatusCode::CREATED, StatusCode::FORBIDDEN)
    );
}

#[tokio::test]
async fn loopback_auth_blocks_cross_origin_writes_but_keeps_cli_working() {
    let app = TestApp::new().await;
    let body = json!({ "raw_text": "loopback" });

    let cross_origin = app
        .with_header("origin", "http://evil.test")
        .with_header("host", "127.0.0.1:7878")
        .post("/v1/items", body.clone())
        .await
        .status;
    let cross_site_read = app
        .with_header("origin", "http://evil.test")
        .with_header("host", "127.0.0.1:7878")
        .get("/v1/me")
        .await
        .status;
    let cli = app.post("/v1/items", body).await.status;

    assert_eq!(
        (cross_origin, cross_site_read, cli),
        (StatusCode::FORBIDDEN, StatusCode::OK, StatusCode::CREATED)
    );
}

#[tokio::test]
async fn logout_clears_cookie_and_blocks_cross_origin_requests() {
    let app = token_app().await;

    let logout = app
        .with_header("origin", ORIGIN)
        .with_header("host", HOST)
        .delete("/v1/session")
        .await;
    let secure_logout = app
        .with_header("x-forwarded-proto", "https")
        .delete("/v1/session")
        .await;
    let cross_origin = app
        .with_header("origin", "http://evil.test")
        .with_header("host", HOST)
        .delete("/v1/session")
        .await;

    assert_eq!(
        (
            logout.status,
            logout.header(header::SET_COOKIE),
            logout.header(header::CACHE_CONTROL),
            secure_logout.header(header::SET_COOKIE),
            cross_origin.status,
            cross_origin.headers.contains_key(header::SET_COOKIE),
        ),
        (
            StatusCode::NO_CONTENT,
            Some("mimir_session=; HttpOnly; SameSite=Strict; Path=/v1; Max-Age=0"),
            Some("no-store"),
            Some("mimir_session=; HttpOnly; SameSite=Strict; Path=/v1; Max-Age=0; Secure"),
            StatusCode::FORBIDDEN,
            false,
        )
    );
}
