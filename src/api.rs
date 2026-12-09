// [LAYER: UI]
//! Axum HTTP router composition root for Dreambees Omega.
//!
//! Wires security headers, CORS, request body limits, and all lane-isolated API route modules.

use std::path::PathBuf;
use std::sync::Arc;

use axum::{
    extract::{DefaultBodyLimit, Request},
    http::{header, HeaderName, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
    Router,
};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use uuid::Uuid;

use crate::core::{StoreService, WorkloadIsolationEngine};
use crate::plumbing::sync::SlidingWindowRateLimiter;
use crate::ui::admin_api::{
    admin_adjust_inventory_handler, admin_bulk_create_products_handler, admin_compact_handler,
    admin_create_product_handler, admin_create_promotion_handler, admin_delete_page_handler,
    admin_delete_product_handler, admin_fulfill_order_handler, admin_list_orders_handler,
    admin_list_pages_handler, admin_list_products_handler, admin_list_promotions_handler,
    admin_stats_handler, admin_toggle_promotion_handler, admin_transition_order_handler,
    admin_update_product_handler, admin_update_store_handler, admin_upsert_page_handler,
    admin_workload_saturation_handler,
};
use crate::ui::media_api::{
    admin_delete_media_handler, admin_list_media_handler, admin_upload_media_handler,
    get_media_handler,
};
use crate::ui::store_api::{
    add_cart_item_handler, apply_cart_promo_handler, change_password_handler,
    checkout_cart_handler, get_cart_handler, get_page_handler, get_product_handler,
    get_store_handler, healthz_handler, list_catalog_handler, list_my_orders_handler,
    login_handler, logout_handler, me_handler, readyz_handler, register_handler,
    remove_cart_item_handler, track_order_handler, update_cart_item_handler,
    validate_promo_handler,
};
pub use crate::ui::workload_guard::AppState;

const MAX_REQUEST_BODY_BYTES: usize = 2 * 1024 * 1024;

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
            Method::HEAD,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            header::ACCEPT,
            header::IF_NONE_MATCH,
            header::RANGE,
            HeaderName::from_static("x-cart-token"),
            HeaderName::from_static("x-filename"),
            HeaderName::from_static("idempotency-key"),
        ])
        .expose_headers([
            header::ETAG,
            header::RETRY_AFTER,
            header::ACCEPT_RANGES,
            header::CONTENT_RANGE,
            HeaderName::from_static("x-request-id"),
            HeaderName::from_static("x-dreambees-workload-lane"),
            HeaderName::from_static("x-dreambees-cache"),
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
    // Preserve anti-buffered SSE Cache-Control if handler already set it.
    let is_sse = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("text/event-stream"));
    if !is_sse
        && (path.starts_with("/api/auth")
            || path.starts_with("/api/admin")
            || path.starts_with("/api/cart")
            || path.starts_with("/api/orders"))
    {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, max-age=0"),
        );
    }
    resp
}

pub fn build_router(store: StoreService) -> Router {
    build_router_with_workload(store, WorkloadIsolationEngine::new())
}

pub fn build_router_with_workload(
    store: StoreService,
    workload: WorkloadIsolationEngine,
) -> Router {
    let state = AppState {
        store,
        limiter: Arc::new(SlidingWindowRateLimiter::new()),
        workload,
    };
    let cors = build_cors_layer();

    let api = Router::new()
        .route("/healthz", get(healthz_handler))
        .route("/readyz", get(readyz_handler))
        .route("/api/store", get(get_store_handler))
        .route("/api/pages/:slug", get(get_page_handler))
        .route(
            "/api/media/:id",
            get(get_media_handler).head(get_media_handler),
        )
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
            "/api/admin/products/bulk",
            post(admin_bulk_create_products_handler),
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
        .route(
            "/api/admin/workload/saturation",
            get(admin_workload_saturation_handler),
        )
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
