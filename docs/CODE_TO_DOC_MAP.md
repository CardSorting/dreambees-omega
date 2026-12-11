<!-- [LAYER: UI] -->
# Code-to-Doc Map

Maps source modules to their owning documentation.

| Source Path | Subsystem | Owning Documentation |
|---|---|---|
| [`src/ledger.rs`](../src/ledger.rs) | `D1Ledger` WAL & Snapshot Kernel | [`README.md`](../README.md), [`SECURITY_BEST_PRACTICES.md`](SECURITY_BEST_PRACTICES.md) |
| [`src/storage.rs`](../src/storage.rs), [`src/infrastructure/r2_coherence.rs`](../src/infrastructure/r2_coherence.rs) | `R2ObjectStore` & Advisory Locks | [`PROJECT_MAP.md`](PROJECT_MAP.md), [`SECURITY_BEST_PRACTICES.md`](SECURITY_BEST_PRACTICES.md) |
| [`src/infrastructure/cas_codec.rs`](../src/infrastructure/cas_codec.rs), [`src/infrastructure/media_store.rs`](../src/infrastructure/media_store.rs) | `HCASOBJ` v1 Compression Kernel & R2 Media Store | [`PROJECT_MAP.md`](PROJECT_MAP.md), [`SECURITY_BEST_PRACTICES.md`](SECURITY_BEST_PRACTICES.md) |
| [`src/infrastructure/press_bridge.rs`](../src/infrastructure/press_bridge.rs), [`HEAV3NS-PRESS/`](../HEAV3NS-PRESS/README.md) | `HEAV3NS-PRESS` CMS Bridge | [`README.md`](../README.md), [`PROJECT_MAP.md`](PROJECT_MAP.md) |
| [`src/domain/store.rs`](../src/domain/store.rs), [`src/domain/errors.rs`](../src/domain/errors.rs), [`src/domain/workload/mod.rs`](../src/domain/workload/mod.rs) | Domain Models, Error Taxonomy & Workload Policies | [`AGENTS.md`](../AGENTS.md), [`PROJECT_MAP.md`](PROJECT_MAP.md), [`WHITEPAPER.md`](zenith-workload-isolation-and-streaming/WHITEPAPER.md) |
| [`src/core/store_service.rs`](../src/core/store_service.rs), [`src/core/workload_isolation/`](../src/core/workload_isolation/mod.rs) | Cart, Checkout, Bulk Import, Bulkheads, Single-Flight & L1 Caches | [`README.md`](../README.md), [`WHITEPAPER.md`](zenith-workload-isolation-and-streaming/WHITEPAPER.md) |
| [`src/api.rs`](../src/api.rs), [`src/ui/`](../src/ui/mod.rs), [`src/main.rs`](../src/main.rs) | Modular Axum HTTP API, Lane Guards, Range/ETag Media & SSE Streaming | [`README.md`](../README.md), [`STAKEHOLDER_HANDOFF.md`](zenith-workload-isolation-and-streaming/STAKEHOLDER_HANDOFF.md) |
| [`frontend/src/`](../frontend/src/App.tsx), [`frontend/src/api/client.ts`](../frontend/src/api/client.ts), [`frontend/src/lib/swr-cache.ts`](../frontend/src/lib/swr-cache.ts), [`frontend/src/lib/cache-bus.ts`](../frontend/src/lib/cache-bus.ts), [`frontend/src/context/StoreContext.tsx`](../frontend/src/context/StoreContext.tsx), [`frontend/src/components/StateViews.tsx`](../frontend/src/components/StateViews.tsx), [`frontend/src/api/stream.ts`](../frontend/src/api/stream.ts) | Storefront, Auth Lifecycle, L1/L2 SWR Cache, Admin & SSE Client SPA | [`README.md`](../README.md), [`STAKEHOLDER_HANDOFF.md`](zenith-workload-isolation-and-streaming/STAKEHOLDER_HANDOFF.md) |
| [`tests/store_and_kernel.rs`](../tests/store_and_kernel.rs), [`tests/workload_isolation_and_streaming.rs`](../tests/workload_isolation_and_streaming.rs), [`tests/zenith_benchmark.rs`](../tests/zenith_benchmark.rs) | Kernel Recovery, Workload Isolation, Streaming & Reproducible Benchmarks | [`WHITEPAPER.md`](zenith-workload-isolation-and-streaming/WHITEPAPER.md), [`SECURITY_BEST_PRACTICES.md`](SECURITY_BEST_PRACTICES.md) |
| [`.agents/skills/omega-architecture-visuals/`](../.agents/skills/omega-architecture-visuals/SKILL.md) | Workspace Image-Generation & Visual Sync Skill | [`skills/README.md`](zenith-workload-isolation-and-streaming/skills/README.md) |
