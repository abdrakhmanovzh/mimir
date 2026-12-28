use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

pub const CHECKSUMS: &str = "SHA256SUMS.txt";

pub struct ReleaseServer {
    pub url: String,
    checks: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct Published {
    description: Value,
    assets: Arc<BTreeMap<String, Vec<u8>>>,
    checks: Arc<AtomicUsize>,
}

impl ReleaseServer {
    pub async fn start(tag: &str, assets: BTreeMap<String, Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let listed: Vec<_> = assets
            .keys()
            .map(|name| {
                json!({ "name": name, "browser_download_url": format!("{url}/download/{name}") })
            })
            .collect();
        let checks = Arc::new(AtomicUsize::new(0));
        let published = Published {
            description: json!({
                "tag_name": tag,
                "html_url": format!("{url}/tag/{tag}"),
                "assets": listed,
            }),
            assets: Arc::new(assets),
            checks: Arc::clone(&checks),
        };
        let router = Router::new()
            .route("/latest", get(latest))
            .route("/download/{name}", get(download))
            .with_state(published);
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { url, checks }
    }

    #[must_use]
    pub fn checks(&self) -> usize {
        self.checks.load(Ordering::Relaxed)
    }
}

async fn latest(State(published): State<Published>) -> Json<Value> {
    published.checks.fetch_add(1, Ordering::Relaxed);
    Json(published.description)
}

async fn download(
    State(published): State<Published>,
    Path(name): Path<String>,
) -> Result<Vec<u8>, StatusCode> {
    published
        .assets
        .get(&name)
        .cloned()
        .ok_or(StatusCode::NOT_FOUND)
}

#[must_use]
pub fn with_checksums(name: &str, archive: Vec<u8>) -> BTreeMap<String, Vec<u8>> {
    let mut checksums = format!("{:x}  another-{name}\n", Sha256::digest(b"another"));
    writeln!(checksums, "{:x}  {name}", Sha256::digest(&archive)).unwrap();
    BTreeMap::from([
        (name.to_string(), archive),
        (CHECKSUMS.to_string(), checksums.into_bytes()),
    ])
}

#[must_use]
pub fn release_archive(name: &str, files: &[(&str, &str)]) -> Vec<u8> {
    if let Some(root) = name.strip_suffix(".zip") {
        let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
        for (path, content) in files {
            archive
                .start_file(format!("{root}/{path}"), SimpleFileOptions::default())
                .unwrap();
            archive.write_all(content.as_bytes()).unwrap();
        }
        return archive.finish().unwrap().into_inner();
    }
    let root = name.strip_suffix(".tar.gz").unwrap();
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (path, content) in files {
        let mut header = tar::Header::new_gnu();
        let path = format!("{root}/{path}");
        header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive.append(&header, content.as_bytes()).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap()
}
