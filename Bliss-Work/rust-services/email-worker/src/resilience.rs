//! Retry + circuit breaker for cross-service HTTP calls: the Rust port of `services/shared/resilience`
//! INCLUDING the `idempotent=False` mode that `provider_mail.send` relies on (the shared `bliss-auth`
//! resilience module has no such mode, so this is a local copy).
//!
//! * Retry only on TRANSIENT failures; delay before retry `n` is uniform in `[0, min(max, base * 2^(n-1)))`.
//! * `idempotent = false` narrows retrying to failures proven to happen BEFORE any byte was sent (connect
//!   errors), because a read timeout or 5xx may already have caused the real-world side effect (an email sent).
//! * The breaker OPENS after `fail_max` consecutive transient failures, fails fast for `reset_timeout`, then
//!   lets ONE probe through (half-open). A non-transient error counts as a breaker success (the far side
//!   answered).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttemptError {
    pub message: String,
    /// Connect/read/timeout errors and HTTP 5xx.
    pub transient: bool,
    /// Failed provably before any request byte was sent (connect error / connect timeout).
    pub pre_send: bool,
    /// HTTP status when the failure came from a response.
    pub status: Option<u16>,
}

impl AttemptError {
    pub fn transport(message: impl Into<String>, pre_send: bool) -> Self {
        Self {
            message: message.into(),
            transient: true,
            pre_send,
            status: None,
        }
    }

    pub fn status(code: u16) -> Self {
        Self {
            message: format!("HTTP status {code}"),
            transient: code >= 500,
            pre_send: false,
            status: Some(code),
        }
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            transient: false,
            pre_send: false,
            status: None,
        }
    }
}

impl std::fmt::Display for AttemptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetryError {
    CircuitOpen(String),
    Failed(AttemptError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakerState {
    Closed,
    Open,
    HalfOpen,
}

struct Inner {
    failures: u32,
    opened_at: Option<Instant>,
    state: BreakerState,
    probe_in_flight: bool,
}

pub struct CircuitBreaker {
    fail_max: u32,
    reset_timeout: Duration,
    name: String,
    inner: Mutex<Inner>,
}

impl CircuitBreaker {
    pub fn new(name: impl Into<String>, fail_max: u32, reset_timeout: Duration) -> Self {
        Self {
            fail_max,
            reset_timeout,
            name: name.into(),
            inner: Mutex::new(Inner {
                failures: 0,
                opened_at: None,
                state: BreakerState::Closed,
                probe_in_flight: false,
            }),
        }
    }

    pub fn state(&self) -> BreakerState {
        self.inner.lock().map_or(BreakerState::Closed, |g| g.state)
    }

    /// Fail fast if OPEN; after the cooldown allow ONE probe (HALF-OPEN).
    pub fn before(&self) -> Result<(), String> {
        let Ok(mut g) = self.inner.lock() else {
            return Ok(());
        };
        match g.state {
            BreakerState::Open => {
                let elapsed = g.opened_at.map_or(Duration::MAX, |t| t.elapsed());
                if elapsed >= self.reset_timeout {
                    g.state = BreakerState::HalfOpen;
                    g.probe_in_flight = true;
                    Ok(())
                } else {
                    Err(format!("{} circuit open", self.name))
                }
            }
            BreakerState::HalfOpen => {
                if g.probe_in_flight {
                    Err(format!("{} half-open probe in flight", self.name))
                } else {
                    g.probe_in_flight = true;
                    Ok(())
                }
            }
            BreakerState::Closed => Ok(()),
        }
    }

    pub fn on_success(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.failures = 0;
            g.state = BreakerState::Closed;
            g.probe_in_flight = false;
        }
    }

    pub fn on_failure(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.failures += 1;
            if g.state == BreakerState::HalfOpen || g.failures >= self.fail_max {
                g.state = BreakerState::Open;
                g.opened_at = Some(Instant::now());
            }
            g.probe_in_flight = false;
        }
    }

    pub fn on_cancelled(&self) {
        if let Ok(mut g) = self.inner.lock() {
            if g.state == BreakerState::HalfOpen {
                g.state = BreakerState::Open;
                g.opened_at = Some(Instant::now());
            }
            g.probe_in_flight = false;
        }
    }
}

struct AttemptGuard<'a> {
    breaker: &'a CircuitBreaker,
    done: bool,
}

impl Drop for AttemptGuard<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.breaker.on_cancelled();
        }
    }
}

/// A uniform random fraction in `[0, 1)`.
pub fn random_fraction() -> f64 {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        return 0.5;
    }
    (u64::from_le_bytes(b) >> 11) as f64 / (1u64 << 53) as f64
}

#[derive(Clone, Copy, Debug)]
pub struct RetryOptions {
    pub attempts: u32,
    pub base_delay: f64,
    pub max_delay: f64,
    pub idempotent: bool,
}

impl Default for RetryOptions {
    fn default() -> Self {
        Self {
            attempts: 3,
            base_delay: 0.2,
            max_delay: 2.0,
            idempotent: true,
        }
    }
}

/// Run `f` with retry on transient errors, gated by `breaker`. `on_retry(attempt, error, delay)` runs before
/// each sleep.
pub async fn retry_async<T, F, Fut>(
    mut f: F,
    opts: RetryOptions,
    breaker: &CircuitBreaker,
    on_retry: impl Fn(u32, &AttemptError, f64),
) -> Result<T, RetryError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, AttemptError>>,
{
    let mut attempt = 1u32;
    loop {
        breaker.before().map_err(RetryError::CircuitOpen)?;
        let mut guard = AttemptGuard {
            breaker,
            done: false,
        };
        let result = f().await;
        guard.done = true;
        match result {
            Ok(v) => {
                breaker.on_success();
                return Ok(v);
            }
            Err(e) => {
                if e.transient {
                    breaker.on_failure();
                } else {
                    breaker.on_success();
                }
                let retryable = if opts.idempotent {
                    e.transient
                } else {
                    e.transient && e.pre_send
                };
                if !retryable || attempt >= opts.attempts {
                    return Err(RetryError::Failed(e));
                }
                let ceiling = opts
                    .max_delay
                    .min(opts.base_delay * f64::from(2u32.pow(attempt - 1)));
                let delay = random_fraction() * ceiling;
                on_retry(attempt, &e, delay);
                tokio::time::sleep(Duration::from_secs_f64(delay.max(0.0))).await;
                attempt += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn transient() -> AttemptError {
        AttemptError::status(503)
    }

    #[test]
    fn breaker_opens_after_fail_max_and_fails_fast() {
        let b = CircuitBreaker::new("x", 2, Duration::from_secs(30));
        for _ in 0..2 {
            assert!(b.before().is_ok());
            b.on_failure();
        }
        assert_eq!(b.state(), BreakerState::Open);
        assert_eq!(b.before().unwrap_err(), "x circuit open");
    }

    #[tokio::test(start_paused = true)]
    async fn idempotent_retries_transient_up_to_attempts() {
        let b = CircuitBreaker::new("x", 100, Duration::from_secs(30));
        let calls = AtomicU32::new(0);
        let r: Result<(), _> = retry_async(
            || {
                calls.fetch_add(1, Ordering::SeqCst);
                async { Err(transient()) }
            },
            RetryOptions::default(),
            &b,
            |_, _, _| {},
        )
        .await;
        assert!(matches!(r, Err(RetryError::Failed(_))));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn non_idempotent_retries_only_pre_send_failures() {
        let b = CircuitBreaker::new("x", 100, Duration::from_secs(30));
        let calls = AtomicU32::new(0);
        let opts = RetryOptions {
            idempotent: false,
            ..RetryOptions::default()
        };
        let _: Result<(), _> = retry_async(
            || {
                calls.fetch_add(1, Ordering::SeqCst);
                async { Err(transient()) }
            },
            opts,
            &b,
            |_, _, _| {},
        )
        .await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "a 5xx may already have sent the mail"
        );
        calls.store(0, Ordering::SeqCst);
        let _: Result<(), _> = retry_async(
            || {
                calls.fetch_add(1, Ordering::SeqCst);
                async { Err(AttemptError::transport("connect refused", true)) }
            },
            opts,
            &b,
            |_, _, _| {},
        )
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_409_is_not_retried_and_counts_as_breaker_success() {
        let b = CircuitBreaker::new("x", 1, Duration::from_secs(30));
        let r: Result<(), _> = retry_async(
            || async { Err(AttemptError::status(409)) },
            RetryOptions::default(),
            &b,
            |_, _, _| {},
        )
        .await;
        assert!(matches!(r, Err(RetryError::Failed(e)) if e.status == Some(409)));
        assert_eq!(b.state(), BreakerState::Closed);
    }
}
