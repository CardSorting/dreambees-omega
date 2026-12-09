// [LAYER: INFRASTRUCTURE]
//! Single-tenant bridge connecting `R2ObjectStore` with `HEAV3NS-PRESS`
//! Markdown rendering, slugification, and SHA-256 content-addressed storage.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use chrono::Utc;
use heav3ns_press::plumbing::hash::sha256_digest;
use heav3ns_press::plumbing::markdown::markdown_to_html;
use heav3ns_press::plumbing::slug::{is_valid_slug, slugify};

use crate::domain::{FabricError, StorePage, UpsertPageRequest};
use crate::plumbing::sync::SharedState;
use crate::storage::R2ObjectStore;

#[derive(Clone)]
pub struct PressBridge {
    r2: R2ObjectStore,
    pages: SharedState<HashMap<String, StorePage>>,
    epoch: Arc<AtomicU64>,
}

impl PressBridge {
    pub fn new(r2: R2ObjectStore) -> Self {
        let mut loaded = HashMap::new();
        for key in r2.list_prefix("press/pages/") {
            if key.ends_with(".json") {
                if let Ok(Some(bytes)) = r2.get_bytes(&key) {
                    if let Ok(page) = serde_json::from_slice::<StorePage>(&bytes) {
                        loaded.insert(page.slug.clone(), page);
                    }
                }
            }
        }
        Self {
            r2,
            pages: SharedState::new(loaded),
            epoch: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    pub fn upsert_page(&self, req: UpsertPageRequest) -> Result<StorePage, FabricError> {
        let raw_slug = if req.slug.trim().is_empty() {
            slugify(&req.title)
        } else {
            slugify(&req.slug)
        };
        if !is_valid_slug(&raw_slug)
            || matches!(
                raw_slug.as_str(),
                "api"
                    | "admin"
                    | "cart"
                    | "checkout"
                    | "catalog"
                    | "account"
                    | "healthz"
                    | "readyz"
            )
        {
            return Err(FabricError::BadRequest(format!(
                "invalid or reserved page slug: {}",
                req.slug
            )));
        }
        if req.body_markdown.len() > 256 * 1024 {
            return Err(FabricError::BadRequest(
                "page markdown exceeds 256 KiB limit".to_string(),
            ));
        }
        let title = req.title.trim().to_string();
        if title.is_empty() {
            return Err(FabricError::BadRequest(
                "page title cannot be empty".to_string(),
            ));
        }

        let body_html = markdown_to_html(&req.body_markdown);
        let content_hash = sha256_digest(req.body_markdown.as_bytes());
        let page = StorePage {
            slug: raw_slug.clone(),
            title,
            body_markdown: req.body_markdown,
            body_html,
            content_hash: content_hash.clone(),
            published: req.published,
            updated_at: Utc::now(),
        };

        // Store immutable CAS blob of markdown + metadata in R2ObjectStore
        let cas_key = format!("press/cas/{content_hash}.md");
        let _ = self
            .r2
            .put_if_absent(&cas_key, page.body_markdown.as_bytes())?;

        let page_key = format!("press/pages/{raw_slug}.json");
        let json_bytes = serde_json::to_vec_pretty(&page)
            .map_err(|e| FabricError::Internal(format!("failed to serialize page: {e}")))?;
        self.r2.put_bytes(&page_key, &json_bytes)?;
        self.pages.write().insert(raw_slug, page.clone());
        self.epoch.fetch_add(1, Ordering::AcqRel);
        Ok(page)
    }

    pub fn get_page(&self, slug: &str, include_unpublished: bool) -> Option<StorePage> {
        self.pages
            .read()
            .get(slug)
            .filter(|p| include_unpublished || p.published)
            .cloned()
    }

    pub fn list_pages(&self, include_unpublished: bool) -> Vec<StorePage> {
        let mut list: Vec<StorePage> = self
            .pages
            .read()
            .values()
            .filter(|p| include_unpublished || p.published)
            .cloned()
            .collect();
        list.sort_by(|a, b| a.slug.cmp(&b.slug));
        list
    }

    pub fn delete_page(&self, slug: &str) -> Result<bool, FabricError> {
        let page_key = format!("press/pages/{slug}.json");
        self.r2.delete_key(&page_key)?;
        let removed = self.pages.write().remove(slug).is_some();
        if removed {
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
        Ok(removed)
    }
}
