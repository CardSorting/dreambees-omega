// [LAYER: UI]
use std::fs::OpenOptions;
use std::io::Write;

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use dreambees_omega::{
    api::build_router,
    build_store_service,
    domain::{CreateProductRequest, ProductStatus, UpdateStoreConfigRequest},
    ledger::D1Ledger,
};

#[test]
fn wal_and_snapshot_crash_recovery_preserves_committed_state() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let d1_dir = tmp.path().join("d1");

    {
        let ledger = D1Ledger::open(&d1_dir).expect("open ledger");
        let svc = dreambees_omega::core::StoreService::new(
            ledger.clone(),
            dreambees_omega::storage::R2ObjectStore::open(tmp.path().join("r2")).expect("r2"),
            dreambees_omega::infrastructure::PressBridge::new(
                dreambees_omega::storage::R2ObjectStore::new(),
            ),
        );
        svc.update_store_config(UpdateStoreConfigRequest {
            store_name: Some("Recovered Store".to_string()),
            tagline: None,
            description: None,
            currency: None,
            hero_title: None,
            hero_subtitle: None,
            accent_color: None,
            support_email: None,
            shipping_flat_rate_cents: None,
            free_shipping_threshold_cents: None,
            tax_rate_bps: None,
            published: None,
        })
        .expect("update config");

        svc.create_product(CreateProductRequest {
            sku: "REC-01".to_string(),
            title: "Durable Ceramic".to_string(),
            slug: None,
            description: "Survives crash".to_string(),
            category: "Ceramics".to_string(),
            price_cents: 1999,
            compare_at_price_cents: None,
            stock_quantity: 10,
            image_url: None,
            tags: vec![],
            status: Some(ProductStatus::Active),
            featured: true,
        })
        .expect("create product");
    }

    // Simulate torn WAL tail from mid-write crash
    let wal_path = d1_dir.join("ledger.wal.jsonl");
    {
        let mut f = OpenOptions::new()
            .append(true)
            .open(&wal_path)
            .expect("wal");
        f.write_all(b"{\"op\":\"upsert_product\",\"seq\":999,\"broken")
            .expect("write torn");
        f.sync_all().expect("sync");
    }

    let reopened = D1Ledger::open(&d1_dir).expect("reopen ledger");
    let stats = reopened.persistence_stats();
    assert!(stats.truncated_torn_tail_bytes > 0);
    assert_eq!(
        reopened.read_state(|s| s.store_config.store_name.clone()),
        "Recovered Store"
    );
    assert_eq!(reopened.read_state(|s| s.products.len()), 1);

    reopened.force_compact().expect("compact");
    assert_eq!(reopened.persistence_stats().compactions, 1);
    assert_eq!(reopened.persistence_stats().wal_records, 0);
}

async fn json_req(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    cart_token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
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
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let val: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, val)
}

#[tokio::test]
async fn end_to_end_single_tenant_store_cart_checkout_and_admin() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = build_store_service(Some(tmp.path())).expect("build store");
    let app = build_router(store);

    // 1. Store & Catalog
    let (st, store_json) = json_req(&app, "GET", "/api/store", None, None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(store_json["store"]["store_name"], "Dreambees Store");

    let (st, cat_json) = json_req(&app, "GET", "/api/catalog", None, None, None).await;
    assert_eq!(st, StatusCode::OK);
    let products = cat_json["products"].as_array().unwrap();
    assert!(!products.is_empty());
    let first_id = products[0]["id"].as_str().unwrap().to_string();
    let initial_stock = products[0]["stock_quantity"].as_u64().unwrap();

    // 2. Guest Cart + Promo + Idempotent Checkout
    let guest = "guest-session-123";
    let (st, cart) = json_req(
        &app,
        "POST",
        "/api/cart/items",
        None,
        Some(guest),
        Some(json!({ "product_id": first_id, "quantity": 2 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cart["items"].as_array().unwrap().len(), 1);

    let (st, cart) = json_req(
        &app,
        "POST",
        "/api/cart/promo",
        None,
        Some(guest),
        Some(json!({ "code": "WELCOME10" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(cart["discount_cents"].as_u64().unwrap() > 0);

    let checkout_payload = json!({
        "customer_email": "buyer@example.com",
        "customer_name": "Alex Buyer",
        "shipping_address": {
            "full_name": "Alex Buyer",
            "line1": "123 Market St",
            "city": "Austin",
            "state": "TX",
            "postal_code": "78701",
            "country": "US"
        },
        "idempotency_key": "idem-checkout-001"
    });
    let (st, order1) = json_req(
        &app,
        "POST",
        "/api/cart/checkout",
        None,
        Some(guest),
        Some(checkout_payload.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let order_number = order1["order_number"].as_str().unwrap().to_string();

    // Duplicate idempotency_key returns the same order without double-charging
    let (st, order2) = json_req(
        &app,
        "POST",
        "/api/cart/checkout",
        None,
        Some(guest),
        Some(checkout_payload),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(order1["id"], order2["id"]);

    // Verify stock deducted by 2
    let (st, prod_after) = json_req(
        &app,
        "GET",
        &format!("/api/products/{first_id}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        prod_after["stock_quantity"].as_u64().unwrap(),
        initial_stock - 2
    );

    // 3. Track Order
    let (st, tracked) = json_req(
        &app,
        "GET",
        &format!("/api/orders/track?order_number={order_number}&email=buyer@example.com"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tracked["id"], order1["id"]);

    // 4. Customer cannot access admin; Admin can fulfill order
    let (st, cust_auth) = json_req(
        &app,
        "POST",
        "/api/auth/register",
        None,
        None,
        Some(json!({ "email": "cust@example.com", "name": "Cust", "password": "password123" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let cust_tok = cust_auth["token"].as_str().unwrap();

    let (st, _) = json_req(&app, "GET", "/api/admin/orders", Some(cust_tok), None, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, admin_auth) = json_req(
        &app,
        "POST",
        "/api/auth/login",
        None,
        None,
        Some(json!({ "email": "admin@dreambees.local", "password": "admin12345" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_tok = admin_auth["token"].as_str().unwrap();

    let order_id = order1["id"].as_str().unwrap();
    let (st, fulfilled) = json_req(
        &app,
        "POST",
        &format!("/api/admin/orders/{order_id}/fulfill"),
        Some(admin_tok),
        None,
        Some(json!({ "tracking_number": "1Z999AA101", "carrier": "UPS" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(fulfilled["status"], "shipped");
    assert_eq!(fulfilled["tracking_number"], "1Z999AA101");

    // Invalid order transition (shipped -> pending) is rejected
    let (st, _) = json_req(
        &app,
        "POST",
        &format!("/api/admin/orders/{order_id}/status"),
        Some(admin_tok),
        None,
        Some(json!({ "status": "pending" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // XSS image_url is rejected
    let (st, _) = json_req(
        &app,
        "POST",
        "/api/admin/products",
        Some(admin_tok),
        None,
        Some(json!({
            "sku": "XSS-01",
            "title": "Bad Product",
            "description": "Test",
            "category": "Test",
            "price_cents": 1000,
            "stock_quantity": 5,
            "image_url": "javascript:alert(1)"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn security_headers_and_login_lockout_enforced() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = build_store_service(Some(tmp.path())).expect("build store");
    let app = build_router(store);

    // Security headers on /api/cart
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/cart")
                .header("x-cart-token", "sec-check-cart")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(resp.headers().get("x-frame-options").unwrap(), "DENY");
    assert!(resp.headers().get("content-security-policy").is_some());
    assert!(resp
        .headers()
        .get(header::CACHE_CONTROL)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("no-store"));

    // 5 failed login attempts trigger lockout
    for _ in 0..5 {
        let (st, _) = json_req(
            &app,
            "POST",
            "/api/auth/login",
            None,
            None,
            Some(json!({ "email": "admin@dreambees.local", "password": "wrongpassword" })),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }
    let (st, _) = json_req(
        &app,
        "POST",
        "/api/auth/login",
        None,
        None,
        Some(json!({ "email": "admin@dreambees.local", "password": "admin12345" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[test]
fn snapshot_backup_recovers_from_corrupt_primary_snapshot() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let d1_dir = tmp.path().join("d1");
    {
        let ledger = D1Ledger::open(&d1_dir).expect("open");
        ledger
            .commit(|state, seq| {
                let mut cfg = state.store_config.clone();
                cfg.store_name = "Snapshot V1".to_string();
                Ok((
                    dreambees_omega::ledger::LedgerWalEntry::UpdateStoreConfig { seq, config: cfg },
                    (),
                ))
            })
            .expect("commit");
        ledger.force_compact().expect("compact 1");
        ledger
            .commit(|state, seq| {
                let mut cfg = state.store_config.clone();
                cfg.store_name = "Snapshot V2".to_string();
                Ok((
                    dreambees_omega::ledger::LedgerWalEntry::UpdateStoreConfig { seq, config: cfg },
                    (),
                ))
            })
            .expect("commit 2");
        ledger.force_compact().expect("compact 2");
    }

    // Corrupt primary snapshot; backup (.bak) should recover V1
    std::fs::write(d1_dir.join("ledger.snapshot.json"), b"{corrupt").expect("corrupt primary");
    let recovered = D1Ledger::open(&d1_dir).expect("recover from bak");
    assert_eq!(
        recovered.read_state(|s| s.store_config.store_name.clone()),
        "Snapshot V1"
    );
}

#[tokio::test]
async fn cancel_order_restores_stock_and_password_change_revokes_sessions() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = build_store_service(Some(tmp.path())).expect("build store");
    let app = build_router(store);

    // Register customer & add item + checkout
    let (st, reg) = json_req(
        &app,
        "POST",
        "/api/auth/register",
        None,
        None,
        Some(json!({ "email": "pw@example.com", "name": "PW User", "password": "oldpassword1" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let old_tok = reg["token"].as_str().unwrap().to_string();

    let (_, cat) = json_req(&app, "GET", "/api/catalog", None, None, None).await;
    let prod_id = cat["products"][0]["id"].as_str().unwrap().to_string();
    let initial_stock = cat["products"][0]["stock_quantity"].as_u64().unwrap();

    let (st, _) = json_req(
        &app,
        "POST",
        "/api/cart/items",
        Some(&old_tok),
        None,
        Some(json!({ "product_id": prod_id, "quantity": 3 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, ord) = json_req(
        &app,
        "POST",
        "/api/cart/checkout",
        Some(&old_tok),
        None,
        Some(json!({
            "customer_email": "pw@example.com",
            "customer_name": "PW User",
            "shipping_address": {
                "full_name": "PW User",
                "line1": "10 Main St",
                "city": "Austin",
                "state": "TX",
                "postal_code": "78701",
                "country": "US"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let order_id = ord["id"].as_str().unwrap().to_string();

    // Change password -> old token must be revoked, new token works
    let (st, chg) = json_req(
        &app,
        "POST",
        "/api/auth/password",
        Some(&old_tok),
        None,
        Some(json!({ "current_password": "oldpassword1", "new_password": "newpassword2" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let new_tok = chg["token"].as_str().unwrap().to_string();

    let (st, _) = json_req(&app, "GET", "/api/auth/me", Some(&old_tok), None, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = json_req(&app, "GET", "/api/auth/me", Some(&new_tok), None, None).await;
    assert_eq!(st, StatusCode::OK);

    // Admin cancels order -> stock is restored
    let (_, adm) = json_req(
        &app,
        "POST",
        "/api/auth/login",
        None,
        None,
        Some(json!({ "email": "admin@dreambees.local", "password": "admin12345" })),
    )
    .await;
    let adm_tok = adm["token"].as_str().unwrap();

    let (st, cancelled) = json_req(
        &app,
        "POST",
        &format!("/api/admin/orders/{order_id}/status"),
        Some(adm_tok),
        None,
        Some(json!({ "status": "cancelled" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cancelled["status"], "cancelled");

    let (_, prod_after) = json_req(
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
        initial_stock
    );
}

#[tokio::test]
async fn cart_syncs_price_updates_and_duplicate_product_titles_get_unique_slugs() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = build_store_service(Some(tmp.path())).expect("build store");
    let app = build_router(store);

    let (_, adm) = json_req(
        &app,
        "POST",
        "/api/auth/login",
        None,
        None,
        Some(json!({ "email": "admin@dreambees.local", "password": "admin12345" })),
    )
    .await;
    let adm_tok = adm["token"].as_str().unwrap();

    // Two products with identical titles get distinct slugs
    let (st, p1) = json_req(
        &app,
        "POST",
        "/api/admin/products",
        Some(adm_tok),
        None,
        Some(json!({
            "sku": "DUP-1",
            "title": "Artisan Cup",
            "description": "First",
            "category": "Ceramics",
            "price_cents": 2000,
            "stock_quantity": 10
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (st, p2) = json_req(
        &app,
        "POST",
        "/api/admin/products",
        Some(adm_tok),
        None,
        Some(json!({
            "sku": "DUP-2",
            "title": "Artisan Cup",
            "description": "Second",
            "category": "Ceramics",
            "price_cents": 2500,
            "stock_quantity": 10
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_ne!(p1["slug"], p2["slug"]);

    // Add p1 to guest cart, then admin updates p1 price -> GET /api/cart reflects new price
    let p1_id = p1["id"].as_str().unwrap();
    let guest = "price-sync-guest";
    let (st, cart1) = json_req(
        &app,
        "POST",
        "/api/cart/items",
        None,
        Some(guest),
        Some(json!({ "product_id": p1_id, "quantity": 2 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cart1["subtotal_cents"].as_u64().unwrap(), 4000);

    let (st, _) = json_req(
        &app,
        "PUT",
        &format!("/api/admin/products/{p1_id}"),
        Some(adm_tok),
        None,
        Some(json!({ "price_cents": 3000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, cart2) = json_req(&app, "GET", "/api/cart", None, Some(guest), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cart2["subtotal_cents"].as_u64().unwrap(), 6000);
}

#[test]
fn hcasobj_compression_kernel_compresses_and_falls_back_to_raw() {
    use dreambees_omega::infrastructure::cas_codec::{decode_cas_object, encode_cas_object};

    // Compressible payload: repetitive text/bytes should compress with zlib
    let repetitive = vec![b'A'; 4096];
    let (frame, hdr) = encode_cas_object(&repetitive).expect("encode repetitive");
    assert!(hdr.is_compressed());
    assert!(frame.len() < repetitive.len());
    let (decoded, parsed_hdr) =
        decode_cas_object(&frame, Some(&hdr.sha256_hex())).expect("decode repetitive");
    assert_eq!(decoded, repetitive);
    assert!(parsed_hdr.is_compressed());

    // Non-HCASOBJ legacy raw payloads are strictly rejected
    assert!(decode_cas_object(b"legacy-raw-payload", None).is_err());

    // Incompressible payload: pseudo-random bytes should fall back to raw (zero bloat)
    let mut rng_bytes = Vec::with_capacity(256);
    let mut x: u32 = 0x1234_5678;
    for _ in 0..256 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        rng_bytes.push((x & 0xff) as u8);
    }
    let (raw_frame, raw_hdr) = encode_cas_object(&rng_bytes).expect("encode random");
    assert!(!raw_hdr.is_compressed());
    assert_eq!(raw_frame.len(), 60 + rng_bytes.len());
    let (decoded_raw, _) = decode_cas_object(&raw_frame, None).expect("decode random");
    assert_eq!(decoded_raw, rng_bytes);

    // Tampered payload must fail SHA-256 verification
    let mut tampered = raw_frame.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xff;
    assert!(decode_cas_object(&tampered, None).is_err());
}

#[tokio::test]
async fn media_store_syncs_compressed_cas_with_r2_and_deduplicates_across_restarts() {
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let tmp = tempfile::tempdir().expect("tempdir");
    // Minimal valid PNG header + repetitive IEND-like padding so it's both valid PNG & compressible
    let mut png_bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    png_bytes.extend_from_slice(&[0u8; 512]);

    let (asset1_id, asset2_id, sha256) = {
        let store = build_store_service(Some(tmp.path())).expect("build store");
        let app = build_router(store);
        let (_, adm) = json_req(
            &app,
            "POST",
            "/api/auth/login",
            None,
            None,
            Some(json!({ "email": "admin@dreambees.local", "password": "admin12345" })),
        )
        .await;
        let adm_tok = adm["token"].as_str().unwrap();

        // 1. Reject non-image / XSS payload
        let bad_req = Request::builder()
            .method("POST")
            .uri("/api/admin/media")
            .header("authorization", format!("Bearer {adm_tok}"))
            .header("x-filename", "evil.html")
            .body(Body::from("<script>alert(1)</script>"))
            .unwrap();
        let bad_resp = app.clone().oneshot(bad_req).await.unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // 2. Upload valid PNG -> compressed & stored in R2
        let req1 = Request::builder()
            .method("POST")
            .uri("/api/admin/media")
            .header("authorization", format!("Bearer {adm_tok}"))
            .header("x-filename", "../hero-banner.png")
            .body(Body::from(png_bytes.clone()))
            .unwrap();
        let resp1 = app.clone().oneshot(req1).await.unwrap();
        assert_eq!(resp1.status(), StatusCode::CREATED);
        let body1 = resp1.into_body().collect().await.unwrap().to_bytes();
        let asset1: serde_json::Value = serde_json::from_slice(&body1).unwrap();
        assert_eq!(asset1["filename"], "hero-banner.png");
        assert_eq!(asset1["mime_type"], "image/png");
        assert_eq!(asset1["compressed"], true);
        assert_eq!(asset1["deduplicated"], false);

        // 3. Upload identical PNG -> deduplicated in R2 CAS
        let req2 = Request::builder()
            .method("POST")
            .uri("/api/admin/media")
            .header("authorization", format!("Bearer {adm_tok}"))
            .header("x-filename", "copy.png")
            .body(Body::from(png_bytes.clone()))
            .unwrap();
        let resp2 = app.clone().oneshot(req2).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::CREATED);
        let body2 = resp2.into_body().collect().await.unwrap().to_bytes();
        let asset2: serde_json::Value = serde_json::from_slice(&body2).unwrap();
        assert_eq!(asset2["deduplicated"], true);
        assert_eq!(asset1["sha256"], asset2["sha256"]);

        (
            asset1["id"].as_str().unwrap().to_string(),
            asset2["id"].as_str().unwrap().to_string(),
            asset1["sha256"].as_str().unwrap().to_string(),
        )
    };

    // 4. Reopen from disk R2 -> assets survive restart and serve decoded bytes
    let reopened = build_store_service(Some(tmp.path())).expect("reopen store");
    let app2 = build_router(reopened);
    let (_, adm2) = json_req(
        &app2,
        "POST",
        "/api/auth/login",
        None,
        None,
        Some(json!({ "email": "admin@dreambees.local", "password": "admin12345" })),
    )
    .await;
    let adm_tok2 = adm2["token"].as_str().unwrap().to_string();

    let get_req = Request::builder()
        .method("GET")
        .uri(format!("/api/media/{asset1_id}"))
        .body(Body::empty())
        .unwrap();
    let get_resp = app2.clone().oneshot(get_req).await.unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    assert_eq!(get_resp.headers().get("content-type").unwrap(), "image/png");
    let served = get_resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(served.as_ref(), png_bytes.as_slice());

    // 5. Deleting asset1 keeps CAS blob (asset2 still references it); deleting asset2 removes blob
    let (st, _) = json_req(
        &app2,
        "DELETE",
        &format!("/api/admin/media/{asset1_id}"),
        Some(&adm_tok2),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let blob_path = tmp
        .path()
        .join("r2")
        .join("media")
        .join("blobs")
        .join(format!("{sha256}.hcas"));
    assert!(blob_path.exists());

    let (st, _) = json_req(
        &app2,
        "DELETE",
        &format!("/api/admin/media/{asset2_id}"),
        Some(&adm_tok2),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!blob_path.exists());
}
