// [LAYER: CORE]
//! Panic-safe asynchronous single-flight coalescer (`AsyncSingleFlight<V, E>`).
//!
//! Coalesces N concurrent duplicate cold reads/computations for the same key into a single
//! leader execution while followers subscribe to the result via a 1-slot broadcast channel.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use tokio::sync::broadcast;

type FlightResult<V, E> = Result<V, E>;

struct FlightInner<V: Clone + Send + 'static, E: Clone + Send + 'static> {
    inflight: Mutex<HashMap<String, broadcast::Sender<FlightResult<V, E>>>>,
    coalesced_total: AtomicU64,
}

/// Panic-safe async single-flight deduplicator.
pub struct AsyncSingleFlight<V: Clone + Send + 'static, E: Clone + Send + 'static> {
    inner: Arc<FlightInner<V, E>>,
}

impl<V: Clone + Send + 'static, E: Clone + Send + 'static> Default for AsyncSingleFlight<V, E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V: Clone + Send + 'static, E: Clone + Send + 'static> Clone for AsyncSingleFlight<V, E> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

struct LeaderCleanup<'a, V: Clone + Send + 'static, E: Clone + Send + 'static> {
    inner: &'a FlightInner<V, E>,
    key: String,
    active: bool,
}

impl<V: Clone + Send + 'static, E: Clone + Send + 'static> Drop for LeaderCleanup<'_, V, E> {
    fn drop(&mut self) {
        if self.active {
            self.inner.inflight.lock().remove(&self.key);
        }
    }
}

impl<V: Clone + Send + 'static, E: Clone + Send + 'static> AsyncSingleFlight<V, E> {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(FlightInner {
                inflight: Mutex::new(HashMap::new()),
                coalesced_total: AtomicU64::new(0),
            }),
        }
    }

    pub fn coalesced_total(&self) -> u64 {
        self.inner.coalesced_total.load(Ordering::Relaxed)
    }

    /// Executes `work` as the single leader for `key`, or coalesces onto an active leader.
    /// Returns `(Result<V, E>, was_coalesced)`.
    pub async fn execute<F, Fut>(&self, key: impl Into<String>, work: F) -> (Result<V, E>, bool)
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<V, E>>,
    {
        let key = key.into();
        let maybe_rx = {
            let mut map = self.inner.inflight.lock();
            if let Some(tx) = map.get(&key) {
                self.inner.coalesced_total.fetch_add(1, Ordering::Relaxed);
                Some(tx.subscribe())
            } else {
                let (tx, _rx) = broadcast::channel(1);
                map.insert(key.clone(), tx);
                None
            }
        };

        if let Some(mut rx) = maybe_rx {
            if let Ok(result) = rx.recv().await {
                return (result, true);
            }
            // Leader was cancelled or dropped before sending; execute fallback directly.
            return (work().await, false);
        }

        let mut cleanup = LeaderCleanup {
            inner: &self.inner,
            key: key.clone(),
            active: true,
        };

        let result = work().await;

        let tx = {
            let mut map = self.inner.inflight.lock();
            cleanup.active = false;
            map.remove(&key)
        };
        if let Some(tx) = tx {
            let _ = tx.send(result.clone());
        }
        (result, false)
    }
}
