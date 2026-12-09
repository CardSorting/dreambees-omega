<!-- [LAYER: UI] -->
# Technical Whitepaper: Dreambees Omega Zenith Workload Isolation, Epoch-Coherent Caching & Streaming Architecture

**Version**: 1.0  
**Target Codebase**: `dreambees-omega` (`v0.1.0`)  
**Architectural Standard**: 5-Zone Joyzoning (`DOMAIN`, `CORE`, `INFRASTRUCTURE`, `UI`, `PLUMBING`)

---

## 1. Problem Statement & Structural Ceilings Identified

A line-by-line audit of Dreambees Omega prior to this milestone revealed six concrete structural ceilings that constrained concurrency, tail latency, and operational visibility:

1. **Tokio Async Worker Starvation**: Synchronous `D1Ledger::commit` (waiting on WAL `fsync`), Argon2id password hashing/verification, `HCASOBJ` v1 deflate/inflate, and `force_compact()` executed directly inside `async fn` Axum handlers.
2. **Unisolated Shared Execution Path**: Media uploads, catalog searches, admin compaction, and checkout shared the same unbounded entry path, enabling noisy-neighbor starvation of revenue-critical cart and checkout routes.
3. **Zero Hot-Read Caching & Missing HTTP Conditional/Range Semantics**: Every `GET /api/media/:id` re-inflated and re-hashed `HCASOBJ` blobs; `If-None-Match` (`304 Not Modified`), `HEAD`, and `Range` (`206 Partial Content`) were unimplemented; `/api/catalog`, `/api/store`, and `/api/pages/:slug` re-scanned and re-sorted full state maps on every call.
4. **O(N) Fsync Overhead & Per-Commit WAL Descriptor Churn**: `D1Ledger::write_wal_record` called `OpenOptions::open` + `sync_data()` on every individual record, turning a 25-product import into 25 sequential opens and 25 fsyncs (`103.9 ms`).
5. **Concurrent Checkout Idempotency Race Window**: Two concurrent `POST /api/cart/checkout` requests sharing an `idempotency_key` could both pass the fast-path `read_state` check, causing the second request to receive `409 Conflict` instead of returning the committed `Order` idempotently.
6. **Monolithic UI Router & Blind Long-Running Operations**: `src/api.rs` had grown to 891 lines (exceeding the 800-line Tier 1 module cap), and heavy operations (bulk product imports, media ingestion, WAL compaction, saturation diagnostics) lacked streaming progress telemetry.

---

## 2. Five-Zone Joyzoning Architecture

![Dreambees Omega Zenith Architecture](visuals/omega_workload_isolation_architecture.jpg)

Every new and refactored module strictly respects Joyzoning dependency direction (`UI -> CORE -> DOMAIN <- INFRASTRUCTURE`; `PLUMBING` leaf with zero upward imports):

| Zone | Module Path | Responsibility |
|---|---|---|
| `DOMAIN` | [`src/domain/workload/mod.rs`](../../src/domain/workload/mod.rs) | Pure 0%-I/O `WorkloadLane`, `LaneBulkheadPolicy`, `BulkheadRejection`, `LaneSaturationSnapshot`, `CacheTelemetrySnapshot`, `WorkloadSaturationReport`, `StreamStageFrame`. |
| `DOMAIN` | [`src/domain/store.rs`](../../src/domain/store.rs) | Added `BulkCreateProductsRequest`, `BulkProductFailure`, `BulkCreateProductsResponse`. |
| `CORE` | [`src/core/workload_isolation/bulkhead.rs`](../../src/core/workload_isolation/bulkhead.rs) | `LaneBulkhead` with global semaphore, per-owner fair-share tracking, bounded queue wait, panic-safe RAII `LanePermit`, and atomic saturation counters. |
| `CORE` | [`src/core/workload_isolation/single_flight.rs`](../../src/core/workload_isolation/single_flight.rs) | Panic-safe `AsyncSingleFlight<V, E>` coalescing N concurrent duplicate cold reads via 1-slot `tokio::sync::broadcast`. |
| `CORE` | [`src/core/workload_isolation/bounded_cache.rs`](../../src/core/workload_isolation/bounded_cache.rs) | `BoundedLruCache<V>` enforcing hard entry-count and byte budgets with O(1) epoch validation and lazy stale-epoch eviction. |
| `CORE` | [`src/core/workload_isolation/sse_stream.rs`](../../src/core/workload_isolation/sse_stream.rs) | `SseFrame`, `StreamStageEmitter`, and zero-dependency `ChannelStream<T>` implementing `futures_core::Stream`. |
| `CORE` | [`src/core/workload_isolation/mod.rs`](../../src/core/workload_isolation/mod.rs) | `WorkloadIsolationEngine` unifying all 6 lanes, 3 L1 caches, 3 single-flight coalescers, and live saturation reporting. |
| `CORE` | [`src/core/store_service.rs`](../../src/core/store_service.rs) | Single-fsync `bulk_create_products`, race-safe concurrent idempotent `checkout_cart`, epoch accessors, and `get_media_metadata`. |
| `INFRASTRUCTURE` | [`src/ledger.rs`](../../src/ledger.rs) | Persistent WAL `File` handle in `WalWorker`, `commit_batch` (`O(1)` fsync), and monotonic `catalog_epoch` / `store_epoch`. |
| `INFRASTRUCTURE` | [`src/storage.rs`](../../src/storage.rs) | Fixed cold disk read `cache_bytes` accounting, added monotonic `write_epoch` & `prefix_epochs`, and `get_bytes_batch`. |
| `INFRASTRUCTURE` | [`src/infrastructure/media_store.rs`](../../src/infrastructure/media_store.rs) | Added monotonic `epoch` and O(1) `get_metadata` for zero-decode `HEAD`/`304`. |
| `INFRASTRUCTURE` | [`src/infrastructure/press_bridge.rs`](../../src/infrastructure/press_bridge.rs) | Added monotonic `epoch` bumped on page upsert/delete. |
| `UI` | [`src/ui/workload_guard.rs`](../../src/ui/workload_guard.rs) | `AppState`, `acquire_lane`, `run_blocking`, `if_none_match_matches`, `503`/`429` `Retry-After` responses, diagnostic headers. |
| `UI` | [`src/ui/sse.rs`](../../src/ui/sse.rs) | Anti-buffered Axum `Sse` adapter (`X-Accel-Buffering: no`, `Cache-Control: no-cache, no-transform`, 5s keepalives). |
| `UI` | [`src/ui/media_api.rs`](../../src/ui/media_api.rs) | `GET`/`HEAD` `/api/media/:id` (`304`, `206`/`416` byte ranges, L1 + single-flight) and SSE media upload. |
| `UI` | [`src/ui/admin_api.rs`](../../src/ui/admin_api.rs) | Admin CRUD, single-fsync bulk product import (JSON + SSE), streaming WAL compaction, and live saturation telemetry. |
| `UI` | [`src/ui/store_api.rs`](../../src/ui/store_api.rs) | Cached storefront/catalog/page reads + offloaded priority `Checkout` lane cart, checkout, order, and auth endpoints. |
| `UI` | [`src/api.rs`](../../src/api.rs) | 235-line composition root wiring security headers, expanded CORS exposed headers, and modular route handlers. |

---

## 3. Six-Lane Bulkhead Admission Policy Matrix

Each lane is configured via `LaneBulkheadPolicy::default_for(lane)` in [`src/domain/workload/mod.rs`](../../src/domain/workload/mod.rs):

| Lane | Global Cap (`max_in_flight`) | Per-Owner Cap | Queue Wait (`ms`) | `Retry-After` (`s`) | Assigned Traffic |
|---|---:|---:|---:|---:|---|
| `checkout` | 64 | 8 | 1,500 | 1 | Cart CRUD, Checkout, Order Tracking, Orders, Auth (`login`/`register`/`password`) |
| `catalog_read` | 128 | 24 | 500 | 1 | `/api/store`, `/api/catalog`, `/api/products/:id`, `/api/pages/:slug`, Promo Validation |
| `media` | 24 | 6 | 750 | 2 | `GET`/`HEAD /api/media/:id`, Admin Media Upload/List/Delete |
| `listings` | 16 | 4 | 1,000 | 2 | Admin Product CRUD, Bulk Product Import, Inventory Adjust, Promos, Pages, Store Config |
| `admin_ops` | 4 | 2 | 500 | 3 | Manual WAL Snapshot Compaction (`POST /api/admin/compact`) |
| `control_plane` | 32 | 8 | 250 | 1 | `/api/auth/me`, `/api/admin/stats`, `/api/admin/workload/saturation` |

### Owner Fair-Share Key Derivation & Cancellation Safety
Owner keys are extracted deterministically (`usr:<id>` -> `cart:<token>` -> `ip:<xff>` -> `anon:local`). When a task waits in `LaneBulkhead::acquire`, an RAII `OwnerReservationGuard` ensures that if the client disconnects or the future is cancelled mid-wait, the per-owner reservation is released cleanly with zero permit leakage.

---

## 4. Epoch-Coherent Bounded L1 Caches & Media Delivery Pipeline

![Epoch-Coherent L1 Cache & HCASOBJ Media Pipeline](visuals/omega_epoch_cache_and_hcasobj_flow.jpg)

Three dedicated `BoundedLruCache` + `AsyncSingleFlight` pairs live in `WorkloadIsolationEngine`:

| Cache | Max Entries | Max Bytes | Coherence Epoch Source |
|---|---:|---:|---|
| `media_decoded_l1` | 256 | 32 MiB | `MediaStore::epoch()` |
| `catalog_query_l1` | 256 | 8 MiB | `D1Ledger::catalog_epoch()` / `store_epoch()` |
| `press_page_l1` | 128 | 4 MiB | `PressBridge::epoch()` |

### Invariants
1. **Zero-Decode Conditional Revalidation**: `GET`/`HEAD /api/media/:id` first consults `MediaStore::get_metadata(&id)` in O(1). If `If-None-Match` matches the asset's `"<sha256>"` ETag, it returns `304 Not Modified` immediately without reading R2 or inflating `HCASOBJ`.
2. **Tamper-Evident Read-After-Write Consistency**: Every write to `D1Ledger` (products, store config, checkout stock deduction, order cancellation stock restoration), `MediaStore` (upload/delete), or `PressBridge` (upsert/delete) atomically increments its epoch via `Ordering::AcqRel`. Any stale entry encountered on read is lazily evicted in O(1).
3. **Stampede Protection**: On a cold cache miss, `AsyncSingleFlight` keys in-flight work by `"{cache_key}@{epoch}"`, coalescing N simultaneous misses into 1 leader computation while N−1 followers await the broadcast result.
4. **HTTP Byte-Range Compliance**: `/api/media/:id` advertises `Accept-Ranges: bytes`, serves valid single byte ranges (`bytes=start-end`, `bytes=start-`, `bytes=-suffix`) as `206 Partial Content` with `Content-Range`, and rejects out-of-bounds or malformed ranges with `416 Range Not Satisfiable`.

---

## 5. Single-Fsync WAL Batching & Race-Safe Idempotent Checkout

### Persistent WAL Handle & `D1Ledger::commit_batch`
`WalWorker` maintains an open `Option<fs::File>` across `Append` and `AppendBatch` messages, releasing it before `Compact` truncates `ledger.wal.jsonl`. For `AppendBatch`, all `N` JSONL records are serialized into one contiguous buffer and flushed with a single `file.write_all(&buf)` followed by a single `file.sync_data()`.

### Race-Safe Idempotent Checkout
`StoreService::checkout_cart` now validates `idempotency_key` (accepting either the JSON body field or the HTTP `Idempotency-Key` header) inside `D1Ledger::commit_batch`. If two concurrent requests with identical keys both pass the fast-path `read_state` check, the second request acquires `tx_lock`, observes the already-committed order in `state.committed_tx_outcomes`, and returns `Ok((vec![], existing.clone()))`—performing zero WAL writes, zero duplicate stock deductions, and returning `201 Created` with the identical `Order`.

---

## 6. Anti-Buffered SSE Streaming & Frontend Integration

All streaming endpoints honor either `?stream=1` / `?stream=true` or `Accept: text/event-stream` and emit:
- `Content-Type: text/event-stream`
- `Cache-Control: no-cache, no-transform`
- `X-Accel-Buffering: no`
- `X-Dreambees-Workload-Lane: <lane>`
- 5-second `: keep-alive` comments via Axum `KeepAlive`

On the client side, [`frontend/src/api/stream.ts`](../../frontend/src/api/stream.ts) implements an incremental chunk-safe SSE parser (`parseSseBuffer`) with automatic JSON fallback and `Retry-After` error enrichment, powering the Store Admin bulk import & compaction flows.

---

## 7. Measured Reproducible Benchmarks vs. Modeled Headroom

![Verified Performance Benchmarks](visuals/omega_wal_batch_and_cache_benchmarks.jpg)

### Measured Results (`cargo test --test zenith_benchmark -- --nocapture`)
- **25-Product Sequential Disk WAL (`create_product` × 25)**: `103,906 µs` (`103.9 ms`)
- **25-Product Single-Fsync Batch Disk WAL (`bulk_create_products`)**: `5,792 µs` (`5.8 ms`) — **`17.94×` speedup**
- **256 KiB PNG Cold HCASOBJ Decode**: `3,440 µs` (`3.44 ms`)
- **256 KiB PNG Epoch-Coherent L1 Hit**: `80 µs` (`0.08 ms`) — **`43.0×` speedup**
- **256 KiB PNG Zero-Decode `304 Not Modified`**: `83 µs` (`0.083 ms`) — **`41.4×` speedup**
- **32-Way Concurrent `GET /api/catalog` Burst**: `2,600 µs` (`2.6 ms` total wall-clock, `32/32` HTTP 200)

### Modeled Production Headroom (Analytical Envelope, Not Measured Load Test)
- With `catalog_read` capped at 128 in-flight and warm L1 hits completing in `< 0.1 ms` in-process, a single multi-core host is analytically bounded by TCP/TLS socket handling rather than ledger lock contention.
- With `checkout` reserved at 64 in-flight and `media`/`listings`/`admin_ops` isolated to 24/16/4 respectively, worst-case media or admin saturation cannot consume Checkout permits or park Tokio worker threads.

---

## 8. Verification Suite Summary

| Suite | Count | Scope |
|---|---:|---|
| Rust Unit Tests (`src/lib.rs`) | 5 | Bulkhead isolation & fair-share, 10-way single-flight coalescing, bounded LRU byte/epoch eviction, sliding-window rate limiter spray & cost budgets. |
| Kernel & E2E Integration (`tests/store_and_kernel.rs`) | 8 | Torn WAL recovery, `.bak` snapshot recovery, `HCASOBJ` v1 compression & tamper detection, R2 media CAS dedup across restarts, security headers, lockout, full store/checkout/admin lifecycle. |
| Workload Isolation & Streaming (`tests/workload_isolation_and_streaming.rs`) | 5 | Checkout continuity under media 503 shedding, SSE media upload + HEAD + 304 + HTTP 206/416 ranges, epoch cache invalidation on mutation, SSE single-fsync bulk import & compaction, 8-way concurrent idempotent checkout race. |
| Reproducible Benchmarks (`tests/zenith_benchmark.rs`) | 1 | WAL batch vs sequential fsync, 256 KiB media cold/hit/304, 32-way catalog burst. |
| Frontend Unit Tests (`frontend/tests/store.test.ts`) | 2 | Currency formatting + incremental SSE chunk parsing. |
