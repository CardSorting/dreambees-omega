<!-- [LAYER: UI] -->
# Code-to-Doc Map

Maps source modules to their owning documentation.

| Source Path | Subsystem | Owning Documentation |
|---|---|---|
| [`src/ledger.rs`](../src/ledger.rs) | `D1Ledger` WAL & Snapshot Kernel | [`README.md`](../README.md), [`SECURITY_BEST_PRACTICES.md`](SECURITY_BEST_PRACTICES.md) |
| [`src/storage.rs`](../src/storage.rs), [`src/infrastructure/r2_coherence.rs`](../src/infrastructure/r2_coherence.rs) | `R2ObjectStore` & Advisory Locks | [`PROJECT_MAP.md`](PROJECT_MAP.md), [`SECURITY_BEST_PRACTICES.md`](SECURITY_BEST_PRACTICES.md) |
| [`src/infrastructure/cas_codec.rs`](../src/infrastructure/cas_codec.rs), [`src/infrastructure/media_store.rs`](../src/infrastructure/media_store.rs) | `HCASOBJ` v1 Compression Kernel & R2 Media Store | [`PROJECT_MAP.md`](PROJECT_MAP.md), [`SECURITY_BEST_PRACTICES.md`](SECURITY_BEST_PRACTICES.md) |
| [`src/infrastructure/press_bridge.rs`](../src/infrastructure/press_bridge.rs), [`HEAV3NS-PRESS/`](../HEAV3NS-PRESS/README.md) | `HEAV3NS-PRESS` CMS Bridge | [`README.md`](../README.md), [`PROJECT_MAP.md`](PROJECT_MAP.md) |
| [`src/domain/store.rs`](../src/domain/store.rs), [`src/domain/errors.rs`](../src/domain/errors.rs) | Domain Models & Error Taxonomy | [`AGENTS.md`](../AGENTS.md), [`PROJECT_MAP.md`](PROJECT_MAP.md) |
| [`src/core/store_service.rs`](../src/core/store_service.rs) | Cart, Checkout, Inventory & Auth | [`README.md`](../README.md), [`SECURITY_BEST_PRACTICES.md`](SECURITY_BEST_PRACTICES.md) |
| [`src/api.rs`](../src/api.rs), [`src/main.rs`](../src/main.rs) | Axum HTTP API & Server Entrypoint | [`README.md`](../README.md), [`GETTING_STARTED.md`](GETTING_STARTED.md) |
| [`frontend/src/`](../frontend/src/App.tsx) | Storefront & Admin React SPA | [`README.md`](../README.md), [`PROJECT_MAP.md`](PROJECT_MAP.md) |
| [`tests/store_and_kernel.rs`](../tests/store_and_kernel.rs) | Integration & Kernel Recovery Tests | [`GETTING_STARTED.md`](GETTING_STARTED.md), [`SECURITY_BEST_PRACTICES.md`](SECURITY_BEST_PRACTICES.md) |
