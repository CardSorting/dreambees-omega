// [LAYER: INFRASTRUCTURE]
//! R2 Object Store abstraction with strong read-after-write consistency,
//! conditional write semantics (`put_if_absent`), and atomic on-disk persistence.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use crate::domain::FabricError;
use crate::infrastructure::cas_codec::{decode_cas_object, encode_cas_object, CasObjectHeader};
use crate::infrastructure::r2_coherence::{
    acquire_lock_at, atomic_write_file, write_new_file_exclusive, DiskFileLock,
};
use crate::plumbing::sync::SharedState;

pub type BatchGetEntry = (String, Option<Vec<u8>>);

#[derive(Debug, Clone)]
pub struct CasPutResult {
    pub key: String,
    pub sha256: String,
    pub raw_len: u64,
    pub stored_len: u64,
    pub compressed: bool,
    pub deduplicated: bool,
}

#[derive(Clone, Default)]
pub struct R2ObjectStore {
    pub(crate) objects: SharedState<HashMap<String, Vec<u8>>>,
    pub(crate) cache_bytes: Arc<AtomicUsize>,
    pub(crate) write_epoch: Arc<AtomicU64>,
    pub(crate) prefix_epochs: SharedState<HashMap<String, u64>>,
    pub(crate) root_dir: Option<PathBuf>,
}

impl R2ObjectStore {
    pub fn new() -> Self {
        Self {
            objects: SharedState::default(),
            cache_bytes: Arc::new(AtomicUsize::new(0)),
            write_epoch: Arc::new(AtomicU64::new(1)),
            prefix_epochs: SharedState::default(),
            root_dir: None,
        }
    }

    pub fn open(root_dir: impl Into<PathBuf>) -> Result<Self, FabricError> {
        let dir = root_dir.into();
        fs::create_dir_all(&dir)
            .map_err(|e| FabricError::BadRequest(format!("failed to create R2 directory: {e}")))?;
        let mut loaded = HashMap::new();
        let mut loaded_bytes = 0usize;
        Self::load_dir_recursive(&dir, &dir, &mut loaded, &mut loaded_bytes)?;
        Ok(Self {
            objects: SharedState::new(loaded),
            cache_bytes: Arc::new(AtomicUsize::new(loaded_bytes)),
            write_epoch: Arc::new(AtomicU64::new(1)),
            prefix_epochs: SharedState::default(),
            root_dir: Some(dir),
        })
    }

    fn bump_key_epoch(&self, key: &str) {
        let next = self.write_epoch.fetch_add(1, Ordering::AcqRel) + 1;
        let prefix = key.split('/').next().unwrap_or("");
        self.prefix_epochs.write().insert(prefix.to_string(), next);
    }

    pub fn write_epoch(&self) -> u64 {
        self.write_epoch.load(Ordering::Acquire)
    }

    pub fn prefix_epoch(&self, prefix: &str) -> u64 {
        let top = prefix.trim_end_matches('/').split('/').next().unwrap_or("");
        self.prefix_epochs.read().get(top).copied().unwrap_or(1)
    }

    pub fn root_dir(&self) -> Option<&Path> {
        self.root_dir.as_deref()
    }

    fn load_dir_recursive(
        base: &Path,
        current: &Path,
        out: &mut HashMap<String, Vec<u8>>,
        total_bytes: &mut usize,
    ) -> Result<(), FabricError> {
        let entries = fs::read_dir(current)
            .map_err(|e| FabricError::Internal(format!("failed to read R2 dir: {e}")))?;
        for entry in entries {
            let entry = entry
                .map_err(|e| FabricError::Internal(format!("failed to read R2 entry: {e}")))?;
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.starts_with('.') || name.ends_with(".lock") {
                    continue;
                }
            }
            if path.is_dir() {
                Self::load_dir_recursive(base, &path, out, total_bytes)?;
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .map_err(|e| FabricError::Internal(format!("invalid R2 path: {e}")))?;
                let key = rel.to_string_lossy().replace('\\', "/");
                let bytes = fs::read(&path)
                    .map_err(|e| FabricError::Internal(format!("failed to read R2 object: {e}")))?;
                *total_bytes += bytes.len();
                out.insert(key, bytes);
            }
        }
        Ok(())
    }

    fn validate_key(key: &str) -> Result<PathBuf, FabricError> {
        if key.trim().is_empty() || key.len() > 512 {
            return Err(FabricError::BadRequest(
                "R2 key must be 1..=512 characters".to_string(),
            ));
        }
        if key.bytes().any(|b| b == 0 || b < 0x20) {
            return Err(FabricError::BadRequest(
                "R2 key contains invalid control characters".to_string(),
            ));
        }
        let mut rel = PathBuf::new();
        for comp in Path::new(key).components() {
            match comp {
                Component::Normal(seg) => rel.push(seg),
                _ => {
                    return Err(FabricError::BadRequest(format!(
                        "invalid R2 key path traversal: {key}"
                    )))
                }
            }
        }
        Ok(rel)
    }

    pub fn put_bytes(&self, key: &str, bytes: &[u8]) -> Result<(), FabricError> {
        let rel = Self::validate_key(key)?;
        if let Some(ref root) = self.root_dir {
            atomic_write_file(&root.join(&rel), bytes)?;
        }
        let mut map = self.objects.write();
        let prev_len = map.get(key).map(|v| v.len()).unwrap_or(0);
        map.insert(key.to_string(), bytes.to_vec());
        if bytes.len() >= prev_len {
            self.cache_bytes
                .fetch_add(bytes.len() - prev_len, Ordering::Relaxed);
        } else {
            self.cache_bytes
                .fetch_sub(prev_len - bytes.len(), Ordering::Relaxed);
        }
        drop(map);
        self.bump_key_epoch(key);
        Ok(())
    }

    pub fn put_if_absent(&self, key: &str, bytes: &[u8]) -> Result<bool, FabricError> {
        let rel = Self::validate_key(key)?;
        let mut map = self.objects.write();
        if map.contains_key(key) {
            return Ok(false);
        }
        if let Some(ref root) = self.root_dir {
            match write_new_file_exclusive(&root.join(&rel), bytes) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
                Err(e) => {
                    return Err(FabricError::Internal(format!(
                        "R2 put_if_absent failed: {e}"
                    )))
                }
            }
        }
        map.insert(key.to_string(), bytes.to_vec());
        self.cache_bytes.fetch_add(bytes.len(), Ordering::Relaxed);
        drop(map);
        self.bump_key_epoch(key);
        Ok(true)
    }

    pub fn get_bytes(&self, key: &str) -> Result<Option<Vec<u8>>, FabricError> {
        let rel = Self::validate_key(key)?;
        if let Some(found) = self.objects.read().get(key).cloned() {
            return Ok(Some(found));
        }
        if let Some(ref root) = self.root_dir {
            let full = root.join(&rel);
            if full.exists() {
                let bytes = fs::read(&full)
                    .map_err(|e| FabricError::Internal(format!("R2 read failed: {e}")))?;
                let mut map = self.objects.write();
                let prev_len = map.get(key).map(|v| v.len()).unwrap_or(0);
                map.insert(key.to_string(), bytes.clone());
                if bytes.len() >= prev_len {
                    self.cache_bytes
                        .fetch_add(bytes.len() - prev_len, Ordering::Relaxed);
                } else {
                    self.cache_bytes
                        .fetch_sub(prev_len - bytes.len(), Ordering::Relaxed);
                }
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }

    pub fn delete_key(&self, key: &str) -> Result<bool, FabricError> {
        let rel = Self::validate_key(key)?;
        if let Some(ref root) = self.root_dir {
            let full = root.join(&rel);
            if full.exists() {
                fs::remove_file(&full)
                    .map_err(|e| FabricError::Internal(format!("R2 delete failed: {e}")))?;
            }
        }
        let removed = self.objects.write().remove(key);
        if let Some(prev) = removed {
            self.cache_bytes.fetch_sub(prev.len(), Ordering::Relaxed);
            self.bump_key_epoch(key);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Reads multiple keys in a single batch without holding the read lock across disk misses.
    pub fn get_bytes_batch(&self, keys: &[String]) -> Result<Vec<BatchGetEntry>, FabricError> {
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            out.push((key.clone(), self.get_bytes(key)?));
        }
        Ok(out)
    }

    pub fn list_prefix(&self, prefix: &str) -> Vec<String> {
        let mut keys: Vec<String> = self
            .objects
            .read()
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect();
        keys.sort();
        keys
    }

    pub fn object_count(&self) -> usize {
        self.objects.read().len()
    }

    pub fn total_bytes(&self) -> usize {
        self.cache_bytes.load(Ordering::Relaxed)
    }

    pub fn acquire_disk_lock(
        &self,
        key: &str,
        timeout_ms: u64,
    ) -> Result<Option<DiskFileLock>, FabricError> {
        let rel = Self::validate_key(key)?;
        if let Some(ref root) = self.root_dir {
            Ok(Some(acquire_lock_at(&root.join(rel), timeout_ms)?))
        } else {
            Ok(None)
        }
    }

    /// Encodes `raw` using the `HCASOBJ` v1 compression data kernel and stores it at
    /// `{prefix}/{sha256}.hcas` via `put_if_absent` (content-addressed deduplication).
    pub fn put_compressed_cas(
        &self,
        prefix: &str,
        raw: &[u8],
    ) -> Result<CasPutResult, FabricError> {
        let trimmed = prefix.trim_end_matches('/');
        let (frame, header) = encode_cas_object(raw)?;
        let sha256 = header.sha256_hex();
        let key = if trimmed.is_empty() {
            format!("{sha256}.hcas")
        } else {
            format!("{trimmed}/{sha256}.hcas")
        };
        let inserted = self.put_if_absent(&key, &frame)?;
        Ok(CasPutResult {
            key,
            sha256,
            raw_len: header.raw_len,
            stored_len: frame.len() as u64,
            compressed: header.is_compressed(),
            deduplicated: !inserted,
        })
    }

    /// Encodes `raw` using the `HCASOBJ` v1 compression data kernel and writes to `key`.
    pub fn put_bytes_compressed(
        &self,
        key: &str,
        raw: &[u8],
    ) -> Result<CasObjectHeader, FabricError> {
        let (frame, header) = encode_cas_object(raw)?;
        self.put_bytes(key, &frame)?;
        Ok(header)
    }

    /// Reads `key` from R2 and decodes strict `HCASOBJ` v1 with SHA-256 verification.
    pub fn get_decompressed(
        &self,
        key: &str,
        expected_sha256: Option<&str>,
    ) -> Result<Option<Vec<u8>>, FabricError> {
        let rel = Self::validate_key(key)?;
        if let Some(encoded) = self.objects.read().get(key) {
            let (raw, _) = decode_cas_object(encoded, expected_sha256)?;
            return Ok(Some(raw));
        }
        if let Some(ref root) = self.root_dir {
            let full = root.join(&rel);
            if full.exists() {
                let encoded = fs::read(&full)
                    .map_err(|e| FabricError::Internal(format!("R2 read failed: {e}")))?;
                let (raw, _) = decode_cas_object(&encoded, expected_sha256)?;
                self.cache_bytes.fetch_add(encoded.len(), Ordering::Relaxed);
                self.objects.write().insert(key.to_string(), encoded);
                return Ok(Some(raw));
            }
        }
        Ok(None)
    }
}
