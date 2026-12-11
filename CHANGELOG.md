<!-- [LAYER: UI] -->
# Changelog

Behavior, interface, and documentation changes are recorded in [`docs/changelog/`](docs/changelog/README.md).

<!-- AUTOROLL:START -->
## Unreleased Highlights

- **Auth Lifecycle Hardening, L1/L2 SWR Single-Flight Cache & Zero-Skeleton Page Transitions** ([`frontend/src/lib/swr-cache.ts`](frontend/src/lib/swr-cache.ts), [`frontend/src/lib/cache-bus.ts`](frontend/src/lib/cache-bus.ts), [`frontend/src/api/client.ts`](frontend/src/api/client.ts), [`frontend/src/context/StoreContext.tsx`](frontend/src/context/StoreContext.tsx), [`frontend/src/components/StateViews.tsx`](frontend/src/components/StateViews.tsx), [`frontend/tests/store.test.ts`](frontend/tests/store.test.ts))
- **Zenith Workload Isolation, Single-Fsync WAL Batching & Streaming** ([`src/domain/workload/mod.rs`](src/domain/workload/mod.rs), [`src/core/workload_isolation/mod.rs`](src/core/workload_isolation/mod.rs), [`src/ui/mod.rs`](src/ui/mod.rs), [`src/ledger.rs`](src/ledger.rs), [`docs/zenith-workload-isolation-and-streaming/README.md`](docs/zenith-workload-isolation-and-streaming/README.md))
- **Single-Tenant Storefront, WAL/CAS Database Kernel & HEAV3NS-PRESS Integration** ([`src/ledger.rs`](src/ledger.rs), [`src/storage.rs`](src/storage.rs), [`src/infrastructure/press_bridge.rs`](src/infrastructure/press_bridge.rs), [`src/core/store_service.rs`](src/core/store_service.rs), [`src/api.rs`](src/api.rs), [`frontend/src/App.tsx`](frontend/src/App.tsx))
- **HCASOBJ v1 Compression Data Kernel & R2 Media Store** ([`src/infrastructure/cas_codec.rs`](src/infrastructure/cas_codec.rs), [`src/infrastructure/media_store.rs`](src/infrastructure/media_store.rs), [`src/storage.rs`](src/storage.rs), [`src/api.rs`](src/api.rs))
- **Security, Atomicity & Durability Hardening** ([`src/ledger.rs`](src/ledger.rs), [`src/core/store_service.rs`](src/core/store_service.rs), [`src/api.rs`](src/api.rs), [`tests/store_and_kernel.rs`](tests/store_and_kernel.rs))
- **Storefront & Admin UX Enhancements** ([`frontend/src/components/Layout.tsx`](frontend/src/components/Layout.tsx), [`frontend/src/pages/CatalogPage.tsx`](frontend/src/pages/CatalogPage.tsx), [`frontend/src/pages/CartPage.tsx`](frontend/src/pages/CartPage.tsx), [`frontend/src/pages/TrackOrderPage.tsx`](frontend/src/pages/TrackOrderPage.tsx), [`frontend/src/pages/AccountPage.tsx`](frontend/src/pages/AccountPage.tsx), [`frontend/src/pages/AdminPage.tsx`](frontend/src/pages/AdminPage.tsx))

See [`docs/changelog/unreleased.md`](docs/changelog/unreleased.md) for full details.

## Changelog Archive Index (`docs/changelog/`)

| Slice | Scope | Status |
|---|---|---|
| [`docs/changelog/unreleased.md`](docs/changelog/unreleased.md) | Unreleased | Active |
<!-- AUTOROLL:END -->
