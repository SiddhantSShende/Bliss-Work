//! Presence transitions, the port of `services/ws-gateway/internal/presence/{presence,batch,snapshot}.go` and
//! `server/presence_grace.go` + `offlineAfterGrace`.
//!
//! * [`Broadcaster`]: announces `presence.online` / `presence.offline` to the org's online members, BATCHED per
//!   org over a short window (a morning rush or a gateway restart is hundreds of transitions in seconds: one
//!   audience lookup per batch, not per transition) with later transitions of the same user coalesced, and
//!   hands out the `presence.snapshot` frame for a hello from a short-TTL cache that concurrent hellos share
//!   (a reconnect storm asks the same question hundreds of times) and that any local transition invalidates;
//! * [`OfflineGrace`]: a person whose LAST connection closed stays shown online for a grace period before the
//!   org is told they went offline: a token refresh, network blip or gateway restart reconnects within seconds
//!   and must not flicker everyone's roster;
//! * [`PresenceService`]: the two together with the Redis presence store, which is what the socket loop calls.
//!
//! The audience (the org's online members) is handed to [`crate::peer::PeerFanout`], which serves sockets on this
//! node in-process and pushes the rest, signed, to the nodes that hold them, so a transition reaches members on
//! every gateway node and not only the one that saw it.
//!
//! The batch rules are a pure state machine ([`BatchState`]); the async layer only owns timers and I/O.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::future::BoxFuture;
use serde_json::json;

use crate::claims::Membership;
use crate::peer::PeerFanout;
use crate::presence_store::{PresenceStore, now_ms};
use crate::ws_metrics;

pub const TYPE_ONLINE: &str = "presence.online";
pub const TYPE_OFFLINE: &str = "presence.offline";
pub const TYPE_SNAPSHOT: &str = "presence.snapshot";

/// Bounds one org's pending batch: a mass reconnect cannot grow it without limit; at the cap it flushes now.
pub const MAX_PENDING_PER_ORG: usize = 5000;
/// Bounds one batch delivery.
pub const DELIVER_TIMEOUT: Duration = Duration::from_secs(10);
/// Hard bound of the snapshot cache (everything is dropped when full, like the signalling caches).
pub const MAX_SNAPSHOT_ENTRIES: usize = 1024;

/// Defaults of `WS_PRESENCE_BATCH_MS`, `WS_PRESENCE_SNAPSHOT_TTL_MS`, `WS_PRESENCE_OFFLINE_GRACE_MS`.
pub const DEFAULT_BATCH_WINDOW: Duration = Duration::from_millis(200);
pub const DEFAULT_SNAPSHOT_TTL: Duration = Duration::from_millis(300);
pub const DEFAULT_OFFLINE_GRACE: Duration = Duration::from_millis(5000);

// ── batching: the pure rules ───────────────────────────────────────────────

#[derive(Debug, Default)]
struct OrgQueue {
    /// user id -> LATEST transition type (a later transition of the same user replaces the earlier one).
    pending: HashMap<String, &'static str>,
    scheduled: bool,
    delivering: bool,
    /// Bumped on every (re)arm; a timer fires only if it still carries the current generation, which is how a
    /// re-arm to "now" (batch full) cancels the older, slower timer.
    generation: u64,
}

/// What [`BatchState::add`] decided.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AddOutcome {
    /// Window disabled or stopped: deliver this one transition immediately, not batched.
    pub deliver_now: Option<(String, &'static str)>,
    /// Arm a timer of `Duration` carrying this generation.
    pub arm: Option<(u64, Duration)>,
    /// A pending transition of the same user was replaced.
    pub coalesced: bool,
}

#[derive(Debug)]
pub struct BatchState {
    window: Duration,
    orgs: HashMap<String, OrgQueue>,
    stopped: bool,
}

impl BatchState {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            orgs: HashMap::new(),
            stopped: false,
        }
    }

    pub fn add(&mut self, org: &str, user: &str, kind: &'static str) -> AddOutcome {
        if self.window.is_zero() || self.stopped {
            return AddOutcome {
                deliver_now: Some((user.to_owned(), kind)),
                ..AddOutcome::default()
            };
        }
        let queue = self.orgs.entry(org.to_owned()).or_default();
        let coalesced = queue.pending.insert(user.to_owned(), kind).is_some();
        let full = queue.pending.len() >= MAX_PENDING_PER_ORG;
        let mut arm = None;
        if !queue.delivering && (!queue.scheduled || full) {
            queue.generation += 1;
            queue.scheduled = true;
            arm = Some((
                queue.generation,
                if full { Duration::ZERO } else { self.window },
            ));
        }
        AddOutcome {
            deliver_now: None,
            arm,
            coalesced,
        }
    }

    /// A timer fired. `Some(batch)` when it is current and there is something to deliver; the org is then
    /// marked as delivering.
    pub fn begin_flush(
        &mut self,
        org: &str,
        generation: Option<u64>,
    ) -> Option<HashMap<String, &'static str>> {
        let queue = self.orgs.get_mut(org)?;
        if let Some(generation) = generation
            && generation != queue.generation
        {
            // Superseded by a later arm: that timer will flush.
            return None;
        }
        if queue.delivering || queue.pending.is_empty() {
            queue.scheduled = false;
            return None;
        }
        queue.scheduled = false;
        queue.delivering = true;
        Some(std::mem::take(&mut queue.pending))
    }

    /// A delivery finished: re-arm if more arrived meanwhile, drop an idle org (idle orgs hold no state).
    pub fn finish_flush(&mut self, org: &str) -> Option<(u64, Duration)> {
        let queue = self.orgs.get_mut(org)?;
        queue.delivering = false;
        if !queue.pending.is_empty() && !self.stopped {
            queue.generation += 1;
            queue.scheduled = true;
            return Some((queue.generation, self.window));
        }
        if queue.pending.is_empty() {
            self.orgs.remove(org);
        }
        None
    }

    /// Stop batching: later adds deliver immediately; returns the orgs with something pending to flush now.
    pub fn stop(&mut self) -> Vec<String> {
        self.stopped = true;
        for queue in self.orgs.values_mut() {
            queue.scheduled = false;
        }
        self.orgs
            .iter()
            .filter(|(_, queue)| !queue.pending.is_empty() && !queue.delivering)
            .map(|(org, _)| org.clone())
            .collect()
    }

    pub fn orgs(&self) -> usize {
        self.orgs.len()
    }
}

// ── snapshot cache ──────────────────────────────────────────────────────────

struct SnapshotData {
    ids: Arc<Vec<String>>,
    fetched: Option<Instant>,
    /// The invalidation generation the data was read under.
    read_generation: u64,
}

struct SnapshotEntry {
    generation: AtomicU64,
    data: tokio::sync::Mutex<SnapshotData>,
}

/// Whether cached data may still be served: read recently AND not invalidated since it was read.
pub fn snapshot_fresh(
    fetched: Option<Instant>,
    now: Instant,
    ttl: Duration,
    read_generation: u64,
    generation: u64,
) -> bool {
    fetched.is_some_and(|at| now.saturating_duration_since(at) < ttl)
        && read_generation == generation
}

// ── offline grace ───────────────────────────────────────────────────────────

type DeferredFn = Box<dyn FnOnce() -> BoxFuture<'static, ()> + Send>;

struct PendingOffline {
    generation: u64,
    run: DeferredFn,
}

/// Runs an action after a grace period, per key. A NEWER request for the same key REPLACES the pending one (the
/// replaced action never runs: the person reconnected and left again, only the latest departure counts).
pub struct OfflineGrace {
    grace: Duration,
    next_generation: AtomicU64,
    pending: Mutex<HashMap<String, PendingOffline>>,
    stopped: std::sync::atomic::AtomicBool,
}

impl OfflineGrace {
    pub fn new(grace: Duration) -> Arc<Self> {
        Arc::new(Self {
            grace,
            next_generation: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            stopped: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub async fn run(self: &Arc<Self>, key: String, action: DeferredFn) {
        if self.grace.is_zero() || self.stopped.load(Ordering::SeqCst) {
            action().await;
            return;
        }
        let generation = self.next_generation.fetch_add(1, Ordering::SeqCst);
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                key.clone(),
                PendingOffline {
                    generation,
                    run: action,
                },
            );
        let this = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(this.grace).await;
            let due = {
                let mut pending = this
                    .pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match pending.get(&key) {
                    Some(entry) if entry.generation == generation => pending.remove(&key),
                    _ => None,
                }
            };
            if let Some(entry) = due {
                (entry.run)().await;
            }
        });
    }

    pub fn pending(&self) -> usize {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Run every waiting action NOW (a graceful shutdown must not strand people online) and stop deferring.
    pub async fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let waiting: Vec<PendingOffline> = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain()
            .map(|(_, entry)| entry)
            .collect();
        for entry in waiting {
            (entry.run)().await;
        }
    }
}

// ── the broadcaster ─────────────────────────────────────────────────────────

pub struct Broadcaster {
    /// Delivers to sockets on this node AND, through signed peer pushes, to the other gateway nodes.
    fanout: Arc<PeerFanout>,
    store: PresenceStore,
    state: Mutex<BatchState>,
    snapshot_ttl: Duration,
    snapshots: Mutex<HashMap<String, Arc<SnapshotEntry>>>,
}

fn event_json(kind: &str, org_id: &str, user_id: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "type": kind,
        "eventId": uuid::Uuid::new_v4().to_string(),
        "orgId": org_id,
        "occurredAt": crate::contract::format_rfc3339_ms(now_ms()),
        "userId": user_id,
    }))
    .unwrap_or_default()
}

/// The `presence.snapshot` frame: its `online` array must ALWAYS be present (an omitted empty set would break
/// the client's `z.array()` parse), and it carries its OWN eventId every time (a client dedupes on eventId, so
/// reusing one across reconnects would make it discard the second snapshot).
pub fn snapshot_frame(org_id: &str, online: &[String]) -> serde_json::Value {
    json!({
        "type": TYPE_SNAPSHOT,
        "eventId": uuid::Uuid::new_v4().to_string(),
        "orgId": org_id,
        "occurredAt": crate::contract::format_rfc3339_ms(now_ms()),
        "online": online,
    })
}

impl Broadcaster {
    pub fn new(
        fanout: Arc<PeerFanout>,
        store: PresenceStore,
        batch_window: Duration,
        snapshot_ttl: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            fanout,
            store,
            state: Mutex::new(BatchState::new(batch_window)),
            snapshot_ttl,
            snapshots: Mutex::new(HashMap::new()),
        })
    }

    pub async fn online(self: &Arc<Self>, org_id: &str, user_id: &str) {
        self.publish(TYPE_ONLINE, org_id, user_id).await;
    }

    pub async fn offline(self: &Arc<Self>, org_id: &str, user_id: &str) {
        self.publish(TYPE_OFFLINE, org_id, user_id).await;
    }

    async fn publish(self: &Arc<Self>, kind: &'static str, org_id: &str, user_id: &str) {
        // Any local transition invalidates the cached snapshot: a hello must not be handed a set that predates
        // a change this node just made.
        self.invalidate(org_id);
        let outcome = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .add(org_id, user_id, kind);
        if outcome.coalesced {
            ws_metrics::presence_transition("coalesced", 1);
        }
        if let Some((user, kind)) = outcome.deliver_now {
            self.deliver(org_id, HashMap::from([(user, kind)])).await;
        }
        if let Some((generation, delay)) = outcome.arm {
            self.arm(org_id.to_owned(), generation, delay);
        }
    }

    fn arm(self: &Arc<Self>, org_id: String, generation: u64, delay: Duration) {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            this.flush(&org_id, Some(generation)).await;
        });
    }

    async fn flush(self: &Arc<Self>, org_id: &str, generation: Option<u64>) {
        let batch = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .begin_flush(org_id, generation);
        let Some(batch) = batch else {
            return;
        };
        if tokio::time::timeout(DELIVER_TIMEOUT, self.deliver(org_id, batch))
            .await
            .is_err()
        {
            tracing::warn!(org = %org_id, "presence batch delivery timed out");
        }
        let rearm = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .finish_flush(org_id);
        if let Some((generation, delay)) = rearm {
            self.arm(org_id.to_owned(), generation, delay);
        }
    }

    /// One audience lookup for the whole batch, then each transition to every online member of the org.
    async fn deliver(&self, org_id: &str, transitions: HashMap<String, &'static str>) {
        let audience = match self.store.online_user_ids(org_id).await {
            Ok(ids) => ids,
            Err(error) => {
                ws_metrics::presence_transition("lookup_failed", transitions.len() as u64);
                tracing::warn!(org = %org_id, error = %error, "presence recipients lookup failed");
                return;
            }
        };
        if audience.is_empty() {
            return;
        }
        for (user_id, kind) in transitions {
            let raw = event_json(kind, org_id, &user_id);
            if raw.is_empty() {
                continue;
            }
            ws_metrics::presence_transition("sent", 1);
            ws_metrics::presence_recipients(audience.len() as f64);
            self.fanout.deliver(&audience, &raw).await;
        }
    }

    /// Flush every org's pending batch now and stop batching (graceful shutdown).
    pub async fn stop(self: &Arc<Self>) {
        let orgs = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stop();
        for org in orgs {
            self.flush(&org, None).await;
        }
    }

    fn invalidate(&self, org_id: &str) {
        if self.snapshot_ttl.is_zero() {
            return;
        }
        let entries = self
            .snapshots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = entries.get(org_id) {
            // A read that started before this must not be cached or reused.
            entry.generation.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// The org's online set for a hello. Concurrent callers share one read (the first holds the entry lock
    /// across the fetch; the rest find fresh data when they get it); a result is reused for the TTL.
    pub async fn online_snapshot(
        &self,
        org_id: &str,
    ) -> Result<Arc<Vec<String>>, bliss_redis::RedisError> {
        if self.snapshot_ttl.is_zero() {
            ws_metrics::presence_snapshot_read("uncached");
            return self.store.online_user_ids(org_id).await.map(Arc::new);
        }
        let entry = {
            let mut entries = self
                .snapshots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if entries.len() >= MAX_SNAPSHOT_ENTRIES && !entries.contains_key(org_id) {
                entries.clear(); // a hard bound, like the signalling caches
            }
            Arc::clone(entries.entry(org_id.to_owned()).or_insert_with(|| {
                Arc::new(SnapshotEntry {
                    generation: AtomicU64::new(0),
                    data: tokio::sync::Mutex::new(SnapshotData {
                        ids: Arc::new(Vec::new()),
                        fetched: None,
                        read_generation: 0,
                    }),
                })
            }))
        };
        let waited = entry.data.try_lock().is_err();
        let mut data = entry.data.lock().await;
        let generation = entry.generation.load(Ordering::SeqCst);
        if snapshot_fresh(
            data.fetched,
            Instant::now(),
            self.snapshot_ttl,
            data.read_generation,
            generation,
        ) {
            ws_metrics::presence_snapshot_read(if waited { "shared" } else { "hit" });
            return Ok(Arc::clone(&data.ids));
        }
        ws_metrics::presence_snapshot_read("miss");
        let ids = Arc::new(self.store.online_user_ids(org_id).await?);
        data.ids = Arc::clone(&ids);
        data.fetched = Some(Instant::now());
        data.read_generation = generation;
        Ok(ids)
    }
}

// ── what the socket loop calls ──────────────────────────────────────────────

pub struct PresenceService {
    pub store: PresenceStore,
    pub broadcaster: Arc<Broadcaster>,
    pub grace: Arc<OfflineGrace>,
}

impl PresenceService {
    pub fn new(
        fanout: Arc<PeerFanout>,
        store: PresenceStore,
        batch_window: Duration,
        snapshot_ttl: Duration,
        offline_grace: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            broadcaster: Broadcaster::new(fanout, store.clone(), batch_window, snapshot_ttl),
            grace: OfflineGrace::new(offline_grace),
            store,
        })
    }

    /// Record this connection in each membership's org; `presence.online` only on the absent-to-present
    /// transition (the person's FIRST socket/tab), evaluated per org.
    pub async fn register(
        self: &Arc<Self>,
        memberships: &[Membership],
        node_id: &str,
        conn_id: &str,
    ) {
        for membership in memberships {
            if let Err(error) = self.store.add(&membership.user_id, node_id, conn_id).await {
                tracing::warn!(org = %membership.org_id, error = %error, "add presence failed");
            }
            match self
                .store
                .add_org(&membership.org_id, &membership.user_id)
                .await
            {
                Ok(true) => {
                    self.broadcaster
                        .online(&membership.org_id, &membership.user_id)
                        .await
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(org = %membership.org_id, error = %error, "add org presence failed")
                }
            }
        }
    }

    /// Withdraw this connection. The per-connection entry goes at once; whether the PERSON is offline is
    /// decided after the grace period, so a reconnect does not flap the org.
    pub async fn withdraw(
        self: &Arc<Self>,
        memberships: &[Membership],
        node_id: &str,
        conn_id: &str,
    ) {
        for membership in memberships {
            if let Err(error) = self
                .store
                .remove(&membership.user_id, node_id, conn_id)
                .await
            {
                tracing::warn!(org = %membership.org_id, error = %error, "remove presence failed");
            }
            let this = Arc::clone(self);
            let (org_id, user_id) = (membership.org_id.clone(), membership.user_id.clone());
            let key = format!("{org_id}|{user_id}");
            self.grace
                .run(
                    key,
                    Box::new(move || {
                        Box::pin(async move {
                            match this.store.remove_org_if_last(&org_id, &user_id).await {
                                Err(error) => {
                                    tracing::error!(org = %org_id, error = %error, "remove org presence failed");
                                }
                                // They reconnected inside the grace period: a flap that reaches nobody.
                                Ok(false) => ws_metrics::presence_offline("suppressed"),
                                Ok(true) => {
                                    ws_metrics::presence_offline("broadcast");
                                    this.broadcaster.offline(&org_id, &user_id).await;
                                }
                            }
                        })
                    }),
                )
                .await;
        }
    }

    /// Graceful shutdown: run the waiting offline decisions now, then flush the batches.
    pub async fn stop(self: &Arc<Self>) {
        self.grace.stop().await;
        self.broadcaster.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Duration = Duration::from_millis(200);

    #[test]
    fn the_first_transition_arms_one_timer_and_later_ones_join_its_batch() {
        let mut state = BatchState::new(WINDOW);
        let first = state.add("org", "u1", TYPE_ONLINE);
        assert_eq!(first.arm, Some((1, WINDOW)));
        assert!(first.deliver_now.is_none() && !first.coalesced);
        let second = state.add("org", "u2", TYPE_ONLINE);
        assert_eq!(second.arm, None, "already scheduled");
        let batch = state.begin_flush("org", Some(1)).unwrap();
        assert_eq!(batch.len(), 2);
    }

    #[test]
    fn a_later_transition_of_the_same_user_replaces_the_earlier_one() {
        let mut state = BatchState::new(WINDOW);
        state.add("org", "u1", TYPE_ONLINE);
        let again = state.add("org", "u1", TYPE_OFFLINE);
        assert!(again.coalesced);
        let batch = state.begin_flush("org", Some(1)).unwrap();
        assert_eq!(
            batch["u1"], TYPE_OFFLINE,
            "only the latest state is announced"
        );
        assert_eq!(batch.len(), 1);
    }

    #[test]
    fn orgs_are_independent() {
        let mut state = BatchState::new(WINDOW);
        assert!(state.add("a", "u1", TYPE_ONLINE).arm.is_some());
        assert!(state.add("b", "u1", TYPE_ONLINE).arm.is_some());
        assert_eq!(state.begin_flush("a", Some(1)).unwrap().len(), 1);
        assert_eq!(state.orgs(), 2);
    }

    #[test]
    fn a_zero_window_or_a_stopped_batcher_delivers_immediately() {
        let mut state = BatchState::new(Duration::ZERO);
        let outcome = state.add("org", "u1", TYPE_OFFLINE);
        assert_eq!(outcome.deliver_now, Some(("u1".to_owned(), TYPE_OFFLINE)));
        assert_eq!(outcome.arm, None);
        let mut state = BatchState::new(WINDOW);
        state.stop();
        assert!(state.add("org", "u1", TYPE_ONLINE).deliver_now.is_some());
    }

    #[test]
    fn a_full_batch_flushes_now_and_supersedes_the_slow_timer() {
        let mut state = BatchState::new(WINDOW);
        assert_eq!(state.add("org", "u0", TYPE_ONLINE).arm, Some((1, WINDOW)));
        let mut last = AddOutcome::default();
        for n in 1..MAX_PENDING_PER_ORG {
            last = state.add("org", &format!("u{n}"), TYPE_ONLINE);
        }
        assert_eq!(
            last.arm,
            Some((2, Duration::ZERO)),
            "the cap re-arms to now"
        );
        // The old, slow timer fires first: it is superseded and delivers nothing.
        assert!(state.begin_flush("org", Some(1)).is_none());
        assert_eq!(
            state.begin_flush("org", Some(2)).unwrap().len(),
            MAX_PENDING_PER_ORG
        );
    }

    #[test]
    fn transitions_arriving_during_a_delivery_wait_for_it_then_re_arm() {
        let mut state = BatchState::new(WINDOW);
        state.add("org", "u1", TYPE_ONLINE);
        state.begin_flush("org", Some(1)).unwrap();
        // Delivering: nothing is armed (the delivery's completion re-arms).
        assert_eq!(state.add("org", "u2", TYPE_ONLINE).arm, None);
        let rearm = state.finish_flush("org").unwrap();
        assert_eq!(rearm.1, WINDOW);
        assert_eq!(state.begin_flush("org", Some(rearm.0)).unwrap().len(), 1);
        assert_eq!(state.finish_flush("org"), None);
        assert_eq!(state.orgs(), 0, "an idle org holds no state");
    }

    #[test]
    fn an_empty_flush_unschedules_and_a_concurrent_flush_is_refused() {
        let mut state = BatchState::new(WINDOW);
        assert!(state.begin_flush("missing", None).is_none());
        state.add("org", "u1", TYPE_ONLINE);
        state.begin_flush("org", Some(1)).unwrap();
        assert!(
            state.begin_flush("org", None).is_none(),
            "one delivery per org at a time"
        );
    }

    #[test]
    fn stop_names_the_orgs_with_something_pending_and_turns_batching_off() {
        let mut state = BatchState::new(WINDOW);
        state.add("a", "u1", TYPE_ONLINE);
        state.add("b", "u2", TYPE_ONLINE);
        state.begin_flush("b", Some(1)).unwrap(); // b is delivering
        let mut rest = state.stop();
        rest.sort();
        assert_eq!(rest, ["a"]);
        assert!(
            state.begin_flush("a", None).is_some(),
            "shutdown flush ignores the timer generation"
        );
        assert_eq!(state.finish_flush("a"), None, "no re-arm after stop");
    }

    #[test]
    fn the_snapshot_is_served_only_while_recent_and_not_invalidated() {
        let t0 = Instant::now();
        let ttl = Duration::from_millis(300);
        assert!(snapshot_fresh(
            Some(t0),
            t0 + Duration::from_millis(299),
            ttl,
            4,
            4
        ));
        assert!(!snapshot_fresh(
            Some(t0),
            t0 + Duration::from_millis(300),
            ttl,
            4,
            4
        ));
        assert!(
            !snapshot_fresh(Some(t0), t0, ttl, 4, 5),
            "a local transition invalidated it"
        );
        assert!(!snapshot_fresh(None, t0, ttl, 0, 0), "never fetched");
    }

    #[test]
    fn the_snapshot_frame_always_has_an_online_array_and_a_fresh_event_id() {
        let first = snapshot_frame("org", &[]);
        let second = snapshot_frame("org", &["u1".to_owned()]);
        assert_eq!(first["type"], "presence.snapshot");
        assert_eq!(first["online"], json!([]));
        assert_eq!(second["online"], json!(["u1"]));
        assert_ne!(first["eventId"], second["eventId"]);
        assert_eq!(first["orgId"], "org");
    }

    #[test]
    fn transition_events_carry_the_envelope_and_the_user() {
        let raw = event_json(TYPE_OFFLINE, "org", "u1");
        let value: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(value["type"], "presence.offline");
        assert_eq!(value["orgId"], "org");
        assert_eq!(value["userId"], "u1");
        assert!(value["eventId"].as_str().is_some_and(|id| id.len() == 36));
        assert!(
            value["occurredAt"]
                .as_str()
                .is_some_and(|at| at.ends_with('Z'))
        );
    }

    #[tokio::test]
    async fn a_zero_grace_runs_the_action_at_once_and_stop_runs_everything_waiting() {
        use std::sync::atomic::AtomicUsize;
        let ran = Arc::new(AtomicUsize::new(0));
        let make = |ran: &Arc<AtomicUsize>| -> DeferredFn {
            let ran = Arc::clone(ran);
            Box::new(move || {
                Box::pin(async move {
                    ran.fetch_add(1, Ordering::SeqCst);
                })
            })
        };
        let immediate = OfflineGrace::new(Duration::ZERO);
        immediate.run("k".to_owned(), make(&ran)).await;
        assert_eq!(ran.load(Ordering::SeqCst), 1);

        let graceful = OfflineGrace::new(Duration::from_secs(3600));
        graceful.run("a".to_owned(), make(&ran)).await;
        graceful.run("b".to_owned(), make(&ran)).await;
        assert_eq!(graceful.pending(), 2);
        assert_eq!(
            ran.load(Ordering::SeqCst),
            1,
            "nothing ran during the grace period"
        );
        graceful.stop().await;
        assert_eq!(ran.load(Ordering::SeqCst), 3);
        assert_eq!(graceful.pending(), 0);
        // After stop, nothing is deferred.
        graceful.run("c".to_owned(), make(&ran)).await;
        assert_eq!(ran.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn a_newer_departure_replaces_the_pending_one_for_the_same_key() {
        use std::sync::atomic::AtomicUsize;
        let first = Arc::new(AtomicUsize::new(0));
        let second = Arc::new(AtomicUsize::new(0));
        let bump = |counter: &Arc<AtomicUsize>| -> DeferredFn {
            let counter = Arc::clone(counter);
            Box::new(move || {
                Box::pin(async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                })
            })
        };
        let grace = OfflineGrace::new(Duration::from_secs(3600));
        grace.run("org|u1".to_owned(), bump(&first)).await;
        grace.run("org|u1".to_owned(), bump(&second)).await;
        assert_eq!(grace.pending(), 1);
        grace.stop().await;
        assert_eq!(
            first.load(Ordering::SeqCst),
            0,
            "the replaced departure never runs"
        );
        assert_eq!(second.load(Ordering::SeqCst), 1);
    }
}
