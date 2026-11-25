//! Inbound WebSocket frame admission, the port of `services/ws-gateway/internal/server/frames.go` and
//! `ratelimit.go`: token buckets, per-frame-type size ceilings, the abuse (violation) budget, the per-user hello
//! budget and the per-connection ordered worker queue.
//!
//! Pure state machines: nothing here does I/O or reads a clock, so every rule is unit-testable. The socket loop
//! calls [`FrameLimits::admit`] for each inbound message and acts on the returned [`Decision`]:
//!
//! * `Inline`  : ping and message.ack: cheap, non-blocking, run in the read loop;
//! * `Queue`   : hello, auth.renew and the rtc/typing/call relay frames touch Redis, HTTP or the verifier, so
//!   they go to the connection's single ordered worker ([`WorkerQueue`]); the read loop must stay in `Read` so
//!   the socket's pings are answered (audit F-13).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

// Per-frame-type size ceilings, in bytes. The websocket read limit (32 KiB) still bounds everything.
pub const MAX_PING_FRAME_BYTES: usize = 256;
pub const MAX_HELLO_FRAME_BYTES: usize = 512;
/// 64 ids x ~40 bytes; WsClient sends at most 32 per frame.
pub const MAX_ACK_FRAME_BYTES: usize = 8 << 10;
/// An access token carries the membership list, so it grows with the number of orgs a person belongs to.
pub const MAX_RENEW_FRAME_BYTES: usize = 16 << 10;
/// A message id is a UUID (36 bytes); anything longer is not an id.
pub const MAX_ACK_ID_LEN: usize = 64;

// Worker queue bounds, per connection (a queued frame can be an SDP offer of up to 32 KiB).
pub const WORKER_QUEUE_FRAMES: usize = 32;
pub const WORKER_QUEUE_BYTES: usize = 256 << 10;

pub const ALL_FRAMES_PER_SEC: f64 = 250.0;
pub const ALL_FRAMES_BURST: u32 = 500;
pub const PING_PER_SEC: f64 = 0.5;
pub const PING_BURST: u32 = 5;
pub const ACK_PER_SEC: f64 = 50.0;
pub const ACK_BURST: u32 = 200;
pub const RENEW_PER_SEC: f64 = 0.1;
pub const RENEW_BURST: u32 = 3;
pub const VIOLATION_PER_SEC: f64 = 2.0;
pub const VIOLATION_BURST: u32 = 50;
/// A second hello on one connection is a bug; repeats are tolerated no faster than this.
pub const HELLO_MIN_INTERVAL: Duration = Duration::from_secs(10);
/// Across ALL of one user's connections.
pub const USER_HELLO_PER_SEC: f64 = 0.2;
pub const USER_HELLO_BURST: u32 = 6;

/// Close reasons (`closeReasonAbuse`, `closeReasonHelloLimit`).
pub const CLOSE_REASON_ABUSE: &str = "rate limit exceeded";
pub const CLOSE_REASON_HELLO_LIMIT: &str = "hello rate limited";

/// A plain token bucket. Not safe for concurrent use: a connection's buckets belong to its read loop.
#[derive(Debug, Clone)]
pub struct TokenBucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    last: Instant,
}

impl TokenBucket {
    pub fn new(rate_per_sec: f64, burst: u32, now: Instant) -> Self {
        Self {
            rate: rate_per_sec,
            burst: f64::from(burst),
            tokens: f64::from(burst),
            last: now,
        }
    }

    pub fn allow(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        if elapsed > 0.0 {
            self.tokens = self.burst.min(self.tokens + elapsed * self.rate);
            self.last = now;
        }
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

struct UserBucket {
    bucket: TokenBucket,
    seen: Instant,
}

/// Limits an action per USER across all of that user's connections (a per-connection limit alone is bypassed by
/// opening more connections). Memory is bounded: when full, buckets idle for longer than `idle` are dropped, and
/// if that does not make room everything is; losing a bucket only means a user briefly gets a fresh budget.
pub struct UserBudget {
    rate: f64,
    burst: u32,
    idle: Duration,
    max: usize,
    buckets: Mutex<HashMap<String, UserBucket>>,
}

impl UserBudget {
    pub fn new(rate_per_sec: f64, burst: u32, idle: Duration, max: usize) -> Self {
        Self {
            rate: rate_per_sec,
            burst,
            idle,
            max,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// The gateway's hello budget (`userHelloPerSec` / `userHelloBurst`).
    pub fn hello(idle: Duration, max: usize) -> Self {
        Self::new(USER_HELLO_PER_SEC, USER_HELLO_BURST, idle, max)
    }

    pub fn allow(&self, user: &str, now: Instant) -> bool {
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = buckets.get_mut(user) {
            entry.seen = now;
            return entry.bucket.allow(now);
        }
        if buckets.len() >= self.max {
            buckets.retain(|_, entry| now.saturating_duration_since(entry.seen) <= self.idle);
            if buckets.len() >= self.max {
                buckets.clear();
            }
        }
        // A fresh bucket takes this frame's token, exactly as the previous insert-then-lookup did.
        let mut bucket = TokenBucket::new(self.rate, self.burst, now);
        let allowed = bucket.allow(now);
        buckets.insert(user.to_owned(), UserBucket { bucket, seen: now });
        allowed
    }

    pub fn len(&self) -> usize {
        self.buckets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// What the admission step did with a frame (`verdict`); also the `reason` label of
/// `ws_frames_rejected_total`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Handled,
    Queued,
    Ignored,
    Binary,
    Malformed,
    Oversize,
    RateLimited,
    Duplicate,
    QueueFull,
    UserHelloBudget,
}

impl Verdict {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Handled => "handled",
            Self::Queued => "queued",
            Self::Ignored => "ignored",
            Self::Binary => "binary",
            Self::Malformed => "malformed",
            Self::Oversize => "oversize",
            Self::RateLimited => "rate_limited",
            Self::Duplicate => "duplicate",
            Self::QueueFull => "queue_full",
            Self::UserHelloBudget => "user_hello_budget",
        }
    }
}

/// The inbound frame types the gateway acts on. Anything else (`subscribe`, unknown) is ignored: fan-out is
/// implicit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    Ping,
    MessageAck,
    Hello,
    AuthRenew,
    /// `rtc.offer|answer|ice|cancel`, `typing`, `call.invite|accept|decline|cancel|end`.
    Relay,
    Other,
}

impl FrameKind {
    pub fn of(frame_type: &str) -> Self {
        match frame_type {
            "ping" => Self::Ping,
            "message.ack" => Self::MessageAck,
            "hello" => Self::Hello,
            "auth.renew" => Self::AuthRenew,
            "rtc.offer" | "rtc.answer" | "rtc.ice" | "rtc.cancel" | "typing" | "call.invite"
            | "call.accept" | "call.decline" | "call.cancel" | "call.end" => Self::Relay,
            _ => Self::Other,
        }
    }

    /// Bounds one frame's dependency work (`frameTimeout`). Hello is the long one: a presence snapshot, a replay
    /// read and up to three hydrate attempts.
    pub const fn timeout(self) -> Duration {
        match self {
            Self::Hello => Duration::from_secs(30),
            Self::AuthRenew => Duration::from_secs(8),
            _ => Duration::from_secs(5),
        }
    }
}

/// One inbound message as the read loop sees it.
#[derive(Debug, Clone, Copy)]
pub struct Inbound<'a> {
    /// `false` for a binary message (no shipped client sends one).
    pub is_text: bool,
    /// The `type` of the decoded frame, `None` when the text was not a JSON object (malformed).
    pub frame_type: Option<&'a str>,
    pub len: usize,
}

/// What the read loop must do with a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Run in the read loop (ping, message.ack).
    Inline(FrameKind),
    /// Hand to the connection's worker; on `Submit::Ok` the caller must call [`FrameLimits::hello_accepted`] for
    /// a hello.
    Queue(FrameKind),
    Ignored,
    /// Refused. `close` is set when the violation budget is exhausted: close with [`CLOSE_REASON_ABUSE`].
    Refused {
        verdict: Verdict,
        close: bool,
    },
    /// A repeated hello inside [`HELLO_MIN_INTERVAL`]: tell a capable client when to retry
    /// (`replay.failed` too-soon, `since` is the time since the last hello), then refuse as a duplicate.
    HelloTooSoon {
        since: Duration,
        close: bool,
    },
    /// The per-user hello budget is spent: close with [`CLOSE_REASON_HELLO_LIMIT`] (1013, "try again later").
    /// Costs no violation.
    HelloUserBudget,
}

/// One connection's rate state, touched only by the read loop.
#[derive(Debug, Clone)]
pub struct FrameLimits {
    all: TokenBucket,
    ping: TokenBucket,
    ack: TokenBucket,
    renew: TokenBucket,
    violations: TokenBucket,
    last_hello: Option<Instant>,
}

impl FrameLimits {
    pub fn new(now: Instant) -> Self {
        Self {
            all: TokenBucket::new(ALL_FRAMES_PER_SEC, ALL_FRAMES_BURST, now),
            ping: TokenBucket::new(PING_PER_SEC, PING_BURST, now),
            ack: TokenBucket::new(ACK_PER_SEC, ACK_BURST, now),
            renew: TokenBucket::new(RENEW_PER_SEC, RENEW_BURST, now),
            violations: TokenBucket::new(VIOLATION_PER_SEC, VIOLATION_BURST, now),
            last_hello: None,
        }
    }

    /// A refused frame; when it is the client's fault it spends one violation and a connection with none left is
    /// closed.
    fn refuse(&mut self, verdict: Verdict, now: Instant, violation: bool) -> Decision {
        let close = violation && !self.violations.allow(now);
        Decision::Refused { verdict, close }
    }

    /// Validate one inbound message and route it (`dispatchFrame`). Never blocks on a dependency. `hello_user`
    /// is the per-user hello budget and the session's user id, when configured.
    pub fn admit(
        &mut self,
        inbound: Inbound<'_>,
        hello_user: Option<(&UserBudget, &str)>,
        now: Instant,
    ) -> Decision {
        if !inbound.is_text {
            // No shipped client sends binary frames.
            return self.refuse(Verdict::Binary, now, true);
        }
        if !self.all.allow(now) {
            // Refused before parsing: a flood costs the gateway almost nothing.
            return self.refuse(Verdict::RateLimited, now, true);
        }
        let Some(frame_type) = inbound.frame_type else {
            return self.refuse(Verdict::Malformed, now, true);
        };
        let kind = FrameKind::of(frame_type);
        match kind {
            FrameKind::Ping => {
                if inbound.len > MAX_PING_FRAME_BYTES {
                    return self.refuse(Verdict::Oversize, now, true);
                }
                if !self.ping.allow(now) {
                    return self.refuse(Verdict::RateLimited, now, true);
                }
                Decision::Inline(kind)
            }
            FrameKind::MessageAck => {
                if inbound.len > MAX_ACK_FRAME_BYTES {
                    return self.refuse(Verdict::Oversize, now, true);
                }
                if !self.ack.allow(now) {
                    return self.refuse(Verdict::RateLimited, now, true);
                }
                Decision::Inline(kind)
            }
            FrameKind::Hello => {
                if inbound.len > MAX_HELLO_FRAME_BYTES {
                    return self.refuse(Verdict::Oversize, now, true);
                }
                if let Some(last) = self.last_hello {
                    let since = now.saturating_duration_since(last);
                    if since < HELLO_MIN_INTERVAL {
                        let close = match self.refuse(Verdict::Duplicate, now, true) {
                            Decision::Refused { close, .. } => close,
                            _ => false,
                        };
                        return Decision::HelloTooSoon { since, close };
                    }
                }
                if let Some((budget, user)) = hello_user
                    && !budget.allow(user, now)
                {
                    return Decision::HelloUserBudget;
                }
                Decision::Queue(kind)
            }
            FrameKind::AuthRenew => {
                if inbound.len > MAX_RENEW_FRAME_BYTES {
                    return self.refuse(Verdict::Oversize, now, true);
                }
                if !self.renew.allow(now) {
                    return self.refuse(Verdict::RateLimited, now, true);
                }
                Decision::Queue(kind)
            }
            FrameKind::Relay => Decision::Queue(kind),
            // "subscribe" and any unknown frames are ignored (fan-out is implicit).
            FrameKind::Other => Decision::Ignored,
        }
    }

    /// A hello was accepted by the worker: start the minimum-interval clock.
    pub fn hello_accepted(&mut self, now: Instant) {
        self.last_hello = Some(now);
    }

    /// What the worker said about a frame [`Decision::Queue`] handed it (`queue`).
    pub fn queue_outcome(&mut self, kind: FrameKind, result: Submit, now: Instant) -> QueueOutcome {
        match result {
            Submit::Ok => {
                if kind == FrameKind::Hello {
                    self.hello_accepted(now);
                }
                QueueOutcome::Queued
            }
            // A duplicate hello/renewal while one is still pending is refused as a violation.
            Submit::Duplicate => QueueOutcome::Refused {
                tell_hello: (kind == FrameKind::Hello).then_some(HelloRefusal::TooSoon),
                decision: self.refuse(Verdict::Duplicate, now, true),
            },
            Submit::Closed => QueueOutcome::Ignored,
            // A full queue sheds the frame WITHOUT penalising the client: it is the dependency that is slow.
            Submit::Full => QueueOutcome::Refused {
                tell_hello: (kind == FrameKind::Hello).then_some(HelloRefusal::Unavailable),
                decision: self.refuse(Verdict::QueueFull, now, false),
            },
        }
    }
}

/// Which `replay.failed` reason a refused hello is told (`replayTooSoon`, `replayUnavailable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelloRefusal {
    TooSoon,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueOutcome {
    Queued,
    Ignored,
    Refused {
        tell_hello: Option<HelloRefusal>,
        decision: Decision,
    },
}

/// The result of offering a frame to the connection's worker (`submitResult`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submit {
    Ok,
    Duplicate,
    Full,
    Closed,
}

/// Bookkeeping of a connection's ordered slow-frame queue (`frameWorker`): bounded in frames AND bytes, at most
/// one hello and one auth.renew pending, frames handed out strictly in arrival order. The async runner owns the
/// task; this owns the rules.
#[derive(Debug)]
pub struct WorkerQueue<T> {
    queue: VecDeque<(FrameKind, usize, T)>,
    bytes: usize,
    hello_pending: bool,
    renew_pending: bool,
    closed: bool,
}

impl<T> Default for WorkerQueue<T> {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            bytes: 0,
            hello_pending: false,
            renew_pending: false,
            closed: false,
        }
    }
}

impl<T> WorkerQueue<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn submit(&mut self, kind: FrameKind, size: usize, item: T) -> Submit {
        if self.closed {
            return Submit::Closed;
        }
        match kind {
            FrameKind::Hello if self.hello_pending => return Submit::Duplicate,
            FrameKind::AuthRenew if self.renew_pending => return Submit::Duplicate,
            _ => {}
        }
        if self.queue.len() >= WORKER_QUEUE_FRAMES || self.bytes + size > WORKER_QUEUE_BYTES {
            return Submit::Full;
        }
        self.queue.push_back((kind, size, item));
        self.bytes += size;
        match kind {
            FrameKind::Hello => self.hello_pending = true,
            FrameKind::AuthRenew => self.renew_pending = true,
            _ => {}
        }
        Submit::Ok
    }

    /// Next frame in arrival order. The hello/renew flag stays set until [`WorkerQueue::finished`], so a second
    /// one is refused while the first is still RUNNING, not only while it is queued.
    #[allow(
        clippy::should_implement_trait,
        reason = "domain method with the legacy name; the std trait does not fit (fallible/unit semantics)"
    )]
    pub fn next(&mut self) -> Option<(FrameKind, T)> {
        if self.closed {
            return None;
        }
        let (kind, size, item) = self.queue.pop_front()?;
        self.bytes -= size;
        Some((kind, item))
    }

    /// The handler for a frame of `kind` returned.
    pub fn finished(&mut self, kind: FrameKind) {
        match kind {
            FrameKind::Hello => self.hello_pending = false,
            FrameKind::AuthRenew => self.renew_pending = false,
            _ => {}
        }
    }

    /// The connection context was cancelled: drop everything queued and refuse anything further.
    pub fn close(&mut self) {
        self.closed = true;
        self.queue.clear();
        self.bytes = 0;
        self.hello_pending = false;
        self.renew_pending = false;
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn queued_bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(frame_type: &str, len: usize) -> Inbound<'_> {
        Inbound {
            is_text: true,
            frame_type: Some(frame_type),
            len,
        }
    }

    fn secs(origin: Instant, s: f64) -> Instant {
        origin + Duration::from_secs_f64(s)
    }

    #[test]
    fn token_bucket_refills_at_its_rate_up_to_burst_and_never_goes_backwards() {
        let t0 = Instant::now();
        let mut bucket = TokenBucket::new(1.0, 2, t0);
        assert!(bucket.allow(t0));
        assert!(bucket.allow(t0));
        assert!(!bucket.allow(t0), "burst spent");
        assert!(!bucket.allow(secs(t0, 0.5)), "half a token is not enough");
        assert!(bucket.allow(secs(t0, 1.0)));
        assert!(!bucket.allow(secs(t0, 1.0)));
        // A long idle refills to the burst, not beyond.
        let later = secs(t0, 1000.0);
        assert!(bucket.allow(later));
        assert!(bucket.allow(later));
        assert!(!bucket.allow(later));
        // An earlier timestamp neither refills nor panics.
        assert!(!bucket.allow(t0));
    }

    #[test]
    fn frame_kinds_match_the_protocol() {
        for relay in [
            "rtc.offer",
            "rtc.answer",
            "rtc.ice",
            "rtc.cancel",
            "typing",
            "call.invite",
            "call.accept",
            "call.decline",
            "call.cancel",
            "call.end",
        ] {
            assert_eq!(FrameKind::of(relay), FrameKind::Relay, "{relay}");
        }
        assert_eq!(FrameKind::of("ping"), FrameKind::Ping);
        assert_eq!(FrameKind::of("message.ack"), FrameKind::MessageAck);
        assert_eq!(FrameKind::of("hello"), FrameKind::Hello);
        assert_eq!(FrameKind::of("auth.renew"), FrameKind::AuthRenew);
        assert_eq!(FrameKind::of("subscribe"), FrameKind::Other);
        assert_eq!(FrameKind::of(""), FrameKind::Other);
        assert_eq!(FrameKind::Hello.timeout(), Duration::from_secs(30));
        assert_eq!(FrameKind::AuthRenew.timeout(), Duration::from_secs(8));
        assert_eq!(FrameKind::Ping.timeout(), Duration::from_secs(5));
    }

    #[test]
    fn cheap_frames_run_inline_and_slow_ones_are_queued() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        assert_eq!(
            lim.admit(text("ping", 20), None, t0),
            Decision::Inline(FrameKind::Ping)
        );
        assert_eq!(
            lim.admit(text("message.ack", 200), None, t0),
            Decision::Inline(FrameKind::MessageAck)
        );
        assert_eq!(
            lim.admit(text("hello", 40), None, t0),
            Decision::Queue(FrameKind::Hello)
        );
        assert_eq!(
            lim.admit(text("auth.renew", 900), None, t0),
            Decision::Queue(FrameKind::AuthRenew)
        );
        assert_eq!(
            lim.admit(text("rtc.offer", 30_000), None, t0),
            Decision::Queue(FrameKind::Relay)
        );
        assert_eq!(
            lim.admit(text("subscribe", 20), None, t0),
            Decision::Ignored
        );
    }

    #[test]
    fn typing_is_a_queued_relay_frame() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        assert_eq!(
            lim.admit(text("typing", 50), None, t0),
            Decision::Queue(FrameKind::Relay)
        );
    }

    #[test]
    fn binary_malformed_and_oversize_frames_are_refused_as_violations() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        let binary = Inbound {
            is_text: false,
            frame_type: None,
            len: 10,
        };
        assert_eq!(
            lim.admit(binary, None, t0),
            Decision::Refused {
                verdict: Verdict::Binary,
                close: false
            }
        );
        let malformed = Inbound {
            is_text: true,
            frame_type: None,
            len: 10,
        };
        assert_eq!(
            lim.admit(malformed, None, t0),
            Decision::Refused {
                verdict: Verdict::Malformed,
                close: false
            }
        );
        assert_eq!(
            lim.admit(text("ping", MAX_PING_FRAME_BYTES + 1), None, t0),
            Decision::Refused {
                verdict: Verdict::Oversize,
                close: false
            }
        );
        assert_eq!(
            lim.admit(text("message.ack", MAX_ACK_FRAME_BYTES + 1), None, t0),
            Decision::Refused {
                verdict: Verdict::Oversize,
                close: false
            }
        );
        assert_eq!(
            lim.admit(text("hello", MAX_HELLO_FRAME_BYTES + 1), None, t0),
            Decision::Refused {
                verdict: Verdict::Oversize,
                close: false
            }
        );
        assert_eq!(
            lim.admit(text("auth.renew", MAX_RENEW_FRAME_BYTES + 1), None, t0),
            Decision::Refused {
                verdict: Verdict::Oversize,
                close: false
            }
        );
        // At the ceiling is accepted.
        assert_eq!(
            lim.admit(text("ping", MAX_PING_FRAME_BYTES), None, t0),
            Decision::Inline(FrameKind::Ping)
        );
    }

    #[test]
    fn a_flood_of_garbage_exhausts_the_violation_budget_and_closes_the_connection() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        let garbage = Inbound {
            is_text: true,
            frame_type: None,
            len: 5,
        };
        let mut closed_at = None;
        for n in 1..=200 {
            if let Decision::Refused { close: true, .. } = lim.admit(garbage, None, t0) {
                closed_at = Some(n);
                break;
            }
        }
        // 50 violations up front; the 51st finds the bucket empty.
        assert_eq!(closed_at, Some(51));
    }

    #[test]
    fn violations_refill_so_an_occasional_bug_is_forgiven() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        let garbage = Inbound {
            is_text: true,
            frame_type: None,
            len: 5,
        };
        for _ in 0..50 {
            assert!(matches!(
                lim.admit(garbage, None, t0),
                Decision::Refused { close: false, .. }
            ));
        }
        // 2 per second: after 10 s there are 20 more.
        let later = secs(t0, 10.0);
        for _ in 0..20 {
            assert!(matches!(
                lim.admit(garbage, None, later),
                Decision::Refused { close: false, .. }
            ));
        }
        assert!(matches!(
            lim.admit(garbage, None, later),
            Decision::Refused { close: true, .. }
        ));
    }

    #[test]
    fn pings_beyond_the_burst_are_rate_limited() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        for _ in 0..PING_BURST {
            assert_eq!(
                lim.admit(text("ping", 20), None, t0),
                Decision::Inline(FrameKind::Ping)
            );
        }
        assert_eq!(
            lim.admit(text("ping", 20), None, t0),
            Decision::Refused {
                verdict: Verdict::RateLimited,
                close: false
            }
        );
        // One every 2 s is sustained.
        assert_eq!(
            lim.admit(text("ping", 20), None, secs(t0, 2.0)),
            Decision::Inline(FrameKind::Ping)
        );
    }

    #[test]
    fn the_global_bucket_refuses_before_parsing() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        for _ in 0..ALL_FRAMES_BURST {
            // Unknown frames still draw from the global bucket.
            assert_eq!(
                lim.admit(text("subscribe", 10), None, t0),
                Decision::Ignored
            );
        }
        assert_eq!(
            lim.admit(text("subscribe", 10), None, t0),
            Decision::Refused {
                verdict: Verdict::RateLimited,
                close: false
            }
        );
    }

    #[test]
    fn auth_renew_allows_three_then_one_per_ten_seconds() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        for _ in 0..RENEW_BURST {
            assert_eq!(
                lim.admit(text("auth.renew", 900), None, t0),
                Decision::Queue(FrameKind::AuthRenew)
            );
        }
        assert_eq!(
            lim.admit(text("auth.renew", 900), None, t0),
            Decision::Refused {
                verdict: Verdict::RateLimited,
                close: false
            }
        );
        assert_eq!(
            lim.admit(text("auth.renew", 900), None, secs(t0, 10.0)),
            Decision::Queue(FrameKind::AuthRenew)
        );
    }

    #[test]
    fn a_second_hello_inside_ten_seconds_is_told_when_to_retry_then_a_deliberate_resync_passes() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        assert_eq!(
            lim.admit(text("hello", 40), None, t0),
            Decision::Queue(FrameKind::Hello)
        );
        // The worker accepted it.
        assert_eq!(
            lim.queue_outcome(FrameKind::Hello, Submit::Ok, t0),
            QueueOutcome::Queued
        );
        let again = secs(t0, 3.0);
        match lim.admit(text("hello", 40), None, again) {
            Decision::HelloTooSoon { since, close } => {
                assert_eq!(since, Duration::from_secs(3));
                assert!(!close);
            }
            other => panic!("expected HelloTooSoon, got {other:?}"),
        }
        assert_eq!(
            lim.admit(text("hello", 40), None, secs(t0, 10.0)),
            Decision::Queue(FrameKind::Hello)
        );
    }

    #[test]
    fn a_hello_the_worker_never_accepted_does_not_start_the_interval_clock() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        assert_eq!(
            lim.admit(text("hello", 40), None, t0),
            Decision::Queue(FrameKind::Hello)
        );
        // No queue_outcome(Ok): e.g. the queue was full.
        assert_eq!(
            lim.admit(text("hello", 40), None, secs(t0, 1.0)),
            Decision::Queue(FrameKind::Hello)
        );
    }

    #[test]
    fn cycling_connections_to_repeat_the_hello_spends_the_per_user_budget() {
        let t0 = Instant::now();
        let budget = UserBudget::hello(Duration::from_secs(600), 100);
        let mut allowed = 0;
        for _ in 0..20 {
            // A fresh connection each time (its own FrameLimits), same user.
            let mut lim = FrameLimits::new(t0);
            match lim.admit(text("hello", 40), Some((&budget, "user-1")), t0) {
                Decision::Queue(FrameKind::Hello) => allowed += 1,
                Decision::HelloUserBudget => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(
            allowed, USER_HELLO_BURST as usize,
            "the burst fits a reconnect storm, no more"
        );
        // Another user is unaffected.
        let mut lim = FrameLimits::new(t0);
        assert_eq!(
            lim.admit(text("hello", 40), Some((&budget, "user-2")), t0),
            Decision::Queue(FrameKind::Hello)
        );
        // 0.2/s: five seconds earns one back.
        let mut lim = FrameLimits::new(secs(t0, 5.0));
        assert_eq!(
            lim.admit(text("hello", 40), Some((&budget, "user-1")), secs(t0, 5.0)),
            Decision::Queue(FrameKind::Hello)
        );
    }

    #[test]
    fn the_user_budget_is_memory_bounded_and_evicts_idle_buckets_before_clearing() {
        let t0 = Instant::now();
        let budget = UserBudget::new(1.0, 1, Duration::from_secs(60), 3);
        for user in ["a", "b", "c"] {
            assert!(budget.allow(user, t0));
        }
        assert_eq!(budget.len(), 3);
        // 'd' arrives when nothing is idle yet: everything is dropped to stay bounded, d gets a fresh bucket.
        assert!(budget.allow("d", secs(t0, 1.0)));
        assert_eq!(budget.len(), 1);
        // Idle buckets are evicted selectively when room can be made that way.
        let budget = UserBudget::new(0.001, 1, Duration::from_secs(60), 2);
        assert!(budget.allow("old", t0));
        assert!(budget.allow("fresh", secs(t0, 100.0)));
        assert!(budget.allow("new", secs(t0, 101.0)));
        assert_eq!(budget.len(), 2, "only the idle 'old' bucket was dropped");
        // Losing a bucket only gives that user a fresh budget (fail-open for the budget, bounded memory).
        assert!(
            !budget.allow("fresh", secs(t0, 101.0)),
            "fresh was kept and is spent"
        );
    }

    #[test]
    fn worker_duplicates_and_full_queues_are_told_to_the_client_correctly() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        match lim.queue_outcome(FrameKind::Hello, Submit::Duplicate, t0) {
            QueueOutcome::Refused {
                tell_hello,
                decision,
            } => {
                assert_eq!(tell_hello, Some(HelloRefusal::TooSoon));
                assert_eq!(
                    decision,
                    Decision::Refused {
                        verdict: Verdict::Duplicate,
                        close: false
                    }
                );
            }
            other => panic!("{other:?}"),
        }
        match lim.queue_outcome(FrameKind::AuthRenew, Submit::Duplicate, t0) {
            QueueOutcome::Refused { tell_hello, .. } => assert_eq!(tell_hello, None),
            other => panic!("{other:?}"),
        }
        match lim.queue_outcome(FrameKind::Hello, Submit::Full, t0) {
            QueueOutcome::Refused {
                tell_hello,
                decision,
            } => {
                assert_eq!(tell_hello, Some(HelloRefusal::Unavailable));
                assert_eq!(
                    decision,
                    Decision::Refused {
                        verdict: Verdict::QueueFull,
                        close: false
                    }
                );
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            lim.queue_outcome(FrameKind::Relay, Submit::Closed, t0),
            QueueOutcome::Ignored
        );
    }

    #[test]
    fn a_full_queue_costs_the_client_no_violation() {
        let t0 = Instant::now();
        let mut lim = FrameLimits::new(t0);
        for _ in 0..500 {
            match lim.queue_outcome(FrameKind::Relay, Submit::Full, t0) {
                QueueOutcome::Refused {
                    decision: Decision::Refused { close, .. },
                    ..
                } => assert!(!close),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn the_worker_queue_is_ordered_and_bounded_in_frames() {
        let mut queue: WorkerQueue<u32> = WorkerQueue::new();
        for n in 0..WORKER_QUEUE_FRAMES as u32 {
            assert_eq!(queue.submit(FrameKind::Relay, 10, n), Submit::Ok);
        }
        assert_eq!(queue.submit(FrameKind::Relay, 10, 99), Submit::Full);
        for n in 0..WORKER_QUEUE_FRAMES as u32 {
            assert_eq!(
                queue.next().map(|(_, item)| item),
                Some(n),
                "strict arrival order"
            );
        }
        assert!(queue.next().is_none());
        assert_eq!(queue.queued_bytes(), 0);
    }

    #[test]
    fn the_worker_queue_is_bounded_in_bytes() {
        let mut queue: WorkerQueue<()> = WorkerQueue::new();
        assert_eq!(
            queue.submit(FrameKind::Relay, WORKER_QUEUE_BYTES - 10, ()),
            Submit::Ok
        );
        assert_eq!(queue.submit(FrameKind::Relay, 11, ()), Submit::Full);
        assert_eq!(queue.submit(FrameKind::Relay, 10, ()), Submit::Ok);
        assert_eq!(queue.queued_bytes(), WORKER_QUEUE_BYTES);
        queue.next();
        assert_eq!(queue.queued_bytes(), 10);
    }

    #[test]
    fn only_one_hello_and_one_renew_may_be_pending_including_while_running() {
        let mut queue: WorkerQueue<&str> = WorkerQueue::new();
        assert_eq!(queue.submit(FrameKind::Hello, 40, "h1"), Submit::Ok);
        assert_eq!(queue.submit(FrameKind::Hello, 40, "h2"), Submit::Duplicate);
        assert_eq!(queue.submit(FrameKind::AuthRenew, 900, "r1"), Submit::Ok);
        assert_eq!(
            queue.submit(FrameKind::AuthRenew, 900, "r2"),
            Submit::Duplicate
        );
        // The hello is now RUNNING (popped) but not finished: still a duplicate.
        assert_eq!(queue.next(), Some((FrameKind::Hello, "h1")));
        assert_eq!(queue.submit(FrameKind::Hello, 40, "h3"), Submit::Duplicate);
        queue.finished(FrameKind::Hello);
        assert_eq!(queue.submit(FrameKind::Hello, 40, "h4"), Submit::Ok);
        // Relay frames are never duplicates of each other.
        assert_eq!(queue.submit(FrameKind::Relay, 10, "a"), Submit::Ok);
        assert_eq!(queue.submit(FrameKind::Relay, 10, "b"), Submit::Ok);
    }

    #[test]
    fn a_closed_worker_queue_drops_everything_and_refuses_more() {
        let mut queue: WorkerQueue<u8> = WorkerQueue::new();
        queue.submit(FrameKind::Hello, 40, 1);
        queue.submit(FrameKind::Relay, 40, 2);
        queue.close();
        assert!(queue.is_empty());
        assert_eq!(queue.queued_bytes(), 0);
        assert_eq!(queue.next(), None);
        assert_eq!(queue.submit(FrameKind::Relay, 10, 3), Submit::Closed);
    }

    #[test]
    fn verdict_labels_are_the_go_metric_values() {
        let labels: Vec<&str> = [
            Verdict::Handled,
            Verdict::Queued,
            Verdict::Ignored,
            Verdict::Binary,
            Verdict::Malformed,
            Verdict::Oversize,
            Verdict::RateLimited,
            Verdict::Duplicate,
            Verdict::QueueFull,
            Verdict::UserHelloBudget,
        ]
        .into_iter()
        .map(Verdict::as_str)
        .collect();
        assert_eq!(
            labels,
            [
                "handled",
                "queued",
                "ignored",
                "binary",
                "malformed",
                "oversize",
                "rate_limited",
                "duplicate",
                "queue_full",
                "user_hello_budget"
            ]
        );
    }
}
