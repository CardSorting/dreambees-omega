<!-- [LAYER: UI] -->
# Dreambees Omega Visual Prompt Templates

Use these structured templates with the `image-generator` subagent to maintain consistent visual craft across milestones.

## 1. Six-Lane Workload Isolation & Joyzoning Architecture Blueprint
- **Target filename**: `omega_workload_isolation_architecture`
- **Layout**: Left-to-right architectural dataflow on dark obsidian canvas (`#0A0E17`).
- **Left Column (`UI` Layer)**: HTTP clients hitting `src/api.rs` & modular `src/ui/` (`store_api.rs`, `media_api.rs`, `admin_api.rs`, `workload_guard.rs`, `sse.rs`), emitting `X-Dreambees-Workload-Lane`, `503 Retry-After`, and anti-buffered SSE (`X-Accel-Buffering: no`).
- **Center Column (`CORE` Layer)**: `WorkloadIsolationEngine` with 6 distinct parallel bulkhead lanes:
  - `checkout` (64 max / 8 owner, emerald priority lane)
  - `catalog_read` (128 max / 24 owner, cyan)
  - `media` (24 max / 6 owner, violet)
  - `listings` (16 max / 4 owner, amber)
  - `admin_ops` (4 max / 2 owner, coral)
  - `control_plane` (32 max / 8 owner, slate)
  - Below/beside lanes: `AsyncSingleFlight`, `BoundedLruCache`, and `spawn_blocking` offload bridge.
- **Right Column (`DOMAIN` + `INFRASTRUCTURE` + `PLUMBING`)**: Pure 0%-I/O `src/domain/workload`, `D1Ledger` (persistent WAL + single-fsync batch), `R2ObjectStore` (`HCASOBJ` v1 CAS), `MediaStore`, `PressBridge`, and leaf `src/plumbing/`.

## 2. Reproducible WAL & L1 Cache Benchmark Infographic
- **Target filename**: `omega_wal_batch_and_cache_benchmarks`
- **Layout**: Clean 3-panel executive telemetry infographic on dark slate background.
- **Panel A (WAL Batch Commit)**: 25-Product Disk WAL Commit: Sequential `103.9 ms` (25 fsyncs, muted red bar) vs Batch Single-Fsync `5.8 ms` (1 fsync, bright emerald bar) with callout badge `17.9x FASTER`.
- **Panel B (256 KiB Media Delivery)**: Cold HCASOBJ Inflate `3.44 ms` vs L1 Cache Hit `0.08 ms` (`43x FASTER`) vs Zero-Decode 304 Revalidation `0.083 ms` (`41x FASTER`).
- **Panel C (Concurrency & Protection)**: 32-Way Concurrent Catalog Burst `2.6 ms` (32/32 HTTP 200), 8-Way Idempotent Checkout Race (1 Order, 1x Stock Deduction), Checkout 201 Continuity Under Media 503 Shedding.

## 3. Epoch-Coherent L1 Cache & HCASOBJ Media Pipeline
- **Target filename**: `omega_epoch_cache_and_hcasobj_flow`
- **Layout**: Crisp technical flow diagram illustrating tamper-evident read-after-write coherence.
- **Top Path (Read Path)**: `GET/HEAD /api/media/:id` -> O(1) Metadata `If-None-Match` -> `304 Not Modified` (Zero Decode) -> Epoch-Checked `BoundedLruCache` (`entry.epoch == store.epoch`) -> `AsyncSingleFlight` Coalescer -> `spawn_blocking` `HCASOBJ` v1 Inflate + SHA-256 -> HTTP `206 Partial Content` (`Range: bytes=`).
- **Bottom Path (Mutation & Invalidation Path)**: `D1Ledger::commit_batch` / `MediaStore::upload` / `PressBridge::upsert_page` -> Atomic Monotonic Epoch Bump (`catalog_epoch++`, `media_epoch++`, `pages_epoch++`) -> Instant Stale-Epoch Eviction on Next Read (Zero Lock Sweep, Zero Stale Reads).

## 4. Admin Kernel & Live Workload Telemetry UI Showcase
- **Target filename**: `omega_admin_telemetry_ui`
- **Layout**: Polished product UI showcase of the Dreambees Omega Store Admin Kernel Console.
- **Content**: Header `Store Admin — Zenith Workload Isolation & D1Ledger WAL Kernel`, live emerald pulse badge `Live SSE Streaming Active`, 6 bulkhead lane utilization cards with progress bars and `admit / peak / shed` monospace counters, 3 Epoch-Coherent L1 Cache cards (`media_decoded_l1`, `catalog_query_l1`, `press_page_l1`) showing hit rate and `ep:N` badges, plus the `Bulk Import (Single-Fsync SSE)` stage progress bar `[100%] epoch_invalidated`.
