// [LAYER: UI]
//! Integration, concurrency, and adversarial tests for Dreambees Omega's Zenith workload
//! isolation engine, epoch-coherent L1 caches, Range/ETag media delivery, single-fsync bulk
//! imports, anti-buffered SSE streaming, and concurrent idempotent checkout.

use std::collections::HashMap;

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use dreambees_omega::{
    api::{build_router, build_router_with_workload},
    build_store_service,
    core::WorkloadIsolationEngine,
    domain::{LaneBulkheadPolicy, WorkloadLane},
};

async fn json_req(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    cart_token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    if let Some(ct) = cart_token {
        builder = builder.header("x-cart-token", ct);
    }
    let req = if let Some(b) = body {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, val)
}

async fn login_admin(app: &axum::Router) -> String {
    let (st, _, body) = json_req(
        app,
        "POST",
        "/api/auth/login",
        None,
        None,
        Some(json!({ "email": "admin@dreambees.local", "password": "admin12345" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    body["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn checkout_lane_stays_available_while_media_lane_is_saturated() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = build_store_service(Some(tmp.path())).expect("build store");

    let mut overrides = HashMap::new();
    overrides.insert(
        WorkloadLane::Media,
        LaneBulkheadPolicy {
            max_in_flight: 1,
            per_owner_max_in_flight: 1,
            queue_wait_ms: 0,
            retry_after_secs: 3,
        },
    );
    let workload = WorkloadIsolationEngine::with_policies(overrides);
    let app = build_router_with_workload(store, workload.clone());

    // Occupy the single Media slot so Media is 100% saturated
    let held_media = workload
        .acquire(WorkloadLane::Media, "flood-client")
        .await
        .expect("acquire media slot");

    let media_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/media/does-not-matter")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(media_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(media_resp.headers().get(header::RETRY_AFTER).unwrap(), "3");
    assert_eq!(
        media_resp
            .headers()
            .get("x-dreambees-workload-lane")
            .unwrap(),
        "media"
    );

    // Checkout flow must remain completely unaffected and succeed with 201 Created!
    let (_, _, cat) = json_req(&app, "GET", "/api/catalog", None, None, None).await;
    let first_id = cat["products"][0]["id"].as_str().unwrap().to_string();
    let guest = "vip-checkout-guest";

    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/cart/items",
        None,
        Some(guest),
        Some(json!({ "product_id": first_id, "quantity": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, headers, order) = json_req(
        &app,
        "POST",
        "/api/cart/checkout",
        None,
        Some(guest),
        Some(json!({
            "customer_email": "vip@example.com",
            "customer_name": "VIP Buyer",
            "shipping_address": {
                "full_name": "VIP Buyer",
                "line1": "100 Priority Way",
                "city": "Austin",
                "state": "TX",
                "postal_code": "78701",
                "country": "US"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(
        headers.get("x-dreambees-workload-lane").unwrap(),
        "checkout"
    );
    assert!(order["order_number"].as_str().is_some());

    drop(held_media);
}

#[tokio::test]
async fn media_supports_sse_upload_head_304_revalidation_and_http_byte_ranges() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = build_store_service(Some(tmp.path())).expect("build store");
    let app = build_router(store);
    let admin_tok = login_admin(&app).await;

    let mut png_bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    for i in 0u16..256 {
        png_bytes.push((i % 251) as u8);
    }

    // 1. Upload via SSE (?stream=1)
    let upload_req = Request::builder()
        .method("POST")
        .uri("/api/admin/media?stream=1")
        .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
        .header("x-filename", "zenith-banner.png")
        .body(Body::from(png_bytes.clone()))
        .unwrap();
    let upload_resp = app.clone().oneshot(upload_req).await.unwrap();
    assert_eq!(upload_resp.status(), StatusCode::OK);
    assert!(upload_resp
        .headers()
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/event-stream"));
    assert_eq!(
        upload_resp.headers().get("x-accel-buffering").unwrap(),
        "no"
    );

    let sse_text = String::from_utf8(
        upload_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(sse_text.contains("event: stage"));
    assert!(sse_text.contains("event: complete"));

    // Extract uploaded asset ID from complete SSE frame
    let complete_data = sse_text
        .split("\n\n")
        .find(|blk| blk.contains("event: complete"))
        .and_then(|blk| blk.lines().find(|l| l.starts_with("data:")))
        .map(|l| l.trim_start_matches("data:").trim())
        .expect("complete data line");
    let complete_json: Value = serde_json::from_str(complete_data).unwrap();
    let asset_id = complete_json["result"]["id"].as_str().unwrap().to_string();

    // 2. HEAD /api/media/:id returns ETag & Content-Length without body
    let head_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("HEAD")
                .uri(format!("/api/media/{asset_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(head_resp.status(), StatusCode::OK);
    assert_eq!(
        head_resp.headers().get("x-dreambees-cache").unwrap(),
        "HEAD"
    );
    assert_eq!(
        head_resp.headers().get(header::ACCEPT_RANGES).unwrap(),
        "bytes"
    );
    let etag = head_resp
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    // 3. GET with matching If-None-Match -> 304 Not Modified (zero decompression)
    let reval_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/media/{asset_id}"))
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reval_resp.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        reval_resp.headers().get("x-dreambees-cache").unwrap(),
        "REVALIDATED"
    );

    // 4. Cold GET -> MISS, warm GET -> HIT
    let cold_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/media/{asset_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cold_resp.status(), StatusCode::OK);
    assert_eq!(
        cold_resp.headers().get("x-dreambees-cache").unwrap(),
        "MISS"
    );

    // 5. Partial Range GET (bytes=0-15) -> 206 Partial Content from L1 HIT
    let range_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/media/{asset_id}"))
                .header(header::RANGE, "bytes=0-15")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_resp.headers().get("x-dreambees-cache").unwrap(),
        "HIT"
    );
    assert_eq!(
        range_resp.headers().get(header::CONTENT_RANGE).unwrap(),
        &format!("bytes 0-15/{}", png_bytes.len())
    );
    let partial = range_resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(partial.as_ref(), &png_bytes[0..16]);

    // 6. Invalid out-of-bounds Range -> 416 Range Not Satisfiable
    let bad_range = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/media/{asset_id}"))
                .header(header::RANGE, "bytes=999999-1000000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_range.status(), StatusCode::RANGE_NOT_SATISFIABLE);
}

#[tokio::test]
async fn catalog_and_page_l1_caches_invalidate_immediately_on_mutation() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = build_store_service(Some(tmp.path())).expect("build store");
    let app = build_router(store);
    let admin_tok = login_admin(&app).await;

    // 1. Cold catalog read -> MISS, second read -> HIT
    let (st1, h1, cat1) = json_req(&app, "GET", "/api/catalog", None, None, None).await;
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(h1.get("x-dreambees-cache").unwrap(), "MISS");
    let etag1 = h1.get(header::ETAG).unwrap().to_str().unwrap().to_string();
    let count1 = cat1["products"].as_array().unwrap().len();

    let (st2, h2, _) = json_req(&app, "GET", "/api/catalog", None, None, None).await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(h2.get("x-dreambees-cache").unwrap(), "HIT");

    // Conditional If-None-Match -> 304 Not Modified
    let reval = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/catalog")
                .header(header::IF_NONE_MATCH, &etag1)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reval.status(), StatusCode::NOT_MODIFIED);

    // 2. Mutate catalog via admin -> epoch bumps -> immediate MISS with new product & new ETag
    let (st_create, _, _) = json_req(
        &app,
        "POST",
        "/api/admin/products",
        Some(&admin_tok),
        None,
        Some(json!({
            "sku": "EPOCH-NEW-01",
            "title": "Epoch Coherent Vessel",
            "description": "Tests immediate L1 cache invalidation",
            "category": "Ceramics",
            "price_cents": 4500,
            "stock_quantity": 12
        })),
    )
    .await;
    assert_eq!(st_create, StatusCode::CREATED);

    let (st3, h3, cat3) = json_req(&app, "GET", "/api/catalog", None, None, None).await;
    assert_eq!(st3, StatusCode::OK);
    assert_eq!(h3.get("x-dreambees-cache").unwrap(), "MISS");
    assert_eq!(cat3["products"].as_array().unwrap().len(), count1 + 1);
    assert_ne!(h3.get(header::ETAG).unwrap().to_str().unwrap(), etag1);

    // 3. Same epoch-coherence check on HEAV3NS-PRESS pages
    let (st_p1, hp1, p1) = json_req(&app, "GET", "/api/pages/about", None, None, None).await;
    assert_eq!(st_p1, StatusCode::OK);
    assert_eq!(hp1.get("x-dreambees-cache").unwrap(), "MISS");
    assert_eq!(p1["title"], "About Dreambees");

    let (st_p2, hp2, _) = json_req(&app, "GET", "/api/pages/about", None, None, None).await;
    assert_eq!(st_p2, StatusCode::OK);
    assert_eq!(hp2.get("x-dreambees-cache").unwrap(), "HIT");

    let (st_up, _, _) = json_req(
        &app,
        "POST",
        "/api/admin/pages",
        Some(&admin_tok),
        None,
        Some(json!({
            "slug": "about",
            "title": "About Dreambees Zenith",
            "body_markdown": "# Updated Zenith Page",
            "published": true
        })),
    )
    .await;
    assert_eq!(st_up, StatusCode::OK);

    let (st_p3, hp3, p3) = json_req(&app, "GET", "/api/pages/about", None, None, None).await;
    assert_eq!(st_p3, StatusCode::OK);
    assert_eq!(hp3.get("x-dreambees-cache").unwrap(), "MISS");
    assert_eq!(p3["title"], "About Dreambees Zenith");
}

#[tokio::test]
async fn bulk_product_import_and_compaction_stream_sse_and_commit_single_fsync() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = build_store_service(Some(tmp.path())).expect("build store");
    let app = build_router(store);
    let admin_tok = login_admin(&app).await;

    // Prepare 25 valid products + 1 duplicate SKU within the same batch
    let mut batch = Vec::new();
    for i in 0..25 {
        batch.push(json!({
            "sku": format!("ZENITH-BULK-{i:03}"),
            "title": format!("Zenith Batch Product #{i}"),
            "description": "Batch imported via single-fsync WAL",
            "category": "Batch",
            "price_cents": 1500 + (i as u64 * 100),
            "stock_quantity": 10
        }));
    }
    // Duplicate SKU of item 0
    batch.push(json!({
        "sku": "ZENITH-BULK-000",
        "title": "Duplicate SKU",
        "description": "Should report in failed[]",
        "category": "Batch",
        "price_cents": 1500,
        "stock_quantity": 10
    }));

    let req = Request::builder()
        .method("POST")
        .uri("/api/admin/products/bulk?stream=1")
        .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "products": batch }).to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers().get("x-accel-buffering").unwrap(), "no");
    assert_eq!(
        resp.headers().get("x-dreambees-workload-lane").unwrap(),
        "listings"
    );

    let sse = String::from_utf8(
        resp.into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(sse.contains("validating_batch"));
    assert!(sse.contains("committing_wal_batch"));
    assert!(sse.contains("event: complete"));

    let complete_line = sse
        .split("\n\n")
        .find(|b| b.contains("event: complete"))
        .and_then(|b| b.lines().find(|l| l.starts_with("data:")))
        .map(|l| l.trim_start_matches("data:").trim())
        .unwrap();
    let complete_val: Value = serde_json::from_str(complete_line).unwrap();
    assert_eq!(
        complete_val["result"]["created"].as_array().unwrap().len(),
        25
    );
    assert_eq!(
        complete_val["result"]["failed"].as_array().unwrap().len(),
        1
    );
    assert_eq!(complete_val["result"]["committed_in_single_fsync"], true);

    // Stream WAL compaction via SSE
    let compact_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/admin/compact?stream=1")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(compact_resp.status(), StatusCode::OK);
    let compact_sse = String::from_utf8(
        compact_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(compact_sse.contains("snapshotting_ledger"));
    assert!(compact_sse.contains("event: complete"));

    // Verify saturation telemetry JSON + SSE
    let (st_sat, _, sat_json) = json_req(
        &app,
        "GET",
        "/api/admin/workload/saturation",
        Some(&admin_tok),
        None,
        None,
    )
    .await;
    assert_eq!(st_sat, StatusCode::OK);
    assert_eq!(sat_json["lanes"].as_array().unwrap().len(), 6);
    assert_eq!(sat_json["caches"].as_array().unwrap().len(), 3);
    assert!(sat_json["total_admitted"].as_u64().unwrap() >= 3);

    let sat_sse_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/admin/workload/saturation?stream=1&ticks=1")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sat_sse_resp.status(), StatusCode::OK);
    let sat_sse = String::from_utf8(
        sat_sse_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(sat_sse.contains("event: telemetry"));
    assert!(sat_sse.contains("event: complete"));
}

#[tokio::test]
async fn concurrent_duplicate_checkout_with_idempotency_key_header_deducts_stock_once() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = build_store_service(Some(tmp.path())).expect("build store");
    let app = build_router(store);

    let (_, _, cat) = json_req(&app, "GET", "/api/catalog", None, None, None).await;
    let prod_id = cat["products"][0]["id"].as_str().unwrap().to_string();
    let initial_stock = cat["products"][0]["stock_quantity"].as_u64().unwrap();
    let guest = "race-idempotent-guest";

    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/cart/items",
        None,
        Some(guest),
        Some(json!({ "product_id": prod_id, "quantity": 4 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Fire 8 concurrent checkouts with the exact same Idempotency-Key HTTP header
    let payload = json!({
        "customer_email": "race@example.com",
        "customer_name": "Race Tester",
        "shipping_address": {
            "full_name": "Race Tester",
            "line1": "42 Concurrency Blvd",
            "city": "Austin",
            "state": "TX",
            "postal_code": "78701",
            "country": "US"
        }
    });

    let mut handles = Vec::new();
    for _ in 0..8 {
        let router = app.clone();
        let body_str = payload.to_string();
        handles.push(tokio::spawn(async move {
            let req = Request::builder()
                .method("POST")
                .uri("/api/cart/checkout")
                .header("x-cart-token", guest)
                .header("idempotency-key", "hdr-idem-race-001")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body_str))
                .unwrap();
            let resp = router.oneshot(req).await.unwrap();
            let status = resp.status();
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            (status, val)
        }));
    }

    let mut order_ids = std::collections::HashSet::new();
    for h in handles {
        let (st, val) = h.await.expect("join");
        assert_eq!(st, StatusCode::CREATED);
        order_ids.insert(val["id"].as_str().unwrap().to_string());
    }
    assert_eq!(
        order_ids.len(),
        1,
        "all 8 concurrent checkouts must converge on exactly 1 order ID"
    );

    let (_, _, prod_after) = json_req(
        &app,
        "GET",
        &format!("/api/products/{prod_id}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(
        prod_after["stock_quantity"].as_u64().unwrap(),
        initial_stock - 4,
        "inventory must be deducted exactly once"
    );
}
