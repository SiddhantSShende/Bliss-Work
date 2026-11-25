//! The transparent column encryptor: per-org DEK management on top of a
//! [`KekProvider`] and a [`DekStore`].
//!
//! A port of the Python `Cryptor` with its behaviours intact:
//!
//! * DEKs are cached per `(org, version)` for `cache_ttl`; a cold lookup for one org
//!   is single-flight (a cache stampede must not become N Vault calls).
//! * **A DEK generated or rotated inside a transaction is cached only on COMMIT.**
//!   Until then it serves only that transaction; on rollback it is dropped. Caching
//!   it at once (as the original once did) meant a rollback removed the `org_keys`
//!   row but not the key, so writes were encrypted under a key that existed nowhere
//!   in the database and became unreadable when the cache expired.
//! * First-key creation and rotation take the same `pg_advisory_xact_lock` key, so
//!   two replicas cannot both write `key_version = 1` or both rotate to `n + 1`.
//! * Rotation is lazy: old ciphertext keeps decrypting through its embedded version.
//! * Deleting an org's rows crypto-shreds it; [`Cryptor::purge_org`] then drops the
//!   in-process copies.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Mutex as AsyncMutex;
use tokio::time::Instant;

use crate::blind::blind_index;
use crate::envelope::{self, Parsed};
use crate::error::CryptoError;
use crate::kek::KekProvider;
use crate::key::{BlindIndexKey, Dek};
use crate::metrics::{MissGuard, record_lookup};
use crate::store::{DekStore, TxId};

/// Default DEK cache TTL (`DATA_DEK_CACHE_TTL_SECONDS`).
pub const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(300);

#[derive(Default)]
struct State {
    /// (org, version) -> (dek, expiry)
    dek_cache: HashMap<(String, i64), (Dek, Instant)>,
    /// org -> (dek, version, expiry): the key new writes use.
    current: HashMap<String, (Dek, i64, Instant)>,
    /// org -> (transaction, dek, version): generated in a transaction that has not ended.
    provisional: HashMap<String, (TxId, Dek, i64)>,
}

struct Shared {
    state: Mutex<State>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Cryptor<K: KekProvider, S: DekStore> {
    kek: K,
    store: S,
    bidx_key: BlindIndexKey,
    ttl: Duration,
    shared: Arc<Shared>,
    locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
}

impl<K: KekProvider, S: DekStore> Cryptor<K, S> {
    pub fn new(kek: K, store: S, blind_index_key: BlindIndexKey, cache_ttl: Duration) -> Self {
        Self {
            kek,
            store,
            bidx_key: blind_index_key,
            ttl: cache_ttl,
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
            }),
            locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn kek(&self) -> &K {
        &self.kek
    }

    /// Pure (no DB, no DEK), so usable before an org context exists (login).
    pub fn blind_index(&self, value: &str) -> [u8; 32] {
        blind_index(&self.bidx_key, value)
    }

    // ── encrypt / decrypt ───────────────────────────────────────────────────

    /// `None` in, `None` out.
    pub async fn encrypt(
        &self,
        ctx: &mut S::Ctx,
        org_id: &str,
        plaintext: Option<&str>,
    ) -> Result<Option<Vec<u8>>, CryptoError> {
        let Some(plaintext) = plaintext else {
            return Ok(None);
        };
        let (dek, version) = self.current_dek(ctx, org_id).await?;
        envelope::seal(&dek, org_id, version, plaintext).map(Some)
    }

    /// `None` in, `None` out. Header problems are reported before any DEK is fetched.
    pub async fn decrypt(
        &self,
        ctx: &mut S::Ctx,
        org_id: &str,
        blob: Option<&[u8]>,
    ) -> Result<Option<String>, CryptoError> {
        let Some(blob) = blob else { return Ok(None) };
        let parsed = envelope::parse(blob)?;
        let dek = self
            .dek_for_version(ctx, org_id, i64::from(parsed.version))
            .await?;
        envelope::open(&dek, org_id, &parsed).map(Some)
    }

    /// The key version embedded in a ciphertext, without decrypting it.
    pub fn peek_version(&self, blob: Option<&[u8]>) -> Result<Option<u16>, CryptoError> {
        blob.map(envelope::peek_version).transpose()
    }

    /// Make sure every version in `versions` is in the cache, fetching what is not.
    /// Call before releasing the connection and then using [`decrypt_batch_cached`](Self::decrypt_batch_cached).
    pub async fn warm_dek_versions(
        &self,
        ctx: &mut S::Ctx,
        org_id: &str,
        versions: &[i64],
    ) -> Result<(), CryptoError> {
        for v in versions {
            self.dek_for_version(ctx, org_id, *v).await?;
        }
        Ok(())
    }

    /// Connection-free batch decrypt for one org. Every version referenced must already
    /// be warm; a cold cache is an error rather than a database read.
    pub fn decrypt_batch_cached(
        &self,
        org_id: &str,
        blobs: &[Option<&[u8]>],
    ) -> Result<Vec<Option<String>>, CryptoError> {
        let now = Instant::now();
        let mut out = Vec::with_capacity(blobs.len());
        for blob in blobs {
            let Some(blob) = blob else {
                out.push(None);
                continue;
            };
            let parsed: Parsed<'_> = envelope::parse(blob)?;
            let version = i64::from(parsed.version);
            let dek = {
                let st = self.shared.lock();
                match st.dek_cache.get(&(org_id.to_owned(), version)) {
                    Some((dek, expiry)) if *expiry > now => dek.clone(),
                    _ => {
                        return Err(CryptoError::DekNotWarm {
                            org: org_id.to_owned(),
                            version,
                        });
                    }
                }
            };
            out.push(Some(envelope::open(&dek, org_id, &parsed)?));
        }
        Ok(out)
    }

    // ── DEK management ──────────────────────────────────────────────────────

    fn org_lock(&self, org: &str) -> Arc<AsyncMutex<()>> {
        self.locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(org.to_owned())
            .or_default()
            .clone()
    }

    fn cached_current(&self, org: &str, now: Instant) -> Option<(Dek, i64)> {
        let st = self.shared.lock();
        st.current
            .get(org)
            .filter(|(_, _, expiry)| *expiry > now)
            .map(|(d, v, _)| (d.clone(), *v))
    }

    fn provisional_for(&self, ctx: &S::Ctx, org: &str, version: Option<i64>) -> Option<(Dek, i64)> {
        let tx = self.store.tx_id(ctx)?;
        let st = self.shared.lock();
        let (held_tx, dek, v) = st.provisional.get(org)?;
        (*held_tx == tx && version.is_none_or(|want| want == *v)).then(|| (dek.clone(), *v))
    }

    async fn current_dek(&self, ctx: &mut S::Ctx, org: &str) -> Result<(Dek, i64), CryptoError> {
        let start = Instant::now();
        if let Some(hit) = self.cached_current(org, start) {
            record_lookup(true, start.into_std());
            return Ok(hit);
        }
        // A key THIS transaction created a moment ago is not committed, so it is in no
        // cache; no org_keys read or unwrap happens on this path, so it is a hit.
        if let Some(hit) = self.provisional_for(ctx, org, None) {
            record_lookup(true, start.into_std());
            return Ok(hit);
        }
        let lock = self.org_lock(org);
        let _single_flight = lock.lock().await; // avoid a cold-cache stampede
        if let Some(hit) = self.cached_current(org, Instant::now()) {
            record_lookup(true, start.into_std());
            return Ok(hit);
        }
        // A genuine miss from here, recorded on every exit path (including errors).
        let _miss = MissGuard(start.into_std());
        match self.store.current(ctx, org).await? {
            None => {
                let (dek, version) = self.generate_dek(ctx, org).await?;
                self.keep_until_commit(ctx, org, &dek, version);
                Ok((dek, version))
            }
            Some((version, wrapped)) => {
                let dek = self.kek.unwrap(org, &wrapped, version).await?;
                let expiry = Instant::now() + self.ttl;
                let mut st = self.shared.lock();
                st.current
                    .insert(org.to_owned(), (dek.clone(), version, expiry));
                st.dek_cache
                    .insert((org.to_owned(), version), (dek.clone(), expiry));
                Ok((dek, version))
            }
        }
    }

    async fn dek_for_version(
        &self,
        ctx: &mut S::Ctx,
        org: &str,
        version: i64,
    ) -> Result<Dek, CryptoError> {
        let start = Instant::now();
        let cached = {
            let st = self.shared.lock();
            st.dek_cache
                .get(&(org.to_owned(), version))
                .filter(|(_, expiry)| *expiry > start)
                .map(|(dek, _)| dek.clone())
        };
        if let Some(dek) = cached {
            record_lookup(true, start.into_std());
            return Ok(dek);
        }
        if let Some((dek, _)) = self.provisional_for(ctx, org, Some(version)) {
            record_lookup(true, start.into_std());
            return Ok(dek);
        }
        let _miss = MissGuard(start.into_std());
        let Some(wrapped) = self.store.by_version(ctx, org, version).await? else {
            return Err(CryptoError::NoDek {
                org: org.to_owned(),
                version,
            });
        };
        let dek = self.kek.unwrap(org, &wrapped, version).await?;
        self.shared.lock().dek_cache.insert(
            (org.to_owned(), version),
            (dek.clone(), Instant::now() + self.ttl),
        );
        Ok(dek)
    }

    /// Hold a DEK this call just generated until the caller's transaction ends.
    fn keep_until_commit(&self, ctx: &mut S::Ctx, org: &str, dek: &Dek, version: i64) {
        let (shared, ttl) = (self.shared.clone(), self.ttl);
        let (org_owned, dek_owned) = (org.to_owned(), dek.clone());
        let Some(tx) = self.store.tx_id(ctx) else {
            return;
        };
        self.shared
            .lock()
            .provisional
            .insert(org.to_owned(), (tx, dek.clone(), version));
        let hook_org = org_owned.clone();
        let registered = self.store.on_settle(
            ctx,
            Box::new(move |committed| {
                let mut st = shared.lock();
                if st
                    .provisional
                    .get(&hook_org)
                    .is_some_and(|(t, _, _)| *t == tx)
                {
                    st.provisional.remove(&hook_org);
                }
                if committed {
                    let expiry = Instant::now() + ttl;
                    st.current
                        .insert(hook_org.clone(), (dek_owned.clone(), version, expiry));
                    st.dek_cache
                        .insert((hook_org, version), (dek_owned, expiry));
                }
            }),
        );
        if registered.is_none() {
            // The end of this transaction cannot be observed: do not cache the key at all.
            let mut st = self.shared.lock();
            if st
                .provisional
                .get(&org_owned)
                .is_some_and(|(t, _, _)| *t == tx)
            {
                st.provisional.remove(&org_owned);
            }
        }
    }

    /// An org's FIRST DEK (`key_version` 1); reached only when no live row exists.
    async fn generate_dek(&self, ctx: &mut S::Ctx, org: &str) -> Result<(Dek, i64), CryptoError> {
        // Same advisory-lock key as rotate_dek: without it the two paths could both
        // write version 1 on different replicas, and rotate's plain INSERT would fail.
        self.store.lock_org(ctx, org).await?;
        let dek = Dek::generate()?;
        let version = 1;
        let (wrapped, _kek_version) = self.kek.wrap(org, &dek).await?;
        self.store
            .insert_if_absent(ctx, org, version, &wrapped)
            .await?;
        // Re-read to win any race: another transaction may have inserted the canonical row.
        match self.store.by_version(ctx, org, version).await? {
            None => Ok((dek, version)), // our INSERT is in flight in this same transaction
            Some(row) => Ok((self.kek.unwrap(org, &row, version).await?, version)),
        }
    }

    /// Rotate: create a new generation and retire the current one. LAZY - existing
    /// ciphertext keeps decrypting through its embedded version; only new writes use
    /// the new key. Returns `(old_version, new_version)` (`old_version` is 0 for an org
    /// that had no key). The process-local mutex only avoids redundant work; the
    /// advisory lock is the cross-replica correctness boundary.
    pub async fn rotate_dek(&self, ctx: &mut S::Ctx, org: &str) -> Result<(i64, i64), CryptoError> {
        let lock = self.org_lock(org);
        let _guard = lock.lock().await;
        self.store.lock_org(ctx, org).await?;
        let cur = self.store.current(ctx, org).await?;
        let max_version = self.store.max_version(ctx, org).await?;
        let old_version = cur.as_ref().map_or(0, |(v, _)| *v);
        let new_version = max_version + 1;
        let new_dek = Dek::generate()?;
        let (wrapped, _) = self.kek.wrap(org, &new_dek).await?;
        self.store
            .insert_new(ctx, org, new_version, &wrapped)
            .await?;
        if cur.is_some() {
            self.store.retire(ctx, org, old_version).await?;
        }
        // Publish to the caches only on commit: a rolled-back rotation must leave
        // `current` exactly as it was.
        self.keep_until_commit(ctx, org, &new_dek, new_version);
        Ok((old_version, new_version))
    }

    /// Drop every cached plaintext DEK held for `org`. Call after its `org_keys` rows
    /// have been durably deleted, so the keys stop being usable from this process's
    /// memory at once rather than lingering until the TTL.
    pub fn purge_org(&self, org: &str) {
        let mut st = self.shared.lock();
        st.current.remove(org);
        st.dek_cache.retain(|(o, _), _| o != org);
        st.provisional.remove(org);
    }

    #[cfg(test)]
    fn seed_current(&self, org: &str, dek: Dek, version: i64) {
        self.shared.lock().current.insert(
            org.to_owned(),
            (dek, version, Instant::now() + Duration::from_secs(9999)),
        );
    }

    #[cfg(test)]
    fn cache_sizes(&self) -> (usize, usize, usize) {
        let st = self.shared.lock();
        (st.current.len(), st.dek_cache.len(), st.provisional.len())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::kek::DevKekProvider;
    use crate::store::memory::{MemTx, MemoryDekStore};

    const ORG: &str = "11111111-1111-1111-1111-111111111111";
    const ORG2: &str = "22222222-2222-2222-2222-222222222222";
    const SALT: &[u8] = b"unit-test-salt-0123456789abcdef";

    /// A KEK that counts calls (to prove caching and single-flight).
    struct Counting {
        inner: DevKekProvider,
        wraps: AtomicUsize,
        unwraps: AtomicUsize,
    }

    impl Counting {
        fn new(passphrase: &str) -> Self {
            Self {
                inner: DevKekProvider::new(passphrase, SALT, 1).unwrap(),
                wraps: 0.into(),
                unwraps: 0.into(),
            }
        }
    }

    impl KekProvider for Counting {
        async fn wrap(&self, org: &str, dek: &Dek) -> Result<(Vec<u8>, i64), CryptoError> {
            self.wraps.fetch_add(1, Ordering::SeqCst);
            self.inner.wrap(org, dek).await
        }
        async fn unwrap(
            &self,
            org: &str,
            wrapped: &[u8],
            version: i64,
        ) -> Result<Dek, CryptoError> {
            self.unwraps.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await; // let concurrent callers interleave
            self.inner.unwrap(org, wrapped, version).await
        }
    }

    type TestCryptor = Cryptor<Counting, MemoryDekStore>;

    fn cryptor() -> TestCryptor {
        cryptor_ttl(DEFAULT_CACHE_TTL)
    }

    fn cryptor_ttl(ttl: Duration) -> TestCryptor {
        Cryptor::new(
            Counting::new("pw"),
            MemoryDekStore::new(),
            BlindIndexKey::from_raw(&[b'z'; 32]).unwrap(),
            ttl,
        )
    }

    fn wraps(c: &TestCryptor) -> usize {
        c.kek().wraps.load(Ordering::SeqCst)
    }

    fn unwraps(c: &TestCryptor) -> usize {
        c.kek().unwraps.load(Ordering::SeqCst)
    }

    async fn enc(c: &TestCryptor, tx: &mut MemTx, org: &str, text: &str) -> Vec<u8> {
        c.encrypt(tx, org, Some(text)).await.unwrap().unwrap()
    }

    // ── the happy path and the null/header contracts ───────────────────────

    #[tokio::test]
    async fn null_in_null_out_and_header_errors_come_before_any_store_read() {
        let c = cryptor();
        let mut tx = c.store().begin();
        assert_eq!(c.encrypt(&mut tx, ORG, None).await.unwrap(), None);
        assert_eq!(c.decrypt(&mut tx, ORG, None).await.unwrap(), None);
        assert_eq!(
            c.decrypt(&mut tx, ORG, Some(&[1, 0, 1])).await.unwrap_err(),
            CryptoError::CiphertextTooShort
        );
        let mut bad = vec![0x02, 0, 1];
        bad.extend_from_slice(&[0u8; 12]);
        assert_eq!(
            c.decrypt(&mut tx, ORG, Some(&bad)).await.unwrap_err(),
            CryptoError::UnknownFormat(2)
        );
        assert_eq!(c.store().reads(), 0);
        assert_eq!(c.peek_version(None).unwrap(), None);
        assert_eq!(
            c.peek_version(Some(&bad)).unwrap_err(),
            CryptoError::UnknownFormat(2)
        );
        assert_eq!(
            wraps(&c),
            0,
            "no key is created by a read-only or invalid call"
        );
    }

    #[tokio::test]
    async fn round_trip_through_a_committed_key_with_unicode() {
        let c = cryptor();
        let mut tx = c.store().begin();
        let blob = enc(&c, &mut tx, ORG, "ünï日本語😀").await;
        tx.commit();
        let mut tx2 = c.store().begin();
        assert_eq!(
            c.decrypt(&mut tx2, ORG, Some(&blob))
                .await
                .unwrap()
                .unwrap(),
            "ünï日本語😀"
        );
        assert_eq!(c.peek_version(Some(&blob)).unwrap(), Some(1));
    }

    #[tokio::test]
    async fn blind_index_is_available_without_a_connection() {
        let c = cryptor();
        assert_eq!(
            c.blind_index("User@Example.com"),
            c.blind_index("  user@example.com ")
        );
    }

    // ── first key creation: only on commit, only for the creating transaction ─

    #[tokio::test]
    async fn the_first_key_serves_its_own_transaction_but_is_cached_only_on_commit() {
        let c = cryptor();
        let mut tx = c.store().begin();
        let a = enc(&c, &mut tx, ORG, "title").await;
        let b = enc(&c, &mut tx, ORG, "description").await;
        assert_eq!(wraps(&c), 1, "one key for the whole transaction");
        assert_eq!(
            c.cache_sizes(),
            (0, 0, 1),
            "provisional only: nothing in the shared caches yet"
        );
        assert_eq!(
            c.store().rows(ORG),
            vec![],
            "not visible to anyone else before commit"
        );
        assert_eq!(
            c.decrypt(&mut tx, ORG, Some(&a)).await.unwrap().unwrap(),
            "title"
        );
        assert_eq!(
            c.decrypt(&mut tx, ORG, Some(&b)).await.unwrap().unwrap(),
            "description"
        );
        assert_eq!(
            c.store().locks_taken(),
            vec![format!("org_dek_rotate:{ORG}")],
            "the same advisory key rotate_dek uses"
        );

        tx.commit();
        assert_eq!(c.store().rows(ORG), vec![(1, false)]);
        assert_eq!(
            c.cache_sizes(),
            (1, 1, 0),
            "published on commit, provisional cleared"
        );
    }

    #[tokio::test]
    async fn after_commit_other_transactions_never_touch_the_store_or_the_kek() {
        let c = cryptor();
        let mut tx = c.store().begin();
        let blob = enc(&c, &mut tx, ORG, "x").await;
        tx.commit();
        let (reads, unw) = (c.store().reads(), unwraps(&c));
        for _ in 0..5 {
            let mut t = c.store().begin();
            let b = enc(&c, &mut t, ORG, "y").await;
            assert_eq!(
                c.decrypt(&mut t, ORG, Some(&b)).await.unwrap().unwrap(),
                "y"
            );
            assert_eq!(
                c.decrypt(&mut t, ORG, Some(&blob)).await.unwrap().unwrap(),
                "x"
            );
        }
        assert_eq!((c.store().reads(), unwraps(&c)), (reads, unw));
    }

    #[tokio::test]
    async fn a_rolled_back_key_is_dropped_everywhere_and_its_ciphertext_is_unreadable() {
        let c = cryptor();
        let mut tx = c.store().begin();
        let orphan = enc(&c, &mut tx, ORG, "written under a key that will not exist").await;
        drop(tx); // rollback
        assert_eq!(c.store().rows(ORG), vec![]);
        assert_eq!(
            c.cache_sizes(),
            (0, 0, 0),
            "nothing may survive the rollback"
        );

        // The next writer must create a NEW key (not reuse the phantom one).
        let mut tx2 = c.store().begin();
        let good = enc(&c, &mut tx2, ORG, "ok").await;
        tx2.commit();
        assert_eq!(wraps(&c), 2);
        let mut tx3 = c.store().begin();
        assert_eq!(
            c.decrypt(&mut tx3, ORG, Some(&good))
                .await
                .unwrap()
                .unwrap(),
            "ok"
        );
        assert_eq!(
            c.decrypt(&mut tx3, ORG, Some(&orphan)).await.unwrap_err(),
            CryptoError::DecryptFailed,
            "this is exactly the corruption the commit-only rule prevents"
        );
    }

    #[tokio::test]
    async fn a_provisional_key_is_invisible_to_other_transactions() {
        let c = cryptor();
        let mut a = c.store().begin();
        let blob = enc(&c, &mut a, ORG, "secret").await;
        let mut b = c.store().begin();
        assert_eq!(
            c.decrypt(&mut b, ORG, Some(&blob)).await.unwrap_err(),
            CryptoError::NoDek {
                org: ORG.into(),
                version: 1
            }
        );
        a.commit();
        let mut b2 = c.store().begin();
        assert_eq!(
            c.decrypt(&mut b2, ORG, Some(&blob)).await.unwrap().unwrap(),
            "secret"
        );
    }

    #[tokio::test]
    async fn a_transaction_whose_end_cannot_be_observed_caches_no_new_key() {
        let c = cryptor();
        let mut tx = c.store().begin_unobservable();
        enc(&c, &mut tx, ORG, "x").await;
        assert_eq!(c.cache_sizes(), (0, 0, 0));
        tx.commit();
        assert_eq!(
            c.cache_sizes(),
            (0, 0, 0),
            "no hook was registered, so nothing is published"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_replicas_racing_to_create_the_first_key_converge_on_one_dek() {
        // Two transactions, as from two replicas, racing against one database. (The
        // in-process lock only covers the cache lookup; the store's lock is held to
        // the end of each transaction, like pg_advisory_xact_lock.)
        let c = Arc::new(cryptor());
        let (ca, cb) = (c.clone(), c.clone());
        let a = tokio::spawn(async move {
            let mut tx = ca.store().begin();
            let blob = ca
                .encrypt(&mut tx, ORG, Some("from A"))
                .await
                .unwrap()
                .unwrap();
            tokio::time::sleep(Duration::from_millis(150)).await; // B arrives while A's key is uncommitted
            tx.commit();
            blob
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        let b = tokio::spawn(async move {
            let mut tx = cb.store().begin();
            let blob = cb
                .encrypt(&mut tx, ORG, Some("from B"))
                .await
                .unwrap()
                .unwrap();
            tx.commit();
            blob
        });
        let (blob_a, blob_b) = (a.await.unwrap(), b.await.unwrap());
        assert_eq!(
            c.store().rows(ORG),
            vec![(1, false)],
            "exactly one version-1 row"
        );
        let mut tx = c.store().begin();
        assert_eq!(
            c.decrypt(&mut tx, ORG, Some(&blob_a))
                .await
                .unwrap()
                .unwrap(),
            "from A"
        );
        assert_eq!(
            c.decrypt(&mut tx, ORG, Some(&blob_b))
                .await
                .unwrap()
                .unwrap(),
            "from B",
            "B adopted A's committed key instead of stranding its data under its own"
        );
    }

    // ── rotation ─────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn rotation_is_lazy_old_ciphertext_keeps_decrypting() {
        let c = cryptor();
        let mut tx = c.store().begin();
        let old = enc(&c, &mut tx, ORG, "old").await;
        tx.commit();
        let mut tx = c.store().begin();
        assert_eq!(c.rotate_dek(&mut tx, ORG).await.unwrap(), (1, 2));
        tx.commit();
        assert_eq!(
            c.store().rows(ORG),
            vec![(1, true), (2, false)],
            "old row retained, marked retired"
        );
        let mut tx = c.store().begin();
        let new = enc(&c, &mut tx, ORG, "new").await;
        assert_eq!(
            (
                c.peek_version(Some(&old)).unwrap(),
                c.peek_version(Some(&new)).unwrap()
            ),
            (Some(1), Some(2))
        );
        assert_eq!(
            c.decrypt(&mut tx, ORG, Some(&old)).await.unwrap().unwrap(),
            "old"
        );
        assert_eq!(
            c.decrypt(&mut tx, ORG, Some(&new)).await.unwrap().unwrap(),
            "new"
        );
    }

    #[tokio::test]
    async fn rotating_an_org_that_never_had_a_key_returns_old_version_zero() {
        let c = cryptor();
        let mut tx = c.store().begin();
        assert_eq!(c.rotate_dek(&mut tx, ORG).await.unwrap(), (0, 1));
        tx.commit();
        assert_eq!(c.store().rows(ORG), vec![(1, false)]);
    }

    #[tokio::test]
    async fn a_rolled_back_rotation_leaves_the_current_key_exactly_as_it_was() {
        let c = cryptor();
        let mut tx = c.store().begin();
        enc(&c, &mut tx, ORG, "x").await;
        tx.commit();
        let mut tx = c.store().begin();
        assert_eq!(c.rotate_dek(&mut tx, ORG).await.unwrap(), (1, 2));
        tx.rollback();
        assert_eq!(c.store().rows(ORG), vec![(1, false)]);
        let mut tx = c.store().begin();
        let blob = enc(&c, &mut tx, ORG, "still v1").await;
        assert_eq!(c.peek_version(Some(&blob)).unwrap(), Some(1));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_rotations_serialise_to_distinct_versions() {
        let c = Arc::new(cryptor());
        let mut tx = c.store().begin();
        enc(&c, &mut tx, ORG, "x").await;
        tx.commit();
        let (c1, c2) = (c.clone(), c.clone());
        let r1 = tokio::spawn(async move {
            let mut tx = c1.store().begin();
            let r = c1.rotate_dek(&mut tx, ORG).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            tx.commit();
            r
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        let r2 = tokio::spawn(async move {
            let mut tx = c2.store().begin();
            let r = c2.rotate_dek(&mut tx, ORG).await.unwrap();
            tx.commit();
            r
        });
        let (a, b) = (r1.await.unwrap(), r2.await.unwrap());
        assert_eq!((a, b), ((1, 2), (2, 3)));
        assert_eq!(c.store().rows(ORG), vec![(1, true), (2, true), (3, false)]);
    }

    // ── caching ──────────────────────────────────────────────────────────────

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_cold_cache_stampede_unwraps_once() {
        let c = Arc::new(cryptor());
        let mut tx = c.store().begin();
        enc(&c, &mut tx, ORG, "seed").await;
        tx.commit();
        c.purge_org(ORG); // cold again
        let before = unwraps(&c);
        let tasks: Vec<_> = (0..20)
            .map(|i| {
                let c = c.clone();
                tokio::spawn(async move {
                    let mut tx = c.store().begin();
                    c.encrypt(&mut tx, ORG, Some(&format!("w{i}")))
                        .await
                        .unwrap()
                        .unwrap()
                })
            })
            .collect();
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(
            unwraps(&c) - before,
            1,
            "single-flight: one Vault call for 20 concurrent callers"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn cache_entries_expire_after_the_ttl() {
        let c = cryptor_ttl(Duration::from_millis(100));
        let mut tx = c.store().begin();
        enc(&c, &mut tx, ORG, "x").await;
        tx.commit();
        let mut tx = c.store().begin();
        enc(&c, &mut tx, ORG, "y").await;
        let (reads, unw) = (c.store().reads(), unwraps(&c));
        tokio::time::advance(Duration::from_millis(250)).await;
        enc(&c, &mut tx, ORG, "z").await;
        assert!(
            c.store().reads() > reads && unwraps(&c) == unw + 1,
            "an expired entry is re-read and re-unwrapped"
        );
    }

    // ── crypto-shredding ─────────────────────────────────────────────────────

    #[tokio::test]
    async fn deleting_an_orgs_rows_shreds_it_once_the_process_cache_is_purged() {
        let c = cryptor();
        let mut tx = c.store().begin();
        let blob = enc(&c, &mut tx, ORG, "gdpr").await;
        tx.commit();
        let mut other = c.store().begin();
        let other_blob = enc(&c, &mut other, ORG2, "unrelated").await;
        other.commit();

        c.store().delete_org(ORG);
        let mut tx = c.store().begin();
        assert_eq!(
            c.decrypt(&mut tx, ORG, Some(&blob)).await.unwrap().unwrap(),
            "gdpr",
            "still in memory until purged"
        );
        c.purge_org(ORG);
        assert_eq!(
            c.decrypt(&mut tx, ORG, Some(&blob)).await.unwrap_err(),
            CryptoError::NoDek {
                org: ORG.into(),
                version: 1
            }
        );
        assert_eq!(
            c.decrypt(&mut tx, ORG2, Some(&other_blob))
                .await
                .unwrap()
                .unwrap(),
            "unrelated",
            "other orgs are untouched"
        );
    }

    // ── batch decrypt ────────────────────────────────────────────────────────

    #[tokio::test]
    async fn batch_decrypt_needs_warm_keys_and_resolves_each_blob_by_its_own_version() {
        let c = cryptor();
        let mut tx = c.store().begin();
        let v1 = enc(&c, &mut tx, ORG, "one").await;
        tx.commit();
        let mut tx = c.store().begin();
        c.rotate_dek(&mut tx, ORG).await.unwrap();
        tx.commit();
        let mut tx = c.store().begin();
        let v2 = enc(&c, &mut tx, ORG, "two").await;
        tx.commit();

        c.purge_org(ORG);
        let blobs = [Some(v1.as_slice()), None, Some(v2.as_slice())];
        assert_eq!(
            c.decrypt_batch_cached(ORG, &blobs).unwrap_err(),
            CryptoError::DekNotWarm {
                org: ORG.into(),
                version: 1
            }
        );

        let mut tx = c.store().begin();
        let versions: Vec<i64> = blobs
            .iter()
            .flatten()
            .map(|b| i64::from(c.peek_version(Some(b)).unwrap().unwrap()))
            .collect();
        c.warm_dek_versions(&mut tx, ORG, &versions).await.unwrap();
        let reads = c.store().reads();
        assert_eq!(
            c.decrypt_batch_cached(ORG, &blobs).unwrap(),
            vec![Some("one".into()), None, Some("two".into())]
        );
        assert_eq!(
            c.store().reads(),
            reads,
            "the batch step never touches the store"
        );

        let mut tampered = v2.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert_eq!(
            c.decrypt_batch_cached(ORG, &[Some(tampered.as_slice())])
                .unwrap_err(),
            CryptoError::DecryptFailed
        );
        assert_eq!(
            c.decrypt_batch_cached(ORG, &[Some(&[1u8][..])])
                .unwrap_err(),
            CryptoError::CiphertextTooShort
        );
    }

    // ── failure handling ─────────────────────────────────────────────────────

    #[tokio::test]
    async fn store_failures_surface_and_are_not_cached() {
        let c = cryptor();
        c.store().set_failing(true);
        let mut tx = c.store().begin();
        assert!(matches!(
            c.encrypt(&mut tx, ORG, Some("x")).await.unwrap_err(),
            CryptoError::Store(_)
        ));
        assert_eq!(c.cache_sizes(), (0, 0, 0));
        c.store().set_failing(false);
        assert!(
            c.encrypt(&mut tx, ORG, Some("x")).await.is_ok(),
            "recovers once the store does"
        );
    }

    #[tokio::test]
    async fn a_kek_that_cannot_unwrap_fails_closed_and_caches_nothing() {
        let c = cryptor();
        let mut tx = c.store().begin();
        let blob = enc(&c, &mut tx, ORG, "x").await;
        tx.commit();
        // Same database, different master passphrase: the stored wrapped DEK cannot be opened.
        let wrong = Cryptor::new(
            Counting::new("not-the-passphrase"),
            MemoryDekStore::new(),
            BlindIndexKey::from_raw(&[b'z'; 32]).unwrap(),
            DEFAULT_CACHE_TTL,
        );
        let mut tx = wrong.store().begin();
        // (the wrong cryptor has its own empty store: seed the real row into it)
        let mut seed = c.store().begin();
        let (_, wrapped) = c.store().current(&mut seed, ORG).await.unwrap().unwrap();
        wrong
            .store()
            .insert_if_absent(&mut tx, ORG, 1, &wrapped)
            .await
            .unwrap();
        tx.commit();
        let mut tx = wrong.store().begin();
        assert_eq!(
            wrong.decrypt(&mut tx, ORG, Some(&blob)).await.unwrap_err(),
            CryptoError::UnwrapFailed
        );
        assert_eq!(wrong.cache_sizes(), (0, 0, 0));
    }

    #[tokio::test]
    async fn the_version_guard_runs_through_the_cryptor_before_any_crypto() {
        let c = cryptor();
        let dek = Dek::generate().unwrap();
        let mut tx = c.store().begin();
        for (version, ok) in [(0, true), (65535, true), (65536, false), (-1, false)] {
            c.seed_current(ORG, dek.clone(), version);
            let r = c.encrypt(&mut tx, ORG, Some("x")).await;
            match (ok, r) {
                (true, Ok(Some(blob))) => assert_eq!(
                    i64::from(c.peek_version(Some(&blob)).unwrap().unwrap()),
                    version
                ),
                (false, Err(e)) => assert_eq!(e, CryptoError::KeyVersionOutOfRange(version)),
                (_, other) => panic!("version {version}: {other:?}"),
            }
        }
    }

    // ── secret hygiene ───────────────────────────────────────────────────────

    #[tokio::test]
    async fn no_error_or_debug_output_ever_contains_plaintext_key_material_or_ciphertext() {
        let secret_plain = "TOP-SECRET-PLAINTEXT-d3adb33f";
        let c = cryptor();
        let mut tx = c.store().begin();
        let blob = enc(&c, &mut tx, ORG, secret_plain).await;
        tx.commit();
        let dek_hex: String = {
            let mut t = c.store().begin();
            let (dek, _) = c.current_dek(&mut t, ORG).await.unwrap();
            dek.as_bytes().iter().map(|b| format!("{b:02x}")).collect()
        };
        let blob_hex: String = blob.iter().map(|b| format!("{b:02x}")).collect();

        let mut tamper = blob.clone();
        *tamper.last_mut().unwrap() ^= 1;
        let mut t = c.store().begin();
        let errors: Vec<CryptoError> = vec![
            c.decrypt(&mut t, ORG, Some(&tamper)).await.unwrap_err(),
            c.decrypt(&mut t, ORG2, Some(&blob)).await.unwrap_err(),
            c.decrypt(&mut t, ORG, Some(&blob[..20])).await.unwrap_err(),
            c.decrypt_batch_cached("another-org", &[Some(blob.as_slice())])
                .unwrap_err(),
            envelope::seal(&Dek::generate().unwrap(), ORG, 70000, secret_plain).unwrap_err(),
        ];
        for e in errors {
            let text = format!("{e} || {e:?}");
            for needle in [
                secret_plain,
                dek_hex.as_str(),
                blob_hex.as_str(),
                "d3adb33f",
            ] {
                assert!(
                    !text.contains(needle),
                    "error text leaked {needle:?}: {text}"
                );
            }
        }
        // And the key/KEK/provider types print as redacted.
        let dbg = format!(
            "{:?} {:?}",
            Dek::generate().unwrap(),
            BlindIndexKey::from_secret("s")
        );
        assert!(dbg.contains("redacted") && !dbg.contains("["), "{dbg}");
    }

    // ── metrics ──────────────────────────────────────────────────────────────

    #[test]
    fn dek_cache_metrics_match_the_python_and_go_services() {
        use metrics_util::debugging::{DebugValue, DebuggingRecorder};
        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        metrics::with_local_recorder(&recorder, || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();
            rt.block_on(async {
                let c = cryptor();
                let mut tx = c.store().begin();
                enc(&c, &mut tx, ORG, "a").await; // miss (creates the key)
                enc(&c, &mut tx, ORG, "b").await; // hit (provisional)
                tx.commit();
                let mut tx = c.store().begin();
                enc(&c, &mut tx, ORG, "c").await; // hit (cache)
                c.store().set_failing(true);
                let _ = c
                    .decrypt(
                        &mut tx,
                        ORG2,
                        Some(&seal_for_test(&Dek::generate().unwrap(), ORG2)),
                    )
                    .await; // failed miss
            });
        });
        let snap = snapshotter.snapshot().into_vec();
        let counter = |name: &str| {
            snap.iter()
                .find(|(k, ..)| k.key().name() == name)
                .map(|(_, _, _, v)| match v {
                    DebugValue::Counter(n) => *n,
                    _ => 0,
                })
                .unwrap_or(0)
        };
        assert_eq!(counter("dek_cache_hits_total"), 2);
        assert_eq!(
            counter("dek_cache_misses_total"),
            2,
            "a FAILED miss is still recorded (the Python `finally`)"
        );
        let outcomes: Vec<String> = snap
            .iter()
            .filter(|(k, ..)| k.key().name() == "dek_cache_lookup_duration_seconds")
            .flat_map(|(k, ..)| {
                k.key()
                    .labels()
                    .map(|l| format!("{}={}", l.key(), l.value()))
            })
            .collect();
        assert!(
            outcomes.contains(&"outcome=hit".to_owned())
                && outcomes.contains(&"outcome=miss".to_owned()),
            "{outcomes:?}"
        );
        // no org/user/version labels, ever
        assert!(
            snap.iter()
                .all(|(k, ..)| k.key().labels().all(|l| l.key() == "outcome"))
        );
    }

    fn seal_for_test(dek: &Dek, org: &str) -> Vec<u8> {
        envelope::seal(dek, org, 1, "x").unwrap()
    }
}
