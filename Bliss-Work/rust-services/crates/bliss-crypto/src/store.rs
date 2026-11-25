//! Where wrapped DEKs live (`org_keys`), as seen by the [`Cryptor`](crate::Cryptor).
//!
//! The trait mirrors, one for one, the SQL the Python `Cryptor` runs, so the
//! Postgres implementation is a transliteration and the `Cryptor`'s transaction
//! behaviour can be tested against an in-memory store that honours the same rules
//! (read-your-writes, locks held until the transaction ends, rollback discards).

use std::future::Future;

use crate::error::StoreError;

/// Identity of a transaction, unique for the life of the process.
pub type TxId = u64;

/// Called exactly once when the transaction ends: `true` = committed, `false` =
/// rolled back (explicitly, or by being dropped without a commit).
pub type SettleHook = Box<dyn FnOnce(bool) + Send + 'static>;

pub trait DekStore: Send + Sync + 'static {
    /// The caller's connection or transaction handle.
    type Ctx: Send;

    /// Newest non-retired `(key_version, wrapped_dek)`:
    /// `SELECT ... WHERE org_id = $1 AND retired_at IS NULL ORDER BY key_version DESC LIMIT 1`.
    fn current(
        &self,
        ctx: &mut Self::Ctx,
        org: &str,
    ) -> impl Future<Output = Result<Option<(i64, Vec<u8>)>, StoreError>> + Send;

    /// `SELECT wrapped_dek ... WHERE org_id = $1 AND key_version = $2` (retired or not).
    fn by_version(
        &self,
        ctx: &mut Self::Ctx,
        org: &str,
        version: i64,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, StoreError>> + Send;

    /// `SELECT COALESCE(MAX(key_version), 0) ... WHERE org_id = $1`.
    fn max_version(
        &self,
        ctx: &mut Self::Ctx,
        org: &str,
    ) -> impl Future<Output = Result<i64, StoreError>> + Send;

    /// `SELECT pg_advisory_xact_lock(hashtext('org_dek_rotate:' || org))`: serialises
    /// first-key creation and rotation across replicas; held until the transaction ends.
    fn lock_org(
        &self,
        ctx: &mut Self::Ctx,
        org: &str,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// `INSERT ... ON CONFLICT (org_id, key_version) DO NOTHING`.
    fn insert_if_absent(
        &self,
        ctx: &mut Self::Ctx,
        org: &str,
        version: i64,
        wrapped: &[u8],
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Plain `INSERT` (a rotation must ERROR, not silently no-op, if its computed
    /// version already exists).
    fn insert_new(
        &self,
        ctx: &mut Self::Ctx,
        org: &str,
        version: i64,
        wrapped: &[u8],
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// `UPDATE org_keys SET retired_at = now() WHERE ... AND retired_at IS NULL`.
    fn retire(
        &self,
        ctx: &mut Self::Ctx,
        org: &str,
        version: i64,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Register `hook` to run when the transaction behind `ctx` ends, and return that
    /// transaction's id. `None` means the end of this transaction cannot be observed
    /// (e.g. a bare pooled connection): the hook is dropped unrun and a freshly
    /// generated key is then not cached at all.
    fn on_settle(&self, ctx: &mut Self::Ctx, hook: SettleHook) -> Option<TxId>;

    /// The id of the transaction behind `ctx`, if it has one.
    fn tx_id(&self, ctx: &Self::Ctx) -> Option<TxId>;
}

#[cfg(any(test, feature = "test-support"))]
pub mod memory {
    //! An in-memory, transactional [`DekStore`]. Models the rules that matter to the
    //! `Cryptor`: a transaction sees its own writes and other transactions' COMMITTED
    //! rows (READ COMMITTED), a rollback discards everything, and `lock_org` blocks
    //! other transactions until this one ends.

    use std::collections::{BTreeMap, HashMap};
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};

    use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

    use super::{DekStore, SettleHook, TxId};
    use crate::error::StoreError;

    #[derive(Clone)]
    struct Row {
        wrapped: Vec<u8>,
        retired: bool,
    }

    #[derive(Default)]
    struct Committed {
        rows: BTreeMap<(String, i64), Row>,
    }

    #[derive(Default)]
    pub struct MemoryDekStore {
        committed: Arc<Mutex<Committed>>,
        locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
        next_tx: AtomicU64,
        reads: AtomicUsize,
        fail: AtomicBool,
        locks_taken: Mutex<Vec<String>>,
        observable: AtomicBool,
    }

    pub struct MemTx {
        id: TxId,
        committed: Arc<Mutex<Committed>>,
        pending: BTreeMap<(String, i64), Row>,
        retired: Vec<(String, i64)>,
        hooks: Vec<SettleHook>,
        guards: Vec<OwnedMutexGuard<()>>,
        locked: Vec<String>,
        observable: bool,
        done: bool,
    }

    impl MemoryDekStore {
        pub fn new() -> Self {
            let s = Self::default();
            s.observable.store(true, Ordering::SeqCst);
            s
        }

        pub fn begin(&self) -> MemTx {
            MemTx {
                id: self.next_tx.fetch_add(1, Ordering::SeqCst) + 1,
                committed: self.committed.clone(),
                pending: BTreeMap::new(),
                retired: Vec::new(),
                hooks: Vec::new(),
                guards: Vec::new(),
                locked: Vec::new(),
                observable: self.observable.load(Ordering::SeqCst),
                done: false,
            }
        }

        /// A transaction whose end cannot be observed (like a bare pooled connection).
        pub fn begin_unobservable(&self) -> MemTx {
            let mut tx = self.begin();
            tx.observable = false;
            tx
        }

        /// Number of `current`/`by_version` reads served (to prove the cache works).
        pub fn reads(&self) -> usize {
            self.reads.load(Ordering::SeqCst)
        }

        /// Make every store call fail (to prove errors propagate and nothing is cached).
        pub fn set_failing(&self, failing: bool) {
            self.fail.store(failing, Ordering::SeqCst);
        }

        /// Advisory-lock keys requested so far, in order.
        pub fn locks_taken(&self) -> Vec<String> {
            self.locks_taken
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        /// Committed rows for an org: `(version, retired)`.
        pub fn rows(&self, org: &str) -> Vec<(i64, bool)> {
            let c = self
                .committed
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            c.rows
                .iter()
                .filter(|((o, _), _)| o == org)
                .map(|((_, v), r)| (*v, r.retired))
                .collect()
        }

        /// Committed rows with their wrapped DEKs: `(version, retired, wrapped)`.
        pub fn export(&self, org: &str) -> Vec<(i64, bool, Vec<u8>)> {
            let c = self
                .committed
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            c.rows
                .iter()
                .filter(|((o, _), _)| o == org)
                .map(|((_, v), r)| (*v, r.retired, r.wrapped.clone()))
                .collect()
        }

        /// Crypto-shred: delete every committed row for the org.
        pub fn delete_org(&self, org: &str) {
            self.committed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .rows
                .retain(|(o, _), _| o != org);
        }

        fn check(&self) -> Result<(), StoreError> {
            if self.fail.load(Ordering::SeqCst) {
                Err(StoreError("injected store failure".into()))
            } else {
                Ok(())
            }
        }
    }

    impl MemTx {
        /// Make this transaction's writes visible and run its hooks with `true`.
        pub fn commit(mut self) {
            {
                let mut c = self
                    .committed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                for ((o, v), row) in std::mem::take(&mut self.pending) {
                    c.rows.entry((o, v)).or_insert(row);
                }
                for key in std::mem::take(&mut self.retired) {
                    if let Some(r) = c.rows.get_mut(&key) {
                        r.retired = true;
                    }
                }
            }
            self.finish(true);
        }

        pub fn rollback(mut self) {
            self.finish(false);
        }

        fn finish(&mut self, committed: bool) {
            self.done = true;
            self.pending.clear();
            self.retired.clear();
            // Locks are released only after the outcome is visible.
            for hook in std::mem::take(&mut self.hooks) {
                hook(committed);
            }
            self.guards.clear();
        }
    }

    impl Drop for MemTx {
        fn drop(&mut self) {
            if !self.done {
                self.finish(false); // dropped without commit == rollback
            }
        }
    }

    impl DekStore for MemoryDekStore {
        type Ctx = MemTx;

        async fn current(
            &self,
            tx: &mut MemTx,
            org: &str,
        ) -> Result<Option<(i64, Vec<u8>)>, StoreError> {
            self.check()?;
            self.reads.fetch_add(1, Ordering::SeqCst);
            let c = self
                .committed
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut best: Option<(i64, Vec<u8>)> = None;
            let mut consider = |v: i64, row: &Row, retired_here: bool| {
                if !row.retired && !retired_here && best.as_ref().is_none_or(|(bv, _)| v > *bv) {
                    best = Some((v, row.wrapped.clone()));
                }
            };
            for ((o, v), row) in &c.rows {
                if o == org {
                    consider(
                        *v,
                        row,
                        tx.retired.iter().any(|(ro, rv)| ro == o && rv == v),
                    );
                }
            }
            for ((o, v), row) in &tx.pending {
                if o == org {
                    consider(*v, row, false);
                }
            }
            Ok(best)
        }

        async fn by_version(
            &self,
            tx: &mut MemTx,
            org: &str,
            version: i64,
        ) -> Result<Option<Vec<u8>>, StoreError> {
            self.check()?;
            self.reads.fetch_add(1, Ordering::SeqCst);
            let key = (org.to_owned(), version);
            if let Some(r) = tx.pending.get(&key) {
                return Ok(Some(r.wrapped.clone()));
            }
            let c = self
                .committed
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            Ok(c.rows.get(&key).map(|r| r.wrapped.clone()))
        }

        async fn max_version(&self, tx: &mut MemTx, org: &str) -> Result<i64, StoreError> {
            self.check()?;
            let c = self
                .committed
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let committed_max = c
                .rows
                .keys()
                .filter(|(o, _)| o == org)
                .map(|(_, v)| *v)
                .max()
                .unwrap_or(0);
            let pending_max = tx
                .pending
                .keys()
                .filter(|(o, _)| o == org)
                .map(|(_, v)| *v)
                .max()
                .unwrap_or(0);
            Ok(committed_max.max(pending_max))
        }

        async fn lock_org(&self, tx: &mut MemTx, org: &str) -> Result<(), StoreError> {
            self.check()?;
            self.locks_taken
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(format!("org_dek_rotate:{org}"));
            let lock = self
                .locks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(org.to_owned())
                .or_default()
                .clone();
            // Re-entrant within one transaction (pg_advisory_xact_lock is): take it once per org.
            if !tx.locked.iter().any(|o| o == org) {
                tx.guards.push(lock.lock_owned().await);
                tx.locked.push(org.to_owned());
            }
            Ok(())
        }

        async fn insert_if_absent(
            &self,
            tx: &mut MemTx,
            org: &str,
            version: i64,
            wrapped: &[u8],
        ) -> Result<(), StoreError> {
            self.check()?;
            let key = (org.to_owned(), version);
            let exists = tx.pending.contains_key(&key)
                || self
                    .committed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .rows
                    .contains_key(&key);
            if !exists {
                tx.pending.insert(
                    key,
                    Row {
                        wrapped: wrapped.to_vec(),
                        retired: false,
                    },
                );
            }
            Ok(())
        }

        async fn insert_new(
            &self,
            tx: &mut MemTx,
            org: &str,
            version: i64,
            wrapped: &[u8],
        ) -> Result<(), StoreError> {
            self.check()?;
            let key = (org.to_owned(), version);
            if tx.pending.contains_key(&key)
                || self
                    .committed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .rows
                    .contains_key(&key)
            {
                return Err(StoreError(
                    "duplicate key value violates unique constraint \"org_keys_pkey\"".into(),
                ));
            }
            tx.pending.insert(
                key,
                Row {
                    wrapped: wrapped.to_vec(),
                    retired: false,
                },
            );
            Ok(())
        }

        async fn retire(&self, tx: &mut MemTx, org: &str, version: i64) -> Result<(), StoreError> {
            self.check()?;
            let key = (org.to_owned(), version);
            if let Some(r) = tx.pending.get_mut(&key) {
                r.retired = true;
            } else {
                tx.retired.push(key);
            }
            Ok(())
        }

        fn on_settle(&self, tx: &mut MemTx, hook: SettleHook) -> Option<TxId> {
            if !tx.observable {
                return None;
            }
            tx.hooks.push(hook);
            Some(tx.id)
        }

        fn tx_id(&self, tx: &MemTx) -> Option<TxId> {
            tx.observable.then_some(tx.id)
        }
    }
}
