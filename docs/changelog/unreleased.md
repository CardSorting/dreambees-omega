<!-- [LAYER: UI] -->
# Unreleased

## Highlights

### Single-Tenant Storefront, WAL/CAS Database Kernel & HEAV3NS-PRESS Integration
- Implemented `D1Ledger` bounded-queue WAL + snapshot compaction kernel ([`src/ledger.rs`](../../src/ledger.rs)) and `R2ObjectStore` CAS persistence ([`src/storage.rs`](../../src/storage.rs)).
- Integrated `HEAV3NS-PRESS` via [`src/infrastructure/press_bridge.rs`](../../src/infrastructure/press_bridge.rs) for Markdown-to-HTML CMS pages and SHA-256 CAS blobs.
- Built single-tenant `StoreService` ([`src/core/store_service.rs`](../../src/core/store_service.rs)), Axum API ([`src/api.rs`](../../src/api.rs)), and React 19 + Tailwind v4 SPA ([`frontend/src/App.tsx`](../../frontend/src/App.tsx)).

### Security, Atomicity & Durability Hardening
- Added `ledger.snapshot.json.bak` fallback recovery, non-blocking background compaction, and bounded `committed_tx_outcomes` / `carts` / expired session pruning.
- Added atomic `MergeCarts` and `CancelOrderRestoreStock` WAL entries, plus strict order state machine transitions.
- Added Argon2id password bounds, `POST /api/auth/password` with full session revocation, 5-attempt login lockout, sliding-window rate limiting, `2 MiB` body limit, and `CSP` / `X-Frame-Options` / `nosniff` / `no-store` headers.

### Zenith Workload Isolation, Single-Fsync WAL Batching & Streaming Telemetry
- Added pure `DOMAIN` workload contracts ([`src/domain/workload/mod.rs`](../../src/domain/workload/mod.rs)) and modular `CORE` `WorkloadIsolationEngine` ([`src/core/workload_isolation/`](../../src/core/workload_isolation/mod.rs)) with 6 bulkhead lanes, per-owner fair-share caps, panic-safe RAII permits, `AsyncSingleFlight` coalescing, epoch-coherent `BoundedLruCache`, and `StreamStageEmitter`.
- Upgraded `D1Ledger` ([`src/ledger.rs`](../../src/ledger.rs)) with a persistent WAL file descriptor, atomic single-fsync `commit_batch` (`17.9×` faster 25-product disk imports), and monotonic `catalog_epoch` / `store_epoch`; added monotonic epochs to `R2ObjectStore`, `MediaStore`, and `PressBridge`.
- Refactored `src/api.rs` into modular `src/ui/` adapters (`workload_guard.rs`, `sse.rs`, `media_api.rs`, `admin_api.rs`, `store_api.rs`) with `spawn_blocking` offload, zero-decode `HEAD` / `If-None-Match` (`304`), HTTP byte ranges (`206` / `416`), `Retry-After` on `429`/`503`, `Idempotency-Key` header fallback + race-safe concurrent checkout, and anti-buffered SSE streaming on bulk imports, media uploads, compaction, and live saturation telemetry.
- Added frontend SSE parser ([`frontend/src/api/stream.ts`](../../frontend/src/api/stream.ts)), SSE-streamed single-fsync bulk product import and WAL compaction controls, milestone documentation dossier ([`docs/zenith-workload-isolation-and-streaming/`](../zenith-workload-isolation-and-streaming/README.md)), and workspace visual-generation skill ([`.agents/skills/omega-architecture-visuals/`](../../.agents/skills/omega-architecture-visuals/SKILL.md)).

### Storefront & Admin UX Enhancements
- Added mobile navigation drawer, free-shipping progress bar, low-stock & in-cart badges, catalog sorting, order tracking timeline, and full Admin CRUD for products, orders, promotions, and `HEAV3NS-PRESS` pages.
