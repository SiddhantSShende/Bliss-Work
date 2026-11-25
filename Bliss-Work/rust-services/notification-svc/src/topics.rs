//! Subscribe only to topics the broker has, and notice when a dropped one appears. A port of
//! `internal/consumer/topics.go` (and `topics_test.go` / `topics_kafka_test.go`).
//!
//! # Why this exists
//!
//! A consumer-group client that subscribes to a topic which does not exist on the broker can be handed EMPTY
//! ASSIGNMENTS for every topic in the group, not just the missing one, and log nothing at ERROR. Production
//! auto-create is off and `billing.events.v1` was never put in `infra/kafka/create-topics.sh`, so the legacy
//! service answered HTTP perfectly while consuming nothing for a month. The topic is now created by
//! `create-topics.sh`; this is the second line of defence: one absent topic costs only that topic's events,
//! loudly, and never silences every other notification.
//!
//! # Deviation from the legacy
//!
//! The legacy `watchMissingTopics` called `c.stop()` (graceful process exit, restarted by the supervisor)
//! because a running kafka-go group reader never re-reads its subscription. The Rust consumer loop already
//! owns its client and re-creates it on every reconnect, so the watcher here makes that loop drop the client and
//! re-run [`resolve_subscription`] instead of exiting the process. The log event text is kept verbatim.
//!
//! STATUS: compiled and unit-tested against fake listers; never run against a real broker.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bliss_kafka::security::SecurityConfig;
use bliss_kafka::topics::list_topics;
use tokio::sync::watch;

/// `topicProbeAttempts` x `topicProbeDelay` bounds how long a (re)connect waits for the broker to answer a
/// metadata request before subscribing blind.
pub const TOPIC_PROBE_ATTEMPTS: u32 = 5;
pub const TOPIC_PROBE_DELAY: Duration = Duration::from_secs(2);
/// `missingTopicRecheck`: how often a dropped topic is looked for again.
pub const MISSING_TOPIC_RECHECK: Duration = Duration::from_secs(30);
/// The per-probe deadline (legacy `context.WithTimeout(..., 5*time.Second)`).
pub const TOPIC_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// The four intervals above, injectable so tests do not wait 30 s.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub attempts: u32,
    pub delay: Duration,
    pub recheck: Duration,
    pub probe_timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            attempts: TOPIC_PROBE_ATTEMPTS,
            delay: TOPIC_PROBE_DELAY,
            recheck: MISSING_TOPIC_RECHECK,
            probe_timeout: TOPIC_PROBE_TIMEOUT,
        }
    }
}

/// Asks the cluster which topics it knows, within the given deadline (legacy `brokerTopics`).
pub type TopicLister = Arc<
    dyn Fn(Duration) -> Pin<Box<dyn Future<Output = Result<HashSet<String>, String>> + Send>>
        + Send
        + Sync,
>;

/// A lister backed by librdkafka metadata over the service's TLS/SASL configuration.
pub fn broker_lister(brokers: Vec<String>, security: SecurityConfig) -> TopicLister {
    Arc::new(move |timeout| {
        let brokers = brokers.clone();
        let security = security.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                list_topics(&brokers, &security, timeout).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| format!("topic probe task failed: {e}"))?
        })
    })
}

/// `splitSubscribable`: partitions `wanted` into the topics the broker has and the ones it lacks, preserving
/// order. When NOTHING wanted exists it returns `wanted` unchanged: an empty subscription is not a useful
/// degraded mode.
pub fn split_subscribable(
    wanted: &[&str],
    existing: &HashSet<String>,
) -> (Vec<String>, Vec<String>) {
    let mut using = Vec::new();
    let mut missing = Vec::new();
    for topic in wanted {
        if existing.contains(*topic) {
            using.push((*topic).to_owned());
        } else {
            missing.push((*topic).to_owned());
        }
    }
    if using.is_empty() {
        return (wanted.iter().map(|t| (*t).to_owned()).collect(), Vec::new());
    }
    (using, missing)
}

async fn probe(lister: &TopicLister, timing: &Timing) -> Result<HashSet<String>, String> {
    match tokio::time::timeout(timing.probe_timeout, lister(timing.probe_timeout)).await {
        Ok(result) => result,
        Err(_) => Err("context deadline exceeded".to_owned()),
    }
}

/// `resolveSubscription`: which of `wanted` this process can safely join the group with, and which it had to
/// leave out. If the broker cannot be asked at all it subscribes to everything, exactly as before the guard
/// existed. Returns early with everything when `shutdown` fires while waiting between attempts.
pub async fn resolve_subscription(
    lister: &TopicLister,
    wanted: &[&str],
    timing: &Timing,
    shutdown: &mut watch::Receiver<bool>,
) -> (Vec<String>, Vec<String>) {
    let all = || wanted.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>();
    for attempt in 1..=timing.attempts {
        match probe(lister, timing).await {
            Ok(existing) => {
                let (using, missing) = split_subscribable(wanted, &existing);
                if !missing.is_empty() {
                    tracing::error!(
                        missing = ?missing,
                        subscribed = ?using,
                        "kafka topics missing — subscribing without them; their events are NOT being consumed. \
                         Create them (infra/kafka/create-topics.sh); this process restarts itself once they appear"
                    );
                }
                return (using, missing);
            }
            Err(error) => {
                if attempt < timing.attempts {
                    tokio::select! {
                        () = tokio::time::sleep(timing.delay) => {}
                        _ = shutdown.changed() => {
                            if *shutdown.borrow() {
                                return (all(), Vec::new());
                            }
                        }
                    }
                    continue;
                }
                tracing::warn!(error = %error, "could not verify kafka topics; subscribing to all");
            }
        }
    }
    (all(), Vec::new())
}

/// `watchMissingTopics`: runs only when [`resolve_subscription`] dropped something. Polls every
/// `timing.recheck` and returns the first dropped topic that now exists (after logging it); the caller then
/// re-subscribes. Never returns on its own otherwise: abort the task to cancel it (legacy `ctx.Done()`).
pub async fn watch_missing_topics(
    lister: TopicLister,
    missing: Vec<String>,
    timing: Timing,
) -> String {
    let mut ticker =
        tokio::time::interval_at(tokio::time::Instant::now() + timing.recheck, timing.recheck);
    loop {
        ticker.tick().await;
        let Ok(existing) = probe(&lister, &timing).await else {
            continue;
        };
        for topic in &missing {
            if existing.contains(topic) {
                tracing::warn!(
                    topic,
                    "a missing kafka topic now exists; restarting to subscribe to it"
                );
                return topic.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn set(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    fn fast() -> Timing {
        Timing {
            attempts: 5,
            delay: Duration::from_millis(1),
            recheck: Duration::from_millis(10),
            probe_timeout: Duration::from_millis(200),
        }
    }

    /// A lister that answers from a script (one entry per call; the last repeats) and counts calls.
    fn scripted(script: Vec<Result<HashSet<String>, String>>) -> (TopicLister, Arc<AtomicU32>) {
        let calls = Arc::new(AtomicU32::new(0));
        let script = Arc::new(Mutex::new(script));
        let counter = calls.clone();
        let lister: TopicLister = Arc::new(move |_| {
            let n = counter.fetch_add(1, Ordering::SeqCst) as usize;
            let script = script.lock().unwrap();
            let answer = script[n.min(script.len() - 1)].clone();
            Box::pin(async move { answer })
        });
        (lister, calls)
    }

    const WANTED: [&str; 4] = [
        "task.events.v1",
        "auth.events",
        "messaging.events.v1",
        "billing.events.v1",
    ];

    // ---- topics_test.go ----

    #[test]
    fn split_subscribable_drops_only_the_missing_topic() {
        let existing = set(&["task.events.v1", "auth.events", "messaging.events.v1"]);
        let (using, missing) = split_subscribable(&WANTED, &existing);
        assert_eq!(
            using,
            strings(&["task.events.v1", "auth.events", "messaging.events.v1"])
        );
        assert_eq!(missing, strings(&["billing.events.v1"]));
    }

    #[test]
    fn split_subscribable_keeps_everything_when_all_exist() {
        let (using, missing) = split_subscribable(&["a", "b"], &set(&["a", "b"]));
        assert_eq!(using, strings(&["a", "b"]));
        assert!(missing.is_empty());
    }

    /// Nothing present means the cluster is not really up (or is a different one): an empty subscription helps
    /// nobody, so the original list is kept.
    #[test]
    fn split_subscribable_never_returns_an_empty_subscription() {
        let (using, missing) = split_subscribable(&["a", "b"], &set(&[]));
        assert_eq!(using, strings(&["a", "b"]));
        assert!(missing.is_empty());
    }

    #[test]
    fn split_subscribable_preserves_wanted_order_not_broker_order() {
        let (using, missing) = split_subscribable(&["c", "a", "b"], &set(&["b", "c", "x"]));
        assert_eq!(using, strings(&["c", "b"]));
        assert_eq!(missing, strings(&["a"]));
    }

    #[test]
    fn production_intervals_match_the_legacy_constants() {
        let t = Timing::default();
        assert_eq!(t.attempts, 5);
        assert_eq!(t.delay, Duration::from_secs(2));
        assert_eq!(t.recheck, Duration::from_secs(30));
        assert_eq!(t.probe_timeout, Duration::from_secs(5));
    }

    // ---- resolveSubscription (the Go test of it needs a real broker; these use a fake lister) ----

    #[tokio::test]
    async fn resolve_subscription_leaves_out_the_absent_topic() {
        let (lister, calls) = scripted(vec![Ok(set(&["task.events.v1", "real", "auth.events"]))]);
        let (_tx, mut rx) = watch::channel(false);
        let (using, missing) =
            resolve_subscription(&lister, &["real", "absent"], &fast(), &mut rx).await;
        assert_eq!(using, strings(&["real"]));
        assert_eq!(missing, strings(&["absent"]));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn resolve_subscription_retries_until_the_broker_answers() {
        let (lister, calls) = scripted(vec![
            Err("dial tcp: refused".into()),
            Err("dial tcp: refused".into()),
            Ok(set(&["a", "b"])),
        ]);
        let (_tx, mut rx) = watch::channel(false);
        let (using, missing) = resolve_subscription(&lister, &["a", "b"], &fast(), &mut rx).await;
        assert_eq!(using, strings(&["a", "b"]));
        assert!(missing.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn resolve_subscription_subscribes_to_everything_when_the_broker_never_answers() {
        let (lister, calls) = scripted(vec![Err("dial tcp: refused".into())]);
        let (_tx, mut rx) = watch::channel(false);
        let (using, missing) = resolve_subscription(&lister, &WANTED, &fast(), &mut rx).await;
        assert_eq!(using, strings(&WANTED));
        assert!(missing.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), TOPIC_PROBE_ATTEMPTS);
    }

    #[tokio::test]
    async fn resolve_subscription_treats_a_hung_probe_as_a_failed_attempt() {
        let lister: TopicLister = Arc::new(|_| Box::pin(std::future::pending()));
        let timing = Timing {
            attempts: 2,
            probe_timeout: Duration::from_millis(5),
            ..fast()
        };
        let (_tx, mut rx) = watch::channel(false);
        let (using, missing) = resolve_subscription(&lister, &["a"], &timing, &mut rx).await;
        assert_eq!(using, strings(&["a"]));
        assert!(missing.is_empty());
    }

    #[tokio::test]
    async fn resolve_subscription_gives_up_waiting_on_shutdown() {
        let (lister, calls) = scripted(vec![Err("down".into())]);
        let (tx, mut rx) = watch::channel(false);
        let timing = Timing {
            delay: Duration::from_secs(60),
            ..fast()
        };
        let waiter =
            tokio::spawn(
                async move { resolve_subscription(&lister, &["a"], &timing, &mut rx).await },
            );
        tokio::time::sleep(Duration::from_millis(50)).await;
        tx.send(true).unwrap();
        let (using, missing) = tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("must not sleep through shutdown")
            .unwrap();
        assert_eq!(using, strings(&["a"]));
        assert!(missing.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    // ---- topics_kafka_test.go TestWatcherRestartsOnceAMissingTopicAppears, against a fake lister ----

    #[tokio::test]
    async fn watcher_returns_only_once_a_missing_topic_appears() {
        let (lister, calls) = scripted(vec![
            Ok(set(&["task.events.v1"])),
            Ok(set(&["task.events.v1"])),
            Err("broker restarting".into()),
            Ok(set(&["task.events.v1", "billing.events.v1"])),
        ]);
        let missing = strings(&["billing.events.v1"]);
        let found = tokio::time::timeout(
            Duration::from_secs(5),
            watch_missing_topics(lister, missing, fast()),
        )
        .await
        .expect("watcher did not notice the new topic");
        assert_eq!(found, "billing.events.v1");
        // Two probes without it, one failed probe skipped, then the hit.
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn watcher_does_not_probe_before_the_first_interval() {
        let (lister, calls) = scripted(vec![Ok(set(&["m"]))]);
        let timing = Timing {
            recheck: Duration::from_secs(60),
            ..fast()
        };
        let handle = tokio::spawn(watch_missing_topics(lister, strings(&["m"]), timing));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        handle.abort();
    }

    #[tokio::test]
    async fn watcher_ignores_topics_that_were_never_missing() {
        let (lister, calls) = scripted(vec![Ok(set(&["task.events.v1", "unrelated.new.topic"]))]);
        let handle = tokio::spawn(watch_missing_topics(
            lister,
            strings(&["billing.events.v1"]),
            fast(),
        ));
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(!handle.is_finished());
        assert!(calls.load(Ordering::SeqCst) >= 2);
        handle.abort();
    }
}
