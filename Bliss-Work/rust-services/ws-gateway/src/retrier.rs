//! Deferred-work retrier, the port of `internal/durable/retrier.go`.
//!
//! When the replay outbox is unavailable the broadcast fan-out keeps delivering live and DEFERS the durable
//! write here: the record's offset stays uncommitted (the commit tracker holds it) while a pool of workers
//! retries the job with jittered exponential backoff until it succeeds or the handler parks it.
//!
//! * `add` queues a job, due immediately.
//! * Each worker takes the DUE job with the earliest `next`, runs the handler's `attempt` under a timeout, and
//!   either finishes the job (`done`) or schedules the next attempt `policy.delay(attempts)` later.
//! * `stats` reports the backlog size and the age of the oldest job (including jobs currently being
//!   attempted), for `ws_fanout_persist_backlog` / `ws_fanout_persist_oldest_age_seconds`.
//! * A job being attempted is owned by its worker, so the handler may mutate its data freely.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, watch};

use crate::commit_tracker::Entry;
use crate::router::jittered_delay;

pub struct Job<T> {
    pub entry: Entry,
    pub data: T,
    pub enqueued: Instant,
    /// Attempts made so far (1 during the first attempt).
    pub attempts: u32,
}

pub trait RetryHandler<T>: Send + Sync + 'static {
    /// One attempt; `true` when the job is finished (succeeded or parked).
    fn attempt(&self, job: &mut Job<T>) -> impl Future<Output = bool> + Send;
    /// Called after a finished job has been removed.
    fn done(&self, job: &Job<T>);
}

struct Slot<T> {
    id: u64,
    enqueued: Instant,
    next: Instant,
    /// `None` while a worker owns the job.
    job: Option<Job<T>>,
}

struct State<T> {
    slots: Vec<Slot<T>>,
    next_id: u64,
}

pub struct Retrier<T, H> {
    handler: Arc<H>,
    workers: usize,
    base: Duration,
    max: Duration,
    attempt_timeout: Duration,
    state: Mutex<State<T>>,
    wake: Notify,
}

enum Take<T> {
    Job(u64, Job<T>),
    /// Nothing due; the soonest job is due after this long.
    Wait(Duration),
    Idle,
}

impl<T: Send + 'static, H: RetryHandler<T>> Retrier<T, H> {
    pub fn new(
        handler: Arc<H>,
        workers: usize,
        base: Duration,
        max: Duration,
        attempt_timeout: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            handler,
            workers: workers.max(1),
            base,
            max,
            attempt_timeout,
            state: Mutex::new(State {
                slots: Vec::new(),
                next_id: 0,
            }),
            wake: Notify::new(),
        })
    }

    pub fn add(&self, entry: Entry, data: T) {
        let now = Instant::now();
        if let Ok(mut state) = self.state.lock() {
            let id = state.next_id;
            state.next_id += 1;
            state.slots.push(Slot {
                id,
                enqueued: now,
                next: now,
                job: Some(Job {
                    entry,
                    data,
                    enqueued: now,
                    attempts: 0,
                }),
            });
        }
        self.wake.notify_one();
    }

    /// `(jobs, age of the oldest)`; `(0, 0)` when empty.
    pub fn stats(&self) -> (usize, Duration) {
        let Ok(state) = self.state.lock() else {
            return (0, Duration::ZERO);
        };
        let oldest = state.slots.iter().map(|slot| slot.enqueued).min();
        (
            state.slots.len(),
            oldest.map_or(Duration::ZERO, |at| at.elapsed()),
        )
    }

    fn take(&self) -> Take<T> {
        let Ok(mut state) = self.state.lock() else {
            return Take::Idle;
        };
        let now = Instant::now();
        let mut best: Option<usize> = None;
        let mut soonest: Option<Instant> = None;
        let mut due = 0;
        for (index, slot) in state.slots.iter().enumerate() {
            if slot.job.is_none() {
                continue;
            }
            if slot.next <= now {
                due += 1;
                if best.is_none_or(|b| slot.next < state.slots[b].next) {
                    best = Some(index);
                }
            } else if soonest.is_none_or(|s| slot.next < s) {
                soonest = Some(slot.next);
            }
        }
        if let Some(index) = best {
            let slot = &mut state.slots[index];
            let id = slot.id;
            let job = slot.job.take();
            if due > 1 {
                self.wake.notify_one(); // chain the wake-up: another idle worker can take the next one
            }
            return match job {
                Some(job) => Take::Job(id, job),
                None => Take::Idle,
            };
        }
        match soonest {
            Some(at) => Take::Wait(at.saturating_duration_since(now)),
            None => Take::Idle,
        }
    }

    fn put_back(&self, id: u64, job: Job<T>, delay: Duration) {
        if let Ok(mut state) = self.state.lock()
            && let Some(slot) = state.slots.iter_mut().find(|slot| slot.id == id)
        {
            slot.next = Instant::now() + delay;
            slot.job = Some(job);
        }
        self.wake.notify_one();
    }

    fn remove(&self, id: u64) {
        if let Ok(mut state) = self.state.lock() {
            state.slots.retain(|slot| slot.id != id);
        }
    }

    /// Run the workers until `shutdown`; returns when they have all stopped.
    pub async fn run(self: Arc<Self>, shutdown: watch::Receiver<bool>) {
        let mut tasks = Vec::with_capacity(self.workers);
        for _ in 0..self.workers {
            let this = Arc::clone(&self);
            let shutdown = shutdown.clone();
            tasks.push(tokio::spawn(async move { this.work(shutdown).await }));
        }
        for task in tasks {
            let _ = task.await;
        }
    }

    async fn work(&self, mut shutdown: watch::Receiver<bool>) {
        loop {
            if *shutdown.borrow() {
                return;
            }
            match self.take() {
                Take::Job(id, mut job) => {
                    job.attempts += 1;
                    let done =
                        tokio::time::timeout(self.attempt_timeout, self.handler.attempt(&mut job))
                            .await
                            .unwrap_or(false);
                    if *shutdown.borrow() && !done {
                        // Shutting down mid-attempt: leave the job owed (its offset stays uncommitted).
                        self.put_back(id, job, Duration::ZERO);
                        return;
                    }
                    if done {
                        self.remove(id);
                        self.handler.done(&job);
                        self.wake.notify_one();
                    } else {
                        let delay = jittered_delay(self.base, self.max, job.attempts);
                        self.put_back(id, job, delay);
                    }
                }
                Take::Wait(delay) => {
                    tokio::select! {
                        _ = shutdown.changed() => {}
                        _ = self.wake.notified() => {}
                        _ = tokio::time::sleep(delay) => {}
                    }
                }
                Take::Idle => {
                    tokio::select! {
                        _ = shutdown.changed() => {}
                        _ = self.wake.notified() => {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Flaky {
        fail_first: u32,
        attempts: AtomicU32,
        finished: Mutex<Vec<i64>>,
    }

    impl RetryHandler<u32> for Flaky {
        async fn attempt(&self, job: &mut Job<u32>) -> bool {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            job.data += 1;
            job.attempts > self.fail_first
        }
        fn done(&self, job: &Job<u32>) {
            if let Ok(mut finished) = self.finished.lock() {
                finished.push(job.entry.offset);
            }
        }
    }

    fn entry(offset: i64) -> Entry {
        Entry {
            topic: "t".into(),
            partition: 0,
            offset,
        }
    }

    #[tokio::test]
    async fn a_failing_job_is_retried_until_it_succeeds_and_then_reported_done() {
        let handler = Arc::new(Flaky {
            fail_first: 2,
            attempts: AtomicU32::new(0),
            finished: Mutex::new(Vec::new()),
        });
        let retrier = Retrier::new(
            Arc::clone(&handler),
            2,
            Duration::from_millis(1),
            Duration::from_millis(5),
            Duration::from_secs(1),
        );
        let (stop, shutdown) = watch::channel(false);
        let running = tokio::spawn(Arc::clone(&retrier).run(shutdown));
        retrier.add(entry(7), 0);
        assert_eq!(retrier.stats().0, 1);
        for _ in 0..200 {
            if retrier.stats().0 == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(retrier.stats(), (0, Duration::ZERO));
        assert_eq!(handler.attempts.load(Ordering::SeqCst), 3);
        assert_eq!(*handler.finished.lock().unwrap(), vec![7]);
        stop.send(true).unwrap();
        running.await.unwrap();
    }

    #[test]
    fn stats_of_an_empty_retrier_are_zero() {
        let handler = Arc::new(Flaky {
            fail_first: 0,
            attempts: AtomicU32::new(0),
            finished: Mutex::new(Vec::new()),
        });
        let retrier = Retrier::new(
            handler,
            1,
            Duration::from_millis(1),
            Duration::from_millis(2),
            Duration::from_secs(1),
        );
        assert_eq!(retrier.stats(), (0, Duration::ZERO));
    }
}
