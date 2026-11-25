//! The delivery-svc Kafka consumer, the port of `internal/router/consumer.go`.
//!
//! ONE stable consumer group (`delivery-svc`) across every replica, so each partition is read by exactly one
//! replica and the stream is read once however many replicas run (the broadcast mode's per-pod groups made
//! every pod read everything).
//!
//! ## Why records are processed serially
//! A live push needs the routing table, which is in the same Redis as the outbox, so a record that cannot be
//! made durable cannot be pushed either; and pushes to one node must leave in event order. One record at a
//! time therefore costs nothing in availability, preserves that order, and makes the commit order trivially
//! the log order.
//!
//! ## What is bounded and what is not
//! * An outbox write Redis REFUSES for a recipient (a wrong-typed key) is parked after a few attempts. One
//!   that merely keeps failing is parked after the policy's age, but only while Redis is serving other
//!   writes.
//! * During a general Redis outage the record is retried for as long as it lasts. Deliberate: the record is
//!   in Kafka, nothing can be written or routed, and moving on would lose it. Not silent:
//!   `ws_route_stuck_seconds` climbs and `ws_route_retries_total` counts.
//! * The routing lookup is retried for [`ROUTE_GIVE_UP_AFTER`], then the live push is abandoned (counted in
//!   `ws_route_abandoned_total`). The event is already durable by then.
//!
//! ## Commit ordering
//! The offset moves only AFTER the event is durable in the recipients' outboxes (or parked). A duplicate costs
//! nothing (idempotent ZADD, clients dedupe on `eventId`); a gap costs a message. A commit failure is logged
//! and not retried: the next successful commit carries the offset, and blocking would stall delivery for a
//! bookkeeping error whose worst case is re-reading an event clients already dedupe.
//!
//! First start reads from the END of the topics (`LastOffset` in Go): a brand-new deployment must not replay
//! the topics' whole retention into everyone's outbox. After that, committed offsets take over.
//!
//! Known difference: rdkafka enforces `max.poll.interval.ms` (5 min by default) and this loop does not poll
//! while a record is being retried, so an outage longer than that makes the consumer leave the group and
//! rejoin (Go's reader heartbeats independently). Nothing is lost: the stuck record was never committed.
//! Needs a consumer-config knob in `bliss-kafka` (see REQUESTS.md).
//!
//! Not ported: OpenTelemetry consumer spans; `ws_fanout_commit_outstanding_records` /
//! `ws_fanout_consumer_paused` / `ws_fanout_persist_*` (they belong to the broadcast consumer, which this
//! binary does not implement).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bliss_kafka::consumer::{Consumer, ReceivedMessage};
use bliss_kafka::security::SecurityConfig;
use bliss_kafka::stuck::StuckTracker;
use tokio::sync::watch;

use crate::contract::FANOUT_TOPICS;
use crate::metrics as m;
use crate::park::{KafkaParker, PARKED_VERSION, ParkPolicy, Record};
use crate::router::{Job, Router, jittered_delay};

/// The shared group id for routed delivery.
pub const CONSUMER_GROUP: &str = "delivery-svc";

const ROUTE_RETRY_BASE: Duration = Duration::from_millis(100);
const ROUTE_RETRY_MAX: Duration = Duration::from_secs(5);
/// Bound one outbox-write attempt and one routing lookup so a Redis that hangs rather than fails cannot park
/// the consumer inside a single call.
pub const PERSIST_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
pub const LOOKUP_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the routing lookup may keep failing before the LIVE push is abandoned.
pub const ROUTE_GIVE_UP_AFTER: Duration = Duration::from_secs(30);
/// How recently an outbox write must have landed for Redis to count as taking writes.
pub const HEALTHY_WINDOW: Duration = Duration::from_secs(3);
const PARK_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BATCH_SIZE: usize = 100;
const BATCH_LINGER: Duration = Duration::from_millis(250);
const RECONNECT_BASE: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

pub struct Parking {
    pub parker: KafkaParker,
    pub policy: ParkPolicy,
}

pub struct RouteConsumer {
    router: Router,
    parking: Option<Parking>,
    /// Unix ms at which the record being retried first failed; 0 when not blocked (Go `stuckSince`). A 1 s
    /// ticker in [`spawn`] turns it into `ws_route_stuck_seconds`, so the gauge keeps climbing during a single
    /// call that hangs (Go reads it at scrape time).
    stuck_since_ms: AtomicI64,
}

/// Offsets are committed at most this often (Go `CommitInterval`: `CommitMessages` is an enqueue).
const COMMIT_INTERVAL: Duration = Duration::from_secs(1);

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// Log on the first failure and then at doubling intervals, so a long outage leaves a readable trail instead
/// of one line per probe (`attempt&(attempt-1) == 0`).
fn should_log(attempt: u32) -> bool {
    attempt != 0 && attempt & (attempt - 1) == 0
}

async fn wait_for(shutdown: &mut watch::Receiver<bool>, delay: Duration) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(delay) => false,
        _ = shutdown.changed() => *shutdown.borrow(),
    }
}

impl RouteConsumer {
    pub fn new(router: Router, parking: Option<Parking>) -> Self {
        Self {
            router,
            parking,
            stuck_since_ms: AtomicI64::new(0),
        }
    }

    /// Note that the current record has started failing (only the first failure counts: the persist and
    /// route stages of one record share one blocked-since time, as Go's `CompareAndSwap(0, ..)`).
    fn mark_stuck(&self, started: Instant) {
        let since =
            unix_ms().saturating_sub(i64::try_from(started.elapsed().as_millis()).unwrap_or(0));
        let _ =
            self.stuck_since_ms
                .compare_exchange(0, since, Ordering::Relaxed, Ordering::Relaxed);
    }

    /// Seconds the current record has been blocked (0 when it is not).
    pub fn stuck_seconds(&self) -> f64 {
        match self.stuck_since_ms.load(Ordering::Relaxed) {
            0 => 0.0,
            since => (unix_ms().saturating_sub(since)).max(0) as f64 / 1000.0,
        }
    }

    /// Take one record to a finished state; `true` once its offset may move (durable and routed, or skipped
    /// because no retry could ever make it deliverable), `false` only when shutdown arrived first.
    async fn deliver(
        &self,
        shutdown: &mut watch::Receiver<bool>,
        message: &ReceivedMessage,
    ) -> bool {
        // Once per event, not per attempt, so retries do not inflate it.
        metrics::counter!(m::EVENTS_CONSUMED).increment(1);
        let Some(raw) = message.payload.as_deref() else {
            return true; // a tombstone carries no event
        };
        let Some(mut job) = self.router.prepare(raw) else {
            return true;
        };
        let done =
            self.persist(shutdown, message, &mut job).await && self.route(shutdown, &job).await;
        self.stuck_since_ms.store(0, Ordering::Relaxed);
        metrics::gauge!(m::ROUTE_STUCK_SECONDS).set(0.0);
        done
    }

    /// Make the event durable for every recipient, retrying what failed.
    async fn persist(
        &self,
        shutdown: &mut watch::Receiver<bool>,
        message: &ReceivedMessage,
        job: &mut Job,
    ) -> bool {
        let started = Instant::now();
        let mut attempt: u32 = 0;
        loop {
            attempt = attempt.saturating_add(1);
            let outcome =
                tokio::time::timeout(PERSIST_ATTEMPT_TIMEOUT, self.router.persist(job)).await;
            let error = match outcome {
                Ok(Ok(())) => return true,
                Ok(Err(error)) => error,
                Err(_) => {
                    m::stage_error(m::STAGE_FANOUT_PERSIST, true);
                    format!("outbox write timed out after {PERSIST_ATTEMPT_TIMEOUT:?}")
                }
            };
            if *shutdown.borrow() {
                return false;
            }
            self.mark_stuck(started);
            metrics::counter!(m::ROUTE_RETRIES).increment(1);
            if should_log(attempt) {
                tracing::error!(
                    attempt,
                    kind = %job.event.kind,
                    event_id = %job.event.event_id,
                    owed = job.owed(),
                    waiting_ms = started.elapsed().as_millis() as u64,
                    error = %error,
                    "outbox write failed; retrying without committing the offset"
                );
            }
            if self
                .try_park(message, job, attempt, started.elapsed())
                .await
                && job.owed() == 0
            {
                return true;
            }
            if wait_for(
                shutdown,
                jittered_delay(ROUTE_RETRY_BASE, ROUTE_RETRY_MAX, attempt),
            )
            .await
            {
                return false;
            }
        }
    }

    /// Park the owed recipients the policy gives up on. A recipient leaves the owed set only after the record
    /// carrying its write has been durably produced.
    async fn try_park(
        &self,
        message: &ReceivedMessage,
        job: &mut Job,
        attempts: u32,
        age: Duration,
    ) -> bool {
        let Some(parking) = &self.parking else {
            return false;
        };
        let healthy = job.had_success() || self.router.recently_wrote(HEALTHY_WINDOW);
        let selected = parking
            .policy
            .select(age, healthy, &job.owed_users(), job.refusals());
        if selected.is_empty() {
            return false;
        }
        let reason = parking.policy.reason(age, healthy);
        let mut record = Record {
            v: PARKED_VERSION,
            parked_at: crate::contract::format_rfc3339_ms(unix_ms()),
            reason: reason.to_owned(),
            attempts: i64::from(attempts),
            topic: message.topic.clone(),
            partition: message.partition,
            offset: message.offset,
            event_id: job.event.event_id.clone(),
            kind: job.event.kind.clone(),
            score_ms: job.score,
            recipients: selected.clone(),
            ..Record::default()
        };
        record.set_outbox(&job.outbox);
        match tokio::time::timeout(PARK_ATTEMPT_TIMEOUT, parking.parker.park(&record)).await {
            Ok(Ok(())) => {}
            failure => {
                let error = match failure {
                    Ok(Err(error)) => error.to_string(),
                    _ => "park timed out".to_owned(),
                };
                metrics::counter!(m::PARK_FAILURES).increment(1);
                tracing::error!(
                    kind = %job.event.kind,
                    event_id = %job.event.event_id,
                    recipients = selected.len(),
                    reason,
                    error = %error,
                    "parking an owed outbox write failed; it stays owed and the offset stays held"
                );
                return false;
            }
        }
        metrics::counter!(m::PARKED_RECIPIENTS, "reason" => reason)
            .increment(selected.len() as u64);
        tracing::error!(
            kind = %job.event.kind,
            event_id = %job.event.event_id,
            recipients = selected.len(),
            reason,
            topic = %message.topic,
            partition = message.partition,
            offset = message.offset,
            attempts,
            "outbox write parked for redrive: these recipients will not see this event on reconnect until it is redriven"
        );
        job.parked(&selected);
        true
    }

    /// Look up where the recipients are and hand the pushes to the node queues.
    async fn route(&self, shutdown: &mut watch::Receiver<bool>, job: &Job) -> bool {
        let started = Instant::now();
        let mut attempt: u32 = 0;
        loop {
            attempt = attempt.saturating_add(1);
            let outcome =
                tokio::time::timeout(LOOKUP_ATTEMPT_TIMEOUT, self.router.dispatch(job)).await;
            let error = match outcome {
                Ok(Ok(())) => return true,
                Ok(Err(error)) => error,
                Err(_) => format!("routing lookup timed out after {LOOKUP_ATTEMPT_TIMEOUT:?}"),
            };
            if *shutdown.borrow() {
                return false;
            }
            self.mark_stuck(started);
            metrics::counter!(m::ROUTE_RETRIES).increment(1);
            if started.elapsed() >= ROUTE_GIVE_UP_AFTER {
                metrics::counter!(m::ROUTE_ABANDONED).increment(1);
                tracing::error!(
                    kind = %job.event.kind,
                    event_id = %job.event.event_id,
                    after_s = started.elapsed().as_secs(),
                    error = %error,
                    "routing lookup kept failing; live push abandoned (the event is in the replay outbox)"
                );
                return true;
            }
            if should_log(attempt) {
                tracing::error!(
                    attempt,
                    kind = %job.event.kind,
                    event_id = %job.event.event_id,
                    error = %error,
                    "routing lookup failed; retrying without committing the offset"
                );
            }
            if wait_for(
                shutdown,
                jittered_delay(ROUTE_RETRY_BASE, ROUTE_RETRY_MAX, attempt),
            )
            .await
            {
                return false;
            }
        }
    }

    async fn run_connected(
        &self,
        consumer: &Consumer,
        stuck: &mut StuckTracker,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<(), String> {
        while !*shutdown.borrow() {
            let batch = tokio::select! {
                _ = shutdown.changed() => return Ok(()),
                result = consumer.recv_batch(MAX_BATCH_SIZE, BATCH_LINGER) => match result {
                    Ok(batch) => batch,
                    Err(error) => {
                        m::stage_error(m::STAGE_FANOUT_FETCH, error.to_string().contains("timed out"));
                        return Err(error.to_string());
                    }
                },
            };
            if batch.is_empty() {
                continue;
            }
            stuck.on_batch_fetched(&batch);
            // Offsets are committed after each record is finished, but paced like Go's CommitInterval: the
            // highest finished offset per partition is flushed at most once a second, at the end of a batch
            // and before leaving on shutdown. (A flush per record would be one OffsetCommit request per event.)
            let mut finished: HashMap<(String, i32), i64> = HashMap::new();
            let mut last_flush = Instant::now();
            let mut flushed_topics: Vec<&str> = Vec::new();
            let mut stopped = false;
            for (index, message) in batch.iter().enumerate() {
                if let Some(timestamp) = message.timestamp.filter(|ts| *ts > 0) {
                    metrics::histogram!(m::EVENT_AGE, "topic" => message.topic.clone())
                        .record(((unix_ms() - timestamp).max(0)) as f64 / 1000.0);
                }
                if !self.deliver(shutdown, message).await {
                    // Shutting down mid-retry: the event is NOT processed, so its offset must not move; the
                    // next start re-reads it from the committed one. Earlier finished records still commit.
                    stopped = true;
                    break;
                }
                finished.insert((message.topic.clone(), message.partition), message.offset);
                flushed_topics.push(message.topic.as_str());
                // Records still waiting in this batch are the ones in flight: keep the stuck-consumer age
                // gauge on the oldest of THEM instead of clearing it when the first record commits.
                stuck.on_batch_fetched(&batch[index + 1..]);
                if last_flush.elapsed() >= COMMIT_INTERVAL {
                    self.flush_commits(consumer, &mut finished);
                    last_flush = Instant::now();
                }
            }
            self.flush_commits(consumer, &mut finished);
            if stopped {
                return Ok(());
            }
            stuck.on_commit(flushed_topics.iter().copied());
        }
        Ok(())
    }

    /// Commit the highest finished offset of each partition. A failure is logged and not retried: the next
    /// successful commit carries the offset, and blocking would stall delivery for a bookkeeping error whose
    /// worst case is re-reading an event clients already dedupe.
    fn flush_commits(&self, consumer: &Consumer, finished: &mut HashMap<(String, i32), i64>) {
        for ((topic, partition), offset) in finished.drain() {
            if let Err(error) = consumer.commit_offset(&topic, partition, offset) {
                m::stage_error(m::STAGE_FANOUT_COMMIT, false);
                tracing::warn!(
                    topic = %topic,
                    partition,
                    offset,
                    error = %error,
                    "kafka commit failed; event will be re-read"
                );
            }
        }
    }
}

/// Run the routed-delivery consumer until `shutdown`. Connect and loop failures reconnect with exponential
/// backoff (1 s to 30 s); one stuck-consumer tracker spans reconnects.
pub fn spawn(
    consumer: Arc<RouteConsumer>,
    brokers: Vec<String>,
    security: SecurityConfig,
    mut shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut stuck = StuckTracker::new("delivery-svc", CONSUMER_GROUP);
        let mut attempt: u32 = 0;
        // `ws_route_stuck_seconds` is a scrape-time gauge in Go; refresh it every second so it keeps climbing
        // while one call hangs.
        let ticker = {
            let consumer = Arc::clone(&consumer);
            let mut stop = shutdown.clone();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(1));
                loop {
                    tokio::select! {
                        _ = stop.changed() => return,
                        _ = tick.tick() => metrics::gauge!(m::ROUTE_STUCK_SECONDS).set(consumer.stuck_seconds()),
                    }
                }
            })
        };
        tracing::info!(group = CONSUMER_GROUP, topics = ?FANOUT_TOPICS, "routed delivery consumer started");
        while !*shutdown.borrow() {
            let connected = Consumer::with_offset_reset(
                &brokers,
                CONSUMER_GROUP,
                &FANOUT_TOPICS,
                security.clone(),
                "latest",
            );
            let connection = match connected {
                Ok(connection) => connection,
                Err(error) => {
                    attempt = attempt.saturating_add(1);
                    let delay = RECONNECT_BASE
                        .saturating_mul(
                            1u32.checked_shl(attempt.saturating_sub(1).min(5))
                                .unwrap_or(32),
                        )
                        .min(RECONNECT_MAX);
                    tracing::warn!(attempt, delay_s = delay.as_secs(), error = %error, "kafka_connect_retry");
                    if wait_for(&mut shutdown, delay).await {
                        break;
                    }
                    continue;
                }
            };
            attempt = 0;
            if let Err(error) = consumer
                .run_connected(&connection, &mut stuck, &mut shutdown)
                .await
            {
                tracing::error!(error = %error, "kafka read failed");
                if wait_for(&mut shutdown, Duration::from_secs(1)).await {
                    break;
                }
            }
        }
        stuck.on_shutdown();
        let _ = ticker.await;
        metrics::gauge!(m::ROUTE_STUCK_SECONDS).set(0.0);
        tracing::info!("routed delivery consumer stopped");
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_logged_first_then_at_doubling_attempts() {
        let logged: Vec<u32> = (1..=40).filter(|attempt| should_log(*attempt)).collect();
        assert_eq!(logged, [1, 2, 4, 8, 16, 32]);
        assert!(!should_log(0));
    }

    #[test]
    fn the_constants_match_go() {
        assert_eq!(CONSUMER_GROUP, "delivery-svc");
        assert_eq!(ROUTE_GIVE_UP_AFTER, Duration::from_secs(30));
        assert_eq!(HEALTHY_WINDOW, Duration::from_secs(3));
        assert_eq!(PERSIST_ATTEMPT_TIMEOUT, Duration::from_secs(5));
        assert_eq!(LOOKUP_ATTEMPT_TIMEOUT, Duration::from_secs(5));
    }
}
