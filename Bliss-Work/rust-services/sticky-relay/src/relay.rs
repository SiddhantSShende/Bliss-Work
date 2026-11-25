//! The sweep loop's state and failure handling (port of `runSweep` in
//! `cmd/sticky-relay/main.go`).
//!
//! Every failure is logged and swallowed: a sweep that cannot reach sticky-svc or Kafka must not
//! take the process down, because the next tick is a minute away and the condition is usually
//! transient. The one thing carried between ticks is `pending`: nudges whose pins sticky-svc has
//! ALREADY claimed (each spent a delivery attempt) but whose publish failed. They go out first on
//! the next tick, and nothing new is claimed until they do. In memory only: a restart loses them,
//! which costs exactly what a crash after the claim always did.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use bliss_observability::log::Logger;
use bliss_observability::time::UtcTime;
use serde_json::json;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::emit::Emitter;
use crate::metrics::Metrics;
use crate::pins::Client;
use crate::sweep::{Pin, Refresh, plan};

/// A sweep is bounded independently of the ticker, so a hung dependency cannot stall the loop
/// past its next tick.
pub const SWEEP_TIMEOUT: Duration = Duration::from_secs(30);

/// What a sweep needs from sticky-svc and from Kafka, as traits so the failure handling can be
/// tested without either.
pub trait PinSource: Send + Sync {
    fn undelivered(
        &self,
        older_than: Duration,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Pin>, String>> + Send;
}

pub trait RefreshSink: Send + Sync {
    fn publish(
        &self,
        refreshes: &[Refresh],
        now: UtcTime,
    ) -> impl Future<Output = Result<(), String>> + Send;
    fn dry_run(&self) -> bool;
}

impl PinSource for Client {
    fn undelivered(
        &self,
        older_than: Duration,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<Pin>, String>> + Send {
        Client::undelivered(self, older_than, limit)
    }
}

impl RefreshSink for Emitter {
    fn publish(
        &self,
        refreshes: &[Refresh],
        now: UtcTime,
    ) -> impl Future<Output = Result<(), String>> + Send {
        Emitter::publish(self, refreshes, now)
    }

    fn dry_run(&self) -> bool {
        Emitter::dry_run(self)
    }
}

/// The process-wide stop signal (SIGINT / SIGTERM).
#[derive(Clone)]
pub struct Shutdown(watch::Receiver<bool>);

pub fn shutdown_channel() -> (watch::Sender<bool>, Shutdown) {
    let (tx, rx) = watch::channel(false);
    (tx, Shutdown(rx))
}

impl Shutdown {
    /// Resolves once shutdown was requested (immediately if it already was).
    pub async fn cancelled(&mut self) {
        let _ = self.0.wait_for(|stop| *stop).await;
    }
}

/// Run `fut` until it finishes, the sweep deadline passes, or shutdown is requested, reporting
/// the last two the way Go's context errors read.
async fn bounded<T>(
    deadline: Instant,
    shutdown: &mut Shutdown,
    fut: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    // `biased`: like a Go context, a cancellation or an expired deadline that is already true wins
    // over work that happens to be ready at the same instant. Deterministic, not a coin flip.
    tokio::select! {
        biased;
        () = shutdown.cancelled() => Err("context canceled".to_owned()),
        () = tokio::time::sleep_until(deadline) => Err("context deadline exceeded".to_owned()),
        r = fut => r,
    }
}

pub struct Relay<S, K> {
    pub stale_after: Duration,
    pub batch_limit: i64,
    src: S,
    sink: K,
    log: Logger,
    metrics: Arc<Metrics>,
    clock: Box<dyn Fn() -> UtcTime + Send + Sync>,
    pending: Vec<Refresh>,
}

impl<S: PinSource, K: RefreshSink> Relay<S, K> {
    pub fn new(
        stale_after: Duration,
        batch_limit: i64,
        src: S,
        sink: K,
        log: Logger,
        metrics: Arc<Metrics>,
    ) -> Self {
        Self {
            stale_after,
            batch_limit,
            src,
            sink,
            log,
            metrics,
            clock: Box::new(UtcTime::now),
            pending: Vec::new(),
        }
    }

    /// Replace the clock (tests).
    pub fn with_clock(mut self, clock: impl Fn() -> UtcTime + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Nudges claimed earlier whose publish failed and are waiting to be re-published.
    pub fn pending(&self) -> &[Refresh] {
        &self.pending
    }

    /// One pass.
    pub async fn run_sweep(&mut self, shutdown: &mut Shutdown) {
        let deadline = Instant::now() + SWEEP_TIMEOUT;
        self.metrics.record_sweep();

        // Nudges already claimed on an earlier tick go out before anything new is claimed: while
        // Kafka is unreachable, claiming more would only spend more attempts on pins nobody can
        // be told about.
        if !self.pending.is_empty() {
            let now = (self.clock)();
            let n = self.pending.len();
            match bounded(deadline, shutdown, self.sink.publish(&self.pending, now)).await {
                Err(e) => {
                    self.log.warn(
                        "sweep_publish_retry_failed",
                        &[("error", json!(e)), ("refreshes", json!(n))],
                    );
                    self.metrics.record_publish_failure();
                    return;
                }
                Ok(()) => {
                    self.log.info(
                        "sweep_published_pending",
                        &[
                            ("refreshes", json!(n)),
                            ("dry_run", json!(self.sink.dry_run())),
                        ],
                    );
                    self.metrics.record_nudges_published(n);
                    self.pending.clear();
                }
            }
        }

        let undelivered = match bounded(
            deadline,
            shutdown,
            self.src.undelivered(self.stale_after, self.batch_limit),
        )
        .await
        {
            Ok(p) => p,
            Err(e) => {
                self.log.warn("sweep_fetch_failed", &[("error", json!(e))]);
                self.metrics.record_fetch_failure();
                return;
            }
        };
        if undelivered.is_empty() {
            self.metrics.record_success();
            return;
        }
        self.metrics.record_pins_claimed(undelivered.len());

        let now = (self.clock)();
        let refreshes = plan(&undelivered);
        if refreshes.is_empty() {
            // Every pin claimed this pass was inside its backoff or past the cap. Worth saying:
            // it is the difference between "nothing to do" and "we are giving up on these".
            self.log.info(
                "sweep_no_nudges_due",
                &[("claimed", json!(undelivered.len()))],
            );
            self.metrics.record_success();
            return;
        }

        if let Err(e) = bounded(deadline, shutdown, self.sink.publish(&refreshes, now)).await {
            // The pins are claimed already; keep the nudges for the next tick.
            self.log.warn(
                "sweep_publish_failed",
                &[("error", json!(e)), ("refreshes", json!(refreshes.len()))],
            );
            self.metrics.record_publish_failure();
            self.pending = refreshes;
            return;
        }
        self.log.info(
            "sweep_published",
            &[
                ("refreshes", json!(refreshes.len())),
                ("pins_claimed", json!(undelivered.len())),
                ("dry_run", json!(self.sink.dry_run())),
            ],
        );
        self.metrics.record_nudges_published(refreshes.len());
        self.metrics.record_success();
    }
}
