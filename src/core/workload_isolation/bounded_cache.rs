// [LAYER: CORE]
//! Epoch-coherent, byte- and count-bounded LRU cache (`BoundedLruCache<V>`).
//!
//! Every entry carries the monotonic write epoch at insertion time. Reads verify `entry.epoch ==
//! current_epoch` so mutations immediately invalidate stale reads without sweeping locks or
//! risking read-after-write drift.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;

#[derive(Clone)]
struct CacheEntry<V: Clone> {
    value: V,
    bytes: usize,
    epoch: u64,
    generation: u64,
}

struct LruState<V: Clone> {
    map: HashMap<String, CacheEntry<V>>,
    lru_queue: VecDeque<(String, u64)>,
    total_bytes: usize,
    next_gen: u64,
}

struct CacheInner<V: Clone> {
    max_entries: usize,
    max_bytes: usize,
    state: Mutex<LruState<V>>,
    hits: AtomicU64,
    misses: AtomicU64,
    evictions: AtomicU64,
}

#[derive(Debug, Clone, Copy)]
pub struct BoundedCacheStats {
    pub entries: usize,
    pub bytes: usize,
    pub max_entries: usize,
    pub max_bytes: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

/// Thread-safe, epoch-coherent, byte- and entry-bounded LRU cache.
pub struct BoundedLruCache<V: Clone> {
    inner: Arc<CacheInner<V>>,
}

impl<V: Clone> Clone for BoundedLruCache<V> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<V: Clone> BoundedLruCache<V> {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            inner: Arc::new(CacheInner {
                max_entries: max_entries.max(1),
                max_bytes: max_bytes.max(1024),
                state: Mutex::new(LruState {
                    map: HashMap::new(),
                    lru_queue: VecDeque::new(),
                    total_bytes: 0,
                    next_gen: 1,
                }),
                hits: AtomicU64::new(0),
                misses: AtomicU64::new(0),
                evictions: AtomicU64::new(0),
            }),
        }
    }

    /// Reads an entry only if its stored `epoch` equals `expected_epoch`.
    pub fn get(&self, key: &str, expected_epoch: u64) -> Option<V> {
        let mut st = self.inner.state.lock();
        let matched = match st.map.get(key) {
            Some(entry) if entry.epoch == expected_epoch => Some(entry.value.clone()),
            Some(_) => {
                // Stale epoch: lazily evict immediately for strict read-after-write coherence.
                if let Some(removed) = st.map.remove(key) {
                    st.total_bytes = st.total_bytes.saturating_sub(removed.bytes);
                    self.inner.evictions.fetch_add(1, Ordering::Relaxed);
                }
                None
            }
            None => None,
        };

        if let Some(val) = matched {
            let gen = st.next_gen;
            st.next_gen = st.next_gen.wrapping_add(1).max(1);
            if let Some(entry) = st.map.get_mut(key) {
                entry.generation = gen;
            }
            st.lru_queue.push_back((key.to_string(), gen));
            Self::compact_queue_if_needed(&mut st, self.inner.max_entries);
            self.inner.hits.fetch_add(1, Ordering::Relaxed);
            Some(val)
        } else {
            self.inner.misses.fetch_add(1, Ordering::Relaxed);
            None
        }
    }

    /// Inserts an entry tagged with `epoch` and estimated `size_bytes`.
    /// Entries larger than `max_bytes` are silently skipped so one huge object never wipes the cache.
    pub fn insert(&self, key: String, value: V, size_bytes: usize, epoch: u64) {
        if size_bytes > self.inner.max_bytes {
            return;
        }
        let mut st = self.inner.state.lock();
        if let Some(prev) = st.map.remove(&key) {
            st.total_bytes = st.total_bytes.saturating_sub(prev.bytes);
        }

        while (st.map.len() >= self.inner.max_entries
            || st.total_bytes.saturating_add(size_bytes) > self.inner.max_bytes)
            && !st.map.is_empty()
        {
            if let Some((cand_key, cand_gen)) = st.lru_queue.pop_front() {
                let should_remove = st
                    .map
                    .get(&cand_key)
                    .is_some_and(|e| e.generation == cand_gen);
                if should_remove {
                    if let Some(removed) = st.map.remove(&cand_key) {
                        st.total_bytes = st.total_bytes.saturating_sub(removed.bytes);
                        self.inner.evictions.fetch_add(1, Ordering::Relaxed);
                    }
                }
            } else if let Some(any_key) = st.map.keys().next().cloned() {
                if let Some(removed) = st.map.remove(&any_key) {
                    st.total_bytes = st.total_bytes.saturating_sub(removed.bytes);
                    self.inner.evictions.fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        let gen = st.next_gen;
        st.next_gen = st.next_gen.wrapping_add(1).max(1);
        st.total_bytes = st.total_bytes.saturating_add(size_bytes);
        st.map.insert(
            key.clone(),
            CacheEntry {
                value,
                bytes: size_bytes,
                epoch,
                generation: gen,
            },
        );
        st.lru_queue.push_back((key, gen));
        Self::compact_queue_if_needed(&mut st, self.inner.max_entries);
    }

    /// Explicitly removes a single key.
    pub fn remove(&self, key: &str) {
        let mut st = self.inner.state.lock();
        if let Some(removed) = st.map.remove(key) {
            st.total_bytes = st.total_bytes.saturating_sub(removed.bytes);
            self.inner.evictions.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn stats(&self) -> BoundedCacheStats {
        let st = self.inner.state.lock();
        BoundedCacheStats {
            entries: st.map.len(),
            bytes: st.total_bytes,
            max_entries: self.inner.max_entries,
            max_bytes: self.inner.max_bytes,
            hits: self.inner.hits.load(Ordering::Relaxed),
            misses: self.inner.misses.load(Ordering::Relaxed),
            evictions: self.inner.evictions.load(Ordering::Relaxed),
        }
    }

    fn compact_queue_if_needed(st: &mut LruState<V>, max_entries: usize) {
        if st.lru_queue.len() > max_entries.saturating_mul(4).max(64) {
            let map = &st.map;
            st.lru_queue
                .retain(|(k, g)| map.get(k).is_some_and(|e| e.generation == *g));
        }
    }
}
