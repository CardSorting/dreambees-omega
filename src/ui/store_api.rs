// [LAYER: UI]
//! Public storefront, catalog, CMS page, cart, checkout, order tracking, and auth handlers.
//!
//! Features:
//! - Epoch-coherent bounded L1 cache + `AsyncSingleFlight` + `ETag` / `304 Not Modified` on hot reads
//! - Dedicated `WorkloadLane::Checkout` priority bulkhead on cart, checkout, and auth paths
//! - `spawn_blocking` offload for Argon2id hashing and durable WAL commits

use std::sync::Arc;

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::json;

use crate::core::workload_isolation::CachedJsonPayload;
use crate::domain::{
    AddCartItemRequest, ChangePasswordRequest, CheckoutCartRequest, FabricError, LoginRequest,
    RegisterRequest, UpdateCartItemRequest, ValidatePromoRequest, WorkloadLane,
};
use crate::plumbing::crypto::sha256_hex;
use crate::ui::workload_guard::{
    acquire_lane, extract_bearer, extract_cart_token, if_none_match_matches, map_error,
    optional_user, rate_limit_key, rate_limited_response, require_user, resolve_cart_owner,
    run_blocking, with_cache_header, with_lane_header, AppState,
};

#[derive(Deserialize)]
pub struct CatalogQuery {
    pub category: Option<String>,
    pub q: Option<String>,
}

#[derive(Deserialize)]
pub struct ApplyPromoReq {
    pub code: Option<String>,
}

#[derive(Deserialize)]
pub struct TrackOrderQuery {
    pub order_number: String,
    pub email: String,
}

fn json_bytes_response(
    headers: &HeaderMap,
    payload: &CachedJsonPayload,
    lane: WorkloadLane,
    cache_status: &'static str,
) -> Response {
    if if_none_match_matches(headers, &payload.etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        if let Ok(val) = HeaderValue::from_str(&payload.etag) {
            resp.headers_mut().insert(header::ETAG, val);
        }
        return with_cache_header(with_lane_header(resp, lane), "REVALIDATED");
    }
    let mut resp = (StatusCode::OK, payload.body.as_ref().clone()).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if let Ok(val) = HeaderValue::from_str(&payload.etag) {
        h.insert(header::ETAG, val);
    }
    with_cache_header(with_lane_header(resp, lane), cache_status)
}

fn encode_cached_json(val: &serde_json::Value) -> Result<CachedJsonPayload, FabricError> {
    let bytes = serde_json::to_vec(val)
        .map_err(|e| FabricError::Internal(format!("json encode failed: {e}")))?;
    let etag = format!("\"{}\"", &sha256_hex(&bytes)[..24]);
    Ok(CachedJsonPayload {
        body: Arc::new(bytes),
        etag,
    })
}

pub async fn healthz_handler() -> impl IntoResponse {
    Json(json!({ "status": "ok", "service": "dreambees-omega" }))
}

pub async fn readyz_handler(State(state): State<AppState>) -> impl IntoResponse {
    let stats = state.store.persistence_stats();
    let (r2_objects, r2_bytes) = state.store.storage_stats();
    let workload = state.workload.saturation_report(
        state.store.media_epoch(),
        state.store.catalog_epoch(),
        state.store.pages_epoch(),
    );
    Json(json!({
        "status": "ready",
        "persistence": stats,
        "storage": { "objects": r2_objects, "bytes": r2_bytes },
        "workload": workload,
    }))
}

pub async fn get_store_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _permit = match acquire_lane(&state, WorkloadLane::CatalogRead, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let epoch = state
        .store
        .store_epoch()
        .wrapping_mul(31)
        .wrapping_add(state.store.pages_epoch());
    let key = "store:meta".to_string();

    if let Some(hit) = state.workload.catalog_cache.get(&key, epoch) {
        return json_bytes_response(&headers, &hit, WorkloadLane::CatalogRead, "HIT");
    }

    let store = state.store.clone();
    let cache = state.workload.catalog_cache.clone();
    let key_clone = key.clone();
    let (res, coalesced) = state
        .workload
        .catalog_flight
        .execute(format!("{key}@{epoch}"), || async move {
            let config = store.get_store_config();
            let pages: Vec<_> = store
                .list_pages(false)
                .into_iter()
                .map(|p| json!({ "slug": p.slug, "title": p.title, "updated_at": p.updated_at }))
                .collect();
            let payload = encode_cached_json(&json!({ "store": config, "pages": pages }))?;
            let size = payload.body.len().saturating_add(64);
            cache.insert(key_clone, payload.clone(), size, epoch);
            Ok(payload)
        })
        .await;

    match res {
        Ok(payload) => json_bytes_response(
            &headers,
            &payload,
            WorkloadLane::CatalogRead,
            if coalesced { "COALESCED" } else { "MISS" },
        ),
        Err(e) => with_lane_header(map_error(e), WorkloadLane::CatalogRead),
    }
}

pub async fn get_page_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Response {
    let _permit = match acquire_lane(&state, WorkloadLane::CatalogRead, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let epoch = state.store.pages_epoch();
    let key = format!("page:{slug}");
    if let Some(hit) = state.workload.page_cache.get(&key, epoch) {
        return json_bytes_response(&headers, &hit, WorkloadLane::CatalogRead, "HIT");
    }

    let store = state.store.clone();
    let cache = state.workload.page_cache.clone();
    let slug_clone = slug.clone();
    let key_clone = key.clone();
    let (res, coalesced) = state
        .workload
        .page_flight
        .execute(format!("{key}@{epoch}"), || async move {
            match store.get_page(&slug_clone, false) {
                Ok(page) => {
                    let val = serde_json::to_value(&page).map_err(|e| {
                        FabricError::Internal(format!("page serialize failed: {e}"))
                    })?;
                    let payload = encode_cached_json(&val)?;
                    let size = payload.body.len().saturating_add(64);
                    cache.insert(key_clone, payload.clone(), size, epoch);
                    Ok(Some(payload))
                }
                Err(FabricError::NotFound(_)) => Ok(None),
                Err(e) => Err(e),
            }
        })
        .await;

    match res {
        Ok(Some(payload)) => json_bytes_response(
            &headers,
            &payload,
            WorkloadLane::CatalogRead,
            if coalesced { "COALESCED" } else { "MISS" },
        ),
        Ok(None) => with_lane_header(
            map_error(FabricError::NotFound(format!("page '{slug}' not found"))),
            WorkloadLane::CatalogRead,
        ),
        Err(e) => with_lane_header(map_error(e), WorkloadLane::CatalogRead),
    }
}

pub async fn list_catalog_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<CatalogQuery>,
) -> Response {
    let _permit = match acquire_lane(&state, WorkloadLane::CatalogRead, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let epoch = state.store.catalog_epoch();
    let cat_norm = q
        .category
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let q_norm =
        q.q.as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
    let key = format!("catalog:{cat_norm}:{q_norm}");

    if let Some(hit) = state.workload.catalog_cache.get(&key, epoch) {
        return json_bytes_response(&headers, &hit, WorkloadLane::CatalogRead, "HIT");
    }

    let store = state.store.clone();
    let cache = state.workload.catalog_cache.clone();
    let key_clone = key.clone();
    let (res, coalesced) = state
        .workload
        .catalog_flight
        .execute(format!("{key}@{epoch}"), || async move {
            let cat_opt = if cat_norm.is_empty() {
                None
            } else {
                Some(cat_norm)
            };
            let q_opt = if q_norm.is_empty() {
                None
            } else {
                Some(q_norm)
            };
            let products = store.list_products(false, cat_opt.as_deref(), q_opt.as_deref());
            let payload = encode_cached_json(&json!({ "products": products }))?;
            let size = payload.body.len().saturating_add(64);
            cache.insert(key_clone, payload.clone(), size, epoch);
            Ok(payload)
        })
        .await;

    match res {
        Ok(payload) => json_bytes_response(
            &headers,
            &payload,
            WorkloadLane::CatalogRead,
            if coalesced { "COALESCED" } else { "MISS" },
        ),
        Err(e) => with_lane_header(map_error(e), WorkloadLane::CatalogRead),
    }
}

pub async fn get_product_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let _permit = match acquire_lane(&state, WorkloadLane::CatalogRead, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let epoch = state.store.catalog_epoch();
    let key = format!("product:{id}");
    if let Some(hit) = state.workload.catalog_cache.get(&key, epoch) {
        return json_bytes_response(&headers, &hit, WorkloadLane::CatalogRead, "HIT");
    }

    match state.store.get_product(&id, false) {
        Ok(prod) => match serde_json::to_value(&prod)
            .map_err(|e| FabricError::Internal(format!("product encode failed: {e}")))
            .and_then(|v| encode_cached_json(&v))
        {
            Ok(payload) => {
                let size = payload.body.len().saturating_add(64);
                state
                    .workload
                    .catalog_cache
                    .insert(key, payload.clone(), size, epoch);
                json_bytes_response(&headers, &payload, WorkloadLane::CatalogRead, "MISS")
            }
            Err(e) => with_lane_header(map_error(e), WorkloadLane::CatalogRead),
        },
        Err(e) => with_lane_header(map_error(e), WorkloadLane::CatalogRead),
    }
}

pub async fn get_cart_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = optional_user(&state.store, &headers);
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, user.as_ref()).await
    {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let (owner_key, _) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return with_lane_header(map_error(e), WorkloadLane::Checkout),
    };
    with_lane_header(
        Json(state.store.get_cart(&owner_key)).into_response(),
        WorkloadLane::Checkout,
    )
}

pub async fn add_cart_item_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AddCartItemRequest>,
) -> Response {
    let user = optional_user(&state.store, &headers);
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, user.as_ref()).await
    {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let (owner_key, _) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return with_lane_header(map_error(e), WorkloadLane::Checkout),
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.add_cart_item(&owner_key, req)).await {
        Ok(cart) => Json(cart).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn update_cart_item_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(product_id): Path<String>,
    Json(req): Json<UpdateCartItemRequest>,
) -> Response {
    let user = optional_user(&state.store, &headers);
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, user.as_ref()).await
    {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let (owner_key, _) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return with_lane_header(map_error(e), WorkloadLane::Checkout),
    };
    let store = state.store.clone();
    let resp =
        match run_blocking(move || store.update_cart_item(&owner_key, &product_id, req)).await {
            Ok(cart) => Json(cart).into_response(),
            Err(e) => map_error(e),
        };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn remove_cart_item_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(product_id): Path<String>,
) -> Response {
    let user = optional_user(&state.store, &headers);
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, user.as_ref()).await
    {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let (owner_key, _) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return with_lane_header(map_error(e), WorkloadLane::Checkout),
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.remove_cart_item(&owner_key, &product_id)).await {
        Ok(cart) => Json(cart).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn apply_cart_promo_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ApplyPromoReq>,
) -> Response {
    let user = optional_user(&state.store, &headers);
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, user.as_ref()).await
    {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let (owner_key, _) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return with_lane_header(map_error(e), WorkloadLane::Checkout),
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.apply_promo_to_cart(&owner_key, req.code)).await {
        Ok(cart) => Json(cart).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn checkout_cart_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(mut req): Json<CheckoutCartRequest>,
) -> Response {
    if let Err(retry) =
        state
            .limiter
            .check_and_record(&rate_limit_key(&headers, "checkout"), 20, 60)
    {
        return with_lane_header(rate_limited_response(retry), WorkloadLane::Checkout);
    }
    let user = optional_user(&state.store, &headers);
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, user.as_ref()).await
    {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    if req.idempotency_key.is_none() {
        if let Some(hdr_idem) = headers
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            req.idempotency_key = Some(hdr_idem.to_string());
        }
    }
    let (owner_key, uid) = match resolve_cart_owner(&state.store, &headers) {
        Ok(v) => v,
        Err(e) => return with_lane_header(map_error(e), WorkloadLane::Checkout),
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.checkout_cart(&owner_key, uid, req)).await {
        Ok(order) => (StatusCode::CREATED, Json(order)).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn validate_promo_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ValidatePromoRequest>,
) -> Response {
    let _permit = match acquire_lane(&state, WorkloadLane::CatalogRead, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    with_lane_header(
        Json(state.store.validate_promotion(req)).into_response(),
        WorkloadLane::CatalogRead,
    )
}

pub async fn list_my_orders_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match require_user(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, Some(&user)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let orders = state.store.list_orders_for_user(&user.id);
    with_lane_header(
        Json(json!({ "orders": orders })).into_response(),
        WorkloadLane::Checkout,
    )
}

pub async fn track_order_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<TrackOrderQuery>,
) -> Response {
    if let Err(retry) = state
        .limiter
        .check_and_record(&rate_limit_key(&headers, "track"), 30, 60)
    {
        return with_lane_header(rate_limited_response(retry), WorkloadLane::Checkout);
    }
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    if q.order_number.trim().is_empty()
        || q.order_number.len() > 64
        || q.email.trim().is_empty()
        || q.email.len() > 254
    {
        return with_lane_header(
            map_error(FabricError::BadRequest(
                "valid order_number and email are required".to_string(),
            )),
            WorkloadLane::Checkout,
        );
    }
    let resp = match state.store.track_order(&q.order_number, &q.email) {
        Ok(order) => Json(order).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn register_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> Response {
    if let Err(retry) =
        state
            .limiter
            .check_and_record(&rate_limit_key(&headers, "register"), 30, 60)
    {
        return with_lane_header(rate_limited_response(retry), WorkloadLane::Checkout);
    }
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let guest_tok = extract_cart_token(&headers);
    let store = state.store.clone();
    let resp = match run_blocking(move || store.register_user(req, guest_tok.as_deref())).await {
        Ok(auth) => (StatusCode::CREATED, Json(auth)).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn login_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Response {
    if let Err(retry) = state
        .limiter
        .check_and_record(&rate_limit_key(&headers, "login"), 30, 60)
    {
        return with_lane_header(rate_limited_response(retry), WorkloadLane::Checkout);
    }
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let guest_tok = extract_cart_token(&headers);
    let store = state.store.clone();
    let resp = match run_blocking(move || store.login_user(req, guest_tok.as_deref())).await {
        Ok(auth) => Json(auth).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn logout_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    if let Some(tok) = extract_bearer(&headers) {
        let store = state.store.clone();
        if let Err(e) = run_blocking(move || store.logout_token(&tok)).await {
            return with_lane_header(map_error(e), WorkloadLane::Checkout);
        }
    }
    with_lane_header(
        Json(json!({ "ok": true })).into_response(),
        WorkloadLane::Checkout,
    )
}

pub async fn change_password_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ChangePasswordRequest>,
) -> Response {
    let user = match require_user(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, Some(&user)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let uid = user.id.clone();
    let resp = match run_blocking(move || store.change_password(&uid, req)).await {
        Ok(auth) => Json(auth).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn me_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let _permit = match acquire_lane(&state, WorkloadLane::ControlPlane, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let resp = match require_user(&state.store, &headers) {
        Ok(user) => Json(json!({ "user": user })).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::ControlPlane)
}
