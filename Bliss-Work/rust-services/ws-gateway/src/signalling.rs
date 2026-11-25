//! RTC signalling, typing and call relay, the port of `services/ws-gateway/internal/signal/{signal,dispatcher}.go`
//! and `internal/server/{signalframes,relay_fields}.go`.
//!
//! The gateway RELAYS client frames to another user's sockets; it holds no call state and invents no message
//! types. The vocabulary is exactly the one the Go gateway relays:
//!
//! * `rtc.offer` / `rtc.answer` / `rtc.ice` / `rtc.cancel`: forwarded to `toUserId` with `fromUserId` stamped by
//!   the SERVER from the verified session (a client can never claim to be someone else); an unreachable peer is
//!   answered to the sender with `rtc.peer.unreachable{offerId, reason:"offline"}`; a sender over 200 frames/s
//!   gets `rtc.rate_limited{retryAfterMs:1000}`;
//! * `typing` (`state` start|stop): forwarded, silent on failure, silent when rate limited;
//! * `call.invite` / `call.accept` / `call.decline` / `call.cancel` / `call.end`: forwarded with the call id,
//!   media kind and the sender's display name; an invite is checked against the call block list first and a
//!   failure to CHECK is treated as unreachable (it never guesses); accept/decline also echo `call.resolved`
//!   to the sender's OTHER devices so they stop ringing.
//!
//! Boundaries preserved: a frame is forwarded only to a user who is FRESHLY online in the SENDER'S org (never
//! across an org boundary; presence is the gate: a destination that is cross-org or offline is unreachable),
//! never to oneself, never when either side has blocked the other, and only with bounded field lengths.
//! Org-presence decisions are cached 3 s (positive only) and block decisions 5 s (both outcomes), 50,000
//! entries each. Delivery is in-process first, then (when this node advertises an address) via signed peer
//! pushes (`peer.rs`); nothing is persisted for replay (a dropped ICE candidate is retried by the peer).
//!
//! Ordering: frames of one socket are handled by that socket's ordered worker, so a renewal is applied before
//! the signalling frame behind it is attributed to the session.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::gateway::ClientFrame;
use crate::metrics::{CACHE_HIT, CACHE_MISS, ROUTE_CACHE};
use crate::ttlcache::TtlCache;

/// Frames per second a connection may send across ALL signalling types.
pub const MAX_RATE_PER_SEC: usize = 200;
pub const RATE_WINDOW: Duration = Duration::from_secs(1);

pub const PEER_CACHE_TTL: Duration = Duration::from_secs(3);
pub const PEER_CACHE_MAX: usize = 50_000;
pub const BLOCK_CACHE_TTL: Duration = Duration::from_secs(5);
pub const BLOCK_CACHE_MAX: usize = 50_000;

/// A message id is a UUID (36 bytes); anything longer is not an id.
pub const MAX_RELAY_ID_LEN: usize = 64;
pub const MAX_RELAY_REASON_LEN: usize = 64;
pub const MAX_RELAY_MEDIA_LEN: usize = 16;
pub const MAX_RELAY_CANDIDATE_LEN: usize = 2048;

/// `route_cache` label values.
pub const CACHE_PEER: &str = "peer";
pub const CACHE_BLOCK: &str = "block";

/// The relayed frame. Field order and omit-when-empty are the Go struct's, because this is what a client parses.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Frame {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "fromUserId", skip_serializing_if = "String::is_empty")]
    pub from_user_id: String,
    #[serde(rename = "toUserId", skip_serializing_if = "String::is_empty")]
    pub to_user_id: String,
    #[serde(rename = "offerId", skip_serializing_if = "String::is_empty")]
    pub offer_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sdp: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub candidate: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(
        rename = "resumeFromChunkIndex",
        skip_serializing_if = "Option::is_none"
    )]
    pub resume_from_chunk_index: Option<i64>,
    #[serde(rename = "conversationId", skip_serializing_if = "String::is_empty")]
    pub conversation_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub state: String,
    #[serde(rename = "callId", skip_serializing_if = "String::is_empty")]
    pub call_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub media: String,
    #[serde(rename = "fromName", skip_serializing_if = "String::is_empty")]
    pub from_name: String,
}

pub fn marshal(frame: &Frame) -> Vec<u8> {
    serde_json::to_vec(frame).unwrap_or_default()
}

/// `rtc.peer.unreachable`: the destination is offline, cross-org, blocked or could not be checked.
pub fn unreachable_frame(offer_id: &str, reason: &str) -> Vec<u8> {
    serde_json::to_vec(
        &json!({"type": "rtc.peer.unreachable", "offerId": offer_id, "reason": reason}),
    )
    .unwrap_or_default()
}

pub fn rate_limited_frame(retry_after_ms: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({"type": "rtc.rate_limited", "retryAfterMs": retry_after_ms}))
        .unwrap_or_default()
}

/// Sliding-window limiter: at most [`MAX_RATE_PER_SEC`] frames in any one second. One per connection, owned by
/// that connection's worker.
#[derive(Debug, Default)]
pub struct Limiter {
    stamps: VecDeque<Instant>,
}

impl Limiter {
    pub fn allow(&mut self, now: Instant) -> bool {
        while let Some(oldest) = self.stamps.front() {
            // Strictly newer than `now - window` is kept (Go: `t.After(cutoff)`).
            if now.saturating_duration_since(*oldest) >= RATE_WINDOW {
                self.stamps.pop_front();
            } else {
                break;
            }
        }
        if self.stamps.len() >= MAX_RATE_PER_SEC {
            return false;
        }
        self.stamps.push_back(now);
        true
    }
}

/// Bounds every relayed field: an oversize frame is dropped, not forwarded (`relayFieldsOK`).
pub fn relay_fields_ok(frame: &ClientFrame) -> bool {
    frame.offer_id.len() <= MAX_RELAY_ID_LEN
        && frame.call_id.len() <= MAX_RELAY_ID_LEN
        && frame.conversation_id.len() <= MAX_RELAY_ID_LEN
        && frame.reason.len() <= MAX_RELAY_REASON_LEN
        && frame.media.len() <= MAX_RELAY_MEDIA_LEN
        && frame.candidate.len() <= MAX_RELAY_CANDIDATE_LEN
}

// ── dependencies, as traits so the rules are testable ──────────────────────

/// Whether a user is freshly online in an org (`PresenceChecker`).
pub trait PresenceChecker: Send + Sync + 'static {
    fn is_online_in_org(
        &self,
        org_id: &str,
        user_id: &str,
    ) -> impl Future<Output = Result<bool, String>> + Send;
}

/// Whether either side has blocked the other (`BlockChecker`). An error is an ERROR: the caller must not guess.
pub trait BlockChecker: Send + Sync + 'static {
    fn is_blocked(
        &self,
        org_id: &str,
        user_a: &str,
        user_b: &str,
    ) -> impl Future<Output = Result<bool, String>> + Send;
}

/// Delivery to a user's sockets: in-process first, then other nodes.
pub trait Deliverer: Send + Sync + 'static {
    /// Enqueue to sockets on THIS node; whether the user had any.
    fn local(&self, user_id: &str, payload: &[u8]) -> impl Future<Output = bool> + Send;
    /// Whether this node can reach others.
    fn has_peers(&self) -> bool;
    /// Push to the other nodes holding the user (best effort).
    fn remote(&self, user_id: &str, payload: &[u8]) -> impl Future<Output = ()> + Send;
}

impl PresenceChecker for crate::presence_store::PresenceStore {
    async fn is_online_in_org(&self, org_id: &str, user_id: &str) -> Result<bool, String> {
        crate::presence_store::PresenceStore::is_online_in_org(self, org_id, user_id)
            .await
            .map_err(|error| error.to_string())
    }
}

impl BlockChecker for crate::blocklist::BlocklistClient {
    async fn is_blocked(&self, org_id: &str, user_a: &str, user_b: &str) -> Result<bool, String> {
        crate::blocklist::BlocklistClient::is_blocked(self, org_id, user_a, user_b)
            .await
            .map_err(|error| error.to_string())
    }
}

impl Deliverer for Arc<crate::peer::PeerFanout> {
    async fn local(&self, user_id: &str, payload: &[u8]) -> bool {
        self.hub().deliver_to_user(user_id, payload).await > 0
    }

    fn has_peers(&self) -> bool {
        crate::peer::PeerFanout::has_peers(self)
    }

    async fn remote(&self, user_id: &str, payload: &[u8]) {
        let ids = [user_id.to_owned()];
        // The local attempt already failed: only the registry lookup and the pushes remain.
        self.deliver_remote(&ids, payload, &std::collections::HashSet::new())
            .await;
    }
}

/// Who is sending: the VERIFIED session, never a client-supplied identity.
#[derive(Debug, Clone)]
pub struct Sender {
    pub org_id: String,
    pub user_id: String,
    /// The display name stamped on call frames (`fromName`).
    pub username: String,
}

pub struct Dispatcher<P: PresenceChecker, B: BlockChecker, D: Deliverer> {
    presence: P,
    blocks: B,
    deliver: D,
    peers: TtlCache<bool>,
    blocked: TtlCache<bool>,
}

fn cache_metric(cache: &'static str, hit: bool) {
    metrics::counter!(ROUTE_CACHE, "cache" => cache, "result" => if hit { CACHE_HIT } else { CACHE_MISS }).increment(1);
}

impl<P: PresenceChecker, B: BlockChecker, D: Deliverer> Dispatcher<P, B, D> {
    pub fn new(presence: P, blocks: B, deliver: D) -> Self {
        Self {
            presence,
            blocks,
            deliver,
            peers: TtlCache::new(PEER_CACHE_TTL, PEER_CACHE_MAX),
            blocked: TtlCache::new(BLOCK_CACHE_TTL, BLOCK_CACHE_MAX),
        }
    }

    /// Whether `to_user` is freshly online in the sender's org. Only a POSITIVE answer is cached (briefly): a
    /// peer who just came online must be reachable at once.
    async fn peer_allowed(&self, sender_org: &str, to_user: &str) -> Result<bool, String> {
        let key = format!("{sender_org}\0{to_user}");
        if self.peers.get(&key).is_some() {
            cache_metric(CACHE_PEER, true);
            return Ok(true);
        }
        cache_metric(CACHE_PEER, false);
        let online = self.presence.is_online_in_org(sender_org, to_user).await?;
        if online {
            self.peers.put(&key, true);
        }
        Ok(online)
    }

    /// A call invite always asks the authority (no cache): an invite is rare and a stale "not blocked" would
    /// ring a person who has blocked the caller.
    pub async fn call_invite_allowed(
        &self,
        org_id: &str,
        from_user: &str,
        to_user: &str,
    ) -> Result<bool, String> {
        Ok(!self.blocks.is_blocked(org_id, from_user, to_user).await?)
    }

    /// The cached block check for ordinary relay frames, both outcomes cached 5 s.
    async fn forward_allowed(
        &self,
        org_id: &str,
        from_user: &str,
        to_user: &str,
    ) -> Result<bool, String> {
        let key = format!("{org_id}\0{from_user}\0{to_user}");
        if let Some(blocked) = self.blocked.get(&key) {
            cache_metric(CACHE_BLOCK, true);
            return Ok(!blocked);
        }
        cache_metric(CACHE_BLOCK, false);
        let blocked = self.blocks.is_blocked(org_id, from_user, to_user).await?;
        self.blocked.put(&key, blocked);
        Ok(!blocked)
    }

    /// Relay a frame to `to_user`. `true` when it was handed to the user's sockets (here or, best effort, on
    /// another node); `false` when the destination is out of the sender's org, offline, blocked or a check
    /// failed. The server stamps `fromUserId` and clears `toUserId`.
    pub async fn forward(
        &self,
        sender_org: &str,
        from_user: &str,
        to_user: &str,
        mut frame: Frame,
    ) -> bool {
        match self.peer_allowed(sender_org, to_user).await {
            Err(error) => {
                tracing::warn!(from = %from_user, to = %to_user, error = %error, "rtc org check failed");
                return false;
            }
            Ok(false) => return false,
            Ok(true) => {}
        }
        match self.forward_allowed(sender_org, from_user, to_user).await {
            Err(error) => {
                tracing::warn!(from = %from_user, to = %to_user, error = %error, "rtc block check failed");
                return false;
            }
            Ok(false) => return false,
            Ok(true) => {}
        }
        frame.from_user_id = from_user.to_owned();
        frame.to_user_id = String::new();
        let raw = marshal(&frame);
        if raw.is_empty() {
            return false;
        }
        if self.deliver.local(to_user, &raw).await {
            return true;
        }
        if !self.deliver.has_peers() {
            return false;
        }
        // Reachable on another node: the push is best effort, and a peer that vanished in between is the same
        // as one who just went offline.
        self.deliver.remote(to_user, &raw).await;
        true
    }

    /// Deliver a frame to ALL of a user's own sockets (here or elsewhere): `call.resolved` stops the other
    /// devices ringing.
    pub async fn echo_to_self(&self, user_id: &str, mut frame: Frame) {
        frame.from_user_id = user_id.to_owned();
        frame.to_user_id = String::new();
        let raw = marshal(&frame);
        if raw.is_empty() {
            return;
        }
        if self.deliver.local(user_id, &raw).await {
            return;
        }
        if self.deliver.has_peers() {
            self.deliver.remote(user_id, &raw).await;
        }
    }

    /// `rtc.offer|answer|ice|cancel`. `Some(frame)` is a reply for the SENDER's own socket.
    pub async fn handle_signalling(
        &self,
        who: &Sender,
        limiter: &mut Limiter,
        now: Instant,
        frame: &ClientFrame,
    ) -> Option<Vec<u8>> {
        if !limiter.allow(now) {
            return Some(rate_limited_frame(RATE_WINDOW.as_millis() as u64));
        }
        if frame.to_user_id.is_empty() || frame.to_user_id == who.user_id {
            return None;
        }
        if !relay_fields_ok(frame) {
            return None;
        }
        let relayed = Frame {
            kind: frame.kind.clone(),
            offer_id: frame.offer_id.clone(),
            sdp: frame.sdp.clone(),
            candidate: frame.candidate.clone(),
            reason: frame.reason.clone(),
            resume_from_chunk_index: frame.resume_from_chunk_index,
            ..Frame::default()
        };
        if self
            .forward(&who.org_id, &who.user_id, &frame.to_user_id, relayed)
            .await
        {
            None
        } else {
            Some(unreachable_frame(&frame.offer_id, "offline"))
        }
    }

    /// `typing`: silent on every failure (a lost typing indicator costs nothing).
    pub async fn handle_typing(
        &self,
        who: &Sender,
        limiter: &mut Limiter,
        now: Instant,
        frame: &ClientFrame,
    ) {
        if !limiter.allow(now) {
            return;
        }
        if frame.to_user_id.is_empty() || frame.to_user_id == who.user_id {
            return;
        }
        if frame.state != "start" && frame.state != "stop" {
            return;
        }
        if !relay_fields_ok(frame) {
            return;
        }
        let relayed = Frame {
            kind: "typing".to_owned(),
            conversation_id: frame.conversation_id.clone(),
            state: frame.state.clone(),
            ..Frame::default()
        };
        let _ = self
            .forward(&who.org_id, &who.user_id, &frame.to_user_id, relayed)
            .await;
    }

    /// `call.invite|accept|decline|cancel|end`. `Some(frame)` is a reply for the SENDER's own socket.
    pub async fn handle_call(
        &self,
        who: &Sender,
        limiter: &mut Limiter,
        now: Instant,
        frame: &ClientFrame,
    ) -> Option<Vec<u8>> {
        if !limiter.allow(now) {
            return None;
        }
        if frame.to_user_id.is_empty()
            || frame.to_user_id == who.user_id
            || frame.call_id.is_empty()
        {
            return None;
        }
        if !relay_fields_ok(frame) {
            return None;
        }
        let invite = frame.kind == "call.invite";
        if invite {
            let allowed = match self
                .call_invite_allowed(&who.org_id, &who.user_id, &frame.to_user_id)
                .await
            {
                Ok(allowed) => allowed,
                Err(error) => {
                    tracing::warn!(from = %who.user_id, to = %frame.to_user_id, error = %error, "call block check failed");
                    false
                }
            };
            if !allowed {
                return Some(unreachable_frame(&frame.call_id, "offline"));
            }
        }
        let relayed = Frame {
            kind: frame.kind.clone(),
            call_id: frame.call_id.clone(),
            media: frame.media.clone(),
            from_name: who.username.clone(),
            ..Frame::default()
        };
        let delivered = self
            .forward(&who.org_id, &who.user_id, &frame.to_user_id, relayed)
            .await;
        let reply = (!delivered && invite).then(|| unreachable_frame(&frame.call_id, "offline"));
        if frame.kind == "call.accept" || frame.kind == "call.decline" {
            self.echo_to_self(
                &who.user_id,
                Frame {
                    kind: "call.resolved".to_owned(),
                    call_id: frame.call_id.clone(),
                    reason: frame.kind.clone(),
                    ..Frame::default()
                },
            )
            .await;
        }
        reply
    }
}

/// The frame types this module handles (everything else is not signalling).
pub fn is_signalling(kind: &str) -> bool {
    matches!(kind, "rtc.offer" | "rtc.answer" | "rtc.ice" | "rtc.cancel")
}

pub fn is_call(kind: &str) -> bool {
    matches!(
        kind,
        "call.invite" | "call.accept" | "call.decline" | "call.cancel" | "call.end"
    )
}

/// A reply frame as a JSON value, for the socket loop.
pub fn reply_text(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8(bytes.to_vec()).ok()?;
    serde_json::from_str::<Value>(&text).ok().map(|_| text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct World {
        /// (org, user) pairs that are freshly online.
        online: Mutex<HashSet<(String, String)>>,
        /// unordered pairs that are blocked.
        blocked: Mutex<HashSet<(String, String)>>,
        fail_presence: Mutex<bool>,
        fail_blocks: Mutex<bool>,
        presence_calls: AtomicUsize,
        block_calls: AtomicUsize,
        /// users with a socket on THIS node.
        local_users: Mutex<HashSet<String>>,
        peers: Mutex<bool>,
        delivered_local: Mutex<Vec<(String, String)>>,
        delivered_remote: Mutex<Vec<(String, String)>>,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<World>);

    impl PresenceChecker for Fake {
        async fn is_online_in_org(&self, org: &str, user: &str) -> Result<bool, String> {
            self.0.presence_calls.fetch_add(1, Ordering::SeqCst);
            if *self.0.fail_presence.lock().unwrap() {
                return Err("redis down".to_owned());
            }
            Ok(self
                .0
                .online
                .lock()
                .unwrap()
                .contains(&(org.to_owned(), user.to_owned())))
        }
    }

    impl BlockChecker for Fake {
        async fn is_blocked(&self, _org: &str, a: &str, b: &str) -> Result<bool, String> {
            self.0.block_calls.fetch_add(1, Ordering::SeqCst);
            if *self.0.fail_blocks.lock().unwrap() {
                return Err("messaging down".to_owned());
            }
            let blocked = self.0.blocked.lock().unwrap();
            Ok(blocked.contains(&(a.to_owned(), b.to_owned()))
                || blocked.contains(&(b.to_owned(), a.to_owned())))
        }
    }

    impl Deliverer for Fake {
        async fn local(&self, user: &str, payload: &[u8]) -> bool {
            if self.0.local_users.lock().unwrap().contains(user) {
                self.0.delivered_local.lock().unwrap().push((
                    user.to_owned(),
                    String::from_utf8_lossy(payload).into_owned(),
                ));
                return true;
            }
            false
        }
        fn has_peers(&self) -> bool {
            *self.0.peers.lock().unwrap()
        }
        async fn remote(&self, user: &str, payload: &[u8]) {
            self.0.delivered_remote.lock().unwrap().push((
                user.to_owned(),
                String::from_utf8_lossy(payload).into_owned(),
            ));
        }
    }

    fn world() -> (Fake, Dispatcher<Fake, Fake, Fake>) {
        let fake = Fake::default();
        (
            fake.clone(),
            Dispatcher::new(fake.clone(), fake.clone(), fake),
        )
    }

    fn me() -> Sender {
        Sender {
            org_id: "org".to_owned(),
            user_id: "alice".to_owned(),
            username: "Alice A".to_owned(),
        }
    }

    fn online(fake: &Fake, org: &str, user: &str, local: bool) {
        fake.0
            .online
            .lock()
            .unwrap()
            .insert((org.to_owned(), user.to_owned()));
        if local {
            fake.0.local_users.lock().unwrap().insert(user.to_owned());
        }
    }

    fn client(kind: &str, to: &str) -> ClientFrame {
        ClientFrame {
            kind: kind.to_owned(),
            to_user_id: to.to_owned(),
            ..ClientFrame::default()
        }
    }

    fn parsed(raw: &str) -> Value {
        serde_json::from_str(raw).unwrap()
    }

    #[tokio::test]
    async fn an_offer_to_an_online_same_org_peer_is_forwarded_with_the_server_stamped_sender() {
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        let mut offer = client("rtc.offer", "bob");
        offer.offer_id = "o1".to_owned();
        offer.sdp = "v=0".to_owned();
        // A client cannot choose who it appears to be from: there is no client-supplied `from` field at all.
        let reply = dispatcher
            .handle_signalling(&me(), &mut Limiter::default(), Instant::now(), &offer)
            .await;
        assert_eq!(reply, None);
        let sent = fake.0.delivered_local.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        let frame = parsed(&sent[0].1);
        assert_eq!(frame["type"], "rtc.offer");
        assert_eq!(frame["fromUserId"], "alice");
        assert_eq!(frame["offerId"], "o1");
        assert_eq!(frame["sdp"], "v=0");
        assert!(
            frame.get("toUserId").is_none(),
            "the destination is stripped"
        );
    }

    #[tokio::test]
    async fn an_offline_or_cross_org_destination_is_unreachable_never_forwarded() {
        let (fake, dispatcher) = world();
        online(&fake, "other-org", "carol", true); // online, but in ANOTHER org
        let mut offer = client("rtc.offer", "carol");
        offer.offer_id = "o2".to_owned();
        let reply = dispatcher
            .handle_signalling(&me(), &mut Limiter::default(), Instant::now(), &offer)
            .await
            .unwrap();
        let reply = parsed(&String::from_utf8(reply).unwrap());
        assert_eq!(
            reply,
            json!({"type": "rtc.peer.unreachable", "offerId": "o2", "reason": "offline"})
        );
        assert!(fake.0.delivered_local.lock().unwrap().is_empty());
        let mut offer = client("rtc.offer", "nobody");
        offer.offer_id = "o3".to_owned();
        assert!(
            dispatcher
                .handle_signalling(&me(), &mut Limiter::default(), Instant::now(), &offer)
                .await
                .is_some()
        );
    }

    #[tokio::test]
    async fn frames_to_oneself_or_with_no_destination_or_oversize_fields_are_dropped_silently() {
        let (fake, dispatcher) = world();
        online(&fake, "org", "alice", true);
        let mut limiter = Limiter::default();
        let now = Instant::now();
        assert_eq!(
            dispatcher
                .handle_signalling(&me(), &mut limiter, now, &client("rtc.offer", "alice"))
                .await,
            None
        );
        assert_eq!(
            dispatcher
                .handle_signalling(&me(), &mut limiter, now, &client("rtc.offer", ""))
                .await,
            None
        );
        let mut big = client("rtc.ice", "bob");
        big.candidate = "x".repeat(MAX_RELAY_CANDIDATE_LEN + 1);
        assert_eq!(
            dispatcher
                .handle_signalling(&me(), &mut limiter, now, &big)
                .await,
            None
        );
        assert!(fake.0.delivered_local.lock().unwrap().is_empty());
        assert_eq!(
            fake.0.presence_calls.load(Ordering::SeqCst),
            0,
            "rejected before any lookup"
        );
    }

    #[tokio::test]
    async fn a_blocked_pair_cannot_signal_in_either_direction_and_a_failed_check_never_guesses() {
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        fake.0
            .blocked
            .lock()
            .unwrap()
            .insert(("bob".to_owned(), "alice".to_owned()));
        let offer = client("rtc.offer", "bob");
        assert!(
            dispatcher
                .handle_signalling(&me(), &mut Limiter::default(), Instant::now(), &offer)
                .await
                .is_some()
        );
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        *fake.0.fail_blocks.lock().unwrap() = true;
        assert!(
            dispatcher
                .handle_signalling(&me(), &mut Limiter::default(), Instant::now(), &offer)
                .await
                .is_some()
        );
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        *fake.0.fail_presence.lock().unwrap() = true;
        assert!(
            dispatcher
                .handle_signalling(&me(), &mut Limiter::default(), Instant::now(), &offer)
                .await
                .is_some()
        );
        assert!(fake.0.delivered_local.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_destination_on_another_node_is_pushed_there_and_counts_as_delivered() {
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", false); // online, but no socket on this node
        *fake.0.peers.lock().unwrap() = true;
        let reply = dispatcher
            .handle_signalling(
                &me(),
                &mut Limiter::default(),
                Instant::now(),
                &client("rtc.answer", "bob"),
            )
            .await;
        assert_eq!(reply, None);
        assert!(fake.0.delivered_local.lock().unwrap().is_empty());
        assert_eq!(fake.0.delivered_remote.lock().unwrap().len(), 1);
        // With no peers the same destination is unreachable.
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", false);
        assert!(
            dispatcher
                .handle_signalling(
                    &me(),
                    &mut Limiter::default(),
                    Instant::now(),
                    &client("rtc.answer", "bob")
                )
                .await
                .is_some()
        );
    }

    #[tokio::test]
    async fn presence_positives_are_cached_but_negatives_are_not_and_blocks_cache_both_outcomes() {
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        let mut limiter = Limiter::default();
        let now = Instant::now();
        for _ in 0..3 {
            dispatcher
                .handle_signalling(&me(), &mut limiter, now, &client("rtc.ice", "bob"))
                .await;
        }
        assert_eq!(
            fake.0.presence_calls.load(Ordering::SeqCst),
            1,
            "a positive answer is cached"
        );
        assert_eq!(fake.0.block_calls.load(Ordering::SeqCst), 1);
        for _ in 0..3 {
            dispatcher
                .handle_signalling(&me(), &mut limiter, now, &client("rtc.ice", "ghost"))
                .await;
        }
        assert_eq!(
            fake.0.presence_calls.load(Ordering::SeqCst),
            4,
            "an offline answer is asked again: a peer who just came online must be reachable at once"
        );
    }

    #[tokio::test]
    async fn the_rate_limit_answers_the_sender_once_over_200_a_second_and_recovers() {
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        let mut limiter = Limiter::default();
        let t0 = Instant::now();
        for _ in 0..MAX_RATE_PER_SEC {
            assert_eq!(
                dispatcher
                    .handle_signalling(&me(), &mut limiter, t0, &client("rtc.ice", "bob"))
                    .await,
                None
            );
        }
        let limited = dispatcher
            .handle_signalling(&me(), &mut limiter, t0, &client("rtc.ice", "bob"))
            .await
            .unwrap();
        assert_eq!(
            parsed(&String::from_utf8(limited).unwrap()),
            json!({"type": "rtc.rate_limited", "retryAfterMs": 1000})
        );
        assert_eq!(
            dispatcher
                .handle_signalling(
                    &me(),
                    &mut limiter,
                    t0 + Duration::from_secs(1),
                    &client("rtc.ice", "bob")
                )
                .await,
            None
        );
    }

    #[tokio::test]
    async fn typing_is_forwarded_for_start_and_stop_only_and_is_silent_on_failure() {
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        let mut limiter = Limiter::default();
        let now = Instant::now();
        let mut typing = client("typing", "bob");
        typing.conversation_id = "c1".to_owned();
        typing.state = "start".to_owned();
        dispatcher
            .handle_typing(&me(), &mut limiter, now, &typing)
            .await;
        typing.state = "paused".to_owned();
        dispatcher
            .handle_typing(&me(), &mut limiter, now, &typing)
            .await;
        typing.state = "stop".to_owned();
        typing.to_user_id = "ghost".to_owned();
        dispatcher
            .handle_typing(&me(), &mut limiter, now, &typing)
            .await;
        let sent = fake.0.delivered_local.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(
            parsed(&sent[0].1),
            json!({"type": "typing", "fromUserId": "alice", "conversationId": "c1", "state": "start"})
        );
    }

    #[tokio::test]
    async fn a_call_invite_carries_the_call_id_media_and_the_senders_display_name() {
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        let mut invite = client("call.invite", "bob");
        invite.call_id = "call-1".to_owned();
        invite.media = "video".to_owned();
        let reply = dispatcher
            .handle_call(&me(), &mut Limiter::default(), Instant::now(), &invite)
            .await;
        assert_eq!(reply, None);
        let sent = fake.0.delivered_local.lock().unwrap().clone();
        assert_eq!(
            parsed(&sent[0].1),
            json!({"type": "call.invite", "fromUserId": "alice", "callId": "call-1", "media": "video", "fromName": "Alice A"})
        );
    }

    #[tokio::test]
    async fn an_invite_to_a_blocked_or_unreachable_or_unverifiable_callee_is_answered_unreachable()
    {
        let call = |to: &str| {
            let mut frame = client("call.invite", to);
            frame.call_id = "call-2".to_owned();
            frame
        };
        let expect =
            json!({"type": "rtc.peer.unreachable", "offerId": "call-2", "reason": "offline"});
        // Blocked: no relay at all.
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        fake.0
            .blocked
            .lock()
            .unwrap()
            .insert(("alice".to_owned(), "bob".to_owned()));
        let reply = dispatcher
            .handle_call(&me(), &mut Limiter::default(), Instant::now(), &call("bob"))
            .await
            .unwrap();
        assert_eq!(parsed(&String::from_utf8(reply).unwrap()), expect);
        assert!(fake.0.delivered_local.lock().unwrap().is_empty());
        // The block check cannot be performed: never guess.
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        *fake.0.fail_blocks.lock().unwrap() = true;
        assert!(
            dispatcher
                .handle_call(&me(), &mut Limiter::default(), Instant::now(), &call("bob"))
                .await
                .is_some()
        );
        // Offline callee.
        let (_fake, dispatcher) = world();
        assert!(
            dispatcher
                .handle_call(&me(), &mut Limiter::default(), Instant::now(), &call("bob"))
                .await
                .is_some()
        );
    }

    #[tokio::test]
    async fn only_invites_get_an_unreachable_reply_the_other_call_frames_fail_silently() {
        let (_fake, dispatcher) = world();
        for kind in ["call.accept", "call.decline", "call.cancel", "call.end"] {
            let mut frame = client(kind, "bob");
            frame.call_id = "c".to_owned();
            assert_eq!(
                dispatcher
                    .handle_call(&me(), &mut Limiter::default(), Instant::now(), &frame)
                    .await,
                None,
                "{kind}"
            );
        }
    }

    #[tokio::test]
    async fn accept_and_decline_echo_call_resolved_to_the_senders_own_devices_so_they_stop_ringing()
    {
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        online(&fake, "org", "alice", true);
        let mut accept = client("call.accept", "bob");
        accept.call_id = "call-3".to_owned();
        dispatcher
            .handle_call(&me(), &mut Limiter::default(), Instant::now(), &accept)
            .await;
        let sent = fake.0.delivered_local.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].0, "bob");
        assert_eq!(sent[1].0, "alice");
        assert_eq!(
            parsed(&sent[1].1),
            json!({"type": "call.resolved", "fromUserId": "alice", "callId": "call-3", "reason": "call.accept"})
        );
        // Not for cancel/end.
        let (fake, dispatcher) = world();
        online(&fake, "org", "bob", true);
        online(&fake, "org", "alice", true);
        let mut end = client("call.end", "bob");
        end.call_id = "call-3".to_owned();
        dispatcher
            .handle_call(&me(), &mut Limiter::default(), Instant::now(), &end)
            .await;
        assert_eq!(fake.0.delivered_local.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn the_echo_goes_to_other_nodes_when_this_one_holds_no_socket_of_the_sender() {
        let (fake, dispatcher) = world();
        *fake.0.peers.lock().unwrap() = true;
        dispatcher
            .echo_to_self(
                "alice",
                Frame {
                    kind: "call.resolved".to_owned(),
                    call_id: "c".to_owned(),
                    ..Frame::default()
                },
            )
            .await;
        assert_eq!(fake.0.delivered_remote.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_call_frame_needs_a_call_id_and_a_destination() {
        let (_fake, dispatcher) = world();
        let mut frame = client("call.invite", "bob");
        assert_eq!(
            dispatcher
                .handle_call(&me(), &mut Limiter::default(), Instant::now(), &frame)
                .await,
            None,
            "no callId"
        );
        frame.call_id = "c".to_owned();
        frame.to_user_id = "alice".to_owned();
        assert_eq!(
            dispatcher
                .handle_call(&me(), &mut Limiter::default(), Instant::now(), &frame)
                .await,
            None,
            "to self"
        );
        let _ = HashMap::<String, String>::new();
    }

    #[test]
    fn the_wire_frame_has_the_go_field_order_and_omits_empty_fields() {
        let frame = Frame {
            kind: "rtc.offer".to_owned(),
            from_user_id: "u".to_owned(),
            offer_id: "o".to_owned(),
            sdp: "s".to_owned(),
            resume_from_chunk_index: Some(0),
            ..Frame::default()
        };
        assert_eq!(
            String::from_utf8(marshal(&frame)).unwrap(),
            r#"{"type":"rtc.offer","fromUserId":"u","offerId":"o","sdp":"s","resumeFromChunkIndex":0}"#
        );
    }

    #[test]
    fn limiter_window_is_strictly_one_second() {
        let mut limiter = Limiter::default();
        let t0 = Instant::now();
        for _ in 0..MAX_RATE_PER_SEC {
            assert!(limiter.allow(t0));
        }
        assert!(!limiter.allow(t0 + Duration::from_millis(999)));
        assert!(limiter.allow(t0 + Duration::from_secs(1)));
    }

    #[test]
    fn field_bounds_and_frame_classes() {
        let mut frame = ClientFrame::default();
        assert!(relay_fields_ok(&frame));
        frame.offer_id = "x".repeat(65);
        assert!(!relay_fields_ok(&frame));
        frame = ClientFrame {
            media: "x".repeat(17),
            ..ClientFrame::default()
        };
        assert!(!relay_fields_ok(&frame));
        frame = ClientFrame {
            reason: "x".repeat(65),
            ..ClientFrame::default()
        };
        assert!(!relay_fields_ok(&frame));
        assert!(is_signalling("rtc.ice") && !is_signalling("rtc.peer.unreachable"));
        assert!(is_call("call.end") && !is_call("call.resolved"));
        assert_eq!(reply_text(b"{\"a\":1}").as_deref(), Some("{\"a\":1}"));
        assert_eq!(reply_text(b"nope"), None);
    }
}
