// [LAYER: CORE]
//! Single-tenant store, catalog, cart, checkout, order, promotion, auth, and CMS page orchestration.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use heav3ns_press::plumbing::slug::slugify;
use uuid::Uuid;

use crate::domain::{
    AddCartItemRequest, AdjustInventoryRequest, AuthResponse, BulkCreateProductsResponse,
    BulkProductFailure, Cart, CartItem, CartStatus, ChangePasswordRequest, CheckoutCartRequest,
    CreateProductRequest, CreatePromotionRequest, DiscountType, FabricError, FulfillOrderRequest,
    LoginRequest, MediaAsset, Order, OrderItem, OrderStatus, Product, ProductStatus,
    PromoValidationResult, Promotion, PublicUser, RegisterRequest, StoreConfig, StorePage,
    TransitionOrderRequest, UpdateCartItemRequest, UpdateProductRequest, UpdateStoreConfigRequest,
    UpsertPageRequest, UserAccount, UserRole, UserSession, ValidatePromoRequest,
};
use crate::infrastructure::{MediaStore, PressBridge};
use crate::ledger::{
    generate_order_number, D1Ledger, LedgerState, LedgerWalEntry, PersistenceStats,
};
use crate::plumbing::crypto::{generate_random_token, hash_password, sha256_hex, verify_password};
use crate::plumbing::sync::{SharedState, StripedLocks};
use crate::storage::R2ObjectStore;

const MAX_LOGIN_FAILURES: u32 = 5;
const LOGIN_LOCKOUT_SECS: i64 = 300;
const MAX_CART_ITEMS: usize = 100;
const MAX_LINE_QUANTITY: u32 = 999;

#[derive(Clone)]
pub struct StoreService {
    ledger: D1Ledger,
    r2: R2ObjectStore,
    press: PressBridge,
    media: MediaStore,
    cart_locks: std::sync::Arc<StripedLocks<128>>,
    login_failures: SharedState<HashMap<String, (u32, DateTime<Utc>)>>,
}

impl StoreService {
    pub fn new(ledger: D1Ledger, r2: R2ObjectStore, press: PressBridge) -> Self {
        let media = MediaStore::new(r2.clone());
        Self {
            ledger,
            r2,
            press,
            media,
            cart_locks: std::sync::Arc::new(StripedLocks::new()),
            login_failures: SharedState::default(),
        }
    }

    pub fn persistence_stats(&self) -> PersistenceStats {
        self.ledger.persistence_stats()
    }

    pub fn storage_stats(&self) -> (usize, usize) {
        (self.r2.object_count(), self.r2.total_bytes())
    }

    pub fn force_compact(&self) -> Result<(), FabricError> {
        self.ledger.force_compact()
    }

    pub fn catalog_epoch(&self) -> u64 {
        self.ledger.catalog_epoch()
    }

    pub fn store_epoch(&self) -> u64 {
        self.ledger.store_epoch()
    }

    pub fn pages_epoch(&self) -> u64 {
        self.press.epoch()
    }

    pub fn media_epoch(&self) -> u64 {
        self.media.epoch()
    }

    // -------------------------------------------------------------------------
    // R2 Media & HCASOBJ Compression Store
    // -------------------------------------------------------------------------

    pub fn upload_media(&self, filename: &str, bytes: &[u8]) -> Result<MediaAsset, FabricError> {
        self.media.upload(filename, bytes)
    }

    pub fn get_media_metadata(&self, id: &str) -> Option<MediaAsset> {
        self.media.get_metadata(id)
    }

    pub fn get_media(&self, id: &str) -> Result<Option<(MediaAsset, Vec<u8>)>, FabricError> {
        self.media.get_bytes(id)
    }

    pub fn list_media(&self) -> Vec<MediaAsset> {
        self.media.list()
    }

    pub fn delete_media(&self, id: &str) -> Result<bool, FabricError> {
        self.media.delete(id)
    }

    // -------------------------------------------------------------------------
    // Store Config & HEAV3NS-PRESS Pages
    // -------------------------------------------------------------------------

    pub fn get_store_config(&self) -> StoreConfig {
        self.ledger.read_state(|s| s.store_config.clone())
    }

    pub fn update_store_config(
        &self,
        req: UpdateStoreConfigRequest,
    ) -> Result<StoreConfig, FabricError> {
        self.ledger.commit(|state, seq| {
            let mut cfg = state.store_config.clone();
            if let Some(v) = req.store_name {
                let t = v.trim();
                if t.is_empty() {
                    return Err(FabricError::BadRequest(
                        "store_name cannot be empty".to_string(),
                    ));
                }
                cfg.store_name = t.to_string();
            }
            if let Some(v) = req.tagline {
                cfg.tagline = v.trim().to_string();
            }
            if let Some(v) = req.description {
                cfg.description = v.trim().to_string();
            }
            if let Some(v) = req.currency {
                let c = v.trim().to_ascii_uppercase();
                if c.len() != 3 {
                    return Err(FabricError::BadRequest(
                        "currency must be 3-letter ISO code".to_string(),
                    ));
                }
                cfg.currency = c;
            }
            if let Some(v) = req.hero_title {
                cfg.hero_title = v.trim().to_string();
            }
            if let Some(v) = req.hero_subtitle {
                cfg.hero_subtitle = v.trim().to_string();
            }
            if let Some(v) = req.accent_color {
                cfg.accent_color = v.trim().to_string();
            }
            if let Some(v) = req.support_email {
                cfg.support_email = v.trim().to_string();
            }
            if let Some(v) = req.shipping_flat_rate_cents {
                cfg.shipping_flat_rate_cents = v;
            }
            if let Some(v) = req.free_shipping_threshold_cents {
                cfg.free_shipping_threshold_cents = v;
            }
            if let Some(v) = req.tax_rate_bps {
                if v > 5000 {
                    return Err(FabricError::BadRequest(
                        "tax_rate_bps cannot exceed 5000 (50%)".to_string(),
                    ));
                }
                cfg.tax_rate_bps = v;
            }
            if let Some(v) = req.published {
                cfg.published = v;
            }
            cfg.updated_at = Utc::now();
            Ok((
                LedgerWalEntry::UpdateStoreConfig {
                    seq,
                    config: cfg.clone(),
                },
                cfg,
            ))
        })
    }

    pub fn list_pages(&self, include_unpublished: bool) -> Vec<StorePage> {
        self.press.list_pages(include_unpublished)
    }

    pub fn get_page(
        &self,
        slug: &str,
        include_unpublished: bool,
    ) -> Result<StorePage, FabricError> {
        self.press
            .get_page(slug, include_unpublished)
            .ok_or_else(|| FabricError::NotFound(format!("page '{slug}' not found")))
    }

    pub fn upsert_page(&self, req: UpsertPageRequest) -> Result<StorePage, FabricError> {
        self.press.upsert_page(req)
    }

    pub fn delete_page(&self, slug: &str) -> Result<bool, FabricError> {
        self.press.delete_page(slug)
    }

    // -------------------------------------------------------------------------
    // Auth & Sessions
    // -------------------------------------------------------------------------

    pub fn register_user(
        &self,
        req: RegisterRequest,
        guest_token: Option<&str>,
    ) -> Result<AuthResponse, FabricError> {
        let email = req.email.trim().to_ascii_lowercase();
        if email.is_empty()
            || email.len() > 254
            || !email.contains('@')
            || email.chars().any(char::is_control)
        {
            return Err(FabricError::BadRequest(
                "valid email (<= 254 chars) is required".to_string(),
            ));
        }
        let name = req.name.trim().to_string();
        if name.is_empty() || name.len() > 120 || name.chars().any(char::is_control) {
            return Err(FabricError::BadRequest(
                "valid name (<= 120 chars) is required".to_string(),
            ));
        }
        let password_hash = hash_password(&req.password)?;
        let user = UserAccount {
            id: format!("usr_{}", Uuid::new_v4().simple()),
            email: email.clone(),
            name,
            role: UserRole::Customer,
            password_hash,
            created_at: Utc::now(),
        };

        self.ledger.commit(|state, seq| {
            if state.email_index.contains_key(&email) {
                return Err(FabricError::Conflict(format!(
                    "account with email '{email}' already exists"
                )));
            }
            Ok((
                LedgerWalEntry::UpsertUser {
                    seq,
                    user: user.clone(),
                },
                (),
            ))
        })?;

        let token = self.create_session(&user.id)?;
        if let Some(gt) = guest_token {
            let _ = self.merge_guest_cart_into_user(gt, &user.id);
        }
        Ok(AuthResponse {
            token,
            user: PublicUser::from(&user),
        })
    }

    pub fn login_user(
        &self,
        req: LoginRequest,
        guest_token: Option<&str>,
    ) -> Result<AuthResponse, FabricError> {
        let email = req.email.trim().to_ascii_lowercase();
        if req.password.len() > 128 {
            return Err(FabricError::Unauthorized);
        }
        let now = Utc::now();
        {
            let failures = self.login_failures.read();
            if let Some((count, until)) = failures.get(&email) {
                if *count >= MAX_LOGIN_FAILURES && *until > now {
                    return Err(FabricError::Forbidden(
                        "too many failed login attempts; try again later".to_string(),
                    ));
                }
            }
        }

        let user = self.ledger.read_state(|state| {
            state
                .email_index
                .get(&email)
                .and_then(|id| state.users.get(id))
                .cloned()
        });
        let valid = user
            .as_ref()
            .is_some_and(|u| verify_password(&req.password, &u.password_hash));

        if !valid {
            let mut failures = self.login_failures.write();
            if failures.len() >= 10_000 && !failures.contains_key(&email) {
                failures.retain(|_, (_, until)| *until > now);
                if failures.len() >= 10_000 {
                    failures.clear();
                }
            }
            let entry = failures.entry(email).or_insert((0, now));
            if entry.1 <= now && entry.0 >= MAX_LOGIN_FAILURES {
                entry.0 = 0;
            }
            entry.0 = entry.0.saturating_add(1);
            entry.1 = now + ChronoDuration::seconds(LOGIN_LOCKOUT_SECS);
            return Err(FabricError::Unauthorized);
        }

        self.login_failures.write().remove(&email);
        let user = user.expect("validated user");
        let token = self.create_session(&user.id)?;
        if let Some(gt) = guest_token {
            let _ = self.merge_guest_cart_into_user(gt, &user.id);
        }
        Ok(AuthResponse {
            token,
            user: PublicUser::from(&user),
        })
    }

    fn create_session(&self, user_id: &str) -> Result<String, FabricError> {
        let raw_token = generate_random_token(32);
        let token_hash = sha256_hex(raw_token.as_bytes());
        let now = Utc::now();
        let session = UserSession {
            token_hash,
            user_id: user_id.to_string(),
            created_at: now,
            expires_at: now + ChronoDuration::days(14),
        };
        self.ledger.commit(|_, seq| {
            Ok((
                LedgerWalEntry::UpsertSession {
                    seq,
                    session: session.clone(),
                },
                (),
            ))
        })?;
        Ok(raw_token)
    }

    pub fn authenticate_token(&self, raw_token: &str) -> Option<PublicUser> {
        let token_hash = sha256_hex(raw_token.trim().as_bytes());
        let now = Utc::now();
        self.ledger.read_state(|state| {
            let session = state.sessions.get(&token_hash)?;
            if session.expires_at <= now {
                return None;
            }
            state.users.get(&session.user_id).map(PublicUser::from)
        })
    }

    pub fn logout_token(&self, raw_token: &str) -> Result<(), FabricError> {
        let token_hash = sha256_hex(raw_token.trim().as_bytes());
        self.ledger
            .commit(|_, seq| Ok((LedgerWalEntry::DeleteSession { seq, token_hash }, ())))
    }

    pub fn change_password(
        &self,
        user_id: &str,
        req: ChangePasswordRequest,
    ) -> Result<AuthResponse, FabricError> {
        let user = self
            .ledger
            .read_state(|s| s.users.get(user_id).cloned())
            .ok_or(FabricError::Unauthorized)?;
        if req.current_password.len() > 128
            || !verify_password(&req.current_password, &user.password_hash)
        {
            return Err(FabricError::Unauthorized);
        }
        let new_hash = hash_password(&req.new_password)?;
        let mut updated_user = user;
        updated_user.password_hash = new_hash;

        self.ledger.commit(|_, seq| {
            Ok((
                LedgerWalEntry::UpsertUser {
                    seq,
                    user: updated_user.clone(),
                },
                (),
            ))
        })?;
        self.ledger.commit(|_, seq| {
            Ok((
                LedgerWalEntry::RevokeUserSessions {
                    seq,
                    user_id: updated_user.id.clone(),
                },
                (),
            ))
        })?;

        let token = self.create_session(&updated_user.id)?;
        Ok(AuthResponse {
            token,
            user: PublicUser::from(&updated_user),
        })
    }

    // -------------------------------------------------------------------------
    // Catalog & Inventory
    // -------------------------------------------------------------------------

    pub fn list_products(
        &self,
        include_non_active: bool,
        category: Option<&str>,
        query: Option<&str>,
    ) -> Vec<Product> {
        let cat_filter = category
            .map(|c| c.trim().to_ascii_lowercase())
            .filter(|c| !c.is_empty());
        let q_filter = query
            .map(|q| q.trim().to_ascii_lowercase())
            .filter(|q| !q.is_empty());

        let mut items: Vec<Product> = self.ledger.read_state(|state| {
            state
                .products
                .values()
                .filter(|p| include_non_active || p.status == ProductStatus::Active)
                .filter(|p| {
                    if let Some(ref cat) = cat_filter {
                        p.category.to_ascii_lowercase() == *cat
                    } else {
                        true
                    }
                })
                .filter(|p| {
                    if let Some(ref q) = q_filter {
                        p.title.to_ascii_lowercase().contains(q)
                            || p.description.to_ascii_lowercase().contains(q)
                            || p.sku.to_ascii_lowercase().contains(q)
                            || p.tags.iter().any(|t| t.to_ascii_lowercase().contains(q))
                    } else {
                        true
                    }
                })
                .cloned()
                .collect()
        });
        items.sort_by(|a, b| {
            b.featured
                .cmp(&a.featured)
                .then_with(|| b.created_at.cmp(&a.created_at))
        });
        items
    }

    pub fn get_product(
        &self,
        id_or_slug: &str,
        include_non_active: bool,
    ) -> Result<Product, FabricError> {
        let found = self.ledger.read_state(|state| {
            state
                .products
                .get(id_or_slug)
                .or_else(|| state.products.values().find(|p| p.slug == id_or_slug))
                .filter(|p| include_non_active || p.status == ProductStatus::Active)
                .cloned()
        });
        found.ok_or_else(|| FabricError::NotFound(format!("product '{id_or_slug}' not found")))
    }

    fn validate_image_url(url: &Option<String>) -> Result<(), FabricError> {
        if let Some(u) = url {
            let trimmed = u.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with("https://")
                && !trimmed.starts_with("http://")
                && !trimmed.starts_with('/')
            {
                return Err(FabricError::BadRequest(
                    "image_url must start with https://, http://, or /".to_string(),
                ));
            }
        }
        Ok(())
    }

    pub fn create_product(&self, req: CreateProductRequest) -> Result<Product, FabricError> {
        let sku = req.sku.trim().to_string();
        let title = req.title.trim().to_string();
        if sku.is_empty() || title.is_empty() {
            return Err(FabricError::BadRequest(
                "sku and title are required".to_string(),
            ));
        }
        if sku.len() > 64 || sku.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(FabricError::BadRequest(
                "sku must be <= 64 chars with no whitespace".to_string(),
            ));
        }
        if title.len() > 200 || req.description.len() > 5000 {
            return Err(FabricError::BadRequest(
                "title (<=200) or description (<=5000) exceeds length limit".to_string(),
            ));
        }
        Self::validate_image_url(&req.image_url)?;
        let slug = req
            .slug
            .as_deref()
            .map(slugify)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| slugify(&title));

        let now = Utc::now();
        self.ledger.commit(|state, seq| {
            if state
                .products
                .values()
                .any(|p| p.sku.eq_ignore_ascii_case(&sku))
            {
                return Err(FabricError::Conflict(format!("SKU '{sku}' already exists")));
            }
            let mut unique_slug = slug.clone();
            let mut suffix = 2u32;
            while state.products.values().any(|p| p.slug == unique_slug) {
                unique_slug = format!("{slug}-{suffix}");
                suffix += 1;
            }
            let product = Product {
                id: format!("prod_{}", Uuid::new_v4().simple()),
                sku,
                title,
                slug: unique_slug,
                description: req.description.trim().to_string(),
                category: if req.category.trim().is_empty() {
                    "General".to_string()
                } else {
                    req.category.trim().to_string()
                },
                price_cents: req.price_cents,
                compare_at_price_cents: req.compare_at_price_cents,
                currency: state.store_config.currency.clone(),
                stock_quantity: req.stock_quantity,
                reserved_quantity: 0,
                image_url: req.image_url,
                tags: req.tags,
                status: req.status.unwrap_or(ProductStatus::Active),
                featured: req.featured,
                created_at: now,
                updated_at: now,
            };
            Ok((
                LedgerWalEntry::UpsertProduct {
                    seq,
                    product: product.clone(),
                },
                product,
            ))
        })
    }

    pub fn update_product(
        &self,
        id: &str,
        req: UpdateProductRequest,
    ) -> Result<Product, FabricError> {
        self.ledger.commit(|state, seq| {
            let mut prod = state
                .products
                .get(id)
                .cloned()
                .ok_or_else(|| FabricError::NotFound(format!("product '{id}' not found")))?;
            if let Some(v) = req.title {
                let t = v.trim();
                if t.is_empty() {
                    return Err(FabricError::BadRequest("title cannot be empty".to_string()));
                }
                prod.title = t.to_string();
            }
            if let Some(v) = req.description {
                prod.description = v.trim().to_string();
            }
            if let Some(v) = req.category {
                prod.category = v.trim().to_string();
            }
            if let Some(v) = req.price_cents {
                prod.price_cents = v;
            }
            if let Some(v) = req.compare_at_price_cents {
                prod.compare_at_price_cents = Some(v);
            }
            if let Some(v) = req.stock_quantity {
                prod.stock_quantity = v;
            }
            if let Some(ref v) = req.image_url {
                Self::validate_image_url(&Some(v.clone()))?;
                prod.image_url = Some(v.clone());
            }
            if let Some(v) = req.tags {
                prod.tags = v;
            }
            if let Some(v) = req.status {
                prod.status = v;
            }
            if let Some(v) = req.featured {
                prod.featured = v;
            }
            prod.updated_at = Utc::now();
            Ok((
                LedgerWalEntry::UpsertProduct {
                    seq,
                    product: prod.clone(),
                },
                prod,
            ))
        })
    }

    pub fn adjust_inventory(&self, req: AdjustInventoryRequest) -> Result<Product, FabricError> {
        self.ledger.commit(|state, seq| {
            let mut prod = state
                .products
                .get(&req.product_id)
                .cloned()
                .ok_or_else(|| {
                    FabricError::NotFound(format!("product '{}' not found", req.product_id))
                })?;
            let next_stock = (prod.stock_quantity as i64) + (req.delta as i64);
            if next_stock < 0 {
                return Err(FabricError::BadRequest(
                    "inventory cannot go below zero".to_string(),
                ));
            }
            prod.stock_quantity = next_stock as u32;
            prod.updated_at = Utc::now();
            Ok((
                LedgerWalEntry::UpsertProduct {
                    seq,
                    product: prod.clone(),
                },
                prod,
            ))
        })
    }

    pub fn delete_product(&self, id: &str) -> Result<bool, FabricError> {
        self.ledger.commit(|state, seq| {
            let existed = state.products.contains_key(id);
            Ok((
                LedgerWalEntry::DeleteProduct {
                    seq,
                    product_id: id.to_string(),
                },
                existed,
            ))
        })
    }

    /// Creates a batch of products atomically in a single WAL `write_all` + `sync_data()` (`O(1)` fsync).
    /// Invalid or duplicate-SKU items are reported in `failed` without aborting valid items.
    pub fn bulk_create_products(
        &self,
        items: Vec<CreateProductRequest>,
    ) -> Result<BulkCreateProductsResponse, FabricError> {
        const MAX_BULK_PRODUCTS: usize = 250;
        if items.is_empty() {
            return Err(FabricError::BadRequest(
                "products batch cannot be empty".to_string(),
            ));
        }
        if items.len() > MAX_BULK_PRODUCTS {
            return Err(FabricError::BadRequest(format!(
                "bulk import exceeds {MAX_BULK_PRODUCTS} product limit per batch"
            )));
        }
        let started = Instant::now();
        let now = Utc::now();

        let (created, failed) = self.ledger.commit_batch(|state, base_seq| {
            let mut existing_skus: HashSet<String> = state
                .products
                .values()
                .map(|p| p.sku.to_ascii_lowercase())
                .collect();
            let mut existing_slugs: HashSet<String> =
                state.products.values().map(|p| p.slug.clone()).collect();

            let mut entries = Vec::with_capacity(items.len());
            let mut created = Vec::with_capacity(items.len());
            let mut failed = Vec::new();
            let mut seq = base_seq;

            for (index, req) in items.into_iter().enumerate() {
                let sku = req.sku.trim().to_string();
                let title = req.title.trim().to_string();
                if sku.is_empty() || title.is_empty() {
                    failed.push(BulkProductFailure {
                        index,
                        sku,
                        error: "sku and title are required".to_string(),
                    });
                    continue;
                }
                if sku.len() > 64 || sku.chars().any(|c| c.is_whitespace() || c.is_control()) {
                    failed.push(BulkProductFailure {
                        index,
                        sku,
                        error: "sku must be <= 64 chars with no whitespace".to_string(),
                    });
                    continue;
                }
                if title.len() > 200 || req.description.len() > 5000 {
                    failed.push(BulkProductFailure {
                        index,
                        sku,
                        error: "title (<=200) or description (<=5000) exceeds length limit"
                            .to_string(),
                    });
                    continue;
                }
                if let Err(err) = Self::validate_image_url(&req.image_url) {
                    failed.push(BulkProductFailure {
                        index,
                        sku,
                        error: err.to_string(),
                    });
                    continue;
                }
                let sku_lower = sku.to_ascii_lowercase();
                if !existing_skus.insert(sku_lower) {
                    failed.push(BulkProductFailure {
                        index,
                        sku: sku.clone(),
                        error: format!("SKU '{sku}' already exists"),
                    });
                    continue;
                }

                let base_slug = req
                    .slug
                    .as_deref()
                    .map(slugify)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| slugify(&title));
                let mut unique_slug = base_slug.clone();
                let mut suffix = 2u32;
                while existing_slugs.contains(&unique_slug) {
                    unique_slug = format!("{base_slug}-{suffix}");
                    suffix += 1;
                }
                existing_slugs.insert(unique_slug.clone());

                let product = Product {
                    id: format!("prod_{}", Uuid::new_v4().simple()),
                    sku,
                    title,
                    slug: unique_slug,
                    description: req.description.trim().to_string(),
                    category: if req.category.trim().is_empty() {
                        "General".to_string()
                    } else {
                        req.category.trim().to_string()
                    },
                    price_cents: req.price_cents,
                    compare_at_price_cents: req.compare_at_price_cents,
                    currency: state.store_config.currency.clone(),
                    stock_quantity: req.stock_quantity,
                    reserved_quantity: 0,
                    image_url: req.image_url,
                    tags: req.tags,
                    status: req.status.unwrap_or(ProductStatus::Active),
                    featured: req.featured,
                    created_at: now,
                    updated_at: now,
                };
                entries.push(LedgerWalEntry::UpsertProduct {
                    seq,
                    product: product.clone(),
                });
                created.push(product);
                seq = seq.saturating_add(1);
            }
            Ok((entries, (created, failed)))
        })?;

        Ok(BulkCreateProductsResponse {
            committed_in_single_fsync: !created.is_empty(),
            created,
            failed,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }

    // -------------------------------------------------------------------------
    // Cart & Checkout
    // -------------------------------------------------------------------------

    pub fn cart_owner_key(
        user_id: Option<&str>,
        guest_token: Option<&str>,
    ) -> Result<String, FabricError> {
        if let Some(uid) = user_id {
            return Ok(format!("user:{uid}"));
        }
        if let Some(gt) = guest_token {
            let trimmed = gt.trim();
            if !trimmed.is_empty() {
                return Ok(format!("guest:{}", sha256_hex(trimmed.as_bytes())));
            }
        }
        Err(FabricError::BadRequest(
            "missing user session or X-Cart-Token".to_string(),
        ))
    }

    fn compute_discount(
        state: &LedgerState,
        promo_code: Option<&str>,
        subtotal_cents: u64,
    ) -> (Option<String>, u64) {
        let Some(code_raw) = promo_code
            .map(|c| c.trim().to_ascii_uppercase())
            .filter(|c| !c.is_empty())
        else {
            return (None, 0);
        };
        let Some(promo) = state.promotions.get(&code_raw) else {
            return (None, 0);
        };
        if !promo.active {
            return (None, 0);
        }
        if let Some(max_uses) = promo.max_uses {
            if promo.uses_count >= max_uses {
                return (None, 0);
            }
        }
        if subtotal_cents < promo.min_subtotal_cents {
            return (None, 0);
        }
        let discount = match promo.discount_type {
            DiscountType::Percentage => (subtotal_cents * promo.value.min(100)) / 100,
            DiscountType::FixedCents => promo.value.min(subtotal_cents),
        };
        (Some(promo.code.clone()), discount)
    }

    fn recalculate_cart(state: &LedgerState, cart: &mut Cart) {
        cart.items.retain_mut(|item| {
            let Some(prod) = state.products.get(&item.product_id) else {
                return false;
            };
            if prod.status != ProductStatus::Active {
                return false;
            }
            item.unit_price_cents = prod.price_cents;
            item.title = prod.title.clone();
            item.image_url = prod.image_url.clone();
            true
        });
        let subtotal: u64 = cart
            .items
            .iter()
            .map(|i| i.unit_price_cents.saturating_mul(i.quantity as u64))
            .sum();
        let (valid_code, discount) =
            Self::compute_discount(state, cart.promo_code.as_deref(), subtotal);
        cart.promo_code = valid_code;
        cart.discount_cents = discount;
        cart.subtotal_cents = subtotal;

        let discounted_subtotal = subtotal.saturating_sub(discount);
        let cfg = &state.store_config;
        cart.shipping_cents =
            if subtotal == 0 || discounted_subtotal >= cfg.free_shipping_threshold_cents {
                0
            } else {
                cfg.shipping_flat_rate_cents
            };
        cart.tax_cents = (discounted_subtotal * cfg.tax_rate_bps) / 10_000;
        cart.total_cents = discounted_subtotal
            .saturating_add(cart.shipping_cents)
            .saturating_add(cart.tax_cents);
        cart.currency = cfg.currency.clone();
        cart.updated_at = Utc::now();
    }

    pub fn get_cart(&self, owner_key: &str) -> Cart {
        self.ledger.read_state(|state| {
            if let Some(existing) = state.carts.get(owner_key) {
                let mut cloned = existing.clone();
                Self::recalculate_cart(state, &mut cloned);
                cloned
            } else {
                Cart {
                    id: format!("cart_{}", &sha256_hex(owner_key.as_bytes())[..16]),
                    owner_key: owner_key.to_string(),
                    items: Vec::new(),
                    promo_code: None,
                    discount_cents: 0,
                    subtotal_cents: 0,
                    shipping_cents: 0,
                    tax_cents: 0,
                    total_cents: 0,
                    currency: state.store_config.currency.clone(),
                    status: CartStatus::Active,
                    updated_at: Utc::now(),
                }
            }
        })
    }

    pub fn add_cart_item(
        &self,
        owner_key: &str,
        req: AddCartItemRequest,
    ) -> Result<Cart, FabricError> {
        if req.quantity == 0 {
            return Err(FabricError::BadRequest("quantity must be >= 1".to_string()));
        }
        let _lock = self.cart_locks.lock_key(owner_key);
        self.ledger.commit(|state, seq| {
            let prod = state.products.get(&req.product_id).ok_or_else(|| {
                FabricError::NotFound(format!("product '{}' not found", req.product_id))
            })?;
            if prod.status != ProductStatus::Active {
                return Err(FabricError::BadRequest(
                    "product is not available".to_string(),
                ));
            }
            let mut cart = state.carts.get(owner_key).cloned().unwrap_or_else(|| Cart {
                id: format!("cart_{}", Uuid::new_v4().simple()),
                owner_key: owner_key.to_string(),
                items: Vec::new(),
                promo_code: None,
                discount_cents: 0,
                subtotal_cents: 0,
                shipping_cents: 0,
                tax_cents: 0,
                total_cents: 0,
                currency: state.store_config.currency.clone(),
                status: CartStatus::Active,
                updated_at: Utc::now(),
            });

            let existing_qty = cart
                .items
                .iter()
                .find(|i| i.product_id == prod.id)
                .map(|i| i.quantity)
                .unwrap_or(0);
            let new_qty = existing_qty.saturating_add(req.quantity);
            if new_qty > MAX_LINE_QUANTITY {
                return Err(FabricError::BadRequest(format!(
                    "quantity cannot exceed {MAX_LINE_QUANTITY} per item"
                )));
            }
            if existing_qty == 0 && cart.items.len() >= MAX_CART_ITEMS {
                return Err(FabricError::BadRequest(format!(
                    "cart cannot exceed {MAX_CART_ITEMS} distinct items"
                )));
            }
            if new_qty > prod.available_quantity() {
                return Err(FabricError::Conflict(format!(
                    "insufficient stock for '{}': requested {}, available {}",
                    prod.title,
                    new_qty,
                    prod.available_quantity()
                )));
            }

            if let Some(item) = cart.items.iter_mut().find(|i| i.product_id == prod.id) {
                item.quantity = new_qty;
                item.unit_price_cents = prod.price_cents;
                item.title = prod.title.clone();
                item.image_url = prod.image_url.clone();
            } else {
                cart.items.push(CartItem {
                    product_id: prod.id.clone(),
                    sku: prod.sku.clone(),
                    title: prod.title.clone(),
                    unit_price_cents: prod.price_cents,
                    quantity: req.quantity,
                    image_url: prod.image_url.clone(),
                });
            }

            Self::recalculate_cart(state, &mut cart);
            Ok((
                LedgerWalEntry::UpsertCart {
                    seq,
                    cart: cart.clone(),
                },
                cart,
            ))
        })
    }

    pub fn update_cart_item(
        &self,
        owner_key: &str,
        product_id: &str,
        req: UpdateCartItemRequest,
    ) -> Result<Cart, FabricError> {
        let _lock = self.cart_locks.lock_key(owner_key);
        self.ledger.commit(|state, seq| {
            let mut cart = state
                .carts
                .get(owner_key)
                .cloned()
                .ok_or_else(|| FabricError::NotFound("cart not found".to_string()))?;

            if req.quantity == 0 {
                cart.items.retain(|i| i.product_id != product_id);
            } else {
                if req.quantity > MAX_LINE_QUANTITY {
                    return Err(FabricError::BadRequest(format!(
                        "quantity cannot exceed {MAX_LINE_QUANTITY} per item"
                    )));
                }
                let prod = state.products.get(product_id).ok_or_else(|| {
                    FabricError::NotFound(format!("product '{product_id}' not found"))
                })?;
                if req.quantity > prod.available_quantity() {
                    return Err(FabricError::Conflict(format!(
                        "insufficient stock for '{}': requested {}, available {}",
                        prod.title,
                        req.quantity,
                        prod.available_quantity()
                    )));
                }
                let item = cart
                    .items
                    .iter_mut()
                    .find(|i| i.product_id == product_id)
                    .ok_or_else(|| FabricError::NotFound("item not in cart".to_string()))?;
                item.quantity = req.quantity;
                item.unit_price_cents = prod.price_cents;
            }

            Self::recalculate_cart(state, &mut cart);
            Ok((
                LedgerWalEntry::UpsertCart {
                    seq,
                    cart: cart.clone(),
                },
                cart,
            ))
        })
    }

    pub fn remove_cart_item(&self, owner_key: &str, product_id: &str) -> Result<Cart, FabricError> {
        self.update_cart_item(owner_key, product_id, UpdateCartItemRequest { quantity: 0 })
    }

    pub fn apply_promo_to_cart(
        &self,
        owner_key: &str,
        code: Option<String>,
    ) -> Result<Cart, FabricError> {
        let _lock = self.cart_locks.lock_key(owner_key);
        self.ledger.commit(|state, seq| {
            let mut cart = state.carts.get(owner_key).cloned().unwrap_or_else(|| Cart {
                id: format!("cart_{}", Uuid::new_v4().simple()),
                owner_key: owner_key.to_string(),
                items: Vec::new(),
                promo_code: None,
                discount_cents: 0,
                subtotal_cents: 0,
                shipping_cents: 0,
                tax_cents: 0,
                total_cents: 0,
                currency: state.store_config.currency.clone(),
                status: CartStatus::Active,
                updated_at: Utc::now(),
            });
            cart.promo_code = code;
            Self::recalculate_cart(state, &mut cart);
            Ok((
                LedgerWalEntry::UpsertCart {
                    seq,
                    cart: cart.clone(),
                },
                cart,
            ))
        })
    }

    fn merge_guest_cart_into_user(
        &self,
        guest_token: &str,
        user_id: &str,
    ) -> Result<(), FabricError> {
        let guest_key = format!("guest:{}", sha256_hex(guest_token.trim().as_bytes()));
        let user_key = format!("user:{user_id}");
        let (first, second) = if guest_key < user_key {
            (&guest_key, &user_key)
        } else {
            (&user_key, &guest_key)
        };
        let _l1 = self.cart_locks.lock_key(first);
        let _l2 = self.cart_locks.lock_key(second);

        let guest_cart = self.ledger.read_state(|s| s.carts.get(&guest_key).cloned());
        let Some(gc) = guest_cart else {
            return Ok(());
        };
        if gc.items.is_empty() {
            return Ok(());
        }

        self.ledger.commit(|state, seq| {
            let mut user_cart = state.carts.get(&user_key).cloned().unwrap_or_else(|| Cart {
                id: format!("cart_{}", Uuid::new_v4().simple()),
                owner_key: user_key.clone(),
                items: Vec::new(),
                promo_code: gc.promo_code.clone(),
                discount_cents: 0,
                subtotal_cents: 0,
                shipping_cents: 0,
                tax_cents: 0,
                total_cents: 0,
                currency: state.store_config.currency.clone(),
                status: CartStatus::Active,
                updated_at: Utc::now(),
            });
            for g_item in gc.items {
                if let Some(prod) = state.products.get(&g_item.product_id) {
                    let max_avail = prod.available_quantity();
                    if let Some(existing) = user_cart
                        .items
                        .iter_mut()
                        .find(|i| i.product_id == g_item.product_id)
                    {
                        existing.quantity = existing
                            .quantity
                            .saturating_add(g_item.quantity)
                            .min(max_avail);
                    } else if max_avail > 0 {
                        let mut item = g_item;
                        item.quantity = item.quantity.min(max_avail);
                        user_cart.items.push(item);
                    }
                }
            }
            Self::recalculate_cart(state, &mut user_cart);
            Ok((
                LedgerWalEntry::MergeCarts {
                    seq,
                    user_cart,
                    guest_owner_key: guest_key,
                },
                (),
            ))
        })
    }

    pub fn checkout_cart(
        &self,
        owner_key: &str,
        user_id: Option<String>,
        req: CheckoutCartRequest,
    ) -> Result<Order, FabricError> {
        let email = req.customer_email.trim().to_ascii_lowercase();
        let name = req.customer_name.trim().to_string();
        if email.is_empty() || !email.contains('@') {
            return Err(FabricError::BadRequest(
                "valid customer_email is required".to_string(),
            ));
        }
        if name.is_empty() {
            return Err(FabricError::BadRequest(
                "customer_name is required".to_string(),
            ));
        }
        if req.shipping_address.line1.trim().is_empty()
            || req.shipping_address.city.trim().is_empty()
            || req.shipping_address.postal_code.trim().is_empty()
            || req.shipping_address.country.trim().is_empty()
        {
            return Err(FabricError::BadRequest(
                "complete shipping_address is required".to_string(),
            ));
        }

        if let Some(ref idem) = req.idempotency_key {
            if idem.len() > 128
                || !idem
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                return Err(FabricError::BadRequest(
                    "invalid idempotency_key format".to_string(),
                ));
            }
        }
        if req.notes.as_ref().is_some_and(|n| n.len() > 1000) {
            return Err(FabricError::BadRequest(
                "order notes exceed 1000 characters".to_string(),
            ));
        }
        let _lock = self.cart_locks.lock_key(owner_key);

        // Fast path idempotency check
        if let Some(ref idem) = req.idempotency_key {
            if let Some(existing) = self.ledger.read_state(|state| {
                state
                    .committed_tx_outcomes
                    .get(idem)
                    .and_then(|oid| state.orders.get(oid))
                    .cloned()
            }) {
                return Ok(existing);
            }
        }

        self.ledger.commit_batch(|state, seq| {
            // Re-check idempotency under tx_lock so concurrent identical checkouts return the
            // exact same Order idempotently without writing a duplicate WAL entry.
            if let Some(ref idem) = req.idempotency_key {
                if let Some(oid) = state.committed_tx_outcomes.get(idem) {
                    if let Some(existing) = state.orders.get(oid) {
                        return Ok((Vec::new(), existing.clone()));
                    }
                }
            }

            let mut cart = state
                .carts
                .get(owner_key)
                .cloned()
                .ok_or_else(|| FabricError::BadRequest("cart is empty".to_string()))?;
            if cart.items.is_empty() {
                return Err(FabricError::BadRequest("cart is empty".to_string()));
            }
            if let Some(code) = req.promo_code.clone() {
                let trimmed = code.trim().to_string();
                if !trimmed.is_empty() {
                    let subtotal: u64 = cart
                        .items
                        .iter()
                        .map(|i| i.unit_price_cents.saturating_mul(i.quantity as u64))
                        .sum();
                    let (valid_code, _) = Self::compute_discount(state, Some(&trimmed), subtotal);
                    if valid_code.is_none() {
                        return Err(FabricError::BadRequest(format!(
                            "promotion code '{trimmed}' is invalid or ineligible"
                        )));
                    }
                    cart.promo_code = valid_code;
                }
            }

            let mut order_items = Vec::with_capacity(cart.items.len());
            for item in &cart.items {
                let prod = state.products.get(&item.product_id).ok_or_else(|| {
                    FabricError::NotFound(format!("product '{}' no longer exists", item.product_id))
                })?;
                if prod.status != ProductStatus::Active {
                    return Err(FabricError::BadRequest(format!(
                        "product '{}' is no longer active",
                        prod.title
                    )));
                }
                if item.quantity > prod.available_quantity() {
                    return Err(FabricError::Conflict(format!(
                        "insufficient stock for '{}': requested {}, available {}",
                        prod.title,
                        item.quantity,
                        prod.available_quantity()
                    )));
                }
                order_items.push(OrderItem {
                    product_id: prod.id.clone(),
                    sku: prod.sku.clone(),
                    title: prod.title.clone(),
                    unit_price_cents: prod.price_cents,
                    quantity: item.quantity,
                    line_total_cents: prod.price_cents.saturating_mul(item.quantity as u64),
                });
            }

            Self::recalculate_cart(state, &mut cart);
            let now = Utc::now();
            let mut order_number = generate_order_number();
            while state.order_number_index.contains_key(&order_number) {
                order_number = generate_order_number();
            }
            let order = Order {
                id: format!("ord_{}", Uuid::new_v4().simple()),
                order_number,
                user_id,
                customer_email: email,
                customer_name: name,
                shipping_address: req.shipping_address,
                items: order_items,
                promo_code: cart.promo_code.clone(),
                subtotal_cents: cart.subtotal_cents,
                discount_cents: cart.discount_cents,
                shipping_cents: cart.shipping_cents,
                tax_cents: cart.tax_cents,
                total_cents: cart.total_cents,
                currency: cart.currency.clone(),
                status: OrderStatus::Paid,
                tracking_number: None,
                carrier: None,
                notes: req.notes,
                idempotency_key: req.idempotency_key.clone(),
                created_at: now,
                updated_at: now,
            };

            Ok((
                vec![LedgerWalEntry::RecordCheckout {
                    seq,
                    order: order.clone(),
                    cart_owner_key: owner_key.to_string(),
                    promo_code: cart.promo_code,
                    idempotency_key: req.idempotency_key,
                }],
                order,
            ))
        })
    }

    // -------------------------------------------------------------------------
    // Orders & Fulfillment
    // -------------------------------------------------------------------------

    pub fn list_orders_for_user(&self, user_id: &str) -> Vec<Order> {
        let mut orders: Vec<Order> = self.ledger.read_state(|state| {
            state
                .orders
                .values()
                .filter(|o| o.user_id.as_deref() == Some(user_id))
                .cloned()
                .collect()
        });
        orders.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        orders
    }

    pub fn list_all_orders(&self) -> Vec<Order> {
        let mut orders: Vec<Order> = self
            .ledger
            .read_state(|state| state.orders.values().cloned().collect());
        orders.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        orders
    }

    pub fn track_order(&self, order_number: &str, email: &str) -> Result<Order, FabricError> {
        let num = order_number.trim().to_ascii_uppercase();
        let em = email.trim().to_ascii_lowercase();
        let found = self.ledger.read_state(|state| {
            state
                .order_number_index
                .get(&num)
                .and_then(|id| state.orders.get(id))
                .filter(|o| o.customer_email.eq_ignore_ascii_case(&em))
                .cloned()
        });
        found.ok_or_else(|| {
            FabricError::NotFound("order not found for that order number and email".to_string())
        })
    }

    fn is_valid_order_transition(from: OrderStatus, to: OrderStatus) -> bool {
        if from == to {
            return true;
        }
        matches!(
            (from, to),
            (
                OrderStatus::Pending,
                OrderStatus::Paid | OrderStatus::Cancelled
            ) | (
                OrderStatus::Paid,
                OrderStatus::Processing
                    | OrderStatus::Shipped
                    | OrderStatus::Cancelled
                    | OrderStatus::Refunded
            ) | (
                OrderStatus::Processing,
                OrderStatus::Shipped | OrderStatus::Cancelled | OrderStatus::Refunded
            ) | (
                OrderStatus::Shipped,
                OrderStatus::Delivered | OrderStatus::Refunded
            ) | (OrderStatus::Delivered, OrderStatus::Refunded)
        )
    }

    pub fn transition_order(
        &self,
        order_id: &str,
        req: TransitionOrderRequest,
    ) -> Result<Order, FabricError> {
        self.ledger.commit(|state, seq| {
            let mut order =
                state.orders.get(order_id).cloned().ok_or_else(|| {
                    FabricError::NotFound(format!("order '{order_id}' not found"))
                })?;
            if !Self::is_valid_order_transition(order.status, req.status) {
                return Err(FabricError::Conflict(format!(
                    "invalid order transition from {:?} to {:?}",
                    order.status, req.status
                )));
            }
            let restore_stock = req.status == OrderStatus::Cancelled
                && !matches!(order.status, OrderStatus::Cancelled | OrderStatus::Refunded);
            order.status = req.status;
            order.updated_at = Utc::now();
            let entry = if restore_stock {
                LedgerWalEntry::CancelOrderRestoreStock {
                    seq,
                    order: order.clone(),
                }
            } else {
                LedgerWalEntry::UpsertOrder {
                    seq,
                    order: order.clone(),
                }
            };
            Ok((entry, order))
        })
    }

    pub fn fulfill_order(
        &self,
        order_id: &str,
        req: FulfillOrderRequest,
    ) -> Result<Order, FabricError> {
        if req.tracking_number.trim().is_empty() || req.carrier.trim().is_empty() {
            return Err(FabricError::BadRequest(
                "tracking_number and carrier are required".to_string(),
            ));
        }
        self.ledger.commit(|state, seq| {
            let mut order =
                state.orders.get(order_id).cloned().ok_or_else(|| {
                    FabricError::NotFound(format!("order '{order_id}' not found"))
                })?;
            if !matches!(order.status, OrderStatus::Paid | OrderStatus::Processing) {
                return Err(FabricError::Conflict(format!(
                    "cannot fulfill order in status {:?}",
                    order.status
                )));
            }
            order.tracking_number = Some(req.tracking_number.trim().to_string());
            order.carrier = Some(req.carrier.trim().to_string());
            order.status = OrderStatus::Shipped;
            order.updated_at = Utc::now();
            Ok((
                LedgerWalEntry::UpsertOrder {
                    seq,
                    order: order.clone(),
                },
                order,
            ))
        })
    }

    // -------------------------------------------------------------------------
    // Promotions
    // -------------------------------------------------------------------------

    pub fn list_promotions(&self) -> Vec<Promotion> {
        let mut list: Vec<Promotion> = self
            .ledger
            .read_state(|s| s.promotions.values().cloned().collect());
        list.sort_by(|a, b| a.code.cmp(&b.code));
        list
    }

    pub fn create_promotion(&self, req: CreatePromotionRequest) -> Result<Promotion, FabricError> {
        let code = req.code.trim().to_ascii_uppercase();
        if code.is_empty()
            || code.len() > 32
            || !code
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err(FabricError::BadRequest(
                "promo code must be 1..=32 alphanumeric/-/_ characters".to_string(),
            ));
        }
        match req.discount_type {
            DiscountType::Percentage if req.value == 0 || req.value > 100 => {
                return Err(FabricError::BadRequest(
                    "percentage discount must be between 1 and 100".to_string(),
                ));
            }
            DiscountType::FixedCents if req.value == 0 => {
                return Err(FabricError::BadRequest(
                    "fixed_cents discount must be > 0".to_string(),
                ));
            }
            _ => {}
        }
        let promo = Promotion {
            code: code.clone(),
            description: req.description.trim().to_string(),
            discount_type: req.discount_type,
            value: req.value,
            min_subtotal_cents: req.min_subtotal_cents,
            max_uses: req.max_uses,
            uses_count: 0,
            active: req.active,
            created_at: Utc::now(),
        };
        self.ledger.commit(|state, seq| {
            if state.promotions.contains_key(&code) {
                return Err(FabricError::Conflict(format!(
                    "promotion '{code}' already exists"
                )));
            }
            Ok((
                LedgerWalEntry::UpsertPromotion {
                    seq,
                    promotion: promo.clone(),
                },
                promo,
            ))
        })
    }

    pub fn toggle_promotion(&self, code: &str, active: bool) -> Result<Promotion, FabricError> {
        let key = code.trim().to_ascii_uppercase();
        self.ledger.commit(|state, seq| {
            let mut promo = state
                .promotions
                .get(&key)
                .cloned()
                .ok_or_else(|| FabricError::NotFound(format!("promotion '{key}' not found")))?;
            promo.active = active;
            Ok((
                LedgerWalEntry::UpsertPromotion {
                    seq,
                    promotion: promo.clone(),
                },
                promo,
            ))
        })
    }

    pub fn validate_promotion(&self, req: ValidatePromoRequest) -> PromoValidationResult {
        let code = req.code.trim().to_ascii_uppercase();
        self.ledger.read_state(|state| {
            let (valid_code, discount) =
                Self::compute_discount(state, Some(&code), req.subtotal_cents);
            if let Some(vc) = valid_code {
                PromoValidationResult {
                    valid: true,
                    code: vc,
                    discount_cents: discount,
                    message: "Promotion applied".to_string(),
                }
            } else {
                PromoValidationResult {
                    valid: false,
                    code,
                    discount_cents: 0,
                    message: "Promotion code is invalid, inactive, or minimum not met".to_string(),
                }
            }
        })
    }

    // -------------------------------------------------------------------------
    // Bootstrap Seed
    // -------------------------------------------------------------------------

    pub fn seed_defaults_if_empty(&self) -> Result<(), FabricError> {
        if std::env::var("DREAMBEES_DISABLE_SEED")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        {
            return Ok(());
        }
        let (has_users, has_products, has_promos) = self.ledger.read_state(|s| {
            (
                !s.users.is_empty(),
                !s.products.is_empty(),
                !s.promotions.is_empty(),
            )
        });

        if !has_users {
            let admin_pw = std::env::var("DREAMBEES_ADMIN_PASSWORD")
                .unwrap_or_else(|_| "admin12345".to_string());
            let admin = UserAccount {
                id: "usr_admin".to_string(),
                email: "admin@dreambees.local".to_string(),
                name: "Store Admin".to_string(),
                role: UserRole::Admin,
                password_hash: hash_password(&admin_pw)?,
                created_at: Utc::now(),
            };
            self.ledger
                .commit(|_, seq| Ok((LedgerWalEntry::UpsertUser { seq, user: admin }, ())))?;
        }

        if !has_products {
            let samples = vec![
                CreateProductRequest {
                    sku: "DB-MUG-01".to_string(),
                    title: "Stoneware Pour-Over Mug".to_string(),
                    slug: Some("stoneware-pour-over-mug".to_string()),
                    description: "Hand-glazed 12oz stoneware mug with heat-retaining base and matte rim.".to_string(),
                    category: "Ceramics".to_string(),
                    price_cents: 3200,
                    compare_at_price_cents: Some(3800),
                    stock_quantity: 42,
                    image_url: None,
                    tags: vec!["ceramic".to_string(), "kitchen".to_string()],
                    status: Some(ProductStatus::Active),
                    featured: true,
                },
                CreateProductRequest {
                    sku: "DB-NTB-02".to_string(),
                    title: "Layflat Dot-Grid Notebook".to_string(),
                    slug: Some("layflat-dot-grid-notebook".to_string()),
                    description: "192-page 120gsm fountain-pen friendly archival paper with linen spine.".to_string(),
                    category: "Stationery".to_string(),
                    price_cents: 2400,
                    compare_at_price_cents: None,
                    stock_quantity: 80,
                    image_url: None,
                    tags: vec!["paper".to_string(), "desk".to_string()],
                    status: Some(ProductStatus::Active),
                    featured: true,
                },
                CreateProductRequest {
                    sku: "DB-TRY-03".to_string(),
                    title: "Walnut Valet Desk Tray".to_string(),
                    slug: Some("walnut-valet-desk-tray".to_string()),
                    description: "CNC-milled American black walnut tray finished with natural beeswax oil.".to_string(),
                    category: "Desk".to_string(),
                    price_cents: 5400,
                    compare_at_price_cents: Some(6400),
                    stock_quantity: 25,
                    image_url: None,
                    tags: vec!["wood".to_string(), "desk".to_string()],
                    status: Some(ProductStatus::Active),
                    featured: true,
                },
                CreateProductRequest {
                    sku: "DB-TOT-04".to_string(),
                    title: "Heavyweight Canvas Market Tote".to_string(),
                    slug: Some("heavyweight-canvas-tote".to_string()),
                    description: "18oz waxed cotton duck canvas tote with reinforced webbing handles and interior pocket.".to_string(),
                    category: "Carry".to_string(),
                    price_cents: 4800,
                    compare_at_price_cents: None,
                    stock_quantity: 35,
                    image_url: None,
                    tags: vec!["canvas".to_string(), "carry".to_string()],
                    status: Some(ProductStatus::Active),
                    featured: false,
                },
                CreateProductRequest {
                    sku: "DB-PEN-05".to_string(),
                    title: "Machined Brass Rollerball Pen".to_string(),
                    slug: Some("machined-brass-pen".to_string()),
                    description: "Solid C36000 brass pen with Schmidt P8126 refill and natural patina finish.".to_string(),
                    category: "Stationery".to_string(),
                    price_cents: 6500,
                    compare_at_price_cents: None,
                    stock_quantity: 18,
                    image_url: None,
                    tags: vec!["brass".to_string(), "writing".to_string()],
                    status: Some(ProductStatus::Active),
                    featured: false,
                },
                CreateProductRequest {
                    sku: "DB-CND-06".to_string(),
                    title: "Cedar & Bergamot Soy Candle".to_string(),
                    slug: Some("cedar-bergamot-soy-candle".to_string()),
                    description: "Small-batch 9oz soy wax candle with cedarwood, bergamot, and vetiver notes.".to_string(),
                    category: "Home".to_string(),
                    price_cents: 2800,
                    compare_at_price_cents: None,
                    stock_quantity: 60,
                    image_url: None,
                    tags: vec!["home".to_string(), "scent".to_string()],
                    status: Some(ProductStatus::Active),
                    featured: false,
                },
            ];
            let _ = self.bulk_create_products(samples)?;
        }

        if !has_promos {
            self.create_promotion(CreatePromotionRequest {
                code: "WELCOME10".to_string(),
                description: "10% off any order".to_string(),
                discount_type: DiscountType::Percentage,
                value: 10,
                min_subtotal_cents: 0,
                max_uses: None,
                active: true,
            })?;
            self.create_promotion(CreatePromotionRequest {
                code: "SAVE15".to_string(),
                description: "$15 off orders $50+".to_string(),
                discount_type: DiscountType::FixedCents,
                value: 1500,
                min_subtotal_cents: 5000,
                max_uses: None,
                active: true,
            })?;
        }

        if self.press.list_pages(true).is_empty() {
            self.press.upsert_page(UpsertPageRequest {
                slug: "about".to_string(),
                title: "About Dreambees".to_string(),
                body_markdown: "# About Dreambees\n\nDreambees is a single-tenant storefront built on a **durable WAL + snapshot database kernel** and **HEAV3NS-PRESS**.\n\n- Deterministic inventory & idempotent checkout\n- Zero external database dependencies\n- Fast local-first architecture".to_string(),
                published: true,
            })?;
            self.press.upsert_page(UpsertPageRequest {
                slug: "shipping-policy".to_string(),
                title: "Shipping & Returns".to_string(),
                body_markdown: "# Shipping & Returns\n\nOrders ship within 1–2 business days. Free shipping is automatically applied on orders over **$75.00**.\n\nReturns are accepted within 30 days of delivery.".to_string(),
                published: true,
            })?;
        }

        Ok(())
    }
}
