// [LAYER: DOMAIN]
//! Pure domain models for the single-tenant store, catalog, cart, checkout, orders, promotions, and auth.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreConfig {
    pub store_name: String,
    pub tagline: String,
    pub description: String,
    pub currency: String,
    pub hero_title: String,
    pub hero_subtitle: String,
    pub accent_color: String,
    pub support_email: String,
    pub shipping_flat_rate_cents: u64,
    pub free_shipping_threshold_cents: u64,
    pub tax_rate_bps: u64,
    pub published: bool,
    pub updated_at: DateTime<Utc>,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            store_name: "Dreambees Store".to_string(),
            tagline: "Curated goods, direct to you.".to_string(),
            description: "A lightweight single-tenant storefront powered by the GALXAI WAL/CAS database kernel and HEAV3NS-PRESS.".to_string(),
            currency: "USD".to_string(),
            hero_title: "Thoughtful essentials for everyday craft".to_string(),
            hero_subtitle: "Fast local checkout, deterministic inventory, and durable order tracking.".to_string(),
            accent_color: "#f59e0b".to_string(),
            support_email: "support@dreambees.local".to_string(),
            shipping_flat_rate_cents: 695,
            free_shipping_threshold_cents: 7500,
            tax_rate_bps: 825,
            published: true,
            updated_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateStoreConfigRequest {
    pub store_name: Option<String>,
    pub tagline: Option<String>,
    pub description: Option<String>,
    pub currency: Option<String>,
    pub hero_title: Option<String>,
    pub hero_subtitle: Option<String>,
    pub accent_color: Option<String>,
    pub support_email: Option<String>,
    pub shipping_flat_rate_cents: Option<u64>,
    pub free_shipping_threshold_cents: Option<u64>,
    pub tax_rate_bps: Option<u64>,
    pub published: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProductStatus {
    Draft,
    Active,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Product {
    pub id: String,
    pub sku: String,
    pub title: String,
    pub slug: String,
    pub description: String,
    pub category: String,
    pub price_cents: u64,
    pub compare_at_price_cents: Option<u64>,
    pub currency: String,
    pub stock_quantity: u32,
    pub reserved_quantity: u32,
    pub image_url: Option<String>,
    pub tags: Vec<String>,
    pub status: ProductStatus,
    pub featured: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Product {
    pub fn available_quantity(&self) -> u32 {
        self.stock_quantity.saturating_sub(self.reserved_quantity)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateProductRequest {
    pub sku: String,
    pub title: String,
    pub slug: Option<String>,
    pub description: String,
    pub category: String,
    pub price_cents: u64,
    pub compare_at_price_cents: Option<u64>,
    pub stock_quantity: u32,
    pub image_url: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub status: Option<ProductStatus>,
    #[serde(default)]
    pub featured: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProductRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
    pub price_cents: Option<u64>,
    pub compare_at_price_cents: Option<u64>,
    pub stock_quantity: Option<u32>,
    pub image_url: Option<String>,
    pub tags: Option<Vec<String>>,
    pub status: Option<ProductStatus>,
    pub featured: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdjustInventoryRequest {
    pub product_id: String,
    pub delta: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkCreateProductsRequest {
    pub products: Vec<CreateProductRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkProductFailure {
    pub index: usize,
    pub sku: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkCreateProductsResponse {
    pub created: Vec<Product>,
    pub failed: Vec<BulkProductFailure>,
    pub committed_in_single_fsync: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CartStatus {
    Active,
    CheckedOut,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CartItem {
    pub product_id: String,
    pub sku: String,
    pub title: String,
    pub unit_price_cents: u64,
    pub quantity: u32,
    pub image_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cart {
    pub id: String,
    pub owner_key: String,
    pub items: Vec<CartItem>,
    pub promo_code: Option<String>,
    pub discount_cents: u64,
    pub subtotal_cents: u64,
    pub shipping_cents: u64,
    pub tax_cents: u64,
    pub total_cents: u64,
    pub currency: String,
    pub status: CartStatus,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddCartItemRequest {
    pub product_id: String,
    pub quantity: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCartItemRequest {
    pub quantity: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShippingAddress {
    pub full_name: String,
    pub line1: String,
    pub line2: Option<String>,
    pub city: String,
    pub state: String,
    pub postal_code: String,
    pub country: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckoutCartRequest {
    pub customer_email: String,
    pub customer_name: String,
    pub shipping_address: ShippingAddress,
    pub promo_code: Option<String>,
    pub notes: Option<String>,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    Pending,
    Paid,
    Processing,
    Shipped,
    Delivered,
    Cancelled,
    Refunded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderItem {
    pub product_id: String,
    pub sku: String,
    pub title: String,
    pub unit_price_cents: u64,
    pub quantity: u32,
    pub line_total_cents: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Order {
    pub id: String,
    pub order_number: String,
    pub user_id: Option<String>,
    pub customer_email: String,
    pub customer_name: String,
    pub shipping_address: ShippingAddress,
    pub items: Vec<OrderItem>,
    pub promo_code: Option<String>,
    pub subtotal_cents: u64,
    pub discount_cents: u64,
    pub shipping_cents: u64,
    pub tax_cents: u64,
    pub total_cents: u64,
    pub currency: String,
    pub status: OrderStatus,
    pub tracking_number: Option<String>,
    pub carrier: Option<String>,
    pub notes: Option<String>,
    pub idempotency_key: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransitionOrderRequest {
    pub status: OrderStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FulfillOrderRequest {
    pub tracking_number: String,
    pub carrier: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscountType {
    Percentage,
    FixedCents,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Promotion {
    pub code: String,
    pub description: String,
    pub discount_type: DiscountType,
    pub value: u64,
    pub min_subtotal_cents: u64,
    pub max_uses: Option<u32>,
    pub uses_count: u32,
    pub active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatePromotionRequest {
    pub code: String,
    pub description: String,
    pub discount_type: DiscountType,
    pub value: u64,
    #[serde(default)]
    pub min_subtotal_cents: u64,
    pub max_uses: Option<u32>,
    #[serde(default = "default_true")]
    pub active: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidatePromoRequest {
    pub code: String,
    pub subtotal_cents: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromoValidationResult {
    pub valid: bool,
    pub code: String,
    pub discount_cents: u64,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserRole {
    Customer,
    Admin,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserAccount {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: UserRole,
    pub password_hash: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicUser {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: UserRole,
    pub created_at: DateTime<Utc>,
}

impl From<&UserAccount> for PublicUser {
    fn from(u: &UserAccount) -> Self {
        Self {
            id: u.id.clone(),
            email: u.email.clone(),
            name: u.name.clone(),
            role: u.role,
            created_at: u.created_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserSession {
    pub token_hash: String,
    pub user_id: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub email: String,
    pub name: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthResponse {
    pub token: String,
    pub user: PublicUser,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorePage {
    pub slug: String,
    pub title: String,
    pub body_markdown: String,
    pub body_html: String,
    pub content_hash: String,
    pub published: bool,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertPageRequest {
    pub slug: String,
    pub title: String,
    pub body_markdown: String,
    #[serde(default = "default_true")]
    pub published: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
}

impl ImageFormat {
    pub fn mime_type(self) -> &'static str {
        match self {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Webp => "image/webp",
            ImageFormat::Gif => "image/gif",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Webp => "webp",
            ImageFormat::Gif => "gif",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaAsset {
    pub id: String,
    pub sha256: String,
    pub r2_key: String,
    pub url: String,
    pub format: ImageFormat,
    pub mime_type: String,
    pub filename: String,
    pub raw_bytes: u64,
    pub stored_bytes: u64,
    pub compressed: bool,
    pub deduplicated: bool,
    pub created_at: DateTime<Utc>,
}
