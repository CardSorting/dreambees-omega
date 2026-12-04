// [LAYER: UI]
//! Axum HTTP router for the single-tenant Dreambees Omega store, cart, checkout, orders, auth, and admin.

use std::path::PathBuf;
use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use uuid::Uuid;

use crate::core::StoreService;
use crate::domain::{
    AddCartItemRequest, AdjustInventoryRequest, ChangePasswordRequest, CheckoutCartRequest,
    CreateProductRequest, CreatePromotionRequest, FabricError, FulfillOrderRequest, LoginRequest,
    PublicUser, RegisterRequest, TransitionOrderRequest, UpdateCartItemRequest,
    UpdateProductRequest, UpdateStoreConfigRequest, UpsertPageRequest, UserRole,
    ValidatePromoRequest,
};
use crate::plumbing::sync::SlidingWindowRateLimiter;

const MAX_REQUEST_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub struct AppState {
    pub store: StoreService,
    pub limiter: Arc<SlidingWindowRateLimiter>,
}

fn build_cors_layer() -> CorsLayer {
    let allow_origin = match std::env::var("DREAMBEES_CORS_ORIGINS") {
        Ok(raw) if raw.trim() == "*" => AllowOrigin::any(),
        Ok(raw) if !raw.trim().is_empty() => {
            let origins: Vec<HeaderValue> = raw
                .split(',')
                .filter_map(|s| HeaderValue::from_str(s.trim()).ok())
                .collect();
            AllowOrigin::list(origins)
        }
        _ => AllowOrigin::list([
            HeaderValue::from_static("http://127.0.0.1:5173"),
            HeaderValue::from_static("http://localhost:5173"),
            HeaderValue::from_static("http://127.0.0.1:8787"),
            HeaderValue::from_static("http://localhost:8787"),
        ]),
    };

    CorsLayer::new()
        .allow_origin(allow_origin)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            header::HeaderName::from_static("x-cart-token"),
        ])
}

async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let req_id = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .map(ToString::to_string)
        .unwrap_or_else(|| Uuid::new_v4().simple().to_string());

    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    headers.insert(
        "referrer-policy",
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert(
        "content-security-policy",
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' https: data:; style-src 'self' 'unsafe-inline'; script-src 'self'; object-src 'none'; frame-ancestors 'none'",
        ),
    );
    if let Ok(val) = HeaderValue::from_str(&req_id) {
        headers.insert("x-request-id", val);
    }
    if path.starts_with("/api/auth")
        || path.starts_with("/api/admin")
        || path.starts_with("/api/cart")
        || path.starts_with("/api/orders")
    {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, max-age=0"),
        );
    }
    resp
}

pub fn build_router(store: StoreService) -> Router {
    let state = AppState {
        store,
        limiter: Arc::new(SlidingWindowRateLimiter::new()),
    };
    let cors = build_cors_layer();

    let api = Router::new()
        .route("/healthz", get(healthz_handler))
        .route("/readyz", get(readyz_handler))
        .route("/api/store", get(get_store_handler))
        .route("/api/pages/:slug", get(get_page_handler))
        .route("/api/media/:id", get(get_media_handler))
        .route("/api/catalog", get(list_catalog_handler))
        .route("/api/products/:id", get(get_product_handler))
        .route("/api/cart", get(get_cart_handler))
        .route("/api/cart/items", post(add_cart_item_handler))
        .route(
            "/api/cart/items/:product_id",
            put(update_cart_item_handler)
                .patch(update_cart_item_handler)
                .delete(remove_cart_item_handler),
        )
        .route("/api/cart/promo", post(apply_cart_promo_handler))
        .route("/api/cart/checkout", post(checkout_cart_handler))
        .route("/api/promotions/validate", post(validate_promo_handler))
        .route("/api/orders", get(list_my_orders_handler))
        .route("/api/orders/track", get(track_order_handler))
        .route("/api/auth/register", post(register_handler))
        .route("/api/auth/login", post(login_handler))
        .route("/api/auth/logout", post(logout_handler))
        .route("/api/auth/password", post(change_password_handler))
        .route("/api/auth/me", get(me_handler))
        // Admin routes
        .route("/api/admin/store", put(admin_update_store_handler))
        .route(
            "/api/admin/products",
            get(admin_list_products_handler).post(admin_create_product_handler),
        )
        .route(
            "/api/admin/products/:id",
            put(admin_update_product_handler).delete(admin_delete_product_handler),
        )
        .route(
            "/api/admin/inventory/adjust",
            post(admin_adjust_inventory_handler),
        )
        .route("/api/admin/orders", get(admin_list_orders_handler))
        .route(
            "/api/admin/orders/:id/status",
            post(admin_transition_order_handler),
        )
        .route(
            "/api/admin/orders/:id/fulfill",
            post(admin_fulfill_order_handler),
        )
        .route(
            "/api/admin/promotions",
            get(admin_list_promotions_handler).post(admin_create_promotion_handler),
        )
        .route(
            "/api/admin/promotions/:code/toggle",
            post(admin_toggle_promotion_handler),
        )
        .route(
            "/api/admin/pages",
            get(admin_list_pages_handler).post(admin_upsert_page_handler),
        )
        .route("/api/admin/pages/:slug", delete(admin_delete_page_handler))
        .route(
            "/api/admin/media",
            get(admin_list_media_handler).post(admin_upload_media_handler),
        )
        .route("/api/admin/media/:id", delete(admin_delete_media_handler))
        .route("/api/admin/stats", get(admin_stats_handler))
        .route("/api/admin/compact", post(admin_compact_handler))
        .with_state(state);

    let frontend_dir = std::env::var("DREAMBEES_FRONTEND_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("frontend/dist"));
    let index_html = frontend_dir.join("index.html");

    if index_html.exists() {
        api.fallback_service(
            ServeDir::new(&frontend_dir).not_found_service(ServeFile::new(index_html)),
        )
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(middleware::from_fn(security_headers_middleware))
        .layer(cors)
    } else {
        api.fallback(get(missing_frontend_handler))
            .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
            .layer(middleware::from_fn(security_headers_middleware))
            .layer(cors)
    }
}

async fn missing_frontend_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        Html("<h1>Dreambees Omega API</h1><p>Frontend build not found at <code>frontend/dist</code>. Run <code>cd frontend && npm run build</code> or start Vite dev server.</p>"),
    )
}

fn map_error(err: FabricError) -> Response {
    let (status, code) = match &err {
        FabricError::Unauthorized => (StatusCode::UNAUTHORIZED, "unauthorized"),
        FabricError::Forbidden(_) => (StatusCode::FORBIDDEN, "forbidden"),
        FabricError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
        FabricError::Conflict(_) => (StatusCode::CONFLICT, "conflict"),
        FabricError::BadRequest(_) => (StatusCode::BAD_REQUEST, "bad_request"),
        FabricError::Internal(_) | FabricError::EncryptionError(_) => {
            (StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
        }
    };
    (
        status,
        Json(json!({
            "error": code,
            "message": err.to_string(),
        })),
    )
        .into_response()
}

fn extract_bearer(headers: &HeaderMap) -> Option<String> {
    let val = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let trimmed = val.trim();
    if let Some(rest) = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
    {
        let tok = rest.trim();
        if !tok.is_empty() {
            return Some(tok.to_string());
        }
    }
    None
}

fn extract_cart_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-cart-token")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
}

fn rate_limit_key(headers: &HeaderMap, scope: &str) -> String {
    let client = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-cart-token")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
        })
        .unwrap_or("local");
    format!("{scope}:{client}")
}

fn rate_limited_response() -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        Json(json!({
            "error": "rate_limited",
            "message": "too many requests; please try again shortly",
        })),
    )
        .into_response()
}

fn optional_user(store: &StoreService, headers: &HeaderMap) -> Option<PublicUser> {
    extract_bearer(headers).and_then(|t| store.authenticate_token(&t))
}

fn require_user(store: &StoreService, headers: &HeaderMap) -> Result<PublicUser, FabricError> {
    optional_user(store, headers).ok_or(FabricError::Unauthorized)
}

fn require_admin(store: &StoreService, headers: &HeaderMap) -> Result<PublicUser, FabricError> {
    let user = require_user(store, headers)?;
    if user.role != UserRole::Admin {
        return Err(FabricError::Forbidden("admin role required".to_string()));
    }
    Ok(user)
}

fn resolve_cart_owner(
    store: &StoreService,
    headers: &HeaderMap,
) -> Result<(String, Option<String>), FabricError> {
    let user = optional_user(store, headers);
    let uid = user.as_ref().map(|u| u.id.clone());
    let guest_tok = extract_cart_token(headers);
    let owner_key = StoreService::cart_owner_key(uid.as_deref(), guest_tok.as_deref())?;
    Ok((owner_key, uid))
}

// -----------------------------------------------------------------------------
// Handlers
// -----------------------------------------------------------------------------

async fn healthz_handler() -> impl IntoResponse {
    Json(json!({ "status": "ok", "service": "dreambees-omega" }))
}

async fn readyz_handler(State(state): State<AppState>) -> impl IntoResponse {
    let stats = state.store.persistence_stats();
    let (r2_objects, r2_bytes) = state.store.storage_stats();
    Json(json!({
        "status": "ready",
        "persistence": stats,
        "storage": { "objects": r2_objects, "bytes": r2_bytes }
    }))
}

async fn get_store_handler(State(state): State<AppState>) -> impl IntoResponse {
    let config = state.store.get_store_config();
    let pages: Vec<_> = state
        .store
        .list_pages(false)
        .into_iter()
        .map(|p| json!({ "slug": p.slug, "title": p.title, "updated_at": p.updated_at }))
        .collect();
    Json(json!({ "store": config, "pages": pages }))
}

async fn get_page_handler(State(state): State<AppState>, Path(slug): Path<String>) -> Response {
    match state.store.get_page(&slug, false) {
        Ok(page) => Json(page).into_response(),
        Err(e) => map_error(e),
    }
}

#[derive(Deserialize)]
struct CatalogQuery {
    category: Option<String>,
    q: Option<String>,
}

async fn list_catalog_handler(
    State(state): State<AppState>,
    Query(q): Query<CatalogQuery>,
) -> impl IntoResponse {
    let products = state
        .store
        .list_products(false, q.category.as_deref(), q.q.as_deref());
    Json(json!({ "products": products }))
}

async fn get_product_handler(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.store.get_product(&id, false) {
        Ok(prod) => Json(prod).into_response(),
        Err(e) => map_error(e),
    }
}

async fn get_cart_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let (owner_key, _) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return map_error(e),
    };
    Json(state.store.get_cart(&owner_key)).into_response()
}

async fn add_cart_item_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AddCartItemRequest>,
) -> Response {
    let (owner_key, _) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return map_error(e),
    };
    match state.store.add_cart_item(&owner_key, req) {
        Ok(cart) => Json(cart).into_response(),
        Err(e) => map_error(e),
    }
}

async fn update_cart_item_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(product_id): Path<String>,
    Json(req): Json<UpdateCartItemRequest>,
) -> Response {
    let (owner_key, _) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return map_error(e),
    };
    match state.store.update_cart_item(&owner_key, &product_id, req) {
        Ok(cart) => Json(cart).into_response(),
        Err(e) => map_error(e),
    }
}

async fn remove_cart_item_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(product_id): Path<String>,
) -> Response {
    let (owner_key, _) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return map_error(e),
    };
    match state.store.remove_cart_item(&owner_key, &product_id) {
        Ok(cart) => Json(cart).into_response(),
        Err(e) => map_error(e),
    }
}

#[derive(Deserialize)]
struct ApplyPromoReq {
    code: Option<String>,
}

async fn apply_cart_promo_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ApplyPromoReq>,
) -> Response {
    let (owner_key, _) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return map_error(e),
    };
    match state.store.apply_promo_to_cart(&owner_key, req.code) {
        Ok(cart) => Json(cart).into_response(),
        Err(e) => map_error(e),
    }
}

async fn checkout_cart_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CheckoutCartRequest>,
) -> Response {
    if state
        .limiter
        .check_and_record(&rate_limit_key(&headers, "checkout"), 20, 60)
        .is_err()
    {
        return rate_limited_response();
    }
    let (owner_key, uid) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return map_error(e),
    };
    match state.store.checkout_cart(&owner_key, uid, req) {
        Ok(order) => (StatusCode::CREATED, Json(order)).into_response(),
        Err(e) => map_error(e),
    }
}

async fn validate_promo_handler(
    State(state): State<AppState>,
    Json(req): Json<ValidatePromoRequest>,
) -> impl IntoResponse {
    Json(state.store.validate_promotion(req))
}

async fn list_my_orders_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match require_user(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let orders = state.store.list_orders_for_user(&user.id);
    Json(json!({ "orders": orders })).into_response()
}

#[derive(Deserialize)]
struct TrackOrderQuery {
    order_number: String,
    email: String,
}

async fn track_order_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TrackOrderQuery>,
) -> Response {
    if state
        .limiter
        .check_and_record(&rate_limit_key(&headers, "track"), 30, 60)
        .is_err()
    {
        return rate_limited_response();
    }
    if q.order_number.trim().is_empty()
        || q.order_number.len() > 64
        || q.email.trim().is_empty()
        || q.email.len() > 254
    {
        return map_error(FabricError::BadRequest(
            "valid order_number and email are required".to_string(),
        ));
    }
    match state.store.track_order(&q.order_number, &q.email) {
        Ok(order) => Json(order).into_response(),
        Err(e) => map_error(e),
    }
}

async fn register_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> Response {
    if state
        .limiter
        .check_and_record(&rate_limit_key(&headers, "register"), 30, 60)
        .is_err()
    {
        return rate_limited_response();
    }
    let guest_tok = extract_cart_token(&headers);
    match state.store.register_user(req, guest_tok.as_deref()) {
        Ok(resp) => (StatusCode::CREATED, Json(resp)).into_response(),
        Err(e) => map_error(e),
    }
}

async fn login_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Response {
    if state
        .limiter
        .check_and_record(&rate_limit_key(&headers, "login"), 30, 60)
        .is_err()
    {
        return rate_limited_response();
    }
    let guest_tok = extract_cart_token(&headers);
    match state.store.login_user(req, guest_tok.as_deref()) {
        Ok(resp) => Json(resp).into_response(),
        Err(e) => map_error(e),
    }
}

async fn logout_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(tok) = extract_bearer(&headers) {
        if let Err(e) = state.store.logout_token(&tok) {
            return map_error(e);
        }
    }
    Json(json!({ "ok": true })).into_response()
}

async fn change_password_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ChangePasswordRequest>,
) -> Response {
    let user = match require_user(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    match state.store.change_password(&user.id, req) {
        Ok(resp) => Json(resp).into_response(),
        Err(e) => map_error(e),
    }
}

async fn me_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match require_user(&state.store, &headers) {
        Ok(user) => Json(json!({ "user": user })).into_response(),
        Err(e) => map_error(e),
    }
}

// -----------------------------------------------------------------------------
// Admin Handlers
// -----------------------------------------------------------------------------

async fn admin_update_store_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateStoreConfigRequest>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.update_store_config(req) {
        Ok(cfg) => Json(cfg).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_list_products_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    let products = state.store.list_products(true, None, None);
    Json(json!({ "products": products })).into_response()
}

async fn admin_create_product_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateProductRequest>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.create_product(req) {
        Ok(prod) => (StatusCode::CREATED, Json(prod)).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_update_product_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateProductRequest>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.update_product(&id, req) {
        Ok(prod) => Json(prod).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_delete_product_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.delete_product(&id) {
        Ok(deleted) => Json(json!({ "deleted": deleted })).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_adjust_inventory_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AdjustInventoryRequest>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.adjust_inventory(req) {
        Ok(prod) => Json(prod).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_list_orders_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    let orders = state.store.list_all_orders();
    Json(json!({ "orders": orders })).into_response()
}

async fn admin_transition_order_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<TransitionOrderRequest>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.transition_order(&id, req) {
        Ok(order) => Json(order).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_fulfill_order_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<FulfillOrderRequest>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.fulfill_order(&id, req) {
        Ok(order) => Json(order).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_list_promotions_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    let promotions = state.store.list_promotions();
    Json(json!({ "promotions": promotions })).into_response()
}

async fn admin_create_promotion_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreatePromotionRequest>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.create_promotion(req) {
        Ok(promo) => (StatusCode::CREATED, Json(promo)).into_response(),
        Err(e) => map_error(e),
    }
}

#[derive(Deserialize)]
struct TogglePromoReq {
    active: bool,
}

async fn admin_toggle_promotion_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(code): Path<String>,
    Json(req): Json<TogglePromoReq>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.toggle_promotion(&code, req.active) {
        Ok(promo) => Json(promo).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_list_pages_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    let pages = state.store.list_pages(true);
    Json(json!({ "pages": pages })).into_response()
}

async fn admin_upsert_page_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpsertPageRequest>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.upsert_page(req) {
        Ok(page) => Json(page).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_delete_page_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.delete_page(&slug) {
        Ok(deleted) => Json(json!({ "deleted": deleted })).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_stats_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    let persistence = state.store.persistence_stats();
    let (r2_objects, r2_bytes) = state.store.storage_stats();
    Json(json!({
        "persistence": persistence,
        "storage": { "objects": r2_objects, "bytes": r2_bytes }
    }))
    .into_response()
}

async fn admin_compact_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.force_compact() {
        Ok(()) => Json(json!({ "compacted": true })).into_response(),
        Err(e) => map_error(e),
    }
}

async fn get_media_handler(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.store.get_media(&id) {
        Ok(Some((asset, bytes))) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            let headers = resp.headers_mut();
            if let Ok(ct) = HeaderValue::from_str(&asset.mime_type) {
                headers.insert(header::CONTENT_TYPE, ct);
            }
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            if let Ok(etag) = HeaderValue::from_str(&format!("\"{}\"", asset.sha256)) {
                headers.insert(header::ETAG, etag);
            }
            resp
        }
        Ok(None) => map_error(FabricError::NotFound(format!("media '{id}' not found"))),
        Err(e) => map_error(e),
    }
}

async fn admin_list_media_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    let media = state.store.list_media();
    Json(json!({ "media": media })).into_response()
}

async fn admin_upload_media_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    let filename = headers
        .get("x-filename")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("upload");
    match state.store.upload_media(filename, &body) {
        Ok(asset) => (StatusCode::CREATED, Json(asset)).into_response(),
        Err(e) => map_error(e),
    }
}

async fn admin_delete_media_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(e) = require_admin(&state.store, &headers) {
        return map_error(e);
    }
    match state.store.delete_media(&id) {
        Ok(deleted) => Json(json!({ "deleted": deleted })).into_response(),
        Err(e) => map_error(e),
    }
}
