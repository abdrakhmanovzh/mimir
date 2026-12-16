use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gpui::{Image, ImageFormat};
use mimir_client_sdk::{BlobDownload, BlobResponse, Bytes, ClientError, ClientResult, MimirClient};

pub const DEFAULT_CAPACITY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug)]
pub struct CachedBlob {
    pub item_id: String,
    pub etag: Option<String>,
    pub content_type: String,
    pub bytes: Bytes,
    pub image: Option<Arc<Image>>,
}

impl CachedBlob {
    fn new(item_id: &str, download: BlobDownload) -> Self {
        let mime = download.content_type.split(';').next().unwrap_or_default();
        let image = ImageFormat::from_mime_type(&mime.trim().to_ascii_lowercase())
            .map(|format| Arc::new(Image::from_bytes(format, download.bytes.to_vec())));
        Self {
            item_id: item_id.to_string(),
            etag: download.etag,
            content_type: download.content_type,
            bytes: download.bytes,
            image,
        }
    }

    fn weight(&self) -> usize {
        self.bytes.len() + self.image.as_ref().map_or(0, |image| image.bytes.len())
    }
}

#[derive(Debug)]
pub struct BlobCache {
    capacity: usize,
    entries: Mutex<Entries>,
}

#[derive(Debug, Default)]
struct Entries {
    blobs: HashMap<String, Entry>,
    total_bytes: usize,
    clock: u64,
}

#[derive(Debug)]
struct Entry {
    blob: Arc<CachedBlob>,
    last_used: u64,
}

impl Default for BlobCache {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY_BYTES)
    }
}

impl BlobCache {
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Mutex::default(),
        }
    }

    #[must_use]
    pub fn get(&self, blob_id: &str) -> Option<Arc<CachedBlob>> {
        self.lock().touch(blob_id)
    }

    pub async fn fetch(
        &self,
        client: &MimirClient,
        item_id: &str,
        blob_id: &str,
    ) -> ClientResult<Arc<CachedBlob>> {
        let cached = self.get(blob_id);
        let etag = cached.as_ref().and_then(|blob| blob.etag.as_deref());
        match client.get_blob(blob_id, etag).await {
            Ok(BlobResponse::Found(download)) => {
                let blob = Arc::new(CachedBlob::new(item_id, download));
                self.lock().insert(blob_id, &blob, self.capacity);
                Ok(blob)
            }
            Ok(BlobResponse::NotModified { .. }) => cached
                .ok_or_else(|| ClientError::Decode(format!("blob {blob_id} was never downloaded"))),
            Err(err) => {
                if err.is_not_found() {
                    self.lock().remove(blob_id);
                }
                Err(err)
            }
        }
    }

    pub fn invalidate_item(&self, item_id: &str) {
        let mut entries = self.lock();
        entries
            .blobs
            .retain(|_, entry| entry.blob.item_id != item_id);
        entries.total_bytes = entries
            .blobs
            .values()
            .map(|entry| entry.blob.weight())
            .sum();
    }

    #[must_use]
    pub fn total_bytes(&self) -> usize {
        self.lock().total_bytes
    }

    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Entries {
    fn touch(&mut self, blob_id: &str) -> Option<Arc<CachedBlob>> {
        self.clock += 1;
        let entry = self.blobs.get_mut(blob_id)?;
        entry.last_used = self.clock;
        Some(Arc::clone(&entry.blob))
    }

    fn insert(&mut self, blob_id: &str, blob: &Arc<CachedBlob>, capacity: usize) {
        self.remove(blob_id);
        if blob.weight() > capacity {
            return;
        }
        while self.total_bytes + blob.weight() > capacity {
            let Some(oldest) = self
                .blobs
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            self.remove(&oldest);
        }
        self.clock += 1;
        self.total_bytes += blob.weight();
        self.blobs.insert(
            blob_id.to_string(),
            Entry {
                blob: Arc::clone(blob),
                last_used: self.clock,
            },
        );
    }

    fn remove(&mut self, blob_id: &str) {
        if let Some(entry) = self.blobs.remove(blob_id) {
            self.total_bytes -= entry.blob.weight();
        }
    }
}
