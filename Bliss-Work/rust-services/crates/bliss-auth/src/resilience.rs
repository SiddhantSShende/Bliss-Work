//! Retry with backoff and a consecutive-failure circuit breaker, as in
//! `services/shared/resilience` (the pieces the JWKS fetch uses).
//!
//! * Retry only on TRANSIENT failures (connect/read/timeout errors, HTTP 5xx). A 4xx or any other
//!   error is surfaced at once: retrying it only adds latency. Delay before retry `n` is a uniform
//!   random value in `[0, min(max_delay, base_delay * 2^(n-1)))` ("full jitter").
//! * The breaker OPENS after `fail_max` consecutive transient failures and fails fast
//!   ([`CircuitOpen`]) for `reset_timeout` seconds, then goes HALF-OPEN and lets exactly one probe
//!   through: success closes it, failure re-opens it. A non-transient error counts as a SUCCESS for
//!   the breaker (the dependency answered).

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct CircuitOpen(pub String);

/// Why one attempt failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct AttemptError {
    pub message: String,
    /// Connect/read/timeout errors and HTTP 5xx.
    pub transient: bool,
}

/// What a retried call finally returns.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RetryError {
    #[error("{0}")]
    CircuitOpen(CircuitOpen),
    #[error("{0}")]
    Failed(AttemptError),
}

pub type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakerState {
    Closed,
    Open,
    HalfOpen,
}

struct Inner {
    failures: u32,
    opened_at: f64,
    state: BreakerState,
    probe_in_flight: bool,
}

pub struct CircuitBreaker {
    fail_max: u32,
    reset_timeout: f64,
    name: String,
    clock: Clock,
    inner: Mutex<Inner>,
}

impl CircuitBreaker {
    pub fn new(
        name: impl Into<String>,
        fail_max: u32,
        reset_timeout: Duration,
        clock: Clock,
    ) -> Self {
        Self {
            fail_max,
            reset_timeout: reset_timeout.as_secs_f64(),
            name: name.into(),
            clock,
            inner: Mutex::new(Inner {
                failures: 0,
                opened_at: 0.0,
                state: BreakerState::Closed,
                probe_in_flight: false,
            }),
        }
    }

    pub fn state(&self) -> BreakerState {
        self.inner.lock().map_or(BreakerState::Closed, |g| g.state)
    }

    /// Fail fast if OPEN; once the cooldown has elapsed, allow ONE probe through (HALF-OPEN).
    pub fn before(&self) -> Result<(), CircuitOpen> {
        let now = (self.clock)();
        let Ok(mut g) = self.inner.lock() else {
            return Ok(());
        };
        match g.state {
            BreakerState::Open => {
                if now - g.opened_at >= self.reset_timeout {
                    g.state = BreakerState::HalfOpen;
                    g.probe_in_flight = true;
                    Ok(())
                } else {
                    Err(CircuitOpen(format!("{} circuit open", self.name)))
                }
            }
            BreakerState::HalfOpen => {
                if g.probe_in_flight {
                    Err(CircuitOpen(format!(
                        "{} half-open probe in flight",
                        self.name
                    )))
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
        let now = (self.clock)();
        if let Ok(mut g) = self.inner.lock() {
            g.failures += 1;
            if g.state == BreakerState::HalfOpen || g.failures >= self.fail_max {
                g.state = BreakerState::Open;
                g.opened_at = now;
            }
            g.probe_in_flight = false;
        }
    }

    /// Release a cancelled half-open probe without recording a result (the probe re-opens).
    pub fn on_cancelled(&self) {
        let now = (self.clock)();
        if let Ok(mut g) = self.inner.lock() {
            if g.state == BreakerState::HalfOpen {
                g.state = BreakerState::Open;
                g.opened_at = now;
            }
            g.probe_in_flight = false;
        }
    }
}

/// Calls `on_cancelled` if the attempt's future is dropped before it finished.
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

#[derive(Clone)]
pub struct RetryPolicy {
    pub attempts: u32,
    pub base_delay: f64,
    pub max_delay: f64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: 3,
            base_delay: 0.2,
            max_delay: 2.0,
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

/// Run `f` with retry on transient errors, gated by `breaker`. `jitter` maps the backoff ceiling
/// to the actual delay (tests inject a deterministic one); `on_retry(attempt, error, delay)` is
/// called before each sleep.
pub async fn retry_async<T, Fut>(
    mut f: impl FnMut() -> Fut,
    policy: &RetryPolicy,
    breaker: &CircuitBreaker,
    jitter: &(dyn Fn(f64) -> f64 + Send + Sync),
    on_retry: &(dyn Fn(u32, &AttemptError, f64) + Send + Sync),
) -> Result<T, RetryError>
where
    Fut: Future<Output = Result<T, AttemptError>>,
{
    let mut attempt = 1;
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
                if !e.transient || attempt >= policy.attempts {
                    return Err(RetryError::Failed(e));
                }
                let ceiling = policy
                    .max_delay
                    .min(policy.base_delay * f64::from(2u32.pow(attempt - 1)));
                let delay = jitter(ceiling);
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

    fn fake_clock() -> (Clock, Arc<Mutex<f64>>) {
        let t = Arc::new(Mutex::new(0.0));
        let c = Arc::clone(&t);
        (Arc::new(move || *c.lock().unwrap()), t)
    }

    fn transient() -> AttemptError {
        AttemptError {
            message: "boom".into(),
            transient: true,
        }
    }

    #[test]
    fn breaker_opens_after_fail_max_probes_once_after_reset_and_reopens_on_probe_failure() {
        let (clock, t) = fake_clock();
        let b = CircuitBreaker::new("jwks", 5, Duration::from_secs(30), clock);
        for _ in 0..4 {
            b.before().unwrap();
            b.on_failure();
        }
        assert_eq!(b.state(), BreakerState::Closed);
        b.before().unwrap();
        b.on_failure();
        assert_eq!(b.state(), BreakerState::Open);
        assert_eq!(b.before().unwrap_err().0, "jwks circuit open");
        *t.lock().unwrap() = 29.9;
        assert!(b.before().is_err());
        *t.lock().unwrap() = 30.0;
        b.before().unwrap(); // the probe
        assert_eq!(b.state(), BreakerState::HalfOpen);
        assert_eq!(b.before().unwrap_err().0, "jwks half-open probe in flight");
        b.on_failure(); // probe fails: re-opens immediately
        assert_eq!(b.state(), BreakerState::Open);
        *t.lock().unwrap() = 60.0;
        b.before().unwrap();
        b.on_success();
        assert_eq!(b.state(), BreakerState::Closed);
    }

    #[test]
    fn a_cancelled_probe_reopens_the_breaker() {
        let (clock, t) = fake_clock();
        let b = CircuitBreaker::new("x", 1, Duration::from_secs(10), clock);
        b.before().unwrap();
        b.on_failure();
        *t.lock().unwrap() = 10.0;
        b.before().unwrap();
        b.on_cancelled();
        assert_eq!(b.state(), BreakerState::Open);
        assert!(
            b.before().is_err(),
            "the cooldown restarts from the cancellation"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn retries_transient_errors_with_full_jitter_and_stops_at_the_attempt_limit() {
        let (clock, _t) = fake_clock();
        let b = CircuitBreaker::new("x", 100, Duration::from_secs(30), clock);
        let calls = Arc::new(AtomicU32::new(0));
        let delays = Arc::new(Mutex::new(Vec::new()));
        let (c, d) = (Arc::clone(&calls), Arc::clone(&delays));
        let r: Result<(), _> = retry_async(
            || {
                c.fetch_add(1, Ordering::SeqCst);
                async { Err(transient()) }
            },
            &RetryPolicy::default(),
            &b,
            &|ceiling| ceiling, // maximum jitter, deterministic
            &move |_, _, delay| d.lock().unwrap().push(delay),
        )
        .await;
        assert_eq!(r.unwrap_err(), RetryError::Failed(transient()));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(
            *delays.lock().unwrap(),
            [0.2, 0.4],
            "min(2.0, 0.2 * 2^(n-1)) before retries 1 and 2"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_non_transient_error_is_not_retried_and_counts_as_breaker_success() {
        let (clock, _t) = fake_clock();
        let b = CircuitBreaker::new("x", 2, Duration::from_secs(30), clock);
        for _ in 0..5 {
            let r: Result<(), _> = retry_async(
                || async {
                    Err(AttemptError {
                        message: "404".into(),
                        transient: false,
                    })
                },
                &RetryPolicy::default(),
                &b,
                &|c| c,
                &|_, _, _| {},
            )
            .await;
            assert!(matches!(r, Err(RetryError::Failed(_))));
        }
        assert_eq!(
            b.state(),
            BreakerState::Closed,
            "4xx never opens the breaker"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_breaker_short_circuits_without_calling() {
        let (clock, _t) = fake_clock();
        let b = CircuitBreaker::new("jwks", 1, Duration::from_secs(30), clock);
        b.before().unwrap();
        b.on_failure();
        let called = Arc::new(AtomicU32::new(0));
        let c = Arc::clone(&called);
        let r: Result<(), _> = retry_async(
            || {
                c.fetch_add(1, Ordering::SeqCst);
                async { Ok(()) }
            },
            &RetryPolicy::default(),
            &b,
            &|c| c,
            &|_, _, _| {},
        )
        .await;
        assert_eq!(
            r.unwrap_err(),
            RetryError::CircuitOpen(CircuitOpen("jwks circuit open".into()))
        );
        assert_eq!(called.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn jitter_is_a_fraction() {
        for _ in 0..1000 {
            let f = random_fraction();
            assert!((0.0..1.0).contains(&f));
        }
    }
}
