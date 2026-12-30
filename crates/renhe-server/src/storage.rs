use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use renhe_core::{
    new_id, validate_sha256_hex, AppError, AppResult, ByteRange, StorageBackend, StoredObject,
};

/// Content-addressed local disk storage seam.
#[derive(Clone)]
pub struct LocalDiskStorage {
    root: PathBuf,
}

impl LocalDiskStorage {
    pub fn new(root: PathBuf) -> AppResult<Self> {
        std::fs::create_dir_all(&root)
            .map_err(|e| AppError::internal(format!("create media dir failed: {e}")))?;
        Ok(Self { root })
    }

    pub fn key_for_sha(sha256: &str) -> AppResult<String> {
        let valid = validate_sha256_hex(sha256)?;
        Ok(format!("{}/{}/{}", &valid[..2], &valid[2..4], valid))
    }

    fn path_for_key(&self, storage_key: &str) -> AppResult<PathBuf> {
        // Strictly reject path traversal segments and enforce `<h0..2>/<h2..4>/<sha256>`.
        let mut parts = storage_key.split('/');
        let (Some(p1), Some(p2), Some(file), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(AppError::bad_request("invalid storage key"));
        };
        let valid = validate_sha256_hex(file)?;
        if p1 != &valid[..2] || p2 != &valid[2..4] {
            return Err(AppError::bad_request("invalid storage key prefix"));
        }
        Ok(self.root.join(p1).join(p2).join(valid))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[async_trait]
impl StorageBackend for LocalDiskStorage {
    async fn put(&self, sha256: &str, bytes: &[u8]) -> AppResult<StoredObject> {
        let key = Self::key_for_sha(sha256)?;
        let path = self.path_for_key(&key)?;
        let sha_owned = validate_sha256_hex(sha256)?;
        let data = bytes.to_vec();
        let size_bytes = data.len() as u64;

        tokio::task::spawn_blocking(move || {
            if path.exists() {
                return Ok(());
            }
            let parent = path
                .parent()
                .ok_or_else(|| AppError::internal("storage path has no parent directory"))?;
            std::fs::create_dir_all(parent)
                .map_err(|e| AppError::internal(format!("create blob subdir failed: {e}")))?;

            // Write atomically via a unique temp file in the target shard directory,
            // guaranteeing cleanup on any error and zero partially written blobs.
            let tmp_path = parent.join(format!(".tmp-{sha_owned}-{}", new_id()));
            let write_result = (|| -> std::io::Result<()> {
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp_path)?;
                file.write_all(&data)?;
                file.sync_all()?;
                drop(file);
                if path.exists() {
                    let _ = std::fs::remove_file(&tmp_path);
                    return Ok(());
                }
                std::fs::rename(&tmp_path, &path)?;
                Ok(())
            })();

            if let Err(err) = write_result {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(AppError::internal(format!("write blob failed: {err}")));
            }
            Ok::<_, AppError>(())
        })
        .await
        .map_err(|e| AppError::internal(format!("storage put task failed: {e}")))??;

        Ok(StoredObject {
            storage_key: key,
            size_bytes,
        })
    }

    async fn get(&self, storage_key: &str, range: Option<ByteRange>) -> AppResult<Vec<u8>> {
        let path = self.path_for_key(storage_key)?;
        tokio::task::spawn_blocking(move || {
            let mut file = std::fs::File::open(&path)
                .map_err(|_| AppError::not_found("media object not found"))?;
            if let Some(r) = range {
                let total_len = file
                    .metadata()
                    .map_err(|e| AppError::internal(format!("stat blob failed: {e}")))?
                    .len();
                if r.start >= total_len || r.start > r.end_inclusive {
                    return Err(AppError::bad_request("invalid byte range"));
                }
                let end = r.end_inclusive.min(total_len - 1);
                let to_read = (end - r.start + 1) as usize;
                file.seek(SeekFrom::Start(r.start))
                    .map_err(|e| AppError::internal(format!("seek blob failed: {e}")))?;
                let mut buf = Vec::with_capacity(to_read);
                file.take(to_read as u64)
                    .read_to_end(&mut buf)
                    .map_err(|e| AppError::internal(format!("read blob range failed: {e}")))?;
                return Ok(buf);
            }
            let mut buf = Vec::new();
            file.read_to_end(&mut buf)
                .map_err(|e| AppError::internal(format!("read blob failed: {e}")))?;
            Ok(buf)
        })
        .await
        .map_err(|e| AppError::internal(format!("storage get task failed: {e}")))?
    }

    async fn head(&self, storage_key: &str) -> AppResult<Option<u64>> {
        let path = self.path_for_key(storage_key)?;
        tokio::task::spawn_blocking(move || match std::fs::metadata(&path) {
            Ok(meta) => Ok(Some(meta.len())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(AppError::internal(format!("stat blob failed: {e}"))),
        })
        .await
        .map_err(|e| AppError::internal(format!("storage head task failed: {e}")))?
    }

    async fn exists(&self, storage_key: &str) -> AppResult<bool> {
        Ok(self.head(storage_key).await?.is_some())
    }
}
