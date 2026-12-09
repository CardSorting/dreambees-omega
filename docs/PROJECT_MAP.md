<!-- [LAYER: UI] -->
# Project Map

Repository layout and 5-zone ownership for **Dreambees Omega**.

## Top-Level Layout

| Path | Zone | Description |
|---|---|---|
| [`Cargo.toml`](../Cargo.toml) | `INFRASTRUCTURE` | Root Rust package manifest (`dreambees-omega`). |
| [`HEAV3NS-PRESS/`](../HEAV3NS-PRESS/Cargo.toml) | `INFRASTRUCTURE` | Self-contained Markdown publishing, slugification, and CAS crate. |
| [`src/plumbing/`](../src/plumbing/mod.rs) | `PLUMBING` | Stateless Argon2id/SHA-256 crypto, `SharedState`, `StripedLocks`, `SlidingWindowRateLimiter`. |
| [`src/domain/`](../src/domain/mod.rs) | `DOMAIN` | Pure store, product, cart, order, promo, auth, workload lane policy, and error types (`0% I/O`). |
| [`src/ledger.rs`](../src/ledger.rs) | `INFRASTRUCTURE` | `D1Ledger` persistent WAL + single-fsync batch commit + snapshot compaction + monotonic epochs. |
| [`src/storage.rs`](../src/storage.rs) | `INFRASTRUCTURE` | `R2ObjectStore` CAS + atomic on-disk persistence + prefix epoch tracking. |
| [`src/infrastructure/`](../src/infrastructure/mod.rs) | `INFRASTRUCTURE` | `DiskFileLock`, `HCASOBJ` v1 codec, epoch-tracked `MediaStore`, and `PressBridge`. |
| [`src/core/`](../src/core/mod.rs) | `CORE` | `StoreService` + modular `workload_isolation/` (6-lane bulkheads, single-flight, bounded L1 caches, SSE emitter). |
| [`src/api.rs`](../src/api.rs), [`src/ui/`](../src/ui/mod.rs), [`src/main.rs`](../src/main.rs) | `UI` | Modular Axum HTTP router, workload guards, SSE streaming, Range/ETag media delivery, and CLI entrypoint. |
| [`frontend/`](../frontend/package.json) | `UI` | React 19 + TypeScript + Tailwind v4 storefront, SSE stream client, and Admin Telemetry SPA. |
| [`tests/`](../tests/store_and_kernel.rs) | `UI` | WAL crash recovery, workload isolation, SSE streaming, concurrent idempotency, and reproducible benchmarks. |
| [`.agents/skills/`](../.agents/skills/omega-architecture-visuals/SKILL.md) | `UI` | Workspace agent skills (`omega-architecture-visuals`). |
| [`docs/`](README.md) | `UI` | Project documentation portal and Zenith milestone dossier. |
