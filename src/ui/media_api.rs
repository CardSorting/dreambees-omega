// [LAYER: UI]
//! Media delivery and admin media management handlers.
//!
//! Features:
//! - Dedicated `WorkloadLane::Media` bulkhead admission control
//! - Zero-decompression `If-None-Match` -> `304 Not Modified` and `HEAD /api/media/:id`
//! - HTTP `Range: bytes=start-end` -> `206 Partial Content` / `416 Range Not Satisfiable`
//! - Epoch-coherent L1 `BoundedLruCache` + `AsyncSingleFlight` coalescing + `spawn_blocking` HCASOBJ decode
//! - Streaming `?stream=1` SSE progress on `POST /api/admin/media`

use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::json;

use crate::core::workload_isolation::{CachedMediaPayload, StreamStageEmitter};
use crate::domain::{FabricError, WorkloadLane};
use crate::ui::sse::{into_sse_response, wants_sse};
use crate::ui::workload_guard::{
    acquire_lane, if_none_match_matches, map_error, require_admin, run_blocking, with_cache_header,
    with_lane_header, AppState,
};

#[derive(Deserialize)]
pub struct StreamQuery {
    pub stream: Option<String>,
}

enum ByteRangeParse {
    None,
    Satisfiable(usize, usize),
    Unsatisfiable,
}

fn parse_single_byte_range(headers: &HeaderMap, total_len: usize) -> ByteRangeParse {
    let Some(raw) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) else {
        return ByteRangeParse::None;
    };
    let Some(spec) = raw.trim().strip_prefix("bytes=") else {
        return ByteRangeParse::Unsatisfiable;
    };
    if spec.contains(',') || total_len == 0 {
        return ByteRangeParse::Unsatisfiable;
    }
    let Some((start_s, end_s)) = spec.split_once('-') else {
        return ByteRangeParse::Unsatisfiable;
    };
    let start_s = start_s.trim();
    let end_s = end_s.trim();

    if start_s.is_empty() {
        // Suffix byte-range: bytes=-N
        let Ok(suffix_len) = end_s.parse::<usize>() else {
            return ByteRangeParse::Unsatisfiable;
        };
        if suffix_len == 0 {
            return ByteRangeParse::Unsatisfiable;
        }
        let start = total_len.saturating_sub(suffix_len);
        return ByteRangeParse::Satisfiable(start, total_len - 1);
    }

    let Ok(start) = start_s.parse::<usize>() else {
        return ByteRangeParse::Unsatisfiable;
    };
    if start >= total_len {
        return ByteRangeParse::Unsatisfiable;
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        match end_s.parse::<usize>() {
            Ok(e) if e >= start => e.min(total_len - 1),
            _ => return ByteRangeParse::Unsatisfiable,
        }
    };
    ByteRangeParse::Satisfiable(start, end)
}

pub async fn get_media_handler(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let _permit = match acquire_lane(&state, WorkloadLane::Media, &headers, None).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    // Fast path 1: O(1) metadata check for ETag / 304 / HEAD without decompressing HCASOBJ bytes.
    let Some(meta) = state.store.get_media_metadata(&id) else {
        return with_lane_header(
            map_error(FabricError::NotFound(format!("media '{id}' not found"))),
            WorkloadLane::Media,
        );
    };
    let etag = format!("\"{}\"", meta.sha256);

    if if_none_match_matches(&headers, &etag) {
        let mut resp = StatusCode::NOT_MODIFIED.into_response();
        let h = resp.headers_mut();
        if let Ok(val) = HeaderValue::from_str(&etag) {
            h.insert(header::ETAG, val);
        }
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
        h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        return with_cache_header(with_lane_header(resp, WorkloadLane::Media), "REVALIDATED");
    }

    if method == Method::HEAD {
        let mut resp = StatusCode::OK.into_response();
        let h = resp.headers_mut();
        if let Ok(ct) = HeaderValue::from_str(&meta.mime_type) {
            h.insert(header::CONTENT_TYPE, ct);
        }
        if let Ok(cl) = HeaderValue::from_str(&meta.raw_bytes.to_string()) {
            h.insert(header::CONTENT_LENGTH, cl);
        }
        if let Ok(val) = HeaderValue::from_str(&etag) {
            h.insert(header::ETAG, val);
        }
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
        h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        return with_cache_header(with_lane_header(resp, WorkloadLane::Media), "HEAD");
    }

    // Fast path 2: Epoch-coherent bounded L1 cache.
    let epoch = state.store.media_epoch();
    let cache_key = format!("media:{id}");
    let (payload, cache_status) =
        if let Some(hit) = state.workload.media_cache.get(&cache_key, epoch) {
            (hit, "HIT")
        } else {
            // Cold miss: coalesce concurrent duplicate decodes via AsyncSingleFlight + spawn_blocking.
            let store = state.store.clone();
            let media_cache = state.workload.media_cache.clone();
            let id_clone = id.clone();
            let key_clone = cache_key.clone();
            let (res, coalesced) = state
                .workload
                .media_flight
                .execute(format!("{cache_key}@{epoch}"), || async move {
                    let decoded = run_blocking(move || store.get_media(&id_clone)).await?;
                    if let Some((asset, raw)) = decoded {
                        let entry = CachedMediaPayload {
                            asset,
                            bytes: Arc::new(raw),
                        };
                        let size = entry.bytes.len().saturating_add(256);
                        media_cache.insert(key_clone, entry.clone(), size, epoch);
                        Ok(Some(entry))
                    } else {
                        Ok(None)
                    }
                })
                .await;

            match res {
                Ok(Some(entry)) => (entry, if coalesced { "COALESCED" } else { "MISS" }),
                Ok(None) => {
                    return with_lane_header(
                        map_error(FabricError::NotFound(format!("media '{id}' not found"))),
                        WorkloadLane::Media,
                    );
                }
                Err(e) => return with_lane_header(map_error(e), WorkloadLane::Media),
            }
        };

    let total_len = payload.bytes.len();
    let mut resp = match parse_single_byte_range(&headers, total_len) {
        ByteRangeParse::None => (StatusCode::OK, payload.bytes.as_ref().clone()).into_response(),
        ByteRangeParse::Satisfiable(start, end) => {
            let slice = payload.bytes[start..=end].to_vec();
            let mut r = (StatusCode::PARTIAL_CONTENT, slice).into_response();
            if let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total_len}")) {
                r.headers_mut().insert(header::CONTENT_RANGE, cr);
            }
            r
        }
        ByteRangeParse::Unsatisfiable => {
            let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total_len}")) {
                r.headers_mut().insert(header::CONTENT_RANGE, cr);
            }
            return with_lane_header(r, WorkloadLane::Media);
        }
    };

    let h = resp.headers_mut();
    if let Ok(ct) = HeaderValue::from_str(&payload.asset.mime_type) {
        h.insert(header::CONTENT_TYPE, ct);
    }
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(val) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, val);
    }
    with_cache_header(with_lane_header(resp, WorkloadLane::Media), cache_status)
}

pub async fn admin_list_media_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Media, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let media = state.store.list_media();
    with_lane_header(
        Json(json!({ "media": media })).into_response(),
        WorkloadLane::Media,
    )
}

pub async fn admin_upload_media_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<StreamQuery>,
    body: Bytes,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let permit = match acquire_lane(&state, WorkloadLane::Media, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let filename = headers
        .get("x-filename")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("upload")
        .to_string();

    if wants_sse(&headers, query.stream.as_deref()) {
        let (emitter, rx) = StreamStageEmitter::channel(16);
        let store = state.store.clone();
        let raw_len = body.len();
        tokio::spawn(async move {
            let _held_permit = permit;
            emitter
                .emit_stage(
                    "validating_format",
                    "running",
                    20,
                    format!("Validating magic bytes for '{filename}' ({raw_len} bytes)"),
                    Some(json!({ "filename": filename, "raw_bytes": raw_len })),
                )
                .await;
            emitter
                .emit_stage(
                    "compressing_hcasobj",
                    "running",
                    55,
                    "Encoding HCASOBJ v1 frame and persisting deduplicated CAS blob",
                    None,
                )
                .await;
            let filename_clone = filename.clone();
            match run_blocking(move || store.upload_media(&filename_clone, &body)).await {
                Ok(asset) => {
                    emitter
                        .emit_stage(
                            "persisted",
                            "done",
                            100,
                            format!(
                                "Stored {} ({} -> {} bytes, deduplicated={})",
                                asset.filename,
                                asset.raw_bytes,
                                asset.stored_bytes,
                                asset.deduplicated
                            ),
                            Some(json!({ "id": asset.id, "sha256": asset.sha256 })),
                        )
                        .await;
                    emitter.emit_complete(&asset).await;
                }
                Err(err) => {
                    emitter
                        .emit_error("media_upload_failed", &err.to_string())
                        .await;
                }
            }
        });
        return into_sse_response(rx, WorkloadLane::Media);
    }

    let store = state.store.clone();
    let resp = match run_blocking(move || store.upload_media(&filename, &body)).await {
        Ok(asset) => (StatusCode::CREATED, Json(asset)).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Media)
}

pub async fn admin_delete_media_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Media, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let id_clone = id.clone();
    let resp = match run_blocking(move || store.delete_media(&id_clone)).await {
        Ok(deleted) => {
            state.workload.media_cache.remove(&format!("media:{id}"));
            Json(json!({ "deleted": deleted })).into_response()
        }
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Media)
}
