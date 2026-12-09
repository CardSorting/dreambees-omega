// [LAYER: CORE]
//! Unified `WorkloadIsolationEngine` coordinating per-lane bulkheads, async single-flight
//! coalescers, and epoch-coherent bounded L1 caches for Dreambees Omega.

pub mod bounded_cache;
pub mod bulkhead;
pub mod single_flight;
pub mod sse_stream;

use std::collections::HashMap;
use std::sync::Arc;

use crate::domain::{
    BulkheadRejection, CacheTelemetrySnapshot, FabricError, LaneBulkheadPolicy, MediaAsset,
    WorkloadLane, WorkloadSaturationReport,
};

pub use bounded_cache::{BoundedCacheStats, BoundedLruCache};
pub use bulkhead::{LaneBulkhead, LanePermit};
pub use single_flight::AsyncSingleFlight;
pub use sse_stream::{ChannelStream, SseFrame, StreamStageEmitter};

const MEDIA_CACHE_MAX_ENTRIES: usize = 256;
const MEDIA_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;
const CATALOG_CACHE_MAX_ENTRIES: usize = 256;
const CATALOG_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;
const PAGE_CACHE_MAX_ENTRIES: usize = 128;
const PAGE_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Cached decoded media payload + asset metadata.
#[derive(Clone)]
pub struct CachedMediaPayload {
    pub asset: MediaAsset,
    pub bytes: Arc<Vec<u8>>,
}

/// Cached pre-serialized JSON response payload + strong ETag.
#[derive(Clone)]
pub struct CachedJsonPayload {
    pub body: Arc<Vec<u8>>,
    pub etag: String,
}

/// Cross-cutting isolation, coalescing, and bounded L1 caching coordinator.
#[derive(Clone)]
pub struct WorkloadIsolationEngine {
    lanes: Arc<HashMap<WorkloadLane, LaneBulkhead>>,
    pub media_cache: BoundedLruCache<CachedMediaPayload>,
    pub media_flight: AsyncSingleFlight<Option<CachedMediaPayload>, FabricError>,
    pub catalog_cache: BoundedLruCache<CachedJsonPayload>,
    pub catalog_flight: AsyncSingleFlight<CachedJsonPayload, FabricError>,
    pub page_cache: BoundedLruCache<CachedJsonPayload>,
    pub page_flight: AsyncSingleFlight<Option<CachedJsonPayload>, FabricError>,
}

impl Default for WorkloadIsolationEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkloadIsolationEngine {
    pub fn new() -> Self {
        let mut lanes = HashMap::with_capacity(WorkloadLane::ALL.len());
        for lane in WorkloadLane::ALL {
            lanes.insert(
                lane,
                LaneBulkhead::new(lane, LaneBulkheadPolicy::default_for(lane)),
            );
        }
        Self::from_lanes(lanes)
    }

    pub fn with_policies(overrides: HashMap<WorkloadLane, LaneBulkheadPolicy>) -> Self {
        let mut lanes = HashMap::with_capacity(WorkloadLane::ALL.len());
        for lane in WorkloadLane::ALL {
            let policy = overrides
                .get(&lane)
                .copied()
                .unwrap_or_else(|| LaneBulkheadPolicy::default_for(lane));
            lanes.insert(lane, LaneBulkhead::new(lane, policy));
        }
        Self::from_lanes(lanes)
    }

    fn from_lanes(lanes: HashMap<WorkloadLane, LaneBulkhead>) -> Self {
        Self {
            lanes: Arc::new(lanes),
            media_cache: BoundedLruCache::new(MEDIA_CACHE_MAX_ENTRIES, MEDIA_CACHE_MAX_BYTES),
            media_flight: AsyncSingleFlight::new(),
            catalog_cache: BoundedLruCache::new(CATALOG_CACHE_MAX_ENTRIES, CATALOG_CACHE_MAX_BYTES),
            catalog_flight: AsyncSingleFlight::new(),
            page_cache: BoundedLruCache::new(PAGE_CACHE_MAX_ENTRIES, PAGE_CACHE_MAX_BYTES),
            page_flight: AsyncSingleFlight::new(),
        }
    }

    pub fn lane(&self, lane: WorkloadLane) -> &LaneBulkhead {
        self.lanes
            .get(&lane)
            .expect("all WorkloadLane variants are registered")
    }

    pub async fn acquire(
        &self,
        lane: WorkloadLane,
        owner_key: &str,
    ) -> Result<LanePermit, BulkheadRejection> {
        self.lane(lane).acquire(owner_key).await
    }

    pub fn try_acquire(
        &self,
        lane: WorkloadLane,
        owner_key: &str,
    ) -> Result<LanePermit, BulkheadRejection> {
        self.lane(lane).try_acquire(owner_key)
    }

    pub fn saturation_report(
        &self,
        media_epoch: u64,
        catalog_epoch: u64,
        pages_epoch: u64,
    ) -> WorkloadSaturationReport {
        let mut lane_snaps = Vec::with_capacity(WorkloadLane::ALL.len());
        let mut total_admitted = 0u64;
        let mut total_shed = 0u64;
        for lane in WorkloadLane::ALL {
            let snap = self.lane(lane).snapshot();
            total_admitted = total_admitted.saturating_add(snap.admitted_total);
            total_shed = total_shed.saturating_add(snap.shed_total);
            lane_snaps.push(snap);
        }

        let m = self.media_cache.stats();
        let c = self.catalog_cache.stats();
        let p = self.page_cache.stats();

        let caches = vec![
            CacheTelemetrySnapshot {
                name: "media_decoded_l1".to_string(),
                entries: m.entries,
                bytes: m.bytes,
                max_entries: m.max_entries,
                max_bytes: m.max_bytes,
                hits: m.hits,
                misses: m.misses,
                evictions: m.evictions,
                single_flight_coalesced: self.media_flight.coalesced_total(),
                epoch: media_epoch,
            },
            CacheTelemetrySnapshot {
                name: "catalog_query_l1".to_string(),
                entries: c.entries,
                bytes: c.bytes,
                max_entries: c.max_entries,
                max_bytes: c.max_bytes,
                hits: c.hits,
                misses: c.misses,
                evictions: c.evictions,
                single_flight_coalesced: self.catalog_flight.coalesced_total(),
                epoch: catalog_epoch,
            },
            CacheTelemetrySnapshot {
                name: "press_page_l1".to_string(),
                entries: p.entries,
                bytes: p.bytes,
                max_entries: p.max_entries,
                max_bytes: p.max_bytes,
                hits: p.hits,
                misses: p.misses,
                evictions: p.evictions,
                single_flight_coalesced: self.page_flight.coalesced_total(),
                epoch: pages_epoch,
            },
        ];

        WorkloadSaturationReport {
            lanes: lane_snaps,
            caches,
            total_admitted,
            total_shed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test]
    async fn bulkhead_isolates_noisy_neighbor_and_preserves_checkout_lane() {
        let mut overrides = HashMap::new();
        overrides.insert(
            WorkloadLane::Media,
            LaneBulkheadPolicy {
                max_in_flight: 2,
                per_owner_max_in_flight: 1,
                queue_wait_ms: 0,
                retry_after_secs: 2,
            },
        );
        let engine = WorkloadIsolationEngine::with_policies(overrides);

        // Owner A occupies its 1 fair-share slot on Media; second request sheds immediately
        let p1 = engine
            .acquire(WorkloadLane::Media, "client-a")
            .await
            .expect("first media slot");
        let err_owner = engine
            .acquire(WorkloadLane::Media, "client-a")
            .await
            .err()
            .expect("fair-share cap must shed second slot for same owner");
        assert_eq!(err_owner.code(), "workload_owner_fair_share_saturated");

        // Owner B takes the 2nd global Media slot; Owner C sheds globally
        let p2 = engine
            .acquire(WorkloadLane::Media, "client-b")
            .await
            .expect("second media slot");
        let err_global = engine
            .acquire(WorkloadLane::Media, "client-c")
            .await
            .err()
            .expect("global cap must shed 3rd concurrent media request");
        assert_eq!(err_global.code(), "workload_lane_saturated");

        // Meanwhile Checkout lane remains 100% available!
        let p_checkout = engine
            .acquire(WorkloadLane::Checkout, "client-c")
            .await
            .expect("checkout must stay unaffected while media is saturated");
        assert_eq!(p_checkout.lane(), WorkloadLane::Checkout);

        drop(p1);
        drop(p2);
        drop(p_checkout);

        // After RAII drop, Media is completely drained
        let snap = engine.lane(WorkloadLane::Media).snapshot();
        assert_eq!(snap.in_flight, 0);
        assert_eq!(snap.peak_in_flight, 2);
        assert_eq!(snap.admitted_total, 2);
        assert_eq!(snap.shed_total, 2);
        assert_eq!(snap.shed_fair_share_total, 1);
    }

    #[tokio::test]
    async fn single_flight_coalesces_ten_concurrent_cold_reads_into_one_execution() {
        let flight: AsyncSingleFlight<String, String> = AsyncSingleFlight::new();
        let executions = Arc::new(AtomicUsize::new(0));

        let mut tasks = Vec::new();
        for _ in 0..10 {
            let f = flight.clone();
            let c = Arc::clone(&executions);
            tasks.push(tokio::spawn(async move {
                f.execute("hot-key", || {
                    let c = Arc::clone(&c);
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        Ok("payload-v1".to_string())
                    }
                })
                .await
            }));
        }

        let mut coalesced = 0usize;
        for t in tasks {
            let (res, was_coalesced) = t.await.expect("join");
            assert_eq!(res.expect("ok"), "payload-v1");
            if was_coalesced {
                coalesced += 1;
            }
        }
        assert_eq!(executions.load(Ordering::SeqCst), 1);
        assert_eq!(coalesced, 9);
        assert_eq!(flight.coalesced_total(), 9);
    }

    #[test]
    fn bounded_lru_cache_enforces_byte_budget_and_epoch_invalidation() {
        let cache: BoundedLruCache<Vec<u8>> = BoundedLruCache::new(4, 2048);
        cache.insert("k1".to_string(), vec![1u8; 900], 900, 1);
        cache.insert("k2".to_string(), vec![2u8; 900], 900, 1);
        assert!(cache.get("k1", 1).is_some());

        // Inserting k3 (900 bytes) exceeds 2048 byte budget -> evicts LRU k2 (k1 was touched)
        cache.insert("k3".to_string(), vec![3u8; 900], 900, 1);
        assert!(cache.get("k1", 1).is_some());
        assert!(cache.get("k2", 1).is_none());
        assert!(cache.get("k3", 1).is_some());

        // Bumping epoch immediately invalidates stale entries on read
        assert!(cache.get("k1", 2).is_none());
        assert!(cache.get("k3", 2).is_none());
        let stats = cache.stats();
        assert_eq!(stats.entries, 0);
        assert_eq!(stats.bytes, 0);
        assert!(stats.evictions >= 3);
    }
}
