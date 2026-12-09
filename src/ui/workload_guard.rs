// [LAYER: UI]
//! Shared UI state, auth extractors, per-lane bulkhead guard helpers, ETag matching,
//! and `spawn_blocking` offloading so synchronous WAL/Argon2/CAS I/O never stalls Tokio workers.

use std::sync::Arc;

use axum::{
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

use crate::core::workload_isolation::{LanePermit, WorkloadIsolationEngine};
use crate::core::StoreService;
use crate::domain::{BulkheadRejection, FabricError, PublicUser, UserRole, WorkloadLane};
use crate::plumbing::sync::SlidingWindowRateLimiter;

pub const WORKLOAD_LANE_HEADER: &str = "x-dreambees-workload-lane";
pub const CACHE_STATUS_HEADER: &str = "x-dreambees-cache";

#[derive(Clone)]
pub struct AppState {
    pub store: StoreService,
    pub limiter: Arc<SlidingWindowRateLimiter>,
    pub workload: WorkloadIsolationEngine,
}

pub fn map_error(err: FabricError) -> Response {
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

pub fn map_bulkhead_rejection(err: BulkheadRejection) -> Response {
    let retry_after = err.retry_after_secs();
    let lane = err.lane();
    let mut resp = (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "error": err.code(),
            "lane": lane.as_str(),
            "retry_after_secs": retry_after,
            "message": err.message(),
        })),
    )
        .into_response();
    let headers = resp.headers_mut();
    if let Ok(val) = HeaderValue::from_str(&retry_after.to_string()) {
        headers.insert(header::RETRY_AFTER, val);
    }
    headers.insert(
        WORKLOAD_LANE_HEADER,
        HeaderValue::from_static(lane.as_str()),
    );
    resp
}

pub fn with_lane_header(mut resp: Response, lane: WorkloadLane) -> Response {
    resp.headers_mut().insert(
        WORKLOAD_LANE_HEADER,
        HeaderValue::from_static(lane.as_str()),
    );
    resp
}

pub fn with_cache_header(mut resp: Response, status: &'static str) -> Response {
    resp.headers_mut()
        .insert(CACHE_STATUS_HEADER, HeaderValue::from_static(status));
    resp
}

pub fn extract_bearer(headers: &HeaderMap) -> Option<String> {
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

pub fn extract_cart_token(headers: &HeaderMap) -> Option<String> {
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

pub fn extract_client_owner_key(headers: &HeaderMap, user: Option<&PublicUser>) -> String {
    if let Some(u) = user {
        return format!("usr:{}", u.id);
    }
    if let Some(ct) = extract_cart_token(headers) {
        return format!("cart:{ct}");
    }
    if let Some(ip) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64)
    {
        return format!("ip:{ip}");
    }
    "anon:local".to_string()
}

pub fn rate_limit_key(headers: &HeaderMap, scope: &str) -> String {
    let client = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .or_else(|| {
            headers
                .get("x-cart-token")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
        })
        .unwrap_or("local");
    format!("{scope}:{client}")
}

pub fn rate_limited_response(retry_after_secs: u64) -> Response {
    let retry = retry_after_secs.max(1);
    let mut resp = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(json!({
            "error": "rate_limited",
            "retry_after_secs": retry,
            "message": "too many requests; please try again shortly",
        })),
    )
        .into_response();
    if let Ok(val) = HeaderValue::from_str(&retry.to_string()) {
        resp.headers_mut().insert(header::RETRY_AFTER, val);
    }
    resp
}

pub fn optional_user(store: &StoreService, headers: &HeaderMap) -> Option<PublicUser> {
    extract_bearer(headers).and_then(|t| store.authenticate_token(&t))
}

pub fn require_user(store: &StoreService, headers: &HeaderMap) -> Result<PublicUser, FabricError> {
    optional_user(store, headers).ok_or(FabricError::Unauthorized)
}

pub fn require_admin(store: &StoreService, headers: &HeaderMap) -> Result<PublicUser, FabricError> {
    let user = require_user(store, headers)?;
    if user.role != UserRole::Admin {
        return Err(FabricError::Forbidden("admin role required".to_string()));
    }
    Ok(user)
}

pub fn resolve_cart_owner(
    store: &StoreService,
    headers: &HeaderMap,
) -> Result<(String, Option<String>), FabricError> {
    let user = optional_user(store, headers);
    let uid = user.as_ref().map(|u| u.id.clone());
    let guest_tok = extract_cart_token(headers);
    let owner_key = StoreService::cart_owner_key(uid.as_deref(), guest_tok.as_deref())?;
    Ok((owner_key, uid))
}

pub async fn acquire_lane(
    state: &AppState,
    lane: WorkloadLane,
    headers: &HeaderMap,
    user: Option<&PublicUser>,
) -> Result<LanePermit, Response> {
    let owner_key = extract_client_owner_key(headers, user);
    state
        .workload
        .acquire(lane, &owner_key)
        .await
        .map_err(map_bulkhead_rejection)
}

/// Offloads synchronous blocking I/O or CPU-intensive crypto onto Tokio's blocking pool
/// so async executor threads never stall behind fsync, HCASOBJ deflate, or Argon2id.
pub async fn run_blocking<F, T>(work: F) -> Result<T, FabricError>
where
    F: FnOnce() -> Result<T, FabricError> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| FabricError::Internal(format!("blocking task join error: {e}")))?
}

/// Checks HTTP `If-None-Match` against a quoted strong ETag (`"..."`), handling weak tags (`W/"..."`),
/// comma-separated lists, and wildcard `*`.
pub fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    let Some(raw) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let clean_target = etag.trim().trim_start_matches("W/").trim();
    for candidate in raw.split(',') {
        let c = candidate.trim();
        if c == "*" {
            return true;
        }
        let clean_cand = c.trim_start_matches("W/").trim();
        if clean_cand == clean_target {
            return true;
        }
    }
    false
}
