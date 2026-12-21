use std::net::SocketAddr;
use std::time::Duration;

use crate::common::{TestApp, failing_plugin, multi_user_auth};
use axum::http::StatusCode;
use mimir_server::{WorkerSettings, build_router, spawn_worker};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const READ_TIMEOUT: Duration = Duration::from_secs(5);

struct SseClient {
    stream: TcpStream,
    raw: Vec<u8>,
    decoded: String,
}

#[derive(Debug, Clone, PartialEq)]
struct SseEvent {
    name: String,
    data: Value,
}

impl SseEvent {
    fn item_id(&self) -> &str {
        self.data["item_id"].as_str().unwrap_or_default()
    }
}

async fn raw_get(addr: SocketAddr, path: &str, user: Option<&str>) -> (u16, TcpStream, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let user_header = user.map_or_else(String::new, |u| format!("x-test-user: {u}\r\n"));
    let request = format!(
        "GET {path} HTTP/1.1\r\nhost: {addr}\r\naccept: text/event-stream\r\n{user_header}\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();

    let mut buf = Vec::new();
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let mut chunk = [0_u8; 1024];
        let read = tokio::time::timeout(READ_TIMEOUT, stream.read(&mut chunk))
            .await
            .unwrap()
            .unwrap();
        assert!(read > 0, "connection closed before headers");
        buf.extend_from_slice(&chunk[..read]);
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap();
    let rest = buf[header_end + 4..].to_vec();
    (status, stream, rest)
}

impl SseClient {
    async fn connect(addr: SocketAddr, user: &str) -> Self {
        let (status, stream, rest) = raw_get(addr, "/v1/events", Some(user)).await;
        assert_eq!(status, 200);
        Self {
            stream,
            raw: rest,
            decoded: String::new(),
        }
    }

    fn dechunk(&mut self) {
        loop {
            let Some(line_end) = self.raw.windows(2).position(|w| w == b"\r\n") else {
                return;
            };
            let size_line = String::from_utf8_lossy(&self.raw[..line_end]).to_string();
            let Ok(size) = usize::from_str_radix(size_line.trim(), 16) else {
                return;
            };
            let start = line_end + 2;
            if self.raw.len() < start + size + 2 {
                return;
            }
            self.decoded
                .push_str(&String::from_utf8_lossy(&self.raw[start..start + size]));
            self.raw.drain(..start + size + 2);
        }
    }

    fn take_event(&mut self) -> Option<SseEvent> {
        loop {
            let end = self.decoded.find("\n\n")?;
            let block: String = self.decoded.drain(..end + 2).collect();
            let mut name = None;
            let mut data = String::new();
            for line in block.lines() {
                if let Some(value) = line.strip_prefix("event:") {
                    name = Some(value.trim().to_string());
                } else if let Some(value) = line.strip_prefix("data:") {
                    data.push_str(value.trim_start());
                }
            }
            if let Some(name) = name {
                return Some(SseEvent {
                    name,
                    data: serde_json::from_str(&data).unwrap(),
                });
            }
        }
    }

    async fn next_event(&mut self, timeout: Duration) -> Option<SseEvent> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            self.dechunk();
            if let Some(event) = self.take_event() {
                return Some(event);
            }
            let mut chunk = [0_u8; 4096];
            let read = tokio::time::timeout_at(deadline, self.stream.read(&mut chunk))
                .await
                .ok()?
                .ok()?;
            if read == 0 {
                return None;
            }
            self.raw.extend_from_slice(&chunk[..read]);
        }
    }

    async fn collect_until(&mut self, name: &str, item_id: &str) -> Vec<SseEvent> {
        let mut events = Vec::new();
        loop {
            let event = self
                .next_event(READ_TIMEOUT)
                .await
                .unwrap_or_else(|| panic!("timed out waiting for {name}; got {events:?}"));
            let done = event.name == name && event.item_id() == item_id;
            events.push(event);
            if done {
                return events;
            }
        }
    }
}

struct LiveServer {
    app: TestApp,
    addr: SocketAddr,
    server: JoinHandle<()>,
    worker: JoinHandle<()>,
}

async fn start_server() -> LiveServer {
    let app = TestApp::builder()
        .auth("test-auth-multi")
        .plugin(multi_user_auth())
        .plugin(failing_plugin())
        .worker(WorkerSettings {
            poll_interval_ms: 50,
            base_backoff_ms: 0,
            max_attempts: 1,
            ..WorkerSettings::default()
        })
        .build()
        .await;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = build_router(app.state.clone());
    let mut shutdown = app.state.shutdown_receiver();
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let _ = shutdown.wait_for(|stopped| *stopped).await;
            })
            .await
            .unwrap();
    });
    let worker = spawn_worker(app.state.clone(), app.state.shutdown_receiver());

    LiveServer {
        app,
        addr,
        server,
        worker,
    }
}

fn names(events: &[SseEvent]) -> Vec<&str> {
    events.iter().map(|e| e.name.as_str()).collect()
}

#[tokio::test]
async fn sse_requires_authentication() {
    let live = start_server().await;

    let (status, _stream, _rest) = raw_get(live.addr, "/v1/events", None).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED.as_u16());
    live.app.state.begin_shutdown();
}

#[tokio::test]
async fn sse_streams_lifecycle_events_scoped_to_owner() {
    let live = start_server().await;
    let alice_api = live.app.as_user("alice");
    let bob_api = live.app.as_user("bob");
    let mut alice = SseClient::connect(live.addr, "alice").await;
    let mut bob = SseClient::connect(live.addr, "bob").await;

    let bob_item = bob_api.create_text("bob private", &[]).await;
    let bob_id = bob_item["id"].as_str().unwrap().to_string();
    let bob_events = bob.collect_until("item.updated", &bob_id).await;
    let bob_events = [
        bob_events,
        bob.collect_until("job.failed", &bob_id).await,
        bob.collect_until("item.updated", &bob_id).await,
    ]
    .concat();

    let alice_item = alice_api.create_text("alice private", &[]).await;
    let alice_id = alice_item["id"].as_str().unwrap().to_string();
    let first_alice = alice.collect_until("job.failed", &alice_id).await;
    let finalized = alice.collect_until("item.updated", &alice_id).await;
    let deleted_status = alice_api
        .delete(&format!("/v1/items/{alice_id}"))
        .await
        .status;
    let deleted = alice.collect_until("item.deleted", &alice_id).await;
    let alice_events = [first_alice, finalized, deleted].concat();

    let bob_extra = bob.next_event(Duration::from_millis(300)).await;

    assert_eq!(
        (
            names(&alice_events),
            alice_events.iter().all(|e| e.item_id() == alice_id),
            alice_events[0].data["status"].as_str(),
            alice_events[1].data["status"].as_str(),
            alice_events[2].data["plugin_id"].as_str(),
            alice_events[3].data["status"].as_str(),
            deleted_status,
        ),
        (
            vec![
                "item.created",
                "item.updated",
                "job.failed",
                "item.updated",
                "item.deleted"
            ],
            true,
            Some("pending"),
            Some("processing"),
            Some("test-fail"),
            Some("failed"),
            StatusCode::NO_CONTENT,
        )
    );
    assert_eq!(
        (
            names(&bob_events),
            bob_events.iter().all(|e| e.item_id() == bob_id),
            bob_extra,
        ),
        (
            vec!["item.created", "item.updated", "job.failed", "item.updated"],
            true,
            None,
        )
    );

    live.app.state.begin_shutdown();
    let server_stopped = tokio::time::timeout(READ_TIMEOUT, live.server).await;
    let worker_stopped = tokio::time::timeout(READ_TIMEOUT, live.worker).await;
    let alice_closed = alice.next_event(READ_TIMEOUT).await;

    assert_eq!(
        (
            server_stopped.is_ok_and(|r| r.is_ok()),
            worker_stopped.is_ok_and(|r| r.is_ok()),
            alice_closed,
        ),
        (true, true, None)
    );
}
