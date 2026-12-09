// [LAYER: INFRASTRUCTURE]
//! Content-addressed image & media store synced with `R2ObjectStore` via the `HCASOBJ` v1
//! compression data kernel.
//!
//! Layout in `R2ObjectStore`:
//! - `media/blobs/{sha256}.hcas`: Immutable, deduplicated image bytes wrapped in `HCASOBJ` v1.
//! - `media/meta/{id}.json`: Compressed `MediaAsset` manifest linking an asset ID to its CAS blob.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use chrono::Utc;
use uuid::Uuid;

use crate::domain::{FabricError, ImageFormat, MediaAsset};
use crate::plumbing::sync::SharedState;
use crate::storage::R2ObjectStore;

pub const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
const MEDIA_BLOB_PREFIX: &str = "media/blobs";
const MEDIA_META_PREFIX: &str = "media/meta/";

#[derive(Default)]
struct MediaIndex {
    assets: HashMap<String, MediaAsset>,
    blob_refs: HashMap<String, usize>,
}

#[derive(Clone)]
pub struct MediaStore {
    r2: R2ObjectStore,
    index: SharedState<MediaIndex>,
    epoch: Arc<AtomicU64>,
}

impl MediaStore {
    pub fn new(r2: R2ObjectStore) -> Self {
        let mut index = MediaIndex::default();
        for key in r2.list_prefix(MEDIA_META_PREFIX) {
            if key.ends_with(".json") {
                if let Ok(Some(bytes)) = r2.get_decompressed(&key, None) {
                    if let Ok(asset) = serde_json::from_slice::<MediaAsset>(&bytes) {
                        *index.blob_refs.entry(asset.sha256.clone()).or_insert(0) += 1;
                        index.assets.insert(asset.id.clone(), asset);
                    }
                }
            }
        }
        Self {
            r2,
            index: SharedState::new(index),
            epoch: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    pub fn get_metadata(&self, id: &str) -> Option<MediaAsset> {
        self.index.read().assets.get(id).cloned()
    }

    pub fn upload(&self, raw_filename: &str, bytes: &[u8]) -> Result<MediaAsset, FabricError> {
        if bytes.is_empty() {
            return Err(FabricError::BadRequest(
                "image payload cannot be empty".to_string(),
            ));
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(FabricError::BadRequest(format!(
                "image payload exceeds {MAX_IMAGE_BYTES} byte limit"
            )));
        }

        let format = sniff_image_format(bytes)?;
        let filename = sanitize_filename(raw_filename, format);
        let cas = self.r2.put_compressed_cas(MEDIA_BLOB_PREFIX, bytes)?;

        let id = Uuid::new_v4().to_string();
        let asset = MediaAsset {
            id: id.clone(),
            sha256: cas.sha256,
            r2_key: cas.key,
            url: format!("/api/media/{id}"),
            format,
            mime_type: format.mime_type().to_string(),
            filename,
            raw_bytes: cas.raw_len,
            stored_bytes: cas.stored_len,
            compressed: cas.compressed,
            deduplicated: cas.deduplicated,
            created_at: Utc::now(),
        };

        let meta_key = format!("{MEDIA_META_PREFIX}{id}.json");
        let meta_json = serde_json::to_vec(&asset)
            .map_err(|e| FabricError::Internal(format!("failed to serialize media meta: {e}")))?;
        self.r2.put_bytes_compressed(&meta_key, &meta_json)?;
        {
            let mut idx = self.index.write();
            *idx.blob_refs.entry(asset.sha256.clone()).or_insert(0) += 1;
            idx.assets.insert(id, asset.clone());
        }
        self.epoch.fetch_add(1, Ordering::AcqRel);
        Ok(asset)
    }

    pub fn get_bytes(&self, id: &str) -> Result<Option<(MediaAsset, Vec<u8>)>, FabricError> {
        let Some(asset) = self.index.read().assets.get(id).cloned() else {
            return Ok(None);
        };
        let Some(raw) = self
            .r2
            .get_decompressed(&asset.r2_key, Some(&asset.sha256))?
        else {
            return Ok(None);
        };
        Ok(Some((asset, raw)))
    }

    pub fn list(&self) -> Vec<MediaAsset> {
        let mut items: Vec<MediaAsset> = self.index.read().assets.values().cloned().collect();
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        items
    }

    pub fn delete(&self, id: &str) -> Result<bool, FabricError> {
        let (asset, last_ref) = {
            let mut idx = self.index.write();
            let Some(asset) = idx.assets.remove(id) else {
                return Ok(false);
            };
            let last_ref = match idx.blob_refs.get_mut(&asset.sha256) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    false
                }
                _ => {
                    idx.blob_refs.remove(&asset.sha256);
                    true
                }
            };
            (asset, last_ref)
        };
        let meta_key = format!("{MEDIA_META_PREFIX}{id}.json");
        self.r2.delete_key(&meta_key)?;
        if last_ref {
            self.r2.delete_key(&asset.r2_key)?;
        }
        self.epoch.fetch_add(1, Ordering::AcqRel);
        Ok(true)
    }
}

pub fn sniff_image_format(bytes: &[u8]) -> Result<ImageFormat, FabricError> {
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return Ok(ImageFormat::Png);
    }
    if bytes.len() >= 3 && bytes[..3] == [0xFF, 0xD8, 0xFF] {
        return Ok(ImageFormat::Jpeg);
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Ok(ImageFormat::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Ok(ImageFormat::Webp);
    }
    Err(FabricError::BadRequest(
        "unsupported or invalid image format (allowed: PNG, JPEG, WebP, GIF)".to_string(),
    ))
}

fn sanitize_filename(raw: &str, format: ImageFormat) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let cleaned: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(96)
        .collect();
    if cleaned.is_empty() || cleaned.starts_with('.') {
        format!("image.{}", format.extension())
    } else {
        cleaned
    }
}
