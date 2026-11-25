//! Delivery-ack dispatcher, the port of `services/ws-gateway/internal/delivery/delivery.go`: translates client
//! `message.ack` frames into POSTs against messaging-svc's `/internal/messages/delivered`.
//!
//! The gateway is deliberately NOT a Kafka producer (that would force it to carry its own outbox and database);
//! it forwards the ack and lets messaging-svc emit the canonical MessageDelivered event from its outbox.
//!
//! * acks are batched per recipient over a 500 ms window, so a receiver who opens a thread with 50 unread
//!   messages fires one call carrying an array of ids, not 50;
//! * ids that are not UUIDs are dropped at enqueue (messaging-svc 400s a whole batch on one bad id);
//! * at most 1024 pending ids per recipient (a misbehaving client cannot spew fake ids), beyond that silently
//!   dropped: a lost "delivered" status is a soft failure;
//! * a batch is sent as chunks of at most 256 ids (messaging-svc truncates beyond that and still answers 204);
//! * up to 3 attempts with capped, fully-jittered exponential backoff (100 ms to 1 s); only transport errors,
//!   429 and 5xx are retried;
//! * circuit breaker: 5 consecutive fully-failed flushes open it for 10 s (fail-fast, no HTTP); a 4xx other
//!   than 429 says nothing about messaging-svc's health and never counts toward it;
//! * at most 8 recipients are flushed concurrently; the final drain at shutdown flushes everything.
//!
//! The pure pieces ([`AckQueue`], [`Breaker`], [`retry_delay`], [`classify_status`], [`chunk_ids`]) take their
//! clock and randomness as arguments so they are unit-testable.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{Semaphore, watch};
use uuid::Uuid;

use crate::ws_metrics::{self, STAGE_ACK_POST};

/// Bounds the per-recipient batching window.
pub const FLUSH_INTERVAL: Duration = Duration::from_millis(500);
/// Per-attempt timeout.
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
/// Total POST attempts (1 initial + 2 retries).
pub const MAX_ATTEMPTS: u32 = 3;
pub const RETRY_BASE: Duration = Duration::from_millis(100);
pub const RETRY_MAX: Duration = Duration::from_secs(1);
pub const CB_THRESHOLD: u32 = 5;
pub const CB_COOLDOWN: Duration = Duration::from_secs(10);
pub const MAX_PENDING_PER_RECIPIENT: usize = 1024;
pub const MAX_IDS_PER_POST: usize = 256;
pub const MAX_PARALLEL_FLUSHES: usize = 8;

/// A pending batch: the ids acked since the window opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub recipient_id: String,
    pub message_ids: Vec<String>,
}

struct Pending {
    ids: HashSet<String>,
    /// Insertion order, so a chunked send is deterministic and the oldest acks go first.
    order: Vec<String>,
    first: Instant,
}

/// The pending set, keyed by recipient.
#[derive(Default)]
pub struct AckQueue {
    pending: HashMap<String, Pending>,
}

fn is_uuid(value: &str) -> bool {
    Uuid::parse_str(value).is_ok()
}

impl AckQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a `(recipient, messageId)` pair for the next flush. Returns whether it was queued (non-UUIDs, a
    /// full recipient and duplicates are not).
    pub fn ack(&mut self, recipient_id: &str, message_id: &str, now: Instant) -> bool {
        if !is_uuid(recipient_id) || !is_uuid(message_id) {
            return false;
        }
        let batch = self
            .pending
            .entry(recipient_id.to_owned())
            .or_insert_with(|| Pending {
                ids: HashSet::new(),
                order: Vec::new(),
                first: now,
            });
        if batch.ids.len() >= MAX_PENDING_PER_RECIPIENT {
            return false;
        }
        if batch.ids.insert(message_id.to_owned()) {
            batch.order.push(message_id.to_owned());
            return true;
        }
        false
    }

    /// Remove and return the batches whose window has elapsed.
    pub fn take_due(&mut self, now: Instant) -> Vec<Batch> {
        let due: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, batch)| now.saturating_duration_since(batch.first) >= FLUSH_INTERVAL)
            .map(|(recipient, _)| recipient.clone())
            .collect();
        due.into_iter()
            .filter_map(|recipient| self.take(&recipient))
            .collect()
    }

    /// Remove and return everything (the shutdown drain).
    pub fn take_all(&mut self) -> Vec<Batch> {
        let all: Vec<String> = self.pending.keys().cloned().collect();
        all.into_iter()
            .filter_map(|recipient| self.take(&recipient))
            .collect()
    }

    fn take(&mut self, recipient: &str) -> Option<Batch> {
        let batch = self.pending.remove(recipient)?;
        Some(Batch {
            recipient_id: recipient.to_owned(),
            message_ids: batch.order,
        })
    }

    pub fn recipients(&self) -> usize {
        self.pending.len()
    }
}

/// Split a batch into POST-sized chunks (messaging-svc silently truncates a request beyond
/// [`MAX_IDS_PER_POST`] ids, so the rest is sent as further requests rather than dropped).
pub fn chunk_ids(ids: &[String]) -> Vec<&[String]> {
    ids.chunks(MAX_IDS_PER_POST).collect()
}

/// Delay before attempt `attempt + 1` (`attempt` is 1-based, as in `backoff.Policy.Delay`): a uniform draw over
/// `[0, capped)` where `capped = min(max, base * 2^(attempt-1))`, the exponent clamped at 32. FULL jitter, the
/// variant that actually decorrelates a fleet. `draw` is a uniform number in `[0, 1)`.
pub fn retry_delay(attempt: u32, draw: f64) -> Duration {
    // Clamp the exponent BEFORE it is applied: an unclamped shift is undefined at attempt 64 and a float
    // exponent is +Inf at attempt 300 (which a long outage reaches), which would turn the sleep into a busy loop.
    let exponent = attempt.saturating_sub(1).min(32);
    let capped =
        (RETRY_BASE.as_secs_f64() * 2f64.powi(exponent as i32)).min(RETRY_MAX.as_secs_f64());
    // Whole nanoseconds, floored and held strictly below the window: `Duration::from_secs_f64` rounds to nearest, which
    // turned a draw just under 1.0 into exactly `capped` and broke the documented half-open `[0, capped)`.
    let window_ns = (capped * 1e9) as u64;
    let nanos = (window_ns as f64 * draw.clamp(0.0, 1.0)) as u64;
    Duration::from_nanos(nanos.min(window_ns.saturating_sub(1)))
}

/// Whether an attempt that ended in `status` is worth repeating: transport errors are decided by the caller;
/// 429 and 5xx are retryable, other 4xx are not (messaging-svc is up and rejected this request).
pub fn classify_status(status: u16) -> Attempt {
    match status {
        200..=299 => Attempt::Delivered,
        429 | 500..=599 => Attempt::Retryable,
        _ => Attempt::Rejected,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    Delivered,
    Retryable,
    Rejected,
}

/// The circuit breaker guarding messaging-svc.
#[derive(Debug, Default)]
pub struct Breaker {
    failures: u32,
    open_until: Option<Instant>,
}

impl Breaker {
    pub fn is_open(&self, now: Instant) -> bool {
        self.open_until.is_some_and(|until| now < until)
    }

    pub fn record_success(&mut self) {
        self.failures = 0;
        self.open_until = None;
    }

    /// Count a fully-failed flush; open the breaker once the consecutive-failure threshold is crossed. The
    /// counter is then reset to `threshold - 1` so that after the cooldown the next single failure re-opens it
    /// immediately (half-open) rather than needing a fresh run of failures.
    pub fn record_failure(&mut self, now: Instant) {
        self.failures += 1;
        if self.failures >= CB_THRESHOLD {
            self.open_until = Some(now + CB_COOLDOWN);
            self.failures = CB_THRESHOLD - 1;
        }
    }
}

/// How one POST attempt ended.
enum PostResult {
    Delivered,
    Failed { retryable: bool },
}

pub struct AckDispatcher {
    base_url: String,
    token: String,
    client: reqwest::Client,
    queue: Mutex<AckQueue>,
    breaker: Mutex<Breaker>,
    rng: ring::rand::SystemRandom,
}

impl AckDispatcher {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Result<Arc<Self>, String> {
        let client = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Arc::new(Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            token: token.into(),
            client,
            queue: Mutex::new(AckQueue::new()),
            breaker: Mutex::new(Breaker::default()),
            rng: ring::rand::SystemRandom::new(),
        }))
    }

    /// Queue an ack for the next flush. Cheap and non-blocking, so the read loop may call it inline.
    pub fn ack(&self, recipient_id: &str, message_id: &str) {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ack(recipient_id, message_id, Instant::now());
    }

    fn draw(&self) -> f64 {
        let mut bytes = [0u8; 8];
        match ring::rand::SecureRandom::fill(&self.rng, &mut bytes) {
            Ok(()) => (u64::from_le_bytes(bytes) >> 11) as f64 / (1u64 << 53) as f64,
            Err(_) => 0.5,
        }
    }

    /// Drive the periodic flush; returns after the final drain once `shutdown` is signalled.
    pub async fn run(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let mut ticker = tokio::time::interval(FLUSH_INTERVAL / 2);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        // A fresh, un-cancelled drain so the final HTTP calls are not aborted.
                        self.flush_all().await;
                        return;
                    }
                }
                _ = ticker.tick() => self.flush_due().await,
            }
        }
    }

    async fn flush_due(self: &Arc<Self>) {
        let due = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take_due(Instant::now());
        // Bounded concurrency so one recipient's retries do not hold up everyone else's acks; waiting keeps
        // ticks from overlapping.
        let permits = Arc::new(Semaphore::new(MAX_PARALLEL_FLUSHES));
        let mut tasks = Vec::with_capacity(due.len());
        for batch in due {
            let Ok(permit) = Arc::clone(&permits).acquire_owned().await else {
                break;
            };
            let this = Arc::clone(self);
            tasks.push(tokio::spawn(async move {
                this.send(batch).await;
                drop(permit);
            }));
        }
        for task in tasks {
            if let Err(error) = task.await {
                tracing::error!(error = %error, "delivery-flush task panicked");
            }
        }
    }

    async fn flush_all(self: &Arc<Self>) {
        let all = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take_all();
        for batch in all {
            self.send(batch).await;
        }
    }

    async fn send(&self, batch: Batch) {
        for chunk in chunk_ids(&batch.message_ids) {
            self.send_chunk(&batch.recipient_id, chunk).await;
        }
    }

    async fn send_chunk(&self, recipient_id: &str, ids: &[String]) {
        let Ok(body) = serde_json::to_vec(&serde_json::json!({
            "recipientId": recipient_id,
            "messageIds": ids,
        })) else {
            return;
        };
        // Fail fast while the breaker is open: messaging-svc is (recently) down.
        let open = self
            .breaker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_open(Instant::now());
        if open {
            ws_metrics::stage_terminal(STAGE_ACK_POST);
            tracing::warn!(
                recipient = recipient_id,
                count = ids.len(),
                "delivery ack skipped: circuit open"
            );
            return;
        }
        let url = format!("{}/internal/messages/delivered", self.base_url);
        let mut retryable = false;
        for attempt in 1..=MAX_ATTEMPTS {
            match self.post_once(&url, &body).await {
                PostResult::Delivered => {
                    self.breaker
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .record_success();
                    return;
                }
                PostResult::Failed { retryable: again } => {
                    retryable = again;
                    // A non-retryable error will not get better by retrying.
                    if !again || attempt == MAX_ATTEMPTS {
                        break;
                    }
                    tokio::time::sleep(retry_delay(attempt, self.draw())).await;
                }
            }
        }
        // A non-retryable failure means messaging-svc is up and rejected this request: it must not count
        // toward the breaker (a handful of rejected batches would otherwise drop everyone's acks).
        if retryable {
            self.breaker
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .record_failure(Instant::now());
        }
        ws_metrics::stage_terminal(STAGE_ACK_POST);
        tracing::warn!(
            recipient = recipient_id,
            count = ids.len(),
            attempts = MAX_ATTEMPTS,
            retryable,
            "delivery ack POST failed after retries"
        );
    }

    async fn post_once(&self, url: &str, body: &[u8]) -> PostResult {
        let mut request = self
            .client
            .post(url)
            .header("Content-Type", "application/json")
            .body(body.to_vec());
        if !self.token.is_empty() {
            request = request.header("X-Internal-Token", &self.token);
        }
        let started = Instant::now();
        let response = request.send().await;
        ws_metrics::ack_post_duration(started.elapsed().as_secs_f64());
        match response {
            Err(error) => {
                ws_metrics::stage_error(STAGE_ACK_POST, error.is_timeout());
                PostResult::Failed { retryable: true }
            }
            Ok(response) => match classify_status(response.status().as_u16()) {
                Attempt::Delivered => PostResult::Delivered,
                Attempt::Retryable => {
                    ws_metrics::stage_error(STAGE_ACK_POST, false);
                    PostResult::Failed { retryable: true }
                }
                Attempt::Rejected => {
                    ws_metrics::stage_error(STAGE_ACK_POST, false);
                    PostResult::Failed { retryable: false }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R1: &str = "11111111-1111-4111-8111-111111111111";
    const R2: &str = "22222222-2222-4222-8222-222222222222";

    fn id(n: u32) -> String {
        format!("00000000-0000-4000-8000-{n:012}")
    }

    #[test]
    fn non_uuid_ids_are_dropped_at_enqueue_so_one_bad_id_cannot_fail_a_whole_batch() {
        let mut queue = AckQueue::new();
        let now = Instant::now();
        assert!(!queue.ack("not-a-uuid", &id(1), now));
        assert!(!queue.ack(R1, "garbage", now));
        assert!(!queue.ack("", "", now));
        assert!(queue.ack(R1, &id(1), now));
        assert_eq!(queue.recipients(), 1);
    }

    #[test]
    fn acks_are_deduplicated_within_a_window_and_keep_arrival_order() {
        let mut queue = AckQueue::new();
        let t0 = Instant::now();
        assert!(queue.ack(R1, &id(3), t0));
        assert!(queue.ack(R1, &id(1), t0));
        assert!(
            !queue.ack(R1, &id(3), t0),
            "a duplicate is not queued twice"
        );
        assert!(queue.ack(R1, &id(2), t0));
        let all = queue.take_all();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].message_ids, [id(3), id(1), id(2)]);
        assert_eq!(queue.recipients(), 0);
    }

    #[test]
    fn a_batch_is_due_only_after_its_window_and_the_window_starts_at_the_first_ack() {
        let mut queue = AckQueue::new();
        let t0 = Instant::now();
        queue.ack(R1, &id(1), t0);
        queue.ack(R2, &id(2), t0 + Duration::from_millis(300));
        assert!(queue.take_due(t0 + Duration::from_millis(499)).is_empty());
        let due = queue.take_due(t0 + Duration::from_millis(500));
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].recipient_id, R1);
        // R2's window (opened at +300 ms) has not elapsed.
        assert_eq!(queue.recipients(), 1);
        let due = queue.take_due(t0 + Duration::from_millis(800));
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].recipient_id, R2);
    }

    #[test]
    fn a_recipient_cannot_hold_more_than_the_pending_cap() {
        let mut queue = AckQueue::new();
        let now = Instant::now();
        for n in 0..MAX_PENDING_PER_RECIPIENT as u32 {
            assert!(queue.ack(R1, &id(n), now));
        }
        assert!(
            !queue.ack(R1, &id(99_999), now),
            "beyond the cap is silently dropped"
        );
        // Another recipient is unaffected.
        assert!(queue.ack(R2, &id(1), now));
        let batches = queue.take_all();
        let big = batches.iter().find(|b| b.recipient_id == R1).unwrap();
        assert_eq!(big.message_ids.len(), MAX_PENDING_PER_RECIPIENT);
    }

    #[test]
    fn a_large_batch_is_sent_as_posts_of_at_most_256_ids_without_losing_the_tail() {
        let ids: Vec<String> = (0..600).map(id).collect();
        let chunks = chunk_ids(&ids);
        assert_eq!(
            chunks.iter().map(|c| c.len()).collect::<Vec<_>>(),
            [256, 256, 88]
        );
        assert_eq!(chunks.concat(), ids);
        assert!(chunk_ids(&[]).is_empty());
    }

    #[test]
    fn retry_delay_is_full_jitter_over_a_capped_exponential_window() {
        // attempt 1: window 100 ms, attempt 2: 200 ms, attempt 3: 400 ms, ... capped at 1 s.
        assert_eq!(retry_delay(1, 0.0), Duration::ZERO);
        assert!(retry_delay(1, 0.999) < Duration::from_millis(100));
        assert!(retry_delay(2, 0.999) < Duration::from_millis(200));
        assert!(retry_delay(2, 0.999) > Duration::from_millis(100));
        assert!(retry_delay(3, 0.999) < Duration::from_millis(400));
        for attempt in [5, 10, 50, 300, u32::MAX] {
            assert!(
                retry_delay(attempt, 0.999999) <= Duration::from_secs(1),
                "attempt {attempt}"
            );
            assert!(
                retry_delay(attempt, 0.999999) > Duration::from_millis(900),
                "attempt {attempt}"
            );
        }
        // attempt 0 behaves as attempt 1; an out-of-range draw is clamped.
        assert_eq!(retry_delay(0, 0.5), retry_delay(1, 0.5));
        assert!(retry_delay(1, 7.0) < Duration::from_millis(100));
        assert_eq!(retry_delay(1, -1.0), Duration::ZERO);
    }

    /// Failure 6 (2026-11-25): the window is half-open `[0, capped)` for EVERY attempt and every draw, including the
    /// draws that used to round up to exactly `capped`, NaN and out-of-range input, and attempt counts that overflow.
    #[test]
    fn retry_delay_never_reaches_its_window_and_never_overflows() {
        let draws = [
            0.0,
            f64::MIN_POSITIVE,
            0.5,
            0.999_999,
            1.0 - f64::EPSILON,
            1.0,
            7.0,
            f64::INFINITY,
            f64::NAN,
            -0.0,
            -3.0,
        ];
        let mut previous_window = Duration::ZERO;
        for attempt in (0..=70).chain([300, 4096, u32::MAX - 1, u32::MAX]) {
            // The window is what a draw just below 1.0 can reach; it must be monotone and capped.
            let window = (RETRY_BASE.as_secs_f64()
                * 2f64.powi(attempt.saturating_sub(1).min(32) as i32))
            .min(RETRY_MAX.as_secs_f64());
            let window = Duration::from_secs_f64(window);
            assert!(
                window >= previous_window && window <= RETRY_MAX,
                "attempt {attempt}"
            );
            previous_window = window;
            for draw in draws {
                let delay = retry_delay(attempt, draw);
                assert!(
                    delay < window,
                    "attempt {attempt} draw {draw}: {delay:?} must be < {window:?}"
                );
            }
            assert_eq!(
                retry_delay(attempt, 0.0),
                Duration::ZERO,
                "attempt {attempt}"
            );
        }
        assert_eq!(previous_window, RETRY_MAX, "the cap is reached");
        // attempt 0 is treated as attempt 1 (1-based like backoff.Policy.Delay).
        assert_eq!(retry_delay(0, 0.25), retry_delay(1, 0.25));
    }

    #[test]
    fn only_429_5xx_and_transport_errors_are_retried() {
        assert_eq!(classify_status(200), Attempt::Delivered);
        assert_eq!(classify_status(204), Attempt::Delivered);
        assert_eq!(classify_status(429), Attempt::Retryable);
        assert_eq!(classify_status(500), Attempt::Retryable);
        assert_eq!(classify_status(503), Attempt::Retryable);
        assert_eq!(classify_status(400), Attempt::Rejected);
        assert_eq!(classify_status(401), Attempt::Rejected);
        assert_eq!(classify_status(404), Attempt::Rejected);
        assert_eq!(classify_status(302), Attempt::Rejected);
    }

    #[test]
    fn five_failed_flushes_open_the_breaker_for_ten_seconds_then_one_failure_reopens_it() {
        let mut breaker = Breaker::default();
        let t0 = Instant::now();
        for _ in 0..CB_THRESHOLD - 1 {
            breaker.record_failure(t0);
            assert!(!breaker.is_open(t0));
        }
        breaker.record_failure(t0);
        assert!(breaker.is_open(t0));
        assert!(breaker.is_open(t0 + Duration::from_secs(9)));
        let after = t0 + CB_COOLDOWN;
        assert!(!breaker.is_open(after), "half-open after the cooldown");
        // Half-open: a single further failure re-opens immediately.
        breaker.record_failure(after);
        assert!(breaker.is_open(after));
    }

    #[test]
    fn a_success_closes_the_breaker_and_resets_the_count() {
        let mut breaker = Breaker::default();
        let t0 = Instant::now();
        for _ in 0..CB_THRESHOLD {
            breaker.record_failure(t0);
        }
        assert!(breaker.is_open(t0));
        breaker.record_success();
        assert!(!breaker.is_open(t0));
        for _ in 0..CB_THRESHOLD - 1 {
            breaker.record_failure(t0);
        }
        assert!(!breaker.is_open(t0), "the count restarted from zero");
    }
}
