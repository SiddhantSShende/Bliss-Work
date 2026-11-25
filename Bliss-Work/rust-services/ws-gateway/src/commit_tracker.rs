//! Contiguous-offset commit tracker, the port of `internal/durable/tracker.go`.
//!
//! The broadcast fan-out consumer decouples the durable outbox write from live delivery, so records finish
//! OUT OF ORDER. A Kafka commit is a high-water mark: committing offset N says everything below N is done. The
//! tracker therefore only releases a commit for the longest contiguous prefix of a partition whose records
//! have all finished: a record whose write is still owed holds back the commit for everything after it.
//!
//! `begin` registers a fetched record; `finish` marks it done and returns the offset to commit (the LAST
//! record of the finished prefix) when the prefix advanced; `outstanding` counts uncommittable records (the
//! consumer pauses when too many pile up behind a stuck one); `wait_below` blocks until `outstanding` drops
//! under a limit.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use tokio::sync::{Notify, watch};

/// A fetched record's identity: its offsets are unique within `(topic, partition)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    pub topic: String,
    pub partition: i32,
    pub offset: i64,
}

/// The offset to commit (the caller commits `offset`; the Kafka client turns it into offset + 1).
pub type Commit = Entry;

#[derive(Default)]
struct Inner {
    /// Per partition, records in fetch order: `(offset, done)`.
    parts: HashMap<(String, i32), VecDeque<(i64, bool)>>,
    outstanding: usize,
}

#[derive(Default)]
pub struct CommitTracker {
    inner: Mutex<Inner>,
    changed: Notify,
}

impl CommitTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a fetched record. Records of one partition must be registered in offset order.
    pub fn begin(&self, topic: &str, partition: i32, offset: i64) -> Entry {
        if let Ok(mut inner) = self.inner.lock() {
            inner
                .parts
                .entry((topic.to_owned(), partition))
                .or_default()
                .push_back((offset, false));
            inner.outstanding += 1;
        }
        Entry {
            topic: topic.to_owned(),
            partition,
            offset,
        }
    }

    /// Mark `entry` done. Returns the commit for the finished contiguous prefix when it advanced, `None` when
    /// an earlier record of the partition is still running (or the entry is unknown / already finished).
    pub fn finish(&self, entry: &Entry) -> Option<Commit> {
        let Ok(mut inner) = self.inner.lock() else {
            return None;
        };
        let key = (entry.topic.clone(), entry.partition);
        let queue = inner.parts.get_mut(&key)?;
        let slot = queue
            .iter_mut()
            .find(|(offset, _)| *offset == entry.offset)?;
        slot.1 = true;
        let mut last = None;
        while queue.front().is_some_and(|(_, done)| *done) {
            last = queue.pop_front().map(|(offset, _)| offset);
        }
        let emptied = queue.is_empty();
        if emptied {
            inner.parts.remove(&key);
        }
        let last = last?;
        // `outstanding` falls by the number of records popped: recompute from the queues, which is O(partitions)
        // and keeps the count exact without tracking the pop count through the borrow.
        inner.outstanding = inner.parts.values().map(VecDeque::len).sum();
        drop(inner);
        self.changed.notify_waiters();
        Some(Commit {
            topic: entry.topic.clone(),
            partition: entry.partition,
            offset: last,
        })
    }

    /// Records fetched but not yet released for commit.
    pub fn outstanding(&self) -> usize {
        self.inner.lock().map_or(0, |inner| inner.outstanding)
    }

    /// Block until fewer than `limit` records are outstanding. `false` if `shutdown` fired first.
    pub async fn wait_below(&self, limit: usize, shutdown: &mut watch::Receiver<bool>) -> bool {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.outstanding() < limit {
                return true;
            }
            if *shutdown.borrow() {
                return false;
            }
            tokio::select! {
                _ = &mut notified => {}
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        return false;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_order_completion_commits_each_record() {
        let tracker = CommitTracker::new();
        let a = tracker.begin("t", 0, 10);
        let b = tracker.begin("t", 0, 11);
        assert_eq!(tracker.outstanding(), 2);
        assert_eq!(tracker.finish(&a).map(|c| c.offset), Some(10));
        assert_eq!(tracker.finish(&b).map(|c| c.offset), Some(11));
        assert_eq!(tracker.outstanding(), 0);
    }

    #[test]
    fn a_later_record_finishing_first_does_not_release_a_commit() {
        let tracker = CommitTracker::new();
        let a = tracker.begin("t", 0, 10);
        let b = tracker.begin("t", 0, 11);
        let c = tracker.begin("t", 0, 12);
        assert_eq!(tracker.finish(&c), None, "10 and 11 are still running");
        assert_eq!(tracker.finish(&b), None, "10 is still running");
        assert_eq!(tracker.outstanding(), 3);
        // finishing the head releases the whole contiguous prefix at once
        assert_eq!(tracker.finish(&a).map(|c| c.offset), Some(12));
        assert_eq!(tracker.outstanding(), 0);
    }

    #[test]
    fn partitions_are_independent() {
        let tracker = CommitTracker::new();
        let a = tracker.begin("t", 0, 5);
        let b = tracker.begin("t", 1, 7);
        assert_eq!(
            tracker.finish(&b).map(|c| (c.partition, c.offset)),
            Some((1, 7))
        );
        assert_eq!(tracker.outstanding(), 1);
        assert_eq!(
            tracker.finish(&a).map(|c| (c.partition, c.offset)),
            Some((0, 5))
        );
    }

    #[test]
    fn finishing_twice_or_an_unknown_entry_releases_nothing() {
        let tracker = CommitTracker::new();
        let a = tracker.begin("t", 0, 1);
        assert!(tracker.finish(&a).is_some());
        assert_eq!(tracker.finish(&a), None);
        assert_eq!(
            tracker.finish(&Entry {
                topic: "x".into(),
                partition: 9,
                offset: 9
            }),
            None
        );
    }

    #[tokio::test]
    async fn wait_below_returns_when_the_backlog_drains_or_on_shutdown() {
        let tracker = std::sync::Arc::new(CommitTracker::new());
        let first = tracker.begin("t", 0, 1);
        let (stop, mut rx) = watch::channel(false);
        // already below a higher limit
        assert!(tracker.wait_below(2, &mut rx).await);
        let waiter = {
            let tracker = std::sync::Arc::clone(&tracker);
            let mut rx = rx.clone();
            tokio::spawn(async move { tracker.wait_below(1, &mut rx).await })
        };
        tokio::task::yield_now().await;
        tracker.finish(&first);
        assert!(waiter.await.unwrap());
        // shutdown path
        let _blocked = tracker.begin("t", 0, 2);
        let waiter = {
            let tracker = std::sync::Arc::clone(&tracker);
            let mut rx = rx.clone();
            tokio::spawn(async move { tracker.wait_below(1, &mut rx).await })
        };
        tokio::task::yield_now().await;
        stop.send(true).unwrap();
        assert!(!waiter.await.unwrap());
    }
}
