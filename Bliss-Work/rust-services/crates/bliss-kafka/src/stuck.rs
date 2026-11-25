//! Stuck-consumer gauges, the Rust port of `services/shared/kafka_stuck_metrics`.
//!
//! The Prometheus rule `PythonConsumerStuckOnOneEvent` (infra/observability/prometheus/rules/eventpipeline.yml)
//! pages on `kafka_consumer_oldest_inflight_event_age_seconds` together with kafka_exporter's lag. A Rust
//! consumer that does not publish these series would be invisible to that alert: a wedged consumer would
//! simply have no series to compare.
//!
//! Observation only: nothing here changes commit timing, retries, seek-back or dead-lettering. Call
//! [`StuckTracker::on_batch_fetched`] right after a fetch and [`StuckTracker::on_commit`] right after the
//! offsets for that batch are committed.
//!
//! * `kafka_consumer_oldest_inflight_event_age_seconds{service,topic,consumer_group}`: age of the oldest
//!   fetched-but-not-yet-committed message; 0 while idle (a topic absent from the batch, an empty batch, or
//!   records with no usable timestamp read as idle, never as stuck).
//! * `kafka_consumer_last_commit_timestamp_seconds{service,topic,consumer_group}`: unix time of the last
//!   successful commit for that topic.
//!
//! LIFECYCLE: create one tracker per consumer task, outside the reconnect loop; pass it into the consume loop
//! by `&mut`; call [`StuckTracker::on_shutdown`] once when the task stops on purpose.
//!
//! Labels are the compile-time service and group names and the topic: never a key or payload field.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::consumer::ReceivedMessage;

pub const OLDEST_INFLIGHT_AGE: &str = "kafka_consumer_oldest_inflight_event_age_seconds";
pub const LAST_COMMIT_TIMESTAMP: &str = "kafka_consumer_last_commit_timestamp_seconds";

#[derive(Debug)]
pub struct StuckTracker {
    service: &'static str,
    group: &'static str,
    /// Every topic that has ever been reported, so a topic missing from a later batch is reset to idle.
    seen: BTreeSet<String>,
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64() * 1000.0)
}

/// Age in seconds of the oldest timestamp, 0 when there is none; never negative.
pub fn age_seconds(oldest_timestamp_ms: Option<i64>, now_ms: f64) -> f64 {
    match oldest_timestamp_ms {
        // A zero or missing timestamp is "unusable" (the Python tracker filters falsy values).
        Some(ts) if ts > 0 => ((now_ms - ts as f64) / 1000.0).max(0.0),
        _ => 0.0,
    }
}

impl StuckTracker {
    pub fn new(service: &'static str, group: &'static str) -> Self {
        Self {
            service,
            group,
            seen: BTreeSet::new(),
        }
    }

    fn set_age(&self, topic: &str, value: f64) {
        metrics::gauge!(
            OLDEST_INFLIGHT_AGE,
            "service" => self.service,
            "topic" => topic.to_owned(),
            "consumer_group" => self.group
        )
        .set(value);
    }

    /// Record the oldest in-flight event per topic in this fetch.
    pub fn on_batch_fetched(&mut self, batch: &[ReceivedMessage]) {
        self.observe(oldest_by_topic(batch), now_ms());
    }

    fn observe(&mut self, oldest: BTreeMap<String, Option<i64>>, now_ms: f64) {
        // A topic known from an earlier fetch but absent now is idle, not "oldest is now very old".
        for topic in &self.seen {
            if !oldest.contains_key(topic) {
                self.set_age(topic, 0.0);
            }
        }
        for (topic, timestamp) in oldest {
            self.set_age(&topic, age_seconds(timestamp, now_ms));
            self.seen.insert(topic);
        }
    }

    /// The consumer is being stopped on purpose: nothing is in flight any more, so a stale non-zero age must
    /// not outlive it. Gauge series cannot be removed, so they read idle. Call this ONLY on deliberate
    /// shutdown, never on a reconnect after an error: the alert has `for: 30m`, and an uncommitted batch that
    /// is being retried across reconnects really is still in flight (zeroing it would reset the alert's
    /// pending timer forever). Keep ONE tracker across reconnects so the topics it has seen are remembered.
    pub fn on_shutdown(&mut self) {
        for topic in &self.seen {
            self.set_age(topic, 0.0);
        }
    }

    /// Call right after a successful offset commit covering `topics`: clears the in-flight age and stamps
    /// the last-successful-commit time.
    pub fn on_commit<'a>(&mut self, topics: impl IntoIterator<Item = &'a str>) {
        let now = now_ms() / 1000.0;
        for topic in topics {
            self.set_age(topic, 0.0);
            metrics::gauge!(
                LAST_COMMIT_TIMESTAMP,
                "service" => self.service,
                "topic" => topic.to_owned(),
                "consumer_group" => self.group
            )
            .set(now);
            self.seen.insert(topic.to_owned());
        }
    }
}

/// Smallest usable timestamp per topic; `None` when no record of that topic carried one.
fn oldest_by_topic(batch: &[ReceivedMessage]) -> BTreeMap<String, Option<i64>> {
    let mut out: BTreeMap<String, Option<i64>> = BTreeMap::new();
    for message in batch {
        let entry = out.entry(message.topic.clone()).or_insert(None);
        if let Some(ts) = message.timestamp.filter(|ts| *ts > 0) {
            *entry = Some(entry.map_or(ts, |current| current.min(ts)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(topic: &str, timestamp: Option<i64>) -> ReceivedMessage {
        ReceivedMessage {
            topic: topic.to_owned(),
            partition: 0,
            offset: 0,
            key: None,
            payload: None,
            headers: Vec::new(),
            timestamp,
        }
    }

    #[test]
    fn age_is_seconds_since_the_oldest_record_and_never_negative() {
        assert_eq!(age_seconds(Some(1_000), 11_000.0), 10.0);
        assert_eq!(
            age_seconds(Some(20_000), 11_000.0),
            0.0,
            "clock skew reads as idle"
        );
        assert_eq!(age_seconds(None, 11_000.0), 0.0);
        assert_eq!(
            age_seconds(Some(0), 11_000.0),
            0.0,
            "a zero timestamp is not usable"
        );
    }

    #[test]
    fn oldest_per_topic_ignores_unusable_timestamps() {
        let batch = [
            message("a", Some(500)),
            message("a", Some(300)),
            message("a", None),
            message("b", None),
            message("b", Some(0)),
        ];
        let oldest = oldest_by_topic(&batch);
        assert_eq!(oldest["a"], Some(300));
        assert_eq!(
            oldest["b"], None,
            "records without a timestamp report idle, not stuck"
        );
        assert!(oldest_by_topic(&[]).is_empty());
    }

    #[test]
    fn a_topic_missing_from_a_later_batch_is_remembered_so_it_can_be_reset() {
        let mut tracker = StuckTracker::new("svc", "grp");
        tracker.observe(oldest_by_topic(&[message("a", Some(1))]), 10.0);
        assert!(tracker.seen.contains("a"));
        tracker.observe(BTreeMap::new(), 20.0);
        tracker.on_commit(["a"]);
        assert_eq!(tracker.seen.len(), 1);
    }
}
