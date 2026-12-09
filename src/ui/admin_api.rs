// [LAYER: UI]
//! Admin control-plane, listings, bulk import, WAL compaction, and live workload saturation handlers.

use std::time::Duration;

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::json;

use crate::core::workload_isolation::StreamStageEmitter;
use crate::domain::{
    AdjustInventoryRequest, BulkCreateProductsRequest, CreateProductRequest,
    CreatePromotionRequest, FulfillOrderRequest, TransitionOrderRequest, UpdateProductRequest,
    UpdateStoreConfigRequest, UpsertPageRequest, WorkloadLane,
};
use crate::ui::media_api::StreamQuery;
use crate::ui::sse::{into_sse_response, wants_sse};
use crate::ui::workload_guard::{
    acquire_lane, map_error, require_admin, run_blocking, with_lane_header, AppState,
};

#[derive(Deserialize)]
pub struct TogglePromoReq {
    pub active: bool,
}

#[derive(Deserialize)]
pub struct TelemetryStreamQuery {
    pub stream: Option<String>,
    pub ticks: Option<usize>,
}

pub async fn admin_update_store_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpdateStoreConfigRequest>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.update_store_config(req)).await {
        Ok(cfg) => Json(cfg).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Listings)
}

pub async fn admin_list_products_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let products = state.store.list_products(true, None, None);
    with_lane_header(
        Json(json!({ "products": products })).into_response(),
        WorkloadLane::Listings,
    )
}

pub async fn admin_create_product_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateProductRequest>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.create_product(req)).await {
        Ok(prod) => (StatusCode::CREATED, Json(prod)).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Listings)
}

/// High-throughput batch product import (`O(1)` WAL fsync) supporting both JSON and `?stream=1` SSE.
pub async fn admin_bulk_create_products_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<StreamQuery>,
    Json(req): Json<BulkCreateProductsRequest>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    if wants_sse(&headers, query.stream.as_deref()) {
        let (emitter, rx) = StreamStageEmitter::channel(32);
        let store = state.store.clone();
        let count = req.products.len();
        tokio::spawn(async move {
            let _held_permit = permit;
            emitter
                .emit_stage(
                    "validating_batch",
                    "running",
                    20,
                    format!("Validating {count} candidate product records"),
                    Some(json!({ "count": count })),
                )
                .await;
            emitter
                .emit_stage(
                    "committing_wal_batch",
                    "running",
                    65,
                    "Writing atomic multi-record WAL batch (single fsync)",
                    None,
                )
                .await;
            match run_blocking(move || store.bulk_create_products(req.products)).await {
                Ok(summary) => {
                    emitter
                        .emit_stage(
                            "epoch_invalidated",
                            "done",
                            100,
                            format!(
                                "Committed {} created, {} failed in {}ms (single_fsync={})",
                                summary.created.len(),
                                summary.failed.len(),
                                summary.elapsed_ms,
                                summary.committed_in_single_fsync
                            ),
                            Some(json!({
                                "created": summary.created.len(),
                                "failed": summary.failed.len(),
                                "single_fsync": summary.committed_in_single_fsync
                            })),
                        )
                        .await;
                    emitter.emit_complete(&summary).await;
                }
                Err(err) => {
                    emitter
                        .emit_error("bulk_import_failed", &err.to_string())
                        .await;
                }
            }
        });
        return into_sse_response(rx, WorkloadLane::Listings);
    }

    let store = state.store.clone();
    let resp = match run_blocking(move || store.bulk_create_products(req.products)).await {
        Ok(summary) => (StatusCode::CREATED, Json(summary)).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Listings)
}

pub async fn admin_update_product_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<UpdateProductRequest>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.update_product(&id, req)).await {
        Ok(prod) => Json(prod).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Listings)
}

pub async fn admin_delete_product_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.delete_product(&id)).await {
        Ok(deleted) => Json(json!({ "deleted": deleted })).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Listings)
}

pub async fn admin_adjust_inventory_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AdjustInventoryRequest>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.adjust_inventory(req)).await {
        Ok(prod) => Json(prod).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Listings)
}

pub async fn admin_list_orders_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let orders = state.store.list_all_orders();
    with_lane_header(
        Json(json!({ "orders": orders })).into_response(),
        WorkloadLane::Checkout,
    )
}

pub async fn admin_transition_order_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<TransitionOrderRequest>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.transition_order(&id, req)).await {
        Ok(order) => Json(order).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn admin_fulfill_order_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<FulfillOrderRequest>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Checkout, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.fulfill_order(&id, req)).await {
        Ok(order) => Json(order).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Checkout)
}

pub async fn admin_list_promotions_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let promotions = state.store.list_promotions();
    with_lane_header(
        Json(json!({ "promotions": promotions })).into_response(),
        WorkloadLane::Listings,
    )
}

pub async fn admin_create_promotion_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreatePromotionRequest>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.create_promotion(req)).await {
        Ok(promo) => (StatusCode::CREATED, Json(promo)).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Listings)
}

pub async fn admin_toggle_promotion_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(code): Path<String>,
    Json(req): Json<TogglePromoReq>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.toggle_promotion(&code, req.active)).await {
        Ok(promo) => Json(promo).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Listings)
}

pub async fn admin_list_pages_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let pages = state.store.list_pages(true);
    with_lane_header(
        Json(json!({ "pages": pages })).into_response(),
        WorkloadLane::Listings,
    )
}

pub async fn admin_upsert_page_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpsertPageRequest>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.upsert_page(req)).await {
        Ok(page) => Json(page).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Listings)
}

pub async fn admin_delete_page_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit = match acquire_lane(&state, WorkloadLane::Listings, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let store = state.store.clone();
    let resp = match run_blocking(move || store.delete_page(&slug)).await {
        Ok(deleted) => Json(json!({ "deleted": deleted })).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::Listings)
}

pub async fn admin_stats_handler(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let _permit =
        match acquire_lane(&state, WorkloadLane::ControlPlane, &headers, Some(&admin)).await {
            Ok(p) => p,
            Err(resp) => return resp,
        };
    let persistence = state.store.persistence_stats();
    let (r2_objects, r2_bytes) = state.store.storage_stats();
    let workload = state.workload.saturation_report(
        state.store.media_epoch(),
        state.store.catalog_epoch(),
        state.store.pages_epoch(),
    );
    with_lane_header(
        Json(json!({
            "persistence": persistence,
            "storage": { "objects": r2_objects, "bytes": r2_bytes },
            "workload": workload
        }))
        .into_response(),
        WorkloadLane::ControlPlane,
    )
}

/// Live workload saturation & L1 cache telemetry (JSON or `?stream=1` SSE ticks).
pub async fn admin_workload_saturation_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TelemetryStreamQuery>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let permit =
        match acquire_lane(&state, WorkloadLane::ControlPlane, &headers, Some(&admin)).await {
            Ok(p) => p,
            Err(resp) => return resp,
        };

    if wants_sse(&headers, query.stream.as_deref()) {
        let (emitter, rx) = StreamStageEmitter::channel(16);
        let max_ticks = query.ticks.unwrap_or(60).clamp(1, 300);
        let state_clone = state.clone();
        tokio::spawn(async move {
            let _held_permit = permit;
            for tick in 0..max_ticks {
                if emitter.is_closed() {
                    break;
                }
                let report = state_clone.workload.saturation_report(
                    state_clone.store.media_epoch(),
                    state_clone.store.catalog_epoch(),
                    state_clone.store.pages_epoch(),
                );
                let persistence = state_clone.store.persistence_stats();
                emitter
                    .emit_event(
                        "telemetry",
                        &json!({
                            "tick": tick + 1,
                            "workload": report,
                            "persistence": persistence,
                        }),
                    )
                    .await;
                if tick + 1 < max_ticks {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
            emitter.emit_complete(&json!({ "ticks": max_ticks })).await;
        });
        return into_sse_response(rx, WorkloadLane::ControlPlane);
    }

    let report = state.workload.saturation_report(
        state.store.media_epoch(),
        state.store.catalog_epoch(),
        state.store.pages_epoch(),
    );
    with_lane_header(Json(report).into_response(), WorkloadLane::ControlPlane)
}

/// Manual WAL snapshot compaction supporting both JSON and `?stream=1` SSE progress.
pub async fn admin_compact_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<StreamQuery>,
) -> Response {
    let admin = match require_admin(&state.store, &headers) {
        Ok(u) => u,
        Err(e) => return map_error(e),
    };
    let permit = match acquire_lane(&state, WorkloadLane::AdminOps, &headers, Some(&admin)).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    if wants_sse(&headers, query.stream.as_deref()) {
        let (emitter, rx) = StreamStageEmitter::channel(16);
        let store = state.store.clone();
        tokio::spawn(async move {
            let _held_permit = permit;
            let before = store.persistence_stats();
            emitter
                .emit_stage(
                    "snapshotting_ledger",
                    "running",
                    25,
                    format!(
                        "Capturing snapshot at seq {} ({} pending WAL records)",
                        before.authoritative_seq, before.wal_records
                    ),
                    Some(json!({
                        "authoritative_seq": before.authoritative_seq,
                        "wal_records": before.wal_records,
                    })),
                )
                .await;
            emitter
                .emit_stage(
                    "writing_snapshot_and_truncating_wal",
                    "running",
                    70,
                    "Writing atomic backup + snapshot and truncating WAL",
                    None,
                )
                .await;
            let store_after = store.clone();
            match run_blocking(move || store.force_compact()).await {
                Ok(()) => {
                    let after = store_after.persistence_stats();
                    emitter
                        .emit_stage(
                            "compacted",
                            "done",
                            100,
                            format!("Compaction #{} finished cleanly", after.compactions),
                            Some(json!({
                                "compactions": after.compactions,
                                "wal_records": after.wal_records,
                            })),
                        )
                        .await;
                    emitter
                        .emit_complete(&json!({ "compacted": true, "persistence": after }))
                        .await;
                }
                Err(err) => {
                    emitter
                        .emit_error("compaction_failed", &err.to_string())
                        .await;
                }
            }
        });
        return into_sse_response(rx, WorkloadLane::AdminOps);
    }

    let store = state.store.clone();
    let resp = match run_blocking(move || store.force_compact()).await {
        Ok(()) => Json(json!({ "compacted": true })).into_response(),
        Err(e) => map_error(e),
    };
    with_lane_header(resp, WorkloadLane::AdminOps)
}
