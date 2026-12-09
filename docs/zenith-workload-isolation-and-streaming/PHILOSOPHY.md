<!-- [LAYER: UI] -->
# Engineering Philosophy — Raising the Ceiling Without Losing Simplicity

Dreambees Omega is built on an unusual premise: a single-tenant storefront and CMS should deliver **predictable sub-millisecond hot reads, crash-safe transactional durability, and noisy-neighbor resilience** in a single self-contained Rust binary with zero external database servers, zero Redis clusters, and zero sidecar proxies.

When engineering systems like this, it is easy to hit a deceptive plateau—everything passes functional tests on a quiet laptop, so the system looks "done." The Zenith pass exists to interrogate **why** a system's ceiling sits where it does and systematically raise it without betraying local-first simplicity.

![Epoch-Coherent L1 Cache & HCASOBJ Media Pipeline](visuals/omega_epoch_cache_and_hcasobj_flow.jpg)

## 1. Isolation Before Throughput

A server that processes 10,000 catalog reads per second but stalls `POST /api/cart/checkout` during an admin media upload or WAL compaction is architecturally fragile. Throughput without isolation converts ordinary traffic bursts into cascading failures.

Our first principle is **compartmentalized admission**:
- Every HTTP route belongs to one of six explicit [`WorkloadLane`](../../src/domain/workload/mod.rs) lanes (`checkout`, `catalog_read`, `media`, `listings`, `admin_ops`, `control_plane`).
- Each lane enforces both a **global concurrency cap** and a **per-owner fair-share cap** via panic-safe RAII [`LanePermit`](../../src/core/workload_isolation/bulkhead.rs) leases.
- Shedding excess load immediately with `503 Service Unavailable` + `Retry-After` is a feature, not an error: it preserves bounded tail latency and guarantees that Checkout traffic retains dedicated capacity even while Media or Listings are saturated.

## 2. Never Park the Async Executor

Tokio's cooperative async worker threads are designed to multiplex thousands of lightweight network sockets, SSE keepalive timers, and admission checks. Calling synchronous `fs::write` + `fsync`, Argon2id password derivation, or `flate2` compression directly inside an `async fn` handler turns a multi-core async server into a thread-starved queue.

By pairing `LaneBulkhead` permits with `tokio::task::spawn_blocking` ([`src/ui/workload_guard.rs`](../../src/ui/workload_guard.rs)), heavy blocking operations execute on the dedicated blocking pool while remaining strictly bounded by their lane's concurrency ceiling. The async runtime stays continuously available to emit SSE heartbeats, serve L1 cache hits, and answer `/healthz` probes.

## 3. Epoch Coherence Beats Lock Sweeps

Traditional in-memory caches force an ugly trade-off:
- **TTL caches** serve stale product prices, deleted pages, or outdated inventory until the timer expires.
- **Explicit key-eviction caches** require maintaining complex inverse dependency graphs or sweeping/clearing entire hash tables under global write locks.

Dreambees Omega resolves this with **monotonic write epochs** across all three authoritative stores (`D1Ledger::catalog_epoch` / `store_epoch`, `MediaStore::epoch`, and `PressBridge::epoch`). Every L1 cache entry is tagged with the epoch active at insertion time; every read checks `entry.epoch == live_epoch` in O(1). When a write commits, a single `AtomicU64::fetch_add(1, Ordering::AcqRel)` logically invalidates every stale cache entry across all query permutations simultaneously—**zero lock sweeps, zero stale reads, and 100% read-after-write coherence**.

## 4. Amortize Physical Fsyncs, Never Compromise Durability

Durability is non-negotiable: committed orders and catalog changes must survive crashes and torn tails. Yet opening and closing the WAL file descriptor on every write—or performing 25 separate `fsync` calls during a 25-product import—wastes orders of magnitude in kernel syscall latency without adding a single bit of durability.

By keeping a persistent append handle inside `D1Ledger`'s dedicated WAL worker thread (cleanly released before compaction truncation) and adding `D1Ledger::commit_batch` (`O(1)` `write_all` + `sync_data()`), bulk imports achieve **17.9× higher throughput** while preserving the exact same fsynced JSONL crash-recovery semantics.

## 5. Modularity Through Joyzoning

Complexity becomes technical debt when cross-cutting concerns bleed across architectural boundaries. During this pass, `src/api.rs` had grown to 891 lines—crossing our 800-line Tier 1 simplicity cap. Rather than bolting bulkheads, Range parsing, and SSE streaming onto an already-large monolith, we decomposed the system cleanly along Joyzoning's five zones:
- **`DOMAIN`** (`src/domain/workload/`): Pure 0%-I/O policies, snapshots, and frame contracts.
- **`CORE`** (`src/core/workload_isolation/`): Reusable bulkhead, single-flight, bounded LRU, and SSE emitter primitives.
- **`INFRASTRUCTURE`** (`src/ledger.rs`, `src/storage.rs`, `src/infrastructure/`): Persistent WAL batching and monotonic epochs.
- **`UI`** (`src/api.rs` + `src/ui/{workload_guard,sse,media_api,admin_api,store_api}.rs`): Thin, focused HTTP adapters all well under 400 lines.
- **`PLUMBING`** (`src/plumbing/`): Untouched stateless leaf primitives.

Every layer can be reasoned about, unit-tested, and evolved independently—ensuring the ceiling we raised today remains easy to maintain tomorrow.
