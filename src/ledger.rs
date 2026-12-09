// [LAYER: INFRASTRUCTURE]
//! Durable single-tenant `D1Ledger` using the GALXAI WAL + Snapshot Compaction kernel.
//!
//! Separates transaction validation (`state.read()`), durable WAL commit + fsync
//! (`WalWorkerHandle`), and in-memory publication (`state.write()`) so readers
//! never block behind disk I/O or full-ledger snapshot compaction.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::{
    Cart, FabricError, Order, Product, Promotion, StoreConfig, UserAccount, UserSession,
};
use crate::infrastructure::r2_coherence::{acquire_lock_at, atomic_write_file, DiskFileLock};
use crate::plumbing::sync::SharedState;

const DEFAULT_WAL_COMPACTION_THRESHOLD: usize = 250;
const DEFAULT_WAL_QUEUE_CAP: usize = 1024;
const DEFAULT_WAL_QUEUE_TIMEOUT_MS: u64 = 2000;

#[derive(Clone, Debug, Default, Serialize)]
pub struct PersistenceStats {
    pub durability_mode: String,
    pub queue_depth: usize,
    pub queue_cap: usize,
    pub commit_latency_us_total: u64,
    pub last_commit_latency_us: u64,
    pub wal_append_us_total: u64,
    pub wal_sync_us_total: u64,
    pub compaction_us_total: u64,
    pub compaction_in_progress: bool,
    pub compactions: u64,
    pub wal_records: u64,
    pub wal_bytes: u64,
    pub replayed_records: u64,
    pub truncated_torn_tail_bytes: u64,
    pub rejected_queue_full: u64,
    pub rejected_timeout: u64,
    pub worker_errors: u64,
    pub authoritative_seq: u64,
    pub ewma_commit_us: u64,
}

#[derive(Debug, Default)]
pub(crate) struct PersistenceMetrics {
    pub queue_depth: AtomicUsize,
    pub queue_cap: AtomicUsize,
    pub commit_latency_us_total: AtomicU64,
    pub last_commit_latency_us: AtomicU64,
    pub wal_append_us_total: AtomicU64,
    pub wal_sync_us_total: AtomicU64,
    pub compaction_us_total: AtomicU64,
    pub compaction_in_progress: AtomicBool,
    pub compactions: AtomicU64,
    pub wal_records: AtomicU64,
    pub wal_bytes: AtomicU64,
    pub replayed_records: AtomicU64,
    pub truncated_torn_tail_bytes: AtomicU64,
    pub rejected_queue_full: AtomicU64,
    pub rejected_timeout: AtomicU64,
    pub worker_errors: AtomicU64,
    pub authoritative_seq: AtomicU64,
    pub ewma_commit_us: AtomicU64,
}

impl PersistenceMetrics {
    fn snapshot(&self, durability_mode: &str) -> PersistenceStats {
        PersistenceStats {
            durability_mode: durability_mode.to_string(),
            queue_depth: self.queue_depth.load(Ordering::Relaxed),
            queue_cap: self.queue_cap.load(Ordering::Relaxed),
            commit_latency_us_total: self.commit_latency_us_total.load(Ordering::Relaxed),
            last_commit_latency_us: self.last_commit_latency_us.load(Ordering::Relaxed),
            wal_append_us_total: self.wal_append_us_total.load(Ordering::Relaxed),
            wal_sync_us_total: self.wal_sync_us_total.load(Ordering::Relaxed),
            compaction_us_total: self.compaction_us_total.load(Ordering::Relaxed),
            compaction_in_progress: self.compaction_in_progress.load(Ordering::Relaxed),
            compactions: self.compactions.load(Ordering::Relaxed),
            wal_records: self.wal_records.load(Ordering::Relaxed),
            wal_bytes: self.wal_bytes.load(Ordering::Relaxed),
            replayed_records: self.replayed_records.load(Ordering::Relaxed),
            truncated_torn_tail_bytes: self.truncated_torn_tail_bytes.load(Ordering::Relaxed),
            rejected_queue_full: self.rejected_queue_full.load(Ordering::Relaxed),
            rejected_timeout: self.rejected_timeout.load(Ordering::Relaxed),
            worker_errors: self.worker_errors.load(Ordering::Relaxed),
            authoritative_seq: self.authoritative_seq.load(Ordering::Relaxed),
            ewma_commit_us: self.ewma_commit_us.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LedgerState {
    pub store_config: StoreConfig,
    pub products: HashMap<String, Product>,
    pub carts: HashMap<String, Cart>,
    pub orders: HashMap<String, Order>,
    #[serde(default)]
    pub order_number_index: HashMap<String, String>,
    pub promotions: HashMap<String, Promotion>,
    pub users: HashMap<String, UserAccount>,
    #[serde(default)]
    pub email_index: HashMap<String, String>,
    pub sessions: HashMap<String, UserSession>,
    #[serde(default)]
    pub committed_tx_outcomes: HashMap<String, String>,
    #[serde(default)]
    pub last_applied_seq: u64,
    #[serde(default)]
    pub compacted_seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum LedgerWalEntry {
    UpdateStoreConfig {
        seq: u64,
        config: StoreConfig,
    },
    UpsertProduct {
        seq: u64,
        product: Product,
    },
    DeleteProduct {
        seq: u64,
        product_id: String,
    },
    UpsertCart {
        seq: u64,
        cart: Cart,
    },
    DeleteCart {
        seq: u64,
        owner_key: String,
    },
    MergeCarts {
        seq: u64,
        user_cart: Cart,
        guest_owner_key: String,
    },
    RecordCheckout {
        seq: u64,
        order: Order,
        cart_owner_key: String,
        promo_code: Option<String>,
        idempotency_key: Option<String>,
    },
    UpsertOrder {
        seq: u64,
        order: Order,
    },
    CancelOrderRestoreStock {
        seq: u64,
        order: Order,
    },
    UpsertPromotion {
        seq: u64,
        promotion: Promotion,
    },
    UpsertUser {
        seq: u64,
        user: UserAccount,
    },
    UpsertSession {
        seq: u64,
        session: UserSession,
    },
    DeleteSession {
        seq: u64,
        token_hash: String,
    },
    RevokeUserSessions {
        seq: u64,
        user_id: String,
    },
}

impl LedgerWalEntry {
    pub fn seq(&self) -> u64 {
        match self {
            Self::UpdateStoreConfig { seq, .. }
            | Self::UpsertProduct { seq, .. }
            | Self::DeleteProduct { seq, .. }
            | Self::UpsertCart { seq, .. }
            | Self::DeleteCart { seq, .. }
            | Self::MergeCarts { seq, .. }
            | Self::RecordCheckout { seq, .. }
            | Self::UpsertOrder { seq, .. }
            | Self::CancelOrderRestoreStock { seq, .. }
            | Self::UpsertPromotion { seq, .. }
            | Self::UpsertUser { seq, .. }
            | Self::UpsertSession { seq, .. }
            | Self::DeleteSession { seq, .. }
            | Self::RevokeUserSessions { seq, .. } => *seq,
        }
    }

    pub fn apply(&self, state: &mut LedgerState) {
        match self {
            Self::UpdateStoreConfig { seq, config } => {
                state.store_config = config.clone();
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::UpsertProduct { seq, product } => {
                state.products.insert(product.id.clone(), product.clone());
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::DeleteProduct { seq, product_id } => {
                state.products.remove(product_id);
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::UpsertCart { seq, cart } => {
                state.carts.insert(cart.owner_key.clone(), cart.clone());
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::DeleteCart { seq, owner_key } => {
                state.carts.remove(owner_key);
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::MergeCarts {
                seq,
                user_cart,
                guest_owner_key,
            } => {
                state
                    .carts
                    .insert(user_cart.owner_key.clone(), user_cart.clone());
                state.carts.remove(guest_owner_key);
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::RecordCheckout {
                seq,
                order,
                cart_owner_key,
                promo_code,
                idempotency_key,
            } => {
                for item in &order.items {
                    if let Some(prod) = state.products.get_mut(&item.product_id) {
                        prod.stock_quantity = prod.stock_quantity.saturating_sub(item.quantity);
                        prod.updated_at = order.created_at;
                    }
                }
                if let Some(code) = promo_code {
                    if let Some(promo) = state.promotions.get_mut(&code.to_ascii_uppercase()) {
                        promo.uses_count = promo.uses_count.saturating_add(1);
                    }
                }
                if let Some(idem) = idempotency_key {
                    state
                        .committed_tx_outcomes
                        .insert(idem.clone(), order.id.clone());
                }
                state
                    .order_number_index
                    .insert(order.order_number.clone(), order.id.clone());
                state.orders.insert(order.id.clone(), order.clone());
                state.carts.remove(cart_owner_key);
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::UpsertOrder { seq, order } => {
                state
                    .order_number_index
                    .insert(order.order_number.clone(), order.id.clone());
                state.orders.insert(order.id.clone(), order.clone());
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::CancelOrderRestoreStock { seq, order } => {
                for item in &order.items {
                    if let Some(prod) = state.products.get_mut(&item.product_id) {
                        prod.stock_quantity = prod.stock_quantity.saturating_add(item.quantity);
                        prod.updated_at = order.updated_at;
                    }
                }
                state
                    .order_number_index
                    .insert(order.order_number.clone(), order.id.clone());
                state.orders.insert(order.id.clone(), order.clone());
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::UpsertPromotion { seq, promotion } => {
                state
                    .promotions
                    .insert(promotion.code.to_ascii_uppercase(), promotion.clone());
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::UpsertUser { seq, user } => {
                state
                    .email_index
                    .insert(user.email.to_ascii_lowercase(), user.id.clone());
                state.users.insert(user.id.clone(), user.clone());
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::UpsertSession { seq, session } => {
                state
                    .sessions
                    .insert(session.token_hash.clone(), session.clone());
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::DeleteSession { seq, token_hash } => {
                state.sessions.remove(token_hash);
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
            Self::RevokeUserSessions { seq, user_id } => {
                state.sessions.retain(|_, s| s.user_id != *user_id);
                state.last_applied_seq = (*seq).max(state.last_applied_seq);
            }
        }
    }
}

enum WalWorkerMsg {
    Append {
        entry: LedgerWalEntry,
        reply: mpsc::SyncSender<Result<(), FabricError>>,
    },
    AppendBatch {
        entries: Vec<LedgerWalEntry>,
        reply: mpsc::SyncSender<Result<(), FabricError>>,
    },
    Compact {
        snapshot: LedgerState,
        reply: mpsc::SyncSender<Result<(), FabricError>>,
    },
    Shutdown,
}

struct WalWorkerHandle {
    tx: SyncSender<WalWorkerMsg>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for WalWorkerHandle {
    fn drop(&mut self) {
        let _ = self.tx.try_send(WalWorkerMsg::Shutdown);
        if let Ok(mut guard) = self.join.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

#[derive(Clone)]
pub struct D1Ledger {
    pub(crate) state: SharedState<LedgerState>,
    tx_lock: Arc<Mutex<()>>,
    next_seq: Arc<AtomicU64>,
    catalog_epoch: Arc<AtomicU64>,
    store_epoch: Arc<AtomicU64>,
    metrics: Arc<PersistenceMetrics>,
    root_dir: Option<PathBuf>,
    wal_worker: Option<Arc<WalWorkerHandle>>,
    _dir_lock: Option<Arc<DiskFileLock>>,
}

impl Default for D1Ledger {
    fn default() -> Self {
        Self::new()
    }
}

impl D1Ledger {
    pub fn new() -> Self {
        let metrics = Arc::new(PersistenceMetrics::default());
        metrics
            .queue_cap
            .store(DEFAULT_WAL_QUEUE_CAP, Ordering::Relaxed);
        Self {
            state: SharedState::default(),
            tx_lock: Arc::new(Mutex::new(())),
            next_seq: Arc::new(AtomicU64::new(1)),
            catalog_epoch: Arc::new(AtomicU64::new(1)),
            store_epoch: Arc::new(AtomicU64::new(1)),
            metrics,
            root_dir: None,
            wal_worker: None,
            _dir_lock: None,
        }
    }

    pub fn open(root_dir: impl Into<PathBuf>) -> Result<Self, FabricError> {
        let dir = root_dir.into();
        fs::create_dir_all(&dir)
            .map_err(|e| FabricError::BadRequest(format!("failed to create ledger dir: {e}")))?;
        let dir_lock = Arc::new(acquire_lock_at(&dir.join("ledger.lock"), 5_000)?);

        let metrics = Arc::new(PersistenceMetrics::default());
        metrics
            .queue_cap
            .store(DEFAULT_WAL_QUEUE_CAP, Ordering::Relaxed);

        let snapshot_path = dir.join("ledger.snapshot.json");
        let snapshot_bak_path = dir.join("ledger.snapshot.json.bak");
        let wal_path = dir.join("ledger.wal.jsonl");

        let mut loaded_state = if snapshot_path.exists() {
            match fs::read_to_string(&snapshot_path)
                .ok()
                .and_then(|raw| serde_json::from_str::<LedgerState>(&raw).ok())
            {
                Some(s) => s,
                None if snapshot_bak_path.exists() => {
                    let raw_bak = fs::read_to_string(&snapshot_bak_path).map_err(|e| {
                        FabricError::Internal(format!("failed to read backup ledger snapshot: {e}"))
                    })?;
                    serde_json::from_str::<LedgerState>(&raw_bak).map_err(|e| {
                        FabricError::Internal(format!("corrupt backup ledger snapshot JSON: {e}"))
                    })?
                }
                None => {
                    return Err(FabricError::Internal(
                        "corrupt ledger snapshot JSON and no valid backup".to_string(),
                    ));
                }
            }
        } else {
            LedgerState::default()
        };

        // Rebuild transient indexes if missing
        for (id, order) in &loaded_state.orders {
            loaded_state
                .order_number_index
                .entry(order.order_number.clone())
                .or_insert_with(|| id.clone());
        }
        for (id, user) in &loaded_state.users {
            loaded_state
                .email_index
                .entry(user.email.to_ascii_lowercase())
                .or_insert_with(|| id.clone());
        }

        // Replay WAL with torn-tail truncation recovery
        let mut replayed = 0u64;
        if wal_path.exists() {
            let bytes = fs::read(&wal_path)
                .map_err(|e| FabricError::Internal(format!("failed to read ledger WAL: {e}")))?;
            let valid_utf8_len = match std::str::from_utf8(&bytes) {
                Ok(_) => bytes.len(),
                Err(e) => e.valid_up_to(),
            };
            let text = std::str::from_utf8(&bytes[..valid_utf8_len]).unwrap_or("");
            let mut last_good_end = 0usize;
            let mut offset = 0usize;

            for line in text.split_inclusive('\n') {
                let line_len = line.len();
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    offset += line_len;
                    last_good_end = offset;
                    continue;
                }
                if !line.ends_with('\n') {
                    // Torn tail without trailing newline
                    break;
                }
                match serde_json::from_str::<LedgerWalEntry>(trimmed) {
                    Ok(entry) => {
                        if entry.seq() > loaded_state.last_applied_seq {
                            entry.apply(&mut loaded_state);
                            replayed += 1;
                        }
                        offset += line_len;
                        last_good_end = offset;
                    }
                    Err(_) => {
                        // Torn/corrupted JSON tail
                        break;
                    }
                }
            }

            if last_good_end < bytes.len() {
                let torn = (bytes.len() - last_good_end) as u64;
                let file = OpenOptions::new()
                    .write(true)
                    .open(&wal_path)
                    .map_err(|e| {
                        FabricError::Internal(format!("failed to open WAL for truncate: {e}"))
                    })?;
                file.set_len(last_good_end as u64)
                    .and_then(|_| file.sync_all())
                    .map_err(|e| {
                        FabricError::Internal(format!("failed to truncate torn WAL tail: {e}"))
                    })?;
                metrics
                    .truncated_torn_tail_bytes
                    .store(torn, Ordering::Relaxed);
            }
            metrics
                .wal_bytes
                .store(last_good_end as u64, Ordering::Relaxed);
            metrics.wal_records.store(replayed, Ordering::Relaxed);
        }

        metrics.replayed_records.store(replayed, Ordering::Relaxed);
        let start_seq = loaded_state.last_applied_seq.saturating_add(1);
        metrics
            .authoritative_seq
            .store(loaded_state.last_applied_seq, Ordering::Relaxed);

        let worker = Self::spawn_wal_worker(wal_path, snapshot_path, Arc::clone(&metrics))?;

        Ok(Self {
            state: SharedState::new(loaded_state),
            tx_lock: Arc::new(Mutex::new(())),
            next_seq: Arc::new(AtomicU64::new(start_seq)),
            catalog_epoch: Arc::new(AtomicU64::new(1)),
            store_epoch: Arc::new(AtomicU64::new(1)),
            metrics,
            root_dir: Some(dir),
            wal_worker: Some(Arc::new(worker)),
            _dir_lock: Some(dir_lock),
        })
    }

    fn spawn_wal_worker(
        wal_path: PathBuf,
        snapshot_path: PathBuf,
        metrics: Arc<PersistenceMetrics>,
    ) -> Result<WalWorkerHandle, FabricError> {
        let (tx, rx) = mpsc::sync_channel::<WalWorkerMsg>(DEFAULT_WAL_QUEUE_CAP);
        let join = std::thread::Builder::new()
            .name("d1-wal-worker".to_string())
            .spawn(move || {
                // Keep WAL file handle open across commits to eliminate per-commit open/close syscalls.
                let mut wal_file: Option<fs::File> = None;
                while let Ok(msg) = rx.recv() {
                    let _ = metrics.queue_depth.fetch_update(
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                        |v| Some(v.saturating_sub(1)),
                    );
                    match msg {
                        WalWorkerMsg::Append { entry, reply } => {
                            let res = Self::write_wal_records(
                                &wal_path,
                                &mut wal_file,
                                std::slice::from_ref(&entry),
                                &metrics,
                            );
                            if res.is_err() {
                                wal_file = None;
                                metrics.worker_errors.fetch_add(1, Ordering::Relaxed);
                            }
                            let _ = reply.send(res);
                        }
                        WalWorkerMsg::AppendBatch { entries, reply } => {
                            let res = Self::write_wal_records(
                                &wal_path,
                                &mut wal_file,
                                &entries,
                                &metrics,
                            );
                            if res.is_err() {
                                wal_file = None;
                                metrics.worker_errors.fetch_add(1, Ordering::Relaxed);
                            }
                            let _ = reply.send(res);
                        }
                        WalWorkerMsg::Compact { snapshot, reply } => {
                            // Release persistent handle before truncating WAL during compaction.
                            wal_file = None;
                            let res = Self::compact_snapshot(
                                &wal_path,
                                &snapshot_path,
                                &snapshot,
                                &metrics,
                            );
                            if res.is_err() {
                                metrics.worker_errors.fetch_add(1, Ordering::Relaxed);
                            }
                            let _ = reply.send(res);
                        }
                        WalWorkerMsg::Shutdown => break,
                    }
                }
            })
            .map_err(|e| FabricError::Internal(format!("failed to spawn WAL worker: {e}")))?;

        Ok(WalWorkerHandle {
            tx,
            join: Mutex::new(Some(join)),
        })
    }

    fn write_wal_records(
        wal_path: &Path,
        wal_file: &mut Option<fs::File>,
        entries: &[LedgerWalEntry],
        metrics: &PersistenceMetrics,
    ) -> Result<(), FabricError> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut buf = Vec::with_capacity(entries.len().saturating_mul(256));
        for entry in entries {
            let line = serde_json::to_vec(entry).map_err(|e| {
                FabricError::Internal(format!("failed to serialize WAL entry: {e}"))
            })?;
            buf.extend_from_slice(&line);
            buf.push(b'\n');
        }

        let t0 = Instant::now();
        if wal_file.is_none() {
            let opened = OpenOptions::new()
                .create(true)
                .append(true)
                .open(wal_path)
                .map_err(|e| FabricError::Internal(format!("failed to open WAL: {e}")))?;
            *wal_file = Some(opened);
        }
        let file = wal_file.as_mut().expect("opened WAL file");
        file.write_all(&buf)
            .map_err(|e| FabricError::Internal(format!("failed to write WAL: {e}")))?;
        let t1 = Instant::now();
        file.sync_data()
            .map_err(|e| FabricError::Internal(format!("failed to fsync WAL: {e}")))?;
        let t2 = Instant::now();

        metrics
            .wal_append_us_total
            .fetch_add(t1.duration_since(t0).as_micros() as u64, Ordering::Relaxed);
        metrics
            .wal_sync_us_total
            .fetch_add(t2.duration_since(t1).as_micros() as u64, Ordering::Relaxed);
        metrics
            .wal_records
            .fetch_add(entries.len() as u64, Ordering::Relaxed);
        metrics
            .wal_bytes
            .fetch_add(buf.len() as u64, Ordering::Relaxed);
        Ok(())
    }

    fn compact_snapshot(
        wal_path: &Path,
        snapshot_path: &Path,
        snapshot: &LedgerState,
        metrics: &PersistenceMetrics,
    ) -> Result<(), FabricError> {
        metrics
            .compaction_in_progress
            .store(true, Ordering::Relaxed);
        let t0 = Instant::now();
        let mut pruned = snapshot.clone();
        let now = chrono::Utc::now();
        pruned.sessions.retain(|_, s| s.expires_at > now);
        pruned
            .carts
            .retain(|_, c| !c.items.is_empty() || c.promo_code.is_some());
        if pruned.committed_tx_outcomes.len() > 20_000 {
            let excess = pruned.committed_tx_outcomes.len() - 20_000;
            let keys: Vec<String> = pruned
                .committed_tx_outcomes
                .keys()
                .take(excess)
                .cloned()
                .collect();
            for k in keys {
                pruned.committed_tx_outcomes.remove(&k);
            }
        }
        let bytes = serde_json::to_vec_pretty(&pruned)
            .map_err(|e| FabricError::Internal(format!("failed to serialize snapshot: {e}")))?;
        let bak_path = snapshot_path.with_extension("json.bak");
        if snapshot_path.exists() {
            let _ = fs::copy(snapshot_path, &bak_path);
        }
        let res = atomic_write_file(snapshot_path, &bytes).and_then(|_| {
            if wal_path.exists() {
                let file = OpenOptions::new()
                    .write(true)
                    .open(wal_path)
                    .map_err(|e| FabricError::Internal(format!("failed to truncate WAL: {e}")))?;
                file.set_len(0).and_then(|_| file.sync_all()).map_err(|e| {
                    FabricError::Internal(format!("failed to sync truncated WAL: {e}"))
                })?;
            }
            metrics.wal_records.store(0, Ordering::Relaxed);
            metrics.wal_bytes.store(0, Ordering::Relaxed);
            metrics.compactions.fetch_add(1, Ordering::Relaxed);
            Ok(())
        });
        metrics
            .compaction_us_total
            .fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
        metrics
            .compaction_in_progress
            .store(false, Ordering::Relaxed);
        res
    }

    /// Executes a validated, durable ledger transaction:
    /// 1. Acquires `tx_lock` for serialized write validation.
    /// 2. Runs `plan(&LedgerState)` under `state.read()` to validate and build `(LedgerWalEntry, T)`.
    /// 3. Commits `LedgerWalEntry` durably to the WAL worker (append + fsync).
    /// 4. Applies the entry to `state.write()` and triggers compaction if threshold reached.
    pub fn commit<F, T>(&self, plan: F) -> Result<T, FabricError>
    where
        F: FnOnce(&LedgerState, u64) -> Result<(LedgerWalEntry, T), FabricError>,
    {
        let start = Instant::now();
        let _tx_guard = self
            .tx_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
        let (entry, output) = {
            let guard = self.state.read();
            plan(&guard, seq)?
        };

        if let Some(ref worker) = self.wal_worker {
            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
            let msg = WalWorkerMsg::Append {
                entry: entry.clone(),
                reply: reply_tx,
            };
            match worker.tx.try_send(msg) {
                Ok(()) => {}
                Err(TrySendError::Full(msg)) => {
                    self.metrics
                        .rejected_queue_full
                        .fetch_add(1, Ordering::Relaxed);
                    let _ = msg;
                    return Err(FabricError::Conflict(
                        "WAL commit queue full; retry shortly".to_string(),
                    ));
                }
                Err(TrySendError::Disconnected(_)) => {
                    return Err(FabricError::Internal("WAL worker disconnected".to_string()));
                }
            }
            self.metrics.queue_depth.fetch_add(1, Ordering::Relaxed);
            reply_rx
                .recv_timeout(Duration::from_millis(DEFAULT_WAL_QUEUE_TIMEOUT_MS))
                .map_err(|_| {
                    self.metrics
                        .rejected_timeout
                        .fetch_add(1, Ordering::Relaxed);
                    FabricError::Internal("WAL commit timed out".to_string())
                })??;
        }

        let maybe_snapshot = {
            let mut guard = self.state.write();
            entry.apply(&mut guard);
            self.bump_epochs_for_entry(&entry);
            if self.wal_worker.is_some()
                && !self.metrics.compaction_in_progress.load(Ordering::Relaxed)
                && self.metrics.wal_records.load(Ordering::Relaxed)
                    >= DEFAULT_WAL_COMPACTION_THRESHOLD as u64
            {
                guard.compacted_seq = guard.last_applied_seq;
                Some(guard.clone())
            } else {
                None
            }
        };

        drop(_tx_guard);

        self.metrics.authoritative_seq.store(seq, Ordering::Relaxed);
        let elapsed_us = start.elapsed().as_micros() as u64;
        self.metrics
            .last_commit_latency_us
            .store(elapsed_us, Ordering::Relaxed);
        self.metrics
            .commit_latency_us_total
            .fetch_add(elapsed_us, Ordering::Relaxed);
        let prev_ewma = self.metrics.ewma_commit_us.load(Ordering::Relaxed);
        let new_ewma = if prev_ewma == 0 {
            elapsed_us
        } else {
            (prev_ewma * 7 + elapsed_us) / 8
        };
        self.metrics
            .ewma_commit_us
            .store(new_ewma, Ordering::Relaxed);

        // Trigger non-blocking background compaction outside tx_lock
        if let (Some(worker), Some(snapshot)) = (&self.wal_worker, maybe_snapshot) {
            let (reply_tx, _reply_rx) = mpsc::sync_channel(1);
            let _ = worker.tx.try_send(WalWorkerMsg::Compact {
                snapshot,
                reply: reply_tx,
            });
        }

        Ok(output)
    }

    /// Commits a multi-entry WAL batch atomically in a single `write_all` + single `sync_data()`
    /// (`O(1)` fsyncs instead of `O(N)` fsyncs) while preserving strict sequential `seq` ordering.
    pub fn commit_batch<F, T>(&self, plan: F) -> Result<T, FabricError>
    where
        F: FnOnce(&LedgerState, u64) -> Result<(Vec<LedgerWalEntry>, T), FabricError>,
    {
        let start = Instant::now();
        let _tx_guard = self
            .tx_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let base_seq = self.next_seq.load(Ordering::SeqCst);
        let (entries, output) = {
            let guard = self.state.read();
            plan(&guard, base_seq)?
        };
        if entries.is_empty() {
            return Ok(output);
        }
        let last_seq = entries
            .iter()
            .map(LedgerWalEntry::seq)
            .max()
            .unwrap_or(base_seq);
        self.next_seq
            .store(last_seq.saturating_add(1), Ordering::SeqCst);

        if let Some(ref worker) = self.wal_worker {
            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
            let msg = WalWorkerMsg::AppendBatch {
                entries: entries.clone(),
                reply: reply_tx,
            };
            match worker.tx.try_send(msg) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    self.metrics
                        .rejected_queue_full
                        .fetch_add(1, Ordering::Relaxed);
                    return Err(FabricError::Conflict(
                        "WAL commit queue full; retry shortly".to_string(),
                    ));
                }
                Err(TrySendError::Disconnected(_)) => {
                    return Err(FabricError::Internal("WAL worker disconnected".to_string()));
                }
            }
            self.metrics.queue_depth.fetch_add(1, Ordering::Relaxed);
            reply_rx
                .recv_timeout(Duration::from_millis(DEFAULT_WAL_QUEUE_TIMEOUT_MS))
                .map_err(|_| {
                    self.metrics
                        .rejected_timeout
                        .fetch_add(1, Ordering::Relaxed);
                    FabricError::Internal("WAL batch commit timed out".to_string())
                })??;
        }

        let maybe_snapshot = {
            let mut guard = self.state.write();
            for entry in &entries {
                entry.apply(&mut guard);
                self.bump_epochs_for_entry(entry);
            }
            if self.wal_worker.is_some()
                && !self.metrics.compaction_in_progress.load(Ordering::Relaxed)
                && self.metrics.wal_records.load(Ordering::Relaxed)
                    >= DEFAULT_WAL_COMPACTION_THRESHOLD as u64
            {
                guard.compacted_seq = guard.last_applied_seq;
                Some(guard.clone())
            } else {
                None
            }
        };

        drop(_tx_guard);

        self.metrics
            .authoritative_seq
            .store(last_seq, Ordering::Relaxed);
        let elapsed_us = start.elapsed().as_micros() as u64;
        self.metrics
            .last_commit_latency_us
            .store(elapsed_us, Ordering::Relaxed);
        self.metrics
            .commit_latency_us_total
            .fetch_add(elapsed_us, Ordering::Relaxed);
        let prev_ewma = self.metrics.ewma_commit_us.load(Ordering::Relaxed);
        let new_ewma = if prev_ewma == 0 {
            elapsed_us
        } else {
            (prev_ewma * 7 + elapsed_us) / 8
        };
        self.metrics
            .ewma_commit_us
            .store(new_ewma, Ordering::Relaxed);

        if let (Some(worker), Some(snapshot)) = (&self.wal_worker, maybe_snapshot) {
            let (reply_tx, _reply_rx) = mpsc::sync_channel(1);
            let _ = worker.tx.try_send(WalWorkerMsg::Compact {
                snapshot,
                reply: reply_tx,
            });
        }

        Ok(output)
    }

    fn bump_epochs_for_entry(&self, entry: &LedgerWalEntry) {
        match entry {
            LedgerWalEntry::UpdateStoreConfig { .. } => {
                self.store_epoch.fetch_add(1, Ordering::AcqRel);
                self.catalog_epoch.fetch_add(1, Ordering::AcqRel);
            }
            LedgerWalEntry::UpsertProduct { .. }
            | LedgerWalEntry::DeleteProduct { .. }
            | LedgerWalEntry::RecordCheckout { .. }
            | LedgerWalEntry::CancelOrderRestoreStock { .. } => {
                self.catalog_epoch.fetch_add(1, Ordering::AcqRel);
            }
            _ => {}
        }
    }

    pub fn catalog_epoch(&self) -> u64 {
        self.catalog_epoch.load(Ordering::Acquire)
    }

    pub fn store_epoch(&self) -> u64 {
        self.store_epoch.load(Ordering::Acquire)
    }

    pub fn read_state<F, T>(&self, f: F) -> T
    where
        F: FnOnce(&LedgerState) -> T,
    {
        let guard = self.state.read();
        f(&guard)
    }

    pub fn force_compact(&self) -> Result<(), FabricError> {
        let Some(ref worker) = self.wal_worker else {
            return Ok(());
        };
        let _tx_guard = self
            .tx_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let snapshot = {
            let mut guard = self.state.write();
            guard.compacted_seq = guard.last_applied_seq;
            guard.clone()
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        worker
            .tx
            .send(WalWorkerMsg::Compact {
                snapshot,
                reply: reply_tx,
            })
            .map_err(|_| FabricError::Internal("WAL worker unavailable".to_string()))?;
        reply_rx
            .recv_timeout(Duration::from_millis(5_000))
            .map_err(|_| FabricError::Internal("compaction timed out".to_string()))?
    }

    pub fn persistence_stats(&self) -> PersistenceStats {
        let mode = if self.root_dir.is_some() {
            "wal_and_snapshot_fsync"
        } else {
            "in_memory"
        };
        self.metrics.snapshot(mode)
    }

    pub fn root_dir(&self) -> Option<&Path> {
        self.root_dir.as_deref()
    }
}

pub fn generate_order_number() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    let suffix = &Uuid::new_v4().simple().to_string()[..6].to_ascii_uppercase();
    format!("ORD-{}-{}", ts % 100_000, suffix)
}
