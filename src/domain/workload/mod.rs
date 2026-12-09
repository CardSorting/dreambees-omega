// [LAYER: DOMAIN]
//! Pure zero-I/O workload isolation contracts: lanes, bulkhead policies, rejection semantics,
//! saturation telemetry snapshots, cache telemetry, and SSE stage frame contracts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Distinct workload lanes so high-volume or heavy-I/O traffic (media uploads, bulk imports,
/// WAL compaction, catalog search) can never starve revenue-critical checkout and cart traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkloadLane {
    /// Highest priority transactional lane: cart, checkout, order tracking, auth/sessions.
    Checkout,
    /// Product, promotion, and CMS page mutations including bulk product imports.
    Listings,
    /// HCASOBJ media uploads, compression, decompression, and Range/ETag blob delivery.
    Media,
    /// Public storefront reads: catalog search, product detail, store config, CMS pages.
    CatalogRead,
    /// Heavy maintenance operations: WAL snapshot compaction and diagnostics.
    AdminOps,
    /// Lightweight probes, health/readiness, and saturation telemetry snapshots.
    ControlPlane,
}

impl WorkloadLane {
    pub const ALL: [WorkloadLane; 6] = [
        WorkloadLane::Checkout,
        WorkloadLane::Listings,
        WorkloadLane::Media,
        WorkloadLane::CatalogRead,
        WorkloadLane::AdminOps,
        WorkloadLane::ControlPlane,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            WorkloadLane::Checkout => "checkout",
            WorkloadLane::Listings => "listings",
            WorkloadLane::Media => "media",
            WorkloadLane::CatalogRead => "catalog_read",
            WorkloadLane::AdminOps => "admin_ops",
            WorkloadLane::ControlPlane => "control_plane",
        }
    }
}

/// Admission control limits for a single workload lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneBulkheadPolicy {
    pub max_in_flight: usize,
    pub per_owner_max_in_flight: usize,
    pub queue_wait_ms: u64,
    pub retry_after_secs: u64,
}

impl LaneBulkheadPolicy {
    /// Production-tuned defaults prioritizing Checkout continuity over heavy I/O and bulk ops.
    pub fn default_for(lane: WorkloadLane) -> Self {
        match lane {
            WorkloadLane::Checkout => Self {
                max_in_flight: 64,
                per_owner_max_in_flight: 8,
                queue_wait_ms: 1_500,
                retry_after_secs: 1,
            },
            WorkloadLane::Listings => Self {
                max_in_flight: 16,
                per_owner_max_in_flight: 4,
                queue_wait_ms: 1_000,
                retry_after_secs: 2,
            },
            WorkloadLane::Media => Self {
                max_in_flight: 24,
                per_owner_max_in_flight: 6,
                queue_wait_ms: 750,
                retry_after_secs: 2,
            },
            WorkloadLane::CatalogRead => Self {
                max_in_flight: 128,
                per_owner_max_in_flight: 24,
                queue_wait_ms: 500,
                retry_after_secs: 1,
            },
            WorkloadLane::AdminOps => Self {
                max_in_flight: 4,
                per_owner_max_in_flight: 2,
                queue_wait_ms: 500,
                retry_after_secs: 3,
            },
            WorkloadLane::ControlPlane => Self {
                max_in_flight: 32,
                per_owner_max_in_flight: 8,
                queue_wait_ms: 250,
                retry_after_secs: 1,
            },
        }
    }
}

/// Deterministic admission rejection emitted when a lane or per-owner fair-share cap is saturated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BulkheadRejection {
    GlobalSaturated {
        lane: WorkloadLane,
        max_in_flight: usize,
        retry_after_secs: u64,
    },
    OwnerFairShareSaturated {
        lane: WorkloadLane,
        per_owner_max_in_flight: usize,
        retry_after_secs: u64,
    },
    QueueWaitTimeout {
        lane: WorkloadLane,
        waited_ms: u64,
        retry_after_secs: u64,
    },
    Closed {
        lane: WorkloadLane,
    },
}

impl BulkheadRejection {
    pub fn lane(&self) -> WorkloadLane {
        match self {
            Self::GlobalSaturated { lane, .. }
            | Self::OwnerFairShareSaturated { lane, .. }
            | Self::QueueWaitTimeout { lane, .. }
            | Self::Closed { lane } => *lane,
        }
    }

    pub fn retry_after_secs(&self) -> u64 {
        match self {
            Self::GlobalSaturated {
                retry_after_secs, ..
            }
            | Self::OwnerFairShareSaturated {
                retry_after_secs, ..
            }
            | Self::QueueWaitTimeout {
                retry_after_secs, ..
            } => (*retry_after_secs).max(1),
            Self::Closed { .. } => 5,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::GlobalSaturated { .. } => "workload_lane_saturated",
            Self::OwnerFairShareSaturated { .. } => "workload_owner_fair_share_saturated",
            Self::QueueWaitTimeout { .. } => "workload_queue_timeout",
            Self::Closed { .. } => "workload_lane_closed",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::GlobalSaturated {
                lane,
                max_in_flight,
                ..
            } => format!(
                "workload lane '{}' is saturated ({max_in_flight} in-flight cap); retry shortly",
                lane.as_str()
            ),
            Self::OwnerFairShareSaturated {
                lane,
                per_owner_max_in_flight,
                ..
            } => format!(
                "per-client fair-share cap ({per_owner_max_in_flight}) reached on lane '{}'; retry shortly",
                lane.as_str()
            ),
            Self::QueueWaitTimeout {
                lane, waited_ms, ..
            } => format!(
                "timed out after {waited_ms}ms waiting for capacity on lane '{}'",
                lane.as_str()
            ),
            Self::Closed { lane } => format!("workload lane '{}' is unavailable", lane.as_str()),
        }
    }
}

/// Live telemetry snapshot for a single bulkhead lane.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaneSaturationSnapshot {
    pub lane: WorkloadLane,
    pub max_in_flight: usize,
    pub per_owner_max_in_flight: usize,
    pub in_flight: usize,
    pub peak_in_flight: usize,
    pub admitted_total: u64,
    pub shed_total: u64,
    pub shed_fair_share_total: u64,
    pub shed_timeout_total: u64,
    pub max_wait_ms: u64,
    pub utilization_pct: u8,
}

/// Live telemetry snapshot for an epoch-coherent bounded L1 cache + single-flight coalescer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheTelemetrySnapshot {
    pub name: String,
    pub entries: usize,
    pub bytes: usize,
    pub max_entries: usize,
    pub max_bytes: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub single_flight_coalesced: u64,
    pub epoch: u64,
}

/// Full workload isolation & caching telemetry report exposed to operators.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkloadSaturationReport {
    pub lanes: Vec<LaneSaturationSnapshot>,
    pub caches: Vec<CacheTelemetrySnapshot>,
    pub total_admitted: u64,
    pub total_shed: u64,
}

/// Structured SSE stage payload emitted by streaming endpoints (`?stream=1` / `Accept: text/event-stream`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamStageFrame {
    pub stage: String,
    pub status: String,
    pub elapsed_ms: u64,
    pub percent: u8,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}
