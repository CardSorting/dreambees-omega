// [LAYER: CORE]
//! Per-lane bulkhead admission control with per-owner fair-share caps, bounded queue wait,
//! panic-safe RAII `LanePermit`, and live atomic saturation telemetry.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::domain::{BulkheadRejection, LaneBulkheadPolicy, LaneSaturationSnapshot, WorkloadLane};

struct BulkheadInner {
    lane: WorkloadLane,
    policy: LaneBulkheadPolicy,
    semaphore: Arc<Semaphore>,
    owner_counts: Mutex<HashMap<String, usize>>,
    in_flight: AtomicUsize,
    peak_in_flight: AtomicUsize,
    admitted_total: AtomicU64,
    shed_total: AtomicU64,
    shed_fair_share_total: AtomicU64,
    shed_timeout_total: AtomicU64,
    max_wait_ms: AtomicU64,
}

/// Panic-safe RAII lease on a workload lane. Releasing or dropping the permit restores
/// both the global semaphore slot and the per-owner fair-share counter.
pub struct LanePermit {
    inner: Arc<BulkheadInner>,
    owner_key: String,
    _semaphore_permit: OwnedSemaphorePermit,
}

impl LanePermit {
    pub fn lane(&self) -> WorkloadLane {
        self.inner.lane
    }
}

impl Drop for LanePermit {
    fn drop(&mut self) {
        self.inner.in_flight.fetch_sub(1, Ordering::AcqRel);
        let mut owners = self.inner.owner_counts.lock();
        if let Some(count) = owners.get_mut(&self.owner_key) {
            if *count <= 1 {
                owners.remove(&self.owner_key);
            } else {
                *count -= 1;
            }
        }
    }
}

/// Cloneable bulkhead protecting a single `WorkloadLane`.
#[derive(Clone)]
pub struct LaneBulkhead {
    inner: Arc<BulkheadInner>,
}

impl LaneBulkhead {
    pub fn new(lane: WorkloadLane, policy: LaneBulkheadPolicy) -> Self {
        let max_in_flight = policy.max_in_flight.max(1);
        let per_owner_max = policy.per_owner_max_in_flight.clamp(1, max_in_flight);
        let normalized = LaneBulkheadPolicy {
            max_in_flight,
            per_owner_max_in_flight: per_owner_max,
            queue_wait_ms: policy.queue_wait_ms,
            retry_after_secs: policy.retry_after_secs.max(1),
        };
        Self {
            inner: Arc::new(BulkheadInner {
                lane,
                policy: normalized,
                semaphore: Arc::new(Semaphore::new(max_in_flight)),
                owner_counts: Mutex::new(HashMap::new()),
                in_flight: AtomicUsize::new(0),
                peak_in_flight: AtomicUsize::new(0),
                admitted_total: AtomicU64::new(0),
                shed_total: AtomicU64::new(0),
                shed_fair_share_total: AtomicU64::new(0),
                shed_timeout_total: AtomicU64::new(0),
                max_wait_ms: AtomicU64::new(0),
            }),
        }
    }

    pub fn lane(&self) -> WorkloadLane {
        self.inner.lane
    }

    pub fn policy(&self) -> LaneBulkheadPolicy {
        self.inner.policy
    }

    fn reserve_owner_slot(&self, owner_key: &str) -> Result<(), BulkheadRejection> {
        let mut owners = self.inner.owner_counts.lock();
        let current = owners.get(owner_key).copied().unwrap_or(0);
        if current >= self.inner.policy.per_owner_max_in_flight {
            self.inner.shed_total.fetch_add(1, Ordering::Relaxed);
            self.inner
                .shed_fair_share_total
                .fetch_add(1, Ordering::Relaxed);
            return Err(BulkheadRejection::OwnerFairShareSaturated {
                lane: self.inner.lane,
                per_owner_max_in_flight: self.inner.policy.per_owner_max_in_flight,
                retry_after_secs: self.inner.policy.retry_after_secs,
            });
        }
        owners.insert(owner_key.to_string(), current + 1);
        Ok(())
    }

    fn release_owner_slot(&self, owner_key: &str) {
        let mut owners = self.inner.owner_counts.lock();
        if let Some(count) = owners.get_mut(owner_key) {
            if *count <= 1 {
                owners.remove(owner_key);
            } else {
                *count -= 1;
            }
        }
    }

    fn finalize_admit(&self, owner_key: String, permit: OwnedSemaphorePermit) -> LanePermit {
        let now_in_flight = self.inner.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
        self.inner
            .peak_in_flight
            .fetch_max(now_in_flight, Ordering::Relaxed);
        self.inner.admitted_total.fetch_add(1, Ordering::Relaxed);
        LanePermit {
            inner: Arc::clone(&self.inner),
            owner_key,
            _semaphore_permit: permit,
        }
    }

    /// Non-blocking admission attempt (zero wait).
    pub fn try_acquire(&self, owner_key: &str) -> Result<LanePermit, BulkheadRejection> {
        self.reserve_owner_slot(owner_key)?;
        match Arc::clone(&self.inner.semaphore).try_acquire_owned() {
            Ok(permit) => Ok(self.finalize_admit(owner_key.to_string(), permit)),
            Err(_) => {
                self.release_owner_slot(owner_key);
                self.inner.shed_total.fetch_add(1, Ordering::Relaxed);
                Err(BulkheadRejection::GlobalSaturated {
                    lane: self.inner.lane,
                    max_in_flight: self.inner.policy.max_in_flight,
                    retry_after_secs: self.inner.policy.retry_after_secs,
                })
            }
        }
    }

    /// Async admission with bounded queue wait and per-owner fair-share enforcement.
    pub async fn acquire(&self, owner_key: &str) -> Result<LanePermit, BulkheadRejection> {
        self.reserve_owner_slot(owner_key)?;

        // Fast path: immediate permit available
        if let Ok(permit) = Arc::clone(&self.inner.semaphore).try_acquire_owned() {
            return Ok(self.finalize_admit(owner_key.to_string(), permit));
        }

        if self.inner.policy.queue_wait_ms == 0 {
            self.release_owner_slot(owner_key);
            self.inner.shed_total.fetch_add(1, Ordering::Relaxed);
            return Err(BulkheadRejection::GlobalSaturated {
                lane: self.inner.lane,
                max_in_flight: self.inner.policy.max_in_flight,
                retry_after_secs: self.inner.policy.retry_after_secs,
            });
        }

        // Guard owner reservation in case the awaiting future is cancelled mid-wait.
        struct OwnerReservationGuard<'a> {
            bulkhead: &'a LaneBulkhead,
            owner_key: &'a str,
            armed: bool,
        }
        impl Drop for OwnerReservationGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    self.bulkhead.release_owner_slot(self.owner_key);
                }
            }
        }

        let mut guard = OwnerReservationGuard {
            bulkhead: self,
            owner_key,
            armed: true,
        };

        let start = Instant::now();
        let wait_limit = Duration::from_millis(self.inner.policy.queue_wait_ms);
        let acquire_fut = Arc::clone(&self.inner.semaphore).acquire_owned();
        match tokio::time::timeout(wait_limit, acquire_fut).await {
            Ok(Ok(permit)) => {
                guard.armed = false;
                let waited = start.elapsed().as_millis() as u64;
                self.inner.max_wait_ms.fetch_max(waited, Ordering::Relaxed);
                Ok(self.finalize_admit(owner_key.to_string(), permit))
            }
            Ok(Err(_closed)) => {
                self.inner.shed_total.fetch_add(1, Ordering::Relaxed);
                Err(BulkheadRejection::Closed {
                    lane: self.inner.lane,
                })
            }
            Err(_elapsed) => {
                let waited = start.elapsed().as_millis() as u64;
                self.inner.max_wait_ms.fetch_max(waited, Ordering::Relaxed);
                self.inner.shed_total.fetch_add(1, Ordering::Relaxed);
                self.inner
                    .shed_timeout_total
                    .fetch_add(1, Ordering::Relaxed);
                Err(BulkheadRejection::QueueWaitTimeout {
                    lane: self.inner.lane,
                    waited_ms: waited,
                    retry_after_secs: self.inner.policy.retry_after_secs,
                })
            }
        }
    }

    pub fn snapshot(&self) -> LaneSaturationSnapshot {
        let in_flight = self.inner.in_flight.load(Ordering::Acquire);
        let max = self.inner.policy.max_in_flight.max(1);
        let util = ((in_flight.saturating_mul(100)) / max).min(100) as u8;
        LaneSaturationSnapshot {
            lane: self.inner.lane,
            max_in_flight: self.inner.policy.max_in_flight,
            per_owner_max_in_flight: self.inner.policy.per_owner_max_in_flight,
            in_flight,
            peak_in_flight: self.inner.peak_in_flight.load(Ordering::Relaxed),
            admitted_total: self.inner.admitted_total.load(Ordering::Relaxed),
            shed_total: self.inner.shed_total.load(Ordering::Relaxed),
            shed_fair_share_total: self.inner.shed_fair_share_total.load(Ordering::Relaxed),
            shed_timeout_total: self.inner.shed_timeout_total.load(Ordering::Relaxed),
            max_wait_ms: self.inner.max_wait_ms.load(Ordering::Relaxed),
            utilization_pct: util,
        }
    }
}
