// [LAYER: UI]
//! Reproducible micro-benchmarks comparing sequential per-record WAL fsync vs single-fsync
//! batch commit, cold HCASOBJ decode vs L1 cache + 304 revalidation, and concurrent catalog reads.

use std::time::Instant;

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;

use dreambees_omega::{
    api::build_router,
    build_store_service,
    domain::{CreateProductRequest, ProductStatus},
};

#[tokio::test]
async fn reproducible_zenith_latency_and_throughput_benchmarks() {
    let tmp_seq = tempfile::tempdir().expect("tempdir seq");
    let store_seq = build_store_service(Some(tmp_seq.path())).expect("store seq");

    let make_req = |prefix: &str, i: usize| CreateProductRequest {
        sku: format!("{prefix}-{i:03}"),
        title: format!("Benchmark Vessel {i}"),
        slug: None,
        description: "Reproducible WAL benchmark item".to_string(),
        category: "Bench".to_string(),
        price_cents: 2500,
        compare_at_price_cents: None,
        stock_quantity: 50,
        image_url: None,
        tags: vec!["bench".to_string()],
        status: Some(ProductStatus::Active),
        featured: false,
    };

    // 1. 25-product sequential creates (25 fsyncs) vs 25-product bulk batch (1 fsync)
    let t_seq = Instant::now();
    for i in 0..25 {
        store_seq
            .create_product(make_req("SEQ", i))
            .expect("seq create");
    }
    let seq_us = t_seq.elapsed().as_micros();

    let tmp_batch = tempfile::tempdir().expect("tempdir batch");
    let store_batch = build_store_service(Some(tmp_batch.path())).expect("store batch");
    let batch_items: Vec<_> = (0..25).map(|i| make_req("BAT", i)).collect();
    let t_batch = Instant::now();
    let batch_res = store_batch
        .bulk_create_products(batch_items)
        .expect("bulk create");
    let batch_us = t_batch.elapsed().as_micros();
    assert_eq!(batch_res.created.len(), 25);
    assert!(batch_res.committed_in_single_fsync);

    // 2. Cold HCASOBJ media decode vs L1 cached hit vs zero-decode 304 revalidation (256 KiB PNG)
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    png.extend(std::iter::repeat_n(0x42u8, 256 * 1024));
    let asset = store_batch
        .upload_media("bench-256k.png", &png)
        .expect("upload bench png");
    let app = build_router(store_batch);

    let t_cold = Instant::now();
    let r_cold = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/media/{}", asset.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_cold.status(), StatusCode::OK);
    let etag = r_cold
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let _ = r_cold.into_body().collect().await.unwrap();
    let media_cold_us = t_cold.elapsed().as_micros();

    let t_hit = Instant::now();
    let r_hit = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/media/{}", asset.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_hit.status(), StatusCode::OK);
    assert_eq!(r_hit.headers().get("x-dreambees-cache").unwrap(), "HIT");
    let _ = r_hit.into_body().collect().await.unwrap();
    let media_hit_us = t_hit.elapsed().as_micros();

    let t_304 = Instant::now();
    let r_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/media/{}", asset.id))
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_304.status(), StatusCode::NOT_MODIFIED);
    let media_304_us = t_304.elapsed().as_micros();

    // 3. 32-way concurrent catalog read burst
    let t_burst = Instant::now();
    let mut handles = Vec::new();
    for _ in 0..32 {
        let router = app.clone();
        handles.push(tokio::spawn(async move {
            let resp = router
                .oneshot(
                    Request::builder()
                        .method("GET")
                        .uri("/api/catalog")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            resp.status()
        }));
    }
    for h in handles {
        assert_eq!(h.await.unwrap(), StatusCode::OK);
    }
    let burst_us = t_burst.elapsed().as_micros();

    println!(
        "{}",
        json!({
            "bench_wal_25_seq_us": seq_us,
            "bench_wal_25_batch_single_fsync_us": batch_us,
            "wal_speedup_x": (seq_us as f64) / (batch_us.max(1) as f64),
            "media_256k_cold_decode_us": media_cold_us,
            "media_256k_l1_hit_us": media_hit_us,
            "media_256k_304_revalidated_us": media_304_us,
            "catalog_32way_concurrent_burst_us": burst_us
        })
    );
}
