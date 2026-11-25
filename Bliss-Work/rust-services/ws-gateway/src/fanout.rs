//! Broadcast fan-out mode, the port of `internal/fanout/{fanout,persist}.go` (+ `contract/score.go` use).
//!
//! **This is the DEFAULT mode of the Go gateway** (`WS_FANOUT_MODE` unset = `broadcast`): every gateway pod
//! consumes the ENTIRE event stream under its OWN stable consumer group, pushes each event to its local
//! sockets immediately, and writes the replay outbox. (`routed` mode, where delivery-svc does this once and
//! pushes to pods, is `router.rs` / `route_consumer.rs`; pods can be flipped one at a time because delivery is
//! idempotent and clients dedupe on `eventId`.) A Rust gateway with no broadcast mode delivers nothing unless
//! delivery-svc runs.
//!
//! ## Shape (differs from routed delivery on purpose)
//! 1. LIVE FIRST: every recipient with a local socket gets the event before any Redis write, so an unhealthy
//!    replay outbox never delays delivery.
//! 2. The durable outbox write happens on a small writer pool (8 tasks, queue 64) with a 2 s inline budget and
//!    two quick attempts. If it cannot be done quickly the record is DEFERRED to the [`Retrier`] (4 workers,
//!    100 ms to 5 s backoff) and live delivery continues. Once the store is known to be down, new records go
//!    straight to the retrier.
//! 3. Records therefore finish OUT OF ORDER, so the offset is committed by the [`CommitTracker`] only for the
//!    contiguous prefix of finished records. If 5,000 records are uncommittable, consumption PAUSES.
//! 4. A recipient whose write can never succeed is PARKED exactly as in routed mode (`park.rs`).
//! 5. When a deferred write finally lands, recipients who had no local socket at push time are pushed again
//!    (they may have connected meanwhile).
//!
//! The consumer group must be unique per node AND stable across restarts ([`broadcast_group_id`]): a group
//! derived from a per-process UUID would restart at the topic tip every time and skip whatever was published
//! while the pod was down, because this mode is the only writer of the replay outbox.
//!
//! Gateway integration (the bin owns it): build a [`Fanout`] with the node's `Hub` (see [`LiveHub`]), call
//! [`Fanout::spawn`], and refuse to start without a group id (Go exits with an explanation).
//!
//! Not ported: OpenTelemetry consumer spans.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bliss_kafka::consumer::{Consumer, ReceivedMessage};
use bliss_kafka::security::SecurityConfig;
use bliss_kafka::stuck::StuckTracker;
use tokio::sync::{mpsc, watch};

use crate::commit_tracker::{CommitTracker, Entry};
use crate::contract::{self, Event, FANOUT_TOPICS};
use crate::metrics as m;
use crate::park::{PARKED_VERSION, Record, next_refusals};
use crate::retrier::{Job, Retrier, RetryHandler};
use crate::route_consumer::Parking;
use crate::router::{OUTBOX_CHUNK, OutboxWriter, chunk, jittered_delay, without};

const INLINE_PERSIST_BUDGET: Duration = Duration::from_secs(2);
const INLINE_PERSIST_ATTEMPTS: u32 = 2;
const PERSIST_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
const PERSIST_WORKERS: usize = 8;
const PERSIST_QUEUE_CAP: usize = 64;
const RETRY_WORKERS: usize = 4;
const MAX_OUTSTANDING_RECORDS: usize = 5000;
const HEALTHY_WINDOW: Duration = Duration::from_secs(3);
const PARK_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BATCH_SIZE: usize = 100;
const BATCH_LINGER: Duration = Duration::from_millis(250);

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// `WS_BROADCAST_GROUP_ID`, else `ws-gateway-<hostname>`; `None` when neither is available (the caller must
/// refuse to start: an empty id would make every pod share one group).
pub fn broadcast_group_id(env_value: Option<&str>, hostname: Option<&str>) -> Option<String> {
    if let Some(value) = env_value.map(str::trim).filter(|value| !value.is_empty()) {
        return Some(value.to_owned());
    }
    hostname
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .map(|host| format!("ws-gateway-{host}"))
}

/// The local sockets of this gateway node, as the fan-out sees them.
pub trait LiveHub: Send + Sync + 'static {
    /// Push `payload` to every local socket of `user_id`; `true` if at least one accepted it.
    fn fanout(&self, user_id: &str, payload: &[u8]) -> impl Future<Output = bool> + Send;
}

impl LiveHub for crate::gateway::Hub {
    async fn fanout(&self, user_id: &str, payload: &[u8]) -> bool {
        self.deliver_to_user(user_id, payload).await > 0
    }
}

/// An event between "consumed" and "durable".
pub struct Prep {
    pub kind: String,
    pub event_id: String,
    pub recipients: Vec<String>,
    pub score: i64,
    pub occurred_ms: Option<i64>,
    /// What sockets receive.
    pub payload: Vec<u8>,
    /// What the replay outbox stores (possibly a compact reference).
    pub outbox: Vec<u8>,
    had_success: bool,
    pending: Vec<Vec<String>>,
    refusals: HashMap<String, u32>,
    /// Recipients with no local socket when pushed live.
    offline: Vec<String>,
}

impl Prep {
    fn owed(&self) -> usize {
        self.pending.iter().map(Vec::len).sum()
    }
}

/// Decode a raw event and compute its recipients; `None` when it must simply be skipped (unparseable, or
/// addressed to no one: its offset is free to move).
pub fn prepare(raw: &[u8]) -> Option<Prep> {
    let event = match Event::parse(raw) {
        Ok(event) => event,
        Err(error) => {
            tracing::warn!(error = %error, "skip unparseable event");
            metrics::counter!(m::EVENTS_SKIPPED, "reason" => m::SKIP_UNPARSEABLE).increment(1);
            return None;
        }
    };
    let recipients = event.recipients_of();
    if recipients.is_empty() {
        return None;
    }
    let payload = contract::delivery_payload(raw);
    let outbox = contract::try_compact(&event, &payload);
    let score = contract::epoch_ms(&event.occurred_at, now_ms());
    let occurred_ms = contract::parse_rfc3339_ms(&event.occurred_at);
    Some(Prep {
        pending: chunk(&recipients, OUTBOX_CHUNK),
        kind: event.kind,
        event_id: event.event_id,
        recipients,
        score,
        occurred_ms,
        payload,
        outbox,
        had_success: false,
        refusals: HashMap::new(),
        offline: Vec::new(),
    })
}

/// Split every multi-recipient owed chunk in half, so a retry isolates the one recipient whose write keeps
/// failing instead of failing the whole chunk again. Single-recipient chunks stay as they are.
pub fn isolate_chunks(owed: Vec<Vec<String>>) -> Vec<Vec<String>> {
    owed.into_iter()
        .flat_map(|users| {
            if users.len() > 1 {
                let mid = users.len() / 2;
                vec![users[..mid].to_vec(), users[mid..].to_vec()]
            } else {
                vec![users]
            }
        })
        .collect()
}

struct InlineJob {
    entry: Entry,
    prep: Prep,
}

struct Core<H: LiveHub> {
    hub: Arc<H>,
    writer: Arc<OutboxWriter>,
    consumer: Arc<Consumer>,
    tracker: CommitTracker,
    /// Orders commits from the fetch loop, the writers and the retrier.
    commit_lock: Mutex<()>,
    parking: Option<Arc<Parking>>,
    retrier: OnceLock<Arc<Retrier<Prep, Core<H>>>>,
    store_down: AtomicBool,
    down_since_ms: AtomicI64,
}

impl<H: LiveHub> Core<H> {
    fn commit(&self, entry: &Entry) {
        let Ok(_guard) = self.commit_lock.lock() else {
            return;
        };
        let Some(commit) = self.tracker.finish(entry) else {
            return;
        };
        if let Err(error) =
            self.consumer
                .commit_offset(&commit.topic, commit.partition, commit.offset)
        {
            m::stage_error(m::STAGE_FANOUT_COMMIT, false);
            tracing::warn!(
                topic = %commit.topic,
                partition = commit.partition,
                offset = commit.offset,
                error = %error,
                "kafka commit failed; event will be re-read"
            );
        }
    }

    fn defer(&self, job: InlineJob) {
        metrics::counter!(m::PERSIST_DEFERRED).increment(1);
        if let Some(retrier) = self.retrier.get() {
            retrier.add(job.entry, job.prep);
        }
    }

    async fn push_live(&self, prep: &mut Prep) {
        for user in &prep.recipients {
            if self.hub.fanout(user, &prep.payload).await {
                metrics::counter!(m::FANOUT_DELIVERED).increment(1);
            } else {
                metrics::counter!(m::FANOUT_DISCARDED).increment(1);
                prep.offline.push(user.clone());
            }
        }
        if let Some(occurred) = prep.occurred_ms {
            metrics::histogram!(m::DELIVERY_LATENCY).record((now_ms() - occurred) as f64 / 1000.0);
        }
    }

    /// Write every owed chunk once. `isolate` splits the failed chunks afterwards (only while the store is
    /// healthy, so a poison recipient is narrowed down without mistaking an outage for one).
    async fn persist(&self, prep: &mut Prep, isolate: bool) -> Result<(), String> {
        if prep.pending.is_empty() {
            return Ok(());
        }
        let folded = self
            .writer
            .persist_chunks(&prep.pending, prep.score, &prep.outbox)
            .await;
        prep.had_success = folded.landed;
        prep.refusals = if folded.rejected.is_empty() {
            HashMap::new()
        } else {
            next_refusals(&prep.refusals, &folded.rejected)
        };
        let healthy = prep.had_success || self.writer.recently_wrote(HEALTHY_WINDOW);
        prep.pending = if isolate && healthy {
            isolate_chunks(folded.owed)
        } else {
            folded.owed
        };
        folded.first_error.map_or(Ok(()), Err)
    }

    async fn persist_quickly(&self, prep: &mut Prep) -> Result<(), String> {
        let mut last = String::new();
        for attempt in 1..=INLINE_PERSIST_ATTEMPTS {
            match self.persist(prep, false).await {
                Ok(()) => return Ok(()),
                Err(error) => last = error,
            }
            if attempt < INLINE_PERSIST_ATTEMPTS {
                tokio::time::sleep(jittered_delay(
                    Duration::from_millis(20),
                    Duration::from_millis(200),
                    attempt,
                ))
                .await;
            }
        }
        Err(last)
    }

    fn mark_store_down(&self, error: &str, entry: &Entry) {
        if self.writer.recently_wrote(HEALTHY_WINDOW) {
            return; // someone's write just landed: this was one bad recipient, not an outage
        }
        if self
            .store_down
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.down_since_ms.store(now_ms(), Ordering::SeqCst);
            tracing::warn!(
                topic = %entry.topic,
                partition = entry.partition,
                offset = entry.offset,
                error,
                "replay outbox unavailable: continuing live delivery, deferring durable writes; offsets stay uncommitted until they succeed"
            );
        }
    }

    /// A deferred write finished: push again to recipients who were offline at the first push, and note the
    /// end of the outage.
    async fn recovered(&self, prep: &Prep, attempts: u32) {
        for user in &prep.offline {
            let _ = self.hub.fanout(user, &prep.payload).await;
        }
        if self
            .store_down
            .compare_exchange(true, false, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let since_ms = now_ms() - self.down_since_ms.load(Ordering::SeqCst);
            tracing::info!(outage_ms = since_ms, attempts, "replay outbox recovered");
        }
    }

    /// Park the owed recipients the policy gives up on; `true` only when nothing is owed afterwards.
    async fn try_park(&self, job: &mut Job<Prep>) -> bool {
        let Some(parking) = &self.parking else {
            return false;
        };
        let prep = &mut job.data;
        let healthy = prep.had_success || self.writer.recently_wrote(HEALTHY_WINDOW);
        let age = job.enqueued.elapsed();
        let owed: Vec<String> = prep.pending.iter().flatten().cloned().collect();
        let selected = parking.policy.select(age, healthy, &owed, &prep.refusals);
        if selected.is_empty() {
            return false;
        }
        let reason = parking.policy.reason(age, healthy);
        let mut record = Record {
            v: PARKED_VERSION,
            parked_at: contract::format_rfc3339_ms(now_ms()),
            reason: reason.to_owned(),
            attempts: i64::from(job.attempts),
            topic: job.entry.topic.clone(),
            partition: job.entry.partition,
            offset: job.entry.offset,
            event_id: prep.event_id.clone(),
            kind: prep.kind.clone(),
            score_ms: prep.score,
            recipients: selected.clone(),
            ..Record::default()
        };
        record.set_outbox(&prep.outbox);
        match tokio::time::timeout(PARK_ATTEMPT_TIMEOUT, parking.parker.park(&record)).await {
            Ok(Ok(())) => {}
            failure => {
                let error = match failure {
                    Ok(Err(error)) => error.to_string(),
                    _ => "park timed out".to_owned(),
                };
                metrics::counter!(m::PARK_FAILURES).increment(1);
                tracing::error!(
                    kind = %prep.kind,
                    event_id = %prep.event_id,
                    recipients = selected.len(),
                    reason,
                    error = %error,
                    "parking an owed replay-outbox write failed; it stays owed and the offset stays held"
                );
                return false;
            }
        }
        metrics::counter!(m::PARKED_RECIPIENTS, "reason" => reason)
            .increment(selected.len() as u64);
        tracing::error!(
            kind = %prep.kind,
            event_id = %prep.event_id,
            recipients = selected.len(),
            reason,
            topic = %job.entry.topic,
            partition = job.entry.partition,
            offset = job.entry.offset,
            attempts = job.attempts,
            "replay-outbox write parked for redrive: these recipients will not see this event on reconnect until it is redriven"
        );
        prep.pending = without(&prep.pending, &selected);
        prep.pending.is_empty()
    }

    async fn deliver_event(
        &self,
        queue: &mpsc::Sender<InlineJob>,
        shutdown: &mut watch::Receiver<bool>,
        message: &ReceivedMessage,
    ) {
        let entry = self
            .tracker
            .begin(&message.topic, message.partition, message.offset);
        metrics::counter!(m::EVENTS_CONSUMED).increment(1);
        if let Some(timestamp) = message.timestamp.filter(|ts| *ts > 0) {
            metrics::histogram!(m::EVENT_AGE, "topic" => message.topic.clone())
                .record((now_ms() - timestamp).max(0) as f64 / 1000.0);
        }
        let Some(mut prep) = message.payload.as_deref().and_then(prepare) else {
            self.commit(&entry);
            return;
        };
        metrics::counter!(m::RECIPIENTS).increment(prep.recipients.len() as u64);
        self.push_live(&mut prep).await;
        let job = InlineJob { entry, prep };
        if self.store_down.load(Ordering::SeqCst) {
            self.defer(job);
            return;
        }
        tokio::select! {
            sent = queue.send(job) => {
                if let Err(rejected) = sent {
                    self.defer(rejected.0);
                }
            }
            _ = shutdown.changed() => {}
        }
    }
}

impl<H: LiveHub> RetryHandler<Prep> for Core<H> {
    async fn attempt(&self, job: &mut Job<Prep>) -> bool {
        let isolate = job.attempts >= 2;
        // `data` is borrowed mutably by persist; take it out so `job` can be used by try_park afterwards.
        // Only the Redis write is bounded by the 5 s attempt budget (Go: the attempt context); parking has its
        // own 15 s budget and must not be cut off by it.
        let result = match tokio::time::timeout(
            PERSIST_ATTEMPT_TIMEOUT,
            self.persist(&mut job.data, isolate),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => {
                m::stage_error(m::STAGE_FANOUT_PERSIST, true);
                Err(format!(
                    "outbox write timed out after {PERSIST_ATTEMPT_TIMEOUT:?}"
                ))
            }
        };
        let error = match result {
            Ok(()) => {
                self.recovered(&job.data, job.attempts).await;
                return true;
            }
            Err(error) => error,
        };
        metrics::counter!(m::FANOUT_RETRIES).increment(1);
        let attempt = job.attempts;
        if attempt != 0 && attempt & (attempt - 1) == 0 {
            tracing::error!(
                attempt,
                kind = %job.data.kind,
                event_id = %job.data.event_id,
                owed = job.data.owed(),
                waiting_ms = job.enqueued.elapsed().as_millis() as u64,
                error = %error,
                "replay outbox write still failing; retrying without committing the offset"
            );
        }
        if self.try_park(job).await {
            self.recovered(&job.data, job.attempts).await;
            return true;
        }
        false
    }

    fn done(&self, job: &Job<Prep>) {
        self.commit(&job.entry);
    }
}

pub struct Fanout<H: LiveHub> {
    hub: Arc<H>,
    writer: Arc<OutboxWriter>,
    parking: Option<Arc<Parking>>,
    brokers: Vec<String>,
    group_id: String,
    security: SecurityConfig,
}

impl<H: LiveHub> Fanout<H> {
    pub fn new(
        hub: Arc<H>,
        writer: Arc<OutboxWriter>,
        brokers: Vec<String>,
        group_id: String,
        security: SecurityConfig,
        parking: Option<Parking>,
    ) -> Self {
        Self {
            hub,
            writer,
            parking: parking.map(Arc::new),
            brokers,
            group_id,
            security,
        }
    }

    /// Run until `shutdown`; connect and read failures reconnect with a 1 s pause (as Go's reader loop does).
    /// A reconnect starts a fresh commit tracker: uncommitted records are re-read and the work is idempotent.
    pub fn spawn(self, mut shutdown: watch::Receiver<bool>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut stuck = StuckTracker::new("ws-gateway", "ws-gateway-broadcast");
            tracing::info!(topics = ?FANOUT_TOPICS, group = %self.group_id, "kafka fan-out consumer started");
            while !*shutdown.borrow() {
                let consumer = match Consumer::with_offset_reset(
                    &self.brokers,
                    &self.group_id,
                    &FANOUT_TOPICS,
                    self.security.clone(),
                    "latest",
                ) {
                    Ok(consumer) => Arc::new(consumer),
                    Err(error) => {
                        tracing::error!(error = %error, "kafka read failed");
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                            _ = shutdown.changed() => {}
                        }
                        continue;
                    }
                };
                if let Err(error) = self
                    .run_connected(consumer, &mut stuck, &mut shutdown)
                    .await
                {
                    tracing::error!(error = %error, "kafka read failed");
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                        _ = shutdown.changed() => {}
                    }
                }
            }
            stuck.on_shutdown();
            tracing::info!("kafka fan-out consumer stopped");
        })
    }

    async fn run_connected(
        &self,
        consumer: Arc<Consumer>,
        stuck: &mut StuckTracker,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<(), String> {
        let core = Arc::new(Core {
            hub: Arc::clone(&self.hub),
            writer: Arc::clone(&self.writer),
            consumer: Arc::clone(&consumer),
            tracker: CommitTracker::new(),
            commit_lock: Mutex::new(()),
            parking: self.parking.clone(),
            retrier: OnceLock::new(),
            store_down: AtomicBool::new(false),
            down_since_ms: AtomicI64::new(0),
        });
        let retrier = Retrier::new(
            Arc::clone(&core),
            RETRY_WORKERS,
            Duration::from_millis(100),
            Duration::from_secs(5),
            // persist (5 s) + park (15 s) + margin: the handler bounds each of them itself.
            PERSIST_ATTEMPT_TIMEOUT + PARK_ATTEMPT_TIMEOUT + Duration::from_secs(5),
        );
        let _ = core.retrier.set(Arc::clone(&retrier));
        // The helper tasks stop on THIS connection's signal, not only on process shutdown: when the fetch loop
        // ends because Kafka failed, they must stop too or `run_connected` would wait for them forever and the
        // consumer would never reconnect.
        let (stop_tx, stop_rx) = watch::channel(false);
        let mut tasks = vec![tokio::spawn(Arc::clone(&retrier).run(stop_rx.clone()))];

        let (queue, receiver) = mpsc::channel::<InlineJob>(PERSIST_QUEUE_CAP);
        let receiver = Arc::new(tokio::sync::Mutex::new(receiver));
        for _ in 0..PERSIST_WORKERS {
            let core = Arc::clone(&core);
            let receiver = Arc::clone(&receiver);
            let mut stop = stop_rx.clone();
            tasks.push(tokio::spawn(async move {
                loop {
                    let job = {
                        let mut receiver = receiver.lock().await;
                        tokio::select! {
                            _ = stop.changed() => return,
                            job = receiver.recv() => job,
                        }
                    };
                    let Some(mut job) = job else { return };
                    match tokio::time::timeout(
                        INLINE_PERSIST_BUDGET,
                        core.persist_quickly(&mut job.prep),
                    )
                    .await
                    {
                        Ok(Ok(())) => core.commit(&job.entry),
                        failure => {
                            let error = match failure {
                                Ok(Err(error)) => error,
                                _ => "inline outbox write timed out".to_owned(),
                            };
                            core.mark_store_down(&error, &job.entry);
                            core.defer(job);
                        }
                    }
                }
            }));
        }
        // Gauges Go computes at scrape time (so a stuck persister cannot leave a stale number): refreshed
        // every second here.
        {
            let core = Arc::clone(&core);
            let retrier = Arc::clone(&retrier);
            let mut stop = stop_rx.clone();
            tasks.push(tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(1));
                loop {
                    tokio::select! {
                        _ = stop.changed() => return,
                        _ = tick.tick() => {
                            let (backlog, oldest) = retrier.stats();
                            metrics::gauge!(m::PERSIST_BACKLOG).set(backlog as f64);
                            metrics::gauge!(m::PERSIST_OLDEST_AGE).set(oldest.as_secs_f64());
                            metrics::gauge!(m::COMMIT_OUTSTANDING).set(core.tracker.outstanding() as f64);
                        }
                    }
                }
            }));
        }

        let result = self.fetch_loop(&core, &queue, stuck, shutdown).await;
        drop(queue);
        let _ = stop_tx.send(true);
        metrics::gauge!(m::CONSUMER_PAUSED).set(0.0);
        for task in tasks {
            let _ = task.await;
        }
        result
    }

    async fn fetch_loop(
        &self,
        core: &Arc<Core<H>>,
        queue: &mpsc::Sender<InlineJob>,
        stuck: &mut StuckTracker,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<(), String> {
        loop {
            if *shutdown.borrow() {
                return Ok(());
            }
            if core.tracker.outstanding() >= MAX_OUTSTANDING_RECORDS {
                metrics::gauge!(m::CONSUMER_PAUSED).set(1.0);
                tracing::warn!(
                    outstanding = core.tracker.outstanding(),
                    limit = MAX_OUTSTANDING_RECORDS,
                    "fan-out consumption paused: too many records are uncommittable"
                );
            }
            let ok = core
                .tracker
                .wait_below(MAX_OUTSTANDING_RECORDS, shutdown)
                .await;
            metrics::gauge!(m::CONSUMER_PAUSED).set(0.0);
            if !ok {
                return Ok(());
            }
            let batch = tokio::select! {
                _ = shutdown.changed() => return Ok(()),
                result = core.consumer.recv_batch(MAX_BATCH_SIZE, BATCH_LINGER) => match result {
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
            for message in &batch {
                core.deliver_event(queue, shutdown, message).await;
            }
            // `StuckTracker::on_commit` mirrors Python's "last successful commit"; the tracker commits
            // out of band, so the gauge is advanced when the fetch loop sees the backlog empty.
            if core.tracker.outstanding() == 0 {
                stuck.on_commit(batch.iter().map(|message| message.topic.as_str()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_group_id_is_the_env_value_else_the_hostname_else_nothing() {
        assert_eq!(
            broadcast_group_id(Some(" custom "), Some("host")).as_deref(),
            Some("custom")
        );
        assert_eq!(
            broadcast_group_id(None, Some("pod-1 ")).as_deref(),
            Some("ws-gateway-pod-1")
        );
        assert_eq!(
            broadcast_group_id(Some("  "), Some("pod-1")).as_deref(),
            Some("ws-gateway-pod-1")
        );
        assert_eq!(
            broadcast_group_id(None, None),
            None,
            "an empty id must make the caller refuse to start"
        );
        assert_eq!(broadcast_group_id(None, Some("  ")), None);
    }

    #[test]
    fn prepare_skips_unparseable_and_unaddressed_events_and_scores_by_occurred_at() {
        assert!(prepare(b"garbage").is_none());
        assert!(prepare(br#"{"type":"mail.outbound","members":["a"]}"#).is_none());
        assert!(prepare(br#"{"type":"nonsense"}"#).is_none());
        let prep = prepare(
            br#"{"type":"channel.message.created","members":["a","b"],"occurredAt":"1970-01-01T00:00:02Z","body":"x"}"#,
        )
        .unwrap();
        assert_eq!(prep.recipients, ["a", "b"]);
        assert_eq!(prep.score, 2000);
        assert_eq!(prep.occurred_ms, Some(2000));
        assert!(
            !String::from_utf8(prep.payload.clone())
                .unwrap()
                .contains("members")
        );
        assert_eq!(prep.pending.concat(), ["a", "b"]);
        assert_eq!(prep.owed(), 2);
    }

    #[test]
    fn a_new_message_is_stored_compact_but_pushed_in_full() {
        let raw = br#"{"type":"message.created","recipientId":"r","senderId":"s","eventId":"11111111-1111-4111-8111-111111111111","messageId":"22222222-2222-4222-8222-222222222222","body":"hello"}"#;
        let prep = prepare(raw).unwrap();
        assert!(contract::is_compact_ref(&prep.outbox));
        assert!(
            String::from_utf8(prep.payload.clone())
                .unwrap()
                .contains("hello")
        );
        assert_eq!(prep.recipients, ["r", "s"]);
    }

    #[test]
    fn isolation_halves_multi_recipient_chunks_and_leaves_singletons() {
        let owed = vec![
            ["a", "b", "c", "d"].map(str::to_owned).to_vec(),
            vec!["e".to_owned()],
            ["f", "g", "h"].map(str::to_owned).to_vec(),
        ];
        let split = isolate_chunks(owed);
        assert_eq!(
            split,
            vec![
                vec!["a".to_owned(), "b".into()],
                vec!["c".to_owned(), "d".into()],
                vec!["e".to_owned()],
                vec!["f".to_owned()],
                vec!["g".to_owned(), "h".into()],
            ]
        );
    }

    #[test]
    fn the_constants_match_go() {
        assert_eq!(INLINE_PERSIST_BUDGET, Duration::from_secs(2));
        assert_eq!(INLINE_PERSIST_ATTEMPTS, 2);
        assert_eq!(PERSIST_WORKERS, 8);
        assert_eq!(PERSIST_QUEUE_CAP, 64);
        assert_eq!(RETRY_WORKERS, 4);
        assert_eq!(MAX_OUTSTANDING_RECORDS, 5000);
    }
}
