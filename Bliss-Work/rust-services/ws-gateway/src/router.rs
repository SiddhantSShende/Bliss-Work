//! Routed delivery, the port of `services/ws-gateway/internal/router/{router,asyncpush}.go` and the store
//! operations it uses (`store/outbox.go` `AppendOutboxMulti`, `store/noderegistry.go` `NodesForUsers` /
//! `NodeAddrs`).
//!
//! One fan-out event becomes the set of pushes that deliver it. The ORDER OF OPERATIONS is load-bearing:
//!
//! 1. write the replay outbox (durability first, so a push that never lands is recovered on reconnect),
//! 2. read the routing table (who is online, and on which node),
//! 3. push to each node ONCE, batched per node.
//!
//! Reversing 1 and 3 would open a window where a delivery is on the wire but not recoverable.
//!
//! A failed push is deliberately NOT an error: by then every recipient's copy is durable in their outbox, so
//! a dead gateway costs that node's users a reconnect, not a message, and retrying would stall the whole
//! partition behind one pod that is mid-restart. Pushes go through bounded per-node queues
//! ([`AsyncPush`]): a slow node only delays and then sheds its own pushes, never another node's.
//!
//! Divergences this port FIXES in the earlier `delivery.rs` (they were bugs, not choices): the routing read
//! used a 30 s presence window where Go uses 120 s (a socket beats every 45 s, so connected users were
//! routed as offline about a third of the time); the outbox score was the wall clock, not the event's
//! `occurredAt`; the clustered outbox key had no hash tag; `message.created` omitted the sender; a push
//! refusal failed and re-read the whole batch; the replay outbox was written one recipient per round trip.
//!
//! STATUS: written without a compiler; never compiled or executed. Behaviour against a real Redis, Kafka and
//! gateway node is unverified.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bliss_redis::Redis;
use futures_util::StreamExt;
use serde_json::value::RawValue;
use tokio::sync::{mpsc, watch};

use crate::contract::{self, Event};
use crate::metrics as m;
use crate::park::next_refusals;
use crate::pushclient::{Delivery, PushClient};

/// Recipients covered by one pipelined outbox write, and chunks of one event written at once.
pub const OUTBOX_CHUNK: usize = 500;
pub const OUTBOX_PARALLEL: usize = 4;
/// Deepest replay any client can ask for; every write trims the user's ZSET to this (`maxReplayHard`).
pub const OUTBOX_MAX_ENTRIES: i64 = 100;
/// Replay buffers live a day (`outboxTTL`).
pub const OUTBOX_TTL_SECONDS: u64 = 24 * 60 * 60;
/// An entry untouched for this long is a dead socket (`presenceStaleAfter`).
pub const PRESENCE_STALE: Duration = Duration::from_secs(120);

const NODE_ADDR_CACHE_TTL: Duration = Duration::from_secs(10);
const NODE_ADDR_CACHE_MAX: usize = 4096;
const NODE_QUEUE_DEPTH: usize = 128;
const MAX_NODE_WORKERS: usize = 256;
const NODE_WORKER_IDLE: Duration = Duration::from_secs(30);
const PUSH_ATTEMPTS: u32 = 3;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// Full-jitter exponential delay, `backoff.Policy.Delay`: uniform in `[0, min(max, base * 2^(attempt-1)))`.
pub fn jittered_delay(base: Duration, max: Duration, attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1).min(32);
    let capped = base
        .checked_mul(1u32.checked_shl(exponent).unwrap_or(u32::MAX))
        .map_or(max, |delay| delay.min(max));
    let nanos = u64::try_from(capped.as_nanos()).unwrap_or(u64::MAX).max(1);
    let random = u64::try_from(uuid::Uuid::new_v4().as_u128() % u128::from(nanos)).unwrap_or(0);
    Duration::from_nanos(random)
}

/// Redis key shapes. In cluster mode the id is a hash tag so related keys of one id share a slot
/// (`store.tag`).
#[derive(Debug, Clone, Copy)]
pub struct Keys {
    pub clustered: bool,
}

impl Keys {
    fn tag(&self, id: &str) -> String {
        if self.clustered {
            format!("{{{id}}}")
        } else {
            id.to_owned()
        }
    }
    pub fn outbox(&self, user_id: &str) -> String {
        format!("outbox:user:{}", self.tag(user_id))
    }
    pub fn presence(&self, user_id: &str) -> String {
        format!("presence:u:{}", self.tag(user_id))
    }
    pub fn node(&self, node_id: &str) -> String {
        format!("node:{}", self.tag(node_id))
    }
}

/// An event partway through being routed. A retry resumes it where the last attempt stopped: the recipient
/// chunks whose outbox write is still owed, not everything.
pub struct Job {
    pub event: Event,
    pub recipients: Vec<String>,
    /// What sockets receive.
    pub payload: Arc<RawValue>,
    /// What the replay outbox stores (possibly a compact reference).
    pub outbox: Vec<u8>,
    pub score: i64,
    pending: Vec<Vec<String>>,
    refusals: HashMap<String, u32>,
    had_success: bool,
}

impl Job {
    pub fn owed(&self) -> usize {
        self.pending.iter().map(Vec::len).sum()
    }
    pub fn owed_users(&self) -> Vec<String> {
        self.pending.iter().flatten().cloned().collect()
    }
    pub fn refusals(&self) -> &HashMap<String, u32> {
        &self.refusals
    }
    pub fn had_success(&self) -> bool {
        self.had_success
    }
    /// Remove recipients whose write has been parked from what is owed.
    pub fn parked(&mut self, users: &[String]) {
        self.pending = without(&self.pending, users);
    }
}

pub fn chunk(ids: &[String], size: usize) -> Vec<Vec<String>> {
    ids.chunks(size.max(1)).map(<[String]>::to_vec).collect()
}

/// `chunks` minus `drop`, re-chunked. Empty when nothing remains.
pub fn without(chunks: &[Vec<String>], drop: &[String]) -> Vec<Vec<String>> {
    let gone: HashSet<&String> = drop.iter().collect();
    let keep: Vec<String> = chunks
        .iter()
        .flatten()
        .filter(|user| !gone.contains(user))
        .cloned()
        .collect();
    chunk(&keep, OUTBOX_CHUNK)
}

/// One batch per node: a node holding forty of the recipients gets ONE request. A user on two nodes appears
/// in both batches; each node fans out only to the sockets it holds.
pub fn group_by_node(
    recipients: &[String],
    nodes_by_user: &HashMap<String, Vec<String>>,
    payload: &Arc<RawValue>,
) -> HashMap<String, Vec<Delivery>> {
    let mut by_node: HashMap<String, Vec<Delivery>> = HashMap::new();
    for user in recipients {
        for node in nodes_by_user.get(user).into_iter().flatten() {
            by_node.entry(node.clone()).or_default().push(Delivery {
                user_id: user.clone(),
                payload: Arc::clone(payload),
            });
        }
    }
    by_node
}

pub fn count_routed(nodes_by_user: &HashMap<String, Vec<String>>, recipients: &[String]) -> usize {
    recipients
        .iter()
        .filter(|user| {
            nodes_by_user
                .get(*user)
                .is_some_and(|nodes| !nodes.is_empty())
        })
        .count()
}

/// Node ids from a presence ZSET's `nodeId:connId` members, first-seen order, no duplicates, no malformed.
pub fn nodes_of_members(members: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for member in members {
        let Some((node, _)) = member.split_once(':') else {
            continue;
        };
        if node.is_empty() || !seen.insert(node) {
            continue;
        }
        out.push(node.to_owned());
    }
    out
}

/// How one chunk's pipelined outbox write went.
#[derive(Debug, PartialEq, Eq)]
pub enum ChunkOutcome {
    Ok,
    /// Some users' commands failed, the rest landed: exactly these are still owed.
    Partial {
        failed: Vec<String>,
        rejected: Vec<String>,
        error: String,
    },
    /// The pipeline itself failed (connection, timeout): every user of the chunk is owed, and nothing is
    /// known to have landed.
    Whole {
        error: String,
    },
}

/// The new owed set after one `persist` attempt.
#[derive(Debug, PartialEq, Eq)]
pub struct Folded {
    pub owed: Vec<Vec<String>>,
    pub landed: bool,
    pub rejected: Vec<String>,
    pub first_error: Option<String>,
}

/// Fold per-chunk outcomes (same order as `chunks`) into what is still owed, exactly as Go's `Persist`.
pub fn fold_outcomes(chunks: &[Vec<String>], outcomes: Vec<ChunkOutcome>) -> Folded {
    let mut owed: Vec<Vec<String>> = Vec::new();
    let mut exact: Vec<String> = Vec::new();
    let mut rejected: Vec<String> = Vec::new();
    let mut landed = false;
    let mut first_error = None;
    for (chunk, outcome) in chunks.iter().zip(outcomes) {
        match outcome {
            ChunkOutcome::Ok => landed = true,
            ChunkOutcome::Partial {
                failed,
                rejected: rej,
                error,
            } => {
                first_error.get_or_insert(error);
                if failed.len() < chunk.len() {
                    landed = true;
                }
                exact.extend(failed);
                rejected.extend(rej);
            }
            ChunkOutcome::Whole { error } => {
                first_error.get_or_insert(error);
                owed.push(chunk.clone());
            }
        }
    }
    if !exact.is_empty() {
        owed.extend(chunk(&exact, OUTBOX_CHUNK));
    }
    Folded {
        owed,
        landed,
        rejected,
        first_error,
    }
}

/// Node id to base URL, cached for a third of the node TTL. A node id is a fresh UUID minted at process
/// start and only ever registers the same address, so a cached answer cannot be wrong in the way a cached
/// presence read can; the only miss is a node that has DIED (already stale by up to the node TTL in Redis).
/// Misses are NOT cached: an unregistered node is very often one that is about to register.
#[derive(Default)]
pub struct AddrCache {
    entries: Mutex<HashMap<String, (String, Instant)>>,
}

impl AddrCache {
    pub fn get(&self, node: &str) -> Option<String> {
        let entries = self.entries.lock().ok()?;
        let (addr, stored) = entries.get(node)?;
        (stored.elapsed() < NODE_ADDR_CACHE_TTL).then(|| addr.clone())
    }

    pub fn put(&self, node: &str, addr: &str) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        // Full AND a new key: prune expired entries, then (like Go's ttlcache) drop everything rather than
        // refuse to cache the newest node for as long as stale ones sit in the map. A miss is one Redis read.
        if entries.len() >= NODE_ADDR_CACHE_MAX && !entries.contains_key(node) {
            entries.retain(|_, (_, stored)| stored.elapsed() < NODE_ADDR_CACHE_TTL);
            if entries.len() >= NODE_ADDR_CACHE_MAX {
                entries.clear();
            }
        }
        entries.insert(node.to_owned(), (addr.to_owned(), Instant::now()));
    }

    /// A push that failed is the strongest evidence a cached address no longer points at a live pod.
    pub fn forget(&self, node: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(node);
        }
    }
}

struct PushJob {
    node_id: String,
    addr: String,
    deliveries: Vec<Delivery>,
}

/// Bounded per-node push queues. A push is best-effort by design (every recipient's copy is already durable),
/// so waiting for it only coupled the consumer to the slowest gateway. Queued per node, a slow pod delays and
/// then sheds its own pushes (counted; replayed from the outbox on reconnect), and pushes to one node still
/// leave in event order.
pub struct AsyncPush {
    pusher: Arc<PushClient>,
    cache: Arc<AddrCache>,
    nodes: Mutex<HashMap<String, mpsc::Sender<PushJob>>>,
    shutdown: watch::Receiver<bool>,
}

impl AsyncPush {
    pub fn new(
        pusher: Arc<PushClient>,
        cache: Arc<AddrCache>,
        shutdown: watch::Receiver<bool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            pusher,
            cache,
            nodes: Mutex::new(HashMap::new()),
            shutdown,
        })
    }

    pub fn dispatch(
        self: &Arc<Self>,
        by_node: HashMap<String, Vec<Delivery>>,
        addrs: &HashMap<String, String>,
    ) {
        for (node_id, deliveries) in by_node {
            let count = deliveries.len() as u64;
            let Some(addr) = addrs.get(&node_id) else {
                // The node's registration expired between the presence read and here: it died or is
                // mid-restart. Its users' events are in the outbox. Its own series, not push errors.
                metrics::counter!(m::PUSH_NODE_EXPIRED).increment(count);
                continue;
            };
            if !self.enqueue(PushJob {
                node_id,
                addr: addr.clone(),
                deliveries,
            }) {
                metrics::counter!(m::PUSH_SHED).increment(count);
                metrics::counter!(m::PUSH_REQUESTS, "result" => "error").increment(1);
            }
        }
    }

    fn enqueue(self: &Arc<Self>, job: PushJob) -> bool {
        if *self.shutdown.borrow() {
            return false;
        }
        let Ok(mut nodes) = self.nodes.lock() else {
            return false;
        };
        let sender = match nodes.get(&job.node_id) {
            Some(sender) => sender.clone(),
            None => {
                if nodes.len() >= MAX_NODE_WORKERS {
                    return false;
                }
                let (sender, receiver) = mpsc::channel(NODE_QUEUE_DEPTH);
                nodes.insert(job.node_id.clone(), sender.clone());
                let this = Arc::clone(self);
                let node_id = job.node_id.clone();
                tokio::spawn(async move { this.work(node_id, receiver).await });
                sender
            }
        };
        sender.try_send(job).is_ok()
    }

    async fn work(self: Arc<Self>, node_id: String, mut queue: mpsc::Receiver<PushJob>) {
        let mut shutdown = self.shutdown.clone();
        loop {
            let next = tokio::select! {
                _ = shutdown.changed() => return,
                next = tokio::time::timeout(NODE_WORKER_IDLE, queue.recv()) => next,
            };
            match next {
                Ok(Some(job)) => self.send(job).await,
                Ok(None) => return,
                Err(_) => {
                    // Idle: retire, but only if nothing slipped in. `enqueue` holds this same lock while it
                    // inserts and sends, so no job can be lost between the check and the removal.
                    let leftover = {
                        let Ok(mut nodes) = self.nodes.lock() else {
                            return;
                        };
                        match queue.try_recv() {
                            Ok(job) => Some(job),
                            Err(_) => {
                                nodes.remove(&node_id);
                                None
                            }
                        }
                    };
                    match leftover {
                        Some(job) => self.send(job).await,
                        None => return,
                    }
                }
            }
        }
    }

    async fn send(&self, job: PushJob) {
        let count = job.deliveries.len() as u64;
        let mut last_error = None;
        for attempt in 1..=PUSH_ATTEMPTS {
            let result = self.pusher.push(&job.addr, &job.deliveries).await;
            let label = m::result_label(&result);
            metrics::counter!(m::PUSH_REQUESTS, "result" => label).increment(1);
            match result {
                Ok(_) => {
                    metrics::counter!(m::PUSH_SENT, "result" => label).increment(count);
                    return;
                }
                Err(error) => {
                    m::stage_error(m::STAGE_PUSH, error.is_timeout());
                    self.cache.forget(&job.node_id);
                    let stop =
                        attempt == PUSH_ATTEMPTS || !error.retryable() || *self.shutdown.borrow();
                    last_error = Some(error);
                    if stop {
                        break;
                    }
                    metrics::counter!(m::PUSH_RETRIES).increment(1);
                    tokio::time::sleep(jittered_delay(
                        Duration::from_millis(100),
                        Duration::from_secs(1),
                        attempt,
                    ))
                    .await;
                }
            }
        }
        metrics::counter!(m::PUSH_SENT, "result" => "error").increment(count);
        tracing::warn!(
            addr = %job.addr,
            deliveries = count,
            error = %last_error.map(|error| error.to_string()).unwrap_or_default(),
            "push failed; recipients on that node get this event from their replay outbox when they reconnect"
        );
    }
}

/// The replay-outbox write path, shared by routed delivery ([`Router`]) and the broadcast fan-out consumer
/// (`fanout.rs`): one pipelined round trip per 500-recipient chunk, chunks written [`OUTBOX_PARALLEL`] at a
/// time, with the exact per-recipient owed set.
pub struct OutboxWriter {
    redis: Arc<Redis>,
    keys: Keys,
    /// Unix milliseconds of the last write that landed; 0 = never.
    last_ok_ms: AtomicI64,
}

impl OutboxWriter {
    pub fn new(redis: Arc<Redis>, clustered: bool) -> Self {
        Self {
            redis,
            keys: Keys { clustered },
            last_ok_ms: AtomicI64::new(0),
        }
    }

    /// Evidence that Redis is taking writes: what separates "this recipient's key is broken" from "Redis is
    /// down".
    pub fn recently_wrote(&self, within: Duration) -> bool {
        let last = self.last_ok_ms.load(Ordering::Relaxed);
        last > 0
            && now_ms().saturating_sub(last) < i64::try_from(within.as_millis()).unwrap_or(i64::MAX)
    }

    async fn write_chunk(&self, users: &[String], score: i64, outbox: &[u8]) -> ChunkOutcome {
        let started = Instant::now();
        let keys: Vec<String> = users.iter().map(|user| self.keys.outbox(user)).collect();
        let result = self
            .redis
            .append_outbox_pipeline(&keys, score, outbox, OUTBOX_MAX_ENTRIES, OUTBOX_TTL_SECONDS)
            .await;
        // Go's `observe` sees the returned error, and a partially failed pipeline returns one (OutboxError).
        m::observe_redis(
            m::PURPOSE_OUTBOX,
            started,
            result
                .as_ref()
                .is_ok_and(|per_key| per_key.iter().all(Option::is_none)),
        );
        match result {
            Err(error) => {
                metrics::counter!(m::OUTBOX_WRITES, "result" => "error")
                    .increment(users.len() as u64);
                m::stage_error(
                    m::STAGE_FANOUT_PERSIST,
                    error.to_string().contains("timed out"),
                );
                ChunkOutcome::Whole {
                    error: error.to_string(),
                }
            }
            Ok(per_key) => {
                let mut failed = Vec::new();
                let mut rejected = Vec::new();
                let mut first = None;
                for (user, error) in users.iter().zip(per_key) {
                    if let Some(error) = error {
                        if error.is_rejected() {
                            rejected.push(user.clone());
                        }
                        first.get_or_insert_with(|| error.to_string());
                        failed.push(user.clone());
                    }
                }
                metrics::counter!(m::OUTBOX_WRITES, "result" => "ok")
                    .increment((users.len() - failed.len()) as u64);
                match first {
                    None => ChunkOutcome::Ok,
                    Some(error) => {
                        metrics::counter!(m::OUTBOX_WRITES, "result" => "error")
                            .increment(failed.len() as u64);
                        m::stage_error(m::STAGE_FANOUT_PERSIST, false);
                        ChunkOutcome::Partial {
                            failed,
                            rejected,
                            error,
                        }
                    }
                }
            }
        }
    }

    /// Write every chunk (all are attempted even if one fails: the write is an idempotent ZADD) and fold the
    /// outcomes into what is still owed. Cancel-safe: nothing is recorded until every chunk has finished.
    pub async fn persist_chunks(
        &self,
        chunks: &[Vec<String>],
        score: i64,
        outbox: &[u8],
    ) -> Folded {
        // Futures are built into a Vec first: a closure inside `stream::iter(..).map(..)` makes the future's `Send`
        // bound unprovable for `tokio::spawn` (higher-ranked lifetime inference), which a plain Vec does not.
        let mut writes = Vec::with_capacity(chunks.len());
        for users in chunks {
            writes.push(self.write_chunk(users, score, outbox));
        }
        let outcomes: Vec<ChunkOutcome> = futures_util::stream::iter(writes)
            .buffered(OUTBOX_PARALLEL)
            .collect()
            .await;
        let folded = fold_outcomes(chunks, outcomes);
        if folded.landed {
            self.last_ok_ms.store(now_ms(), Ordering::Relaxed);
        }
        folded
    }
}

pub struct Router {
    redis: Arc<Redis>,
    keys: Keys,
    cache: Arc<AddrCache>,
    push: Arc<AsyncPush>,
    writer: OutboxWriter,
}

impl Router {
    pub fn new(
        redis: Arc<Redis>,
        clustered: bool,
        pusher: Arc<PushClient>,
        shutdown: watch::Receiver<bool>,
    ) -> Self {
        let cache = Arc::new(AddrCache::default());
        let push = AsyncPush::new(pusher, Arc::clone(&cache), shutdown);
        let writer = OutboxWriter::new(Arc::clone(&redis), clustered);
        Self {
            redis,
            keys: Keys { clustered },
            cache,
            push,
            writer,
        }
    }

    /// Evidence that Redis is taking writes: what separates "this recipient's key is broken" from "Redis is
    /// down".
    pub fn recently_wrote(&self, within: Duration) -> bool {
        self.writer.recently_wrote(within)
    }

    /// Decode a raw event and compute its recipients. `None` for an event that must simply be skipped
    /// (unparseable, or addressed to no one): its offset is free to move.
    pub fn prepare(&self, raw: &[u8]) -> Option<Job> {
        let event = match Event::parse(raw) {
            Ok(event) => event,
            Err(error) => {
                // Permanent: the same bytes will never parse. Skipped and counted, not retried: retrying
                // would wedge the partition on one poison message.
                metrics::counter!(m::EVENTS_SKIPPED, "reason" => m::SKIP_UNPARSEABLE).increment(1);
                tracing::warn!(error = %error, "skip unparseable event");
                return None;
            }
        };
        let recipients = event.recipients_of();
        if recipients.is_empty() {
            return None; // internal-only or unknown type; never pushed to a socket
        }
        metrics::counter!(m::RECIPIENTS).increment(recipients.len() as u64);
        // The routing metadata has done its job: strip it before any per-recipient copy is stored or sent.
        let stripped = contract::delivery_payload(raw);
        let payload = RawValue::from_string(String::from_utf8(stripped.clone()).ok()?).ok()?;
        let outbox = contract::try_compact(&event, &stripped);
        let score = contract::epoch_ms(&event.occurred_at, now_ms());
        let pending = chunk(&recipients, OUTBOX_CHUNK);
        Some(Job {
            event,
            recipients,
            payload: Arc::from(payload),
            outbox,
            score,
            pending,
            refusals: HashMap::new(),
            had_success: false,
        })
    }

    /// Write the event to the replay outbox of every recipient still owed, one pipelined call per chunk,
    /// [`OUTBOX_PARALLEL`] chunks at a time. Every chunk is attempted even if one fails: the write is an
    /// idempotent ZADD, so a retry repeats it harmlessly and the chunks that landed are not wasted. On
    /// return `job` holds exactly what is still owed.
    ///
    /// Cancel-safe: `job` is only updated after every chunk has finished, so a caller's timeout leaves the
    /// whole owed set intact for the retry.
    pub async fn persist(&self, job: &mut Job) -> Result<(), String> {
        if job.pending.is_empty() {
            return Ok(());
        }
        let chunks = job.pending.clone();
        let folded = self
            .writer
            .persist_chunks(&chunks, job.score, &job.outbox)
            .await;
        job.pending = folded.owed;
        job.had_success = folded.landed;
        job.refusals = if folded.rejected.is_empty() {
            HashMap::new()
        } else {
            next_refusals(&job.refusals, &folded.rejected)
        };
        match folded.first_error {
            None => Ok(()),
            Some(error) => Err(format!(
                "append outbox for {} recipients: {error}",
                job.owed()
            )),
        }
    }

    async fn nodes_for_users(
        &self,
        recipients: &[String],
    ) -> Result<HashMap<String, Vec<String>>, String> {
        let started = Instant::now();
        let cutoff =
            now_ms().saturating_sub(i64::try_from(PRESENCE_STALE.as_millis()).unwrap_or(0)) as f64;
        let keys: Vec<String> = recipients
            .iter()
            .map(|user| self.keys.presence(user))
            .collect();
        let result = self.redis.zrangebyscore_pipeline(&keys, cutoff).await;
        m::observe_redis(m::PURPOSE_NODES, started, result.is_ok());
        let per_user = result.map_err(|error| error.to_string())?;
        let mut out = HashMap::with_capacity(recipients.len());
        for (user, members) in recipients.iter().zip(per_user) {
            let nodes = nodes_of_members(&members);
            if !nodes.is_empty() {
                out.insert(user.clone(), nodes);
            }
        }
        Ok(out)
    }

    async fn node_addrs(&self, node_ids: &[String]) -> Result<HashMap<String, String>, String> {
        let mut addrs = HashMap::with_capacity(node_ids.len());
        let mut missing = Vec::new();
        for node in node_ids {
            if let Some(addr) = self.cache.get(node) {
                metrics::counter!(m::ROUTE_CACHE, "cache" => m::CACHE_NODE_ADDR, "result" => m::CACHE_HIT).increment(1);
                addrs.insert(node.clone(), addr);
            } else {
                metrics::counter!(m::ROUTE_CACHE, "cache" => m::CACHE_NODE_ADDR, "result" => m::CACHE_MISS).increment(1);
                missing.push(node.clone());
            }
        }
        if missing.is_empty() {
            return Ok(addrs);
        }
        let started = Instant::now();
        let keys: Vec<String> = missing.iter().map(|node| self.keys.node(node)).collect();
        let result = self.redis.get_pipeline(&keys).await;
        m::observe_redis(m::PURPOSE_NODES, started, result.is_ok());
        let fetched = result.map_err(|error| error.to_string())?;
        for (node, addr) in missing.iter().zip(fetched) {
            // A missing or empty registration expired between the presence read and here: ordinary.
            if let Some(addr) = addr.filter(|addr| !addr.is_empty()) {
                self.cache.put(node, &addr);
                addrs.insert(node.clone(), addr);
            }
        }
        Ok(addrs)
    }

    /// Look up where the recipients are connected and queue a push to each node. The event must already be
    /// durable. An error means a lookup failed (Redis); pushes themselves never produce one.
    pub async fn dispatch(&self, job: &Job) -> Result<(), String> {
        let nodes_by_user = self
            .nodes_for_users(&job.recipients)
            .await
            .map_err(|error| {
                format!(
                    "routing lookup for {} recipients: {error}",
                    job.recipients.len()
                )
            })?;
        // Recipients with no live node anywhere: the ordinary state of an offline user, not a fault.
        let unroutable = job.recipients.len() - count_routed(&nodes_by_user, &job.recipients);
        if unroutable > 0 {
            metrics::counter!(m::PUSH_UNROUTABLE).increment(unroutable as u64);
        }
        let by_node = group_by_node(&job.recipients, &nodes_by_user, &job.payload);
        if by_node.is_empty() {
            return Ok(()); // the whole audience is offline
        }
        let node_ids: Vec<String> = by_node.keys().cloned().collect();
        let addrs = self.node_addrs(&node_ids).await.map_err(|error| {
            format!("node address lookup for {} nodes: {error}", node_ids.len())
        })?;
        // Producer stamp to handed-to-the-push-stage (durable, routed, about to be sent).
        if let Some(occurred) = contract::parse_rfc3339_ms(&job.event.occurred_at) {
            metrics::histogram!(m::DELIVERY_LATENCY).record((now_ms() - occurred) as f64 / 1000.0);
        }
        self.push.dispatch(by_node, &addrs);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn users(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|i| format!("u{i}")).collect()
    }

    fn payload() -> Arc<RawValue> {
        Arc::from(RawValue::from_string(r#"{"type":"x"}"#.to_owned()).unwrap())
    }

    #[test]
    fn key_shapes_carry_a_hash_tag_only_when_clustered() {
        let plain = Keys { clustered: false };
        let tagged = Keys { clustered: true };
        assert_eq!(plain.outbox("u1"), "outbox:user:u1");
        assert_eq!(tagged.outbox("u1"), "outbox:user:{u1}");
        assert_eq!(plain.presence("u1"), "presence:u:u1");
        assert_eq!(tagged.presence("u1"), "presence:u:{u1}");
        assert_eq!(plain.node("n1"), "node:n1");
        assert_eq!(tagged.node("n1"), "node:{n1}");
    }

    #[test]
    fn chunking_covers_everyone_in_bounded_groups() {
        let ids = users(0..1201);
        let chunks = chunk(&ids, OUTBOX_CHUNK);
        assert_eq!(
            chunks.iter().map(Vec::len).collect::<Vec<_>>(),
            [500, 500, 201]
        );
        assert_eq!(chunks.concat(), ids);
        assert_eq!(chunk(&[], OUTBOX_CHUNK).len(), 0);
    }

    #[test]
    fn without_removes_the_parked_and_rechunks() {
        let chunks = chunk(&users(0..10), 4);
        let rest = without(&chunks, &["u1".to_owned(), "u9".to_owned()]);
        assert_eq!(
            rest.concat(),
            ["u0", "u2", "u3", "u4", "u5", "u6", "u7", "u8"]
        );
        assert!(without(&chunks, &users(0..10)).is_empty());
    }

    #[test]
    fn a_user_on_two_nodes_appears_in_both_batches_and_offline_users_in_none() {
        let recipients = users(0..3);
        let mut table = HashMap::new();
        table.insert("u0".to_owned(), vec!["a".to_owned()]);
        table.insert("u1".to_owned(), vec!["a".to_owned(), "b".to_owned()]);
        let batches = group_by_node(&recipients, &table, &payload());
        assert_eq!(
            batches["a"]
                .iter()
                .map(|d| d.user_id.as_str())
                .collect::<Vec<_>>(),
            ["u0", "u1"]
        );
        assert_eq!(
            batches["b"]
                .iter()
                .map(|d| d.user_id.as_str())
                .collect::<Vec<_>>(),
            ["u1"]
        );
        assert_eq!(batches.len(), 2);
        assert_eq!(count_routed(&table, &recipients), 2);
        // one shared payload, never copied per recipient
        assert!(Arc::ptr_eq(
            &batches["a"][0].payload,
            &batches["b"][0].payload
        ));
    }

    #[test]
    fn presence_members_yield_distinct_wellformed_node_ids() {
        let members = ["n1:c1", "n1:c2", "n2:c9", ":c3", "garbage", "n3:"].map(str::to_owned);
        assert_eq!(nodes_of_members(&members), ["n1", "n2", "n3"]);
        assert!(nodes_of_members(&[]).is_empty());
    }

    #[test]
    fn a_whole_pipeline_failure_owes_every_chunk_and_proves_nothing_landed() {
        let chunks = chunk(&users(0..6), 3);
        let folded = fold_outcomes(
            &chunks,
            vec![
                ChunkOutcome::Whole {
                    error: "down".into(),
                },
                ChunkOutcome::Whole {
                    error: "down2".into(),
                },
            ],
        );
        assert_eq!(folded.owed, chunks);
        assert!(!folded.landed);
        assert_eq!(folded.first_error.as_deref(), Some("down"));
        assert!(folded.rejected.is_empty());
    }

    #[test]
    fn a_partial_failure_owes_exactly_the_failed_users_and_records_the_refused() {
        let chunks = chunk(&users(0..4), 4);
        let folded = fold_outcomes(
            &chunks,
            vec![ChunkOutcome::Partial {
                failed: vec!["u1".into(), "u3".into()],
                rejected: vec!["u3".into()],
                error: "WRONGTYPE".into(),
            }],
        );
        assert_eq!(folded.owed.concat(), ["u1", "u3"]);
        assert!(folded.landed, "u0 and u2 landed");
        assert_eq!(folded.rejected, ["u3"]);
    }

    #[test]
    fn a_fully_failed_partial_chunk_does_not_count_as_landed() {
        let chunks = chunk(&users(0..2), 2);
        let folded = fold_outcomes(
            &chunks,
            vec![ChunkOutcome::Partial {
                failed: users(0..2),
                rejected: vec![],
                error: "x".into(),
            }],
        );
        assert!(!folded.landed);
    }

    #[test]
    fn a_clean_attempt_owes_nothing() {
        let chunks = chunk(&users(0..2), 2);
        let folded = fold_outcomes(&chunks, vec![ChunkOutcome::Ok]);
        assert!(folded.owed.is_empty() && folded.landed && folded.first_error.is_none());
    }

    #[test]
    fn mixed_chunks_keep_whole_failures_intact_and_rechunk_the_exact_ones() {
        let chunks = chunk(&users(0..6), 3);
        let folded = fold_outcomes(
            &chunks,
            vec![
                ChunkOutcome::Whole { error: "e".into() },
                ChunkOutcome::Partial {
                    failed: vec!["u4".into()],
                    rejected: vec![],
                    error: "e2".into(),
                },
            ],
        );
        assert_eq!(
            folded.owed,
            vec![
                vec!["u0".to_owned(), "u1".into(), "u2".into()],
                vec!["u4".to_owned()]
            ]
        );
        assert!(folded.landed);
    }

    #[test]
    fn jitter_stays_inside_the_capped_exponential_window() {
        let base = Duration::from_millis(100);
        let max = Duration::from_secs(5);
        for attempt in 1..=12 {
            let cap = (base * 2u32.pow((attempt - 1).min(20))).min(max);
            for _ in 0..20 {
                assert!(jittered_delay(base, max, attempt) < cap.max(Duration::from_nanos(1)));
            }
        }
        // a huge attempt number must not overflow
        assert!(jittered_delay(base, max, u32::MAX) < max);
    }

    #[test]
    fn the_address_cache_serves_forgets_and_never_stores_a_miss() {
        let cache = AddrCache::default();
        assert_eq!(cache.get("n1"), None);
        cache.put("n1", "http://10.0.0.1:8080");
        assert_eq!(cache.get("n1").as_deref(), Some("http://10.0.0.1:8080"));
        cache.forget("n1");
        assert_eq!(cache.get("n1"), None);
    }

    #[test]
    fn prepare_is_exercised_by_event_routing_tests_not_here() {
        // `Router::prepare` needs a Redis handle to construct; its pure parts are covered in
        // `contract` (routing, stripping, compact, score) and above (chunking). A construction-level test
        // belongs in the Redis-backed suite (tests/redis.rs).
        const { assert!(OUTBOX_CHUNK > 0 && OUTBOX_PARALLEL > 0) };
    }
}
