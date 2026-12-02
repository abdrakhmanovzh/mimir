use std::fmt::Write;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use async_trait::async_trait;
use bytes::Bytes;
use sha2::{Digest, Sha256};
use sinus_core::{BlobStore, CoreError, CoreResult, new_id};
use tokio::fs;

#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

#[must_use]
pub fn storage_key_for_sha(sha256: &str) -> String {
    if sha256.len() >= 4 && sha256.is_ascii() {
        format!("{}/{}/{sha256}", &sha256[..2], &sha256[2..4])
    } else {
        sha256.to_string()
    }
}

#[derive(Debug, Clone)]
pub struct LocalFsBlobStore {
    root: PathBuf,
}

impl LocalFsBlobStore {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn resolve_path(&self, key: &str) -> CoreResult<PathBuf> {
        if key.is_empty() || key.contains('\\') {
            return Err(CoreError::InvalidInput(format!("invalid blob key: {key}")));
        }

        let rel = Path::new(key);
        let mut clean = PathBuf::new();
        for component in rel.components() {
            match component {
                Component::Normal(part) => clean.push(part),
                _ => {
                    return Err(CoreError::InvalidInput(format!("invalid blob key: {key}")));
                }
            }
        }

        if clean.as_os_str().is_empty() {
            return Err(CoreError::InvalidInput(format!("invalid blob key: {key}")));
        }

        Ok(self.root.join(clean))
    }
}

#[async_trait]
impl BlobStore for LocalFsBlobStore {
    async fn put(&self, key: &str, bytes: Bytes) -> CoreResult<()> {
        let target = self.resolve_path(key)?;
        let Some(parent) = target.parent() else {
            return Err(CoreError::InvalidInput(format!("invalid blob key: {key}")));
        };

        fs::create_dir_all(parent)
            .await
            .map_err(|e| CoreError::Storage(format!("failed to create blob dir: {e}")))?;

        let tmp_name = format!(".tmp.{}", new_id());
        let tmp_path = parent.join(tmp_name);

        fs::write(&tmp_path, &bytes)
            .await
            .map_err(|e| CoreError::Storage(format!("failed to write temp blob: {e}")))?;

        if let Err(err) = fs::rename(&tmp_path, &target).await {
            let _ = fs::remove_file(&tmp_path).await;
            return Err(CoreError::Storage(format!("failed to commit blob: {err}")));
        }

        Ok(())
    }

    async fn get(&self, key: &str) -> CoreResult<Option<Bytes>> {
        let target = self.resolve_path(key)?;
        match fs::read(&target).await {
            Ok(data) => Ok(Some(Bytes::from(data))),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(CoreError::Storage(format!("failed to read blob: {err}"))),
        }
    }

    async fn delete(&self, key: &str) -> CoreResult<()> {
        let target = self.resolve_path(key)?;
        match fs::remove_file(&target).await {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => Err(CoreError::Storage(format!("failed to delete blob: {err}"))),
        }
    }

    async fn exists(&self, key: &str) -> CoreResult<bool> {
        let target = self.resolve_path(key)?;
        fs::try_exists(&target)
            .await
            .map_err(|e| CoreError::Storage(format!("failed to stat blob: {e}")))
    }
}
