//! A small bounded TTL cache, the port of `internal/ttlcache/ttlcache.go`.
//!
//! Entries expire `ttl` after they were stored; reads of an expired entry miss. At capacity a `put` of a NEW
//! key first prunes expired entries and, if that frees nothing, drops EVERYTHING (cheap, and the cache only
//! holds values that are cheap to re-derive). Used for the peer-gateway address cache and the call-block
//! cache.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{Duration, Instant};

pub struct TtlCache<V> {
    ttl: Duration,
    max: usize,
    entries: RwLock<HashMap<String, (V, Instant)>>,
    now: Box<dyn Fn() -> Instant + Send + Sync>,
}

impl<V: Clone> TtlCache<V> {
    pub fn new(ttl: Duration, max: usize) -> Self {
        Self::with_clock(ttl, max, Box::new(Instant::now))
    }

    /// Tests inject a clock.
    pub fn with_clock(
        ttl: Duration,
        max: usize,
        now: Box<dyn Fn() -> Instant + Send + Sync>,
    ) -> Self {
        Self {
            ttl,
            max: max.max(1),
            entries: RwLock::new(HashMap::new()),
            now,
        }
    }

    pub fn get(&self, key: &str) -> Option<V> {
        let entries = self.entries.read().ok()?;
        let (value, expires) = entries.get(key)?;
        ((self.now)() < *expires).then(|| value.clone())
    }

    pub fn put(&self, key: &str, value: V) {
        let now = (self.now)();
        let Ok(mut entries) = self.entries.write() else {
            return;
        };
        if !entries.contains_key(key) && entries.len() >= self.max {
            entries.retain(|_, (_, expires)| now < *expires);
            if entries.len() >= self.max {
                entries.clear();
            }
        }
        entries.insert(key.to_owned(), (value, now + self.ttl));
    }

    pub fn forget(&self, key: &str) {
        if let Ok(mut entries) = self.entries.write() {
            entries.remove(key);
        }
    }

    pub fn len(&self) -> usize {
        self.entries.read().map_or(0, |entries| entries.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn clock() -> (Arc<AtomicU64>, Box<dyn Fn() -> Instant + Send + Sync>) {
        let origin = Instant::now();
        let offset = Arc::new(AtomicU64::new(0));
        let shared = Arc::clone(&offset);
        (
            offset,
            Box::new(move || origin + Duration::from_secs(shared.load(Ordering::SeqCst))),
        )
    }

    #[test]
    fn entries_expire_after_the_ttl() {
        let (offset, now) = clock();
        let cache = TtlCache::with_clock(Duration::from_secs(10), 8, now);
        cache.put("a", 1);
        assert_eq!(cache.get("a"), Some(1));
        offset.store(9, Ordering::SeqCst);
        assert_eq!(cache.get("a"), Some(1));
        offset.store(10, Ordering::SeqCst);
        assert_eq!(cache.get("a"), None, "an entry is dead at exactly ttl");
    }

    #[test]
    fn forget_removes_and_overwrite_refreshes() {
        let (offset, now) = clock();
        let cache = TtlCache::with_clock(Duration::from_secs(10), 8, now);
        cache.put("a", 1);
        offset.store(8, Ordering::SeqCst);
        cache.put("a", 2);
        offset.store(15, Ordering::SeqCst);
        assert_eq!(cache.get("a"), Some(2), "the overwrite restarted the clock");
        cache.forget("a");
        assert_eq!(cache.get("a"), None);
    }

    #[test]
    fn at_capacity_expired_entries_are_pruned_first_then_everything_is_dropped() {
        let (offset, now) = clock();
        let cache = TtlCache::with_clock(Duration::from_secs(10), 2, now);
        cache.put("a", 1);
        cache.put("b", 2);
        offset.store(11, Ordering::SeqCst);
        cache.put("c", 3); // a and b expired: pruned, c fits
        assert_eq!(cache.len(), 1);
        cache.put("d", 4);
        assert_eq!(cache.len(), 2);
        cache.put("e", 5); // full of live entries: everything goes, e remains
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("e"), Some(5));
        assert_eq!(cache.get("c"), None);
    }

    #[test]
    fn a_zero_max_is_treated_as_one() {
        let cache: TtlCache<i32> = TtlCache::new(Duration::from_secs(1), 0);
        cache.put("a", 1);
        cache.put("b", 2);
        assert_eq!(cache.len(), 1);
    }
}
