use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::Path;
use mimir_core::{NewJob, new_id};
use mimir_protocol::{ItemStatus, JobStage};
use mimir_server::{WorkerSettings, spawn_worker};
use serde_json::json;
use tokio::net::TcpListener;

use crate::common::{TestApp, TestPlugin, detail, id_of};

const HOLD: Duration = Duration::from_millis(300);

#[derive(Default)]
struct Tracker {
    running: usize,
    max_running: usize,
    running_per_item: HashMap<String, usize>,
    max_per_item: HashMap<String, usize>,
    completed: usize,
}

async fn start_slow_server(tracker: Arc<Mutex<Tracker>>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route(
        "/slow/{item}",
        axum::routing::get(move |Path(item): Path<String>| {
            let tracker = Arc::clone(&tracker);
            async move {
                {
                    let mut t = tracker.lock().unwrap();
                    t.running += 1;
                    t.max_running = t.max_running.max(t.running);
                    let current = t.running_per_item.entry(item.clone()).or_default();
                    *current += 1;
                    let current = *current;
                    let peak = t.max_per_item.entry(item.clone()).or_default();
                    *peak = (*peak).max(current);
                }
                tokio::time::sleep(HOLD).await;
                let mut t = tracker.lock().unwrap();
                t.running -= 1;
                if let Some(current) = t.running_per_item.get_mut(&item) {
                    *current -= 1;
                }
                t.completed += 1;
                "ok"
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    addr
}

fn slow_plugin(addr: SocketAddr) -> TestPlugin {
    let source = format!(
        r#"
return {{
    ["item.extract"] = function(ctx)
        mimir.http.get("http://{addr}/slow/" .. ctx.item.id)
        return {{ category = "slow" }}
    end,
}}
"#
    );
    TestPlugin {
        id: "test-slow",
        manifest: json!({
            "id": "test-slow",
            "name": "Slow Extractor",
            "version": "0.1.0",
            "target": "server",
            "priority": 20,
            "hooks": ["item.extract"],
            "permissions": ["items.read", "items.enrich", "network", "network.local"]
        }),
        source: source.leak(),
    }
}

#[tokio::test]
async fn worker_runs_different_items_concurrently_but_serializes_each_item() {
    let tracker = Arc::new(Mutex::new(Tracker::default()));
    let addr = start_slow_server(Arc::clone(&tracker)).await;
    let app = TestApp::builder()
        .plugin(slow_plugin(addr))
        .worker(WorkerSettings {
            poll_interval_ms: 20,
            base_backoff_ms: 0,
            max_attempts: 1,
            concurrency: 2,
        })
        .build()
        .await;

    let first = id_of(&app.create_text("first", &[]).await);
    let second = id_of(&app.create_text("second", &[]).await);
    app.state
        .jobs
        .enqueue(NewJob {
            id: new_id(),
            owner_id: "local".to_string(),
            item_id: first.clone(),
            stage: JobStage::Extract,
            plugin_id: None,
            max_attempts: 1,
            run_after: 0,
            created_at: 0,
        })
        .await
        .unwrap();

    let worker = spawn_worker(app.state.clone(), app.state.shutdown_receiver());
    let finished = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if tracker.lock().unwrap().completed == 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    app.state.begin_shutdown();
    let stopped = tokio::time::timeout(Duration::from_secs(5), worker).await;

    let (max_running, first_peak, second_peak) = {
        let t = tracker.lock().unwrap();
        (
            t.max_running,
            t.max_per_item.get(&first).copied(),
            t.max_per_item.get(&second).copied(),
        )
    };

    assert_eq!(
        (
            finished.is_ok(),
            stopped.is_ok_and(|joined| joined.is_ok()),
            max_running,
            first_peak,
            second_peak,
            detail(&app, &first).await.summary.status,
            detail(&app, &second).await.summary.status,
        ),
        (
            true,
            true,
            2,
            Some(1),
            Some(1),
            ItemStatus::Ready,
            ItemStatus::Ready,
        )
    );
}
