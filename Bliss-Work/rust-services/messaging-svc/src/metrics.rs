//! messaging-svc Prometheus metrics: the names, labels and buckets of `internal/metrics/metrics.go`,
//! `internal/middleware/metrics.go` and the scrape-time gauges of `cmd/server/main.go`. Alert rules in
//! `infra/observability` read `messaging_outbox_*`, `messaging_consumer_*`, `messaging_delivery_ack_latency_seconds`
//! and `http_requests_total{method,path,status}` (Go labels: `bliss_http_metrics::go`).
//!
//! The Go service reads backlog gauges at SCRAPE time (so a restart cannot report "all clear"); here a background
//! task refreshes them every 5 s from the same queries and the gauge keeps the last value, `-1` when the read
//! failed (the Go convention). `messaging_db_pool_*` are covered by `bliss-db`'s `db_pool_*` series (name
//! difference recorded in the migration doc).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use metrics_exporter_prometheus::{BuildError, Matcher, PrometheusHandle};
use sqlx::Row;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub const OUTBOX_PUBLISHED_TOTAL: &str = "messaging_outbox_published_total";
pub const OUTBOX_DEAD_LETTERED_TOTAL: &str = "messaging_outbox_dead_lettered_total";
pub const CONSUMER_EVENTS_SKIPPED_TOTAL: &str = "messaging_consumer_events_skipped_total";
pub const OUTBOX_PUBLISH_LATENCY: &str = "messaging_outbox_publish_latency_seconds";
pub const OUTBOX_PUBLISH_FAILURES_TOTAL: &str = "messaging_outbox_publish_failures_total";
pub const OUTBOX_WAKEUPS_TOTAL: &str = "messaging_outbox_wakeups_total";
pub const OUTBOX_LISTENER_UP: &str = "messaging_outbox_listener_up";
pub const CONSUMER_RETRIES_TOTAL: &str = "messaging_consumer_retries_total";
pub const CONSUMER_QUARANTINED_TOTAL: &str = "messaging_consumer_quarantined_total";
pub const CONSUMER_HEAD_EVENT_AGE: &str = "messaging_consumer_head_event_age_seconds";
pub const CONSUMER_PROCESS_SECONDS: &str = "messaging_consumer_process_seconds";
pub const CONSUMER_EVENT_AGE_SECONDS: &str = "messaging_consumer_event_age_seconds";
pub const DELIVERY_ACK_LATENCY: &str = "messaging_delivery_ack_latency_seconds";
pub const CALL_SETUP_DURATION: &str = "messaging_call_setup_duration_seconds";
const CALL_SETUP_BUCKETS: [f64; 8] = [0.5, 1.0, 2.0, 3.0, 5.0, 10.0, 20.0, 30.0];
// Client-reported receive quality ("media_quality" telemetry) - see Go metrics/calls.go for what each measures and why.
pub const CALL_AV_SYNC_OFFSET: &str = "messaging_call_av_sync_offset_seconds";
pub const CALL_JITTER_BUFFER: &str = "messaging_call_jitter_buffer_seconds";
pub const CALL_MEDIA_RTT: &str = "messaging_call_media_rtt_seconds";
pub const CALL_MEDIA_LOSS_RATIO: &str = "messaging_call_media_loss_ratio";
const AV_SYNC_BUCKETS: [f64; 9] = [0.01, 0.02, 0.04, 0.08, 0.12, 0.2, 0.4, 1.0, 5.0];
const JITTER_BUFFER_BUCKETS: [f64; 9] = [0.02, 0.05, 0.1, 0.2, 0.3, 0.5, 1.0, 2.0, 10.0];
const MEDIA_RTT_BUCKETS: [f64; 8] = [0.02, 0.05, 0.1, 0.2, 0.4, 0.8, 2.0, 30.0];
const LOSS_RATIO_BUCKETS: [f64; 8] = [0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0];

const PUBLISH_LATENCY_BUCKETS: [f64; 13] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0,
];
const PROCESS_BUCKETS: [f64; 10] = [0.001, 0.005, 0.025, 0.1, 0.5, 1.0, 5.0, 30.0, 120.0, 600.0];
const EVENT_AGE_BUCKETS: [f64; 9] = [0.01, 0.05, 0.25, 1.0, 5.0, 30.0, 120.0, 600.0, 3600.0];
const ACK_BUCKETS: [f64; 11] = [
    0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 300.0, 3600.0,
];

/// The Go `init` pre-registers every call-metric label combination at zero so rate alerts see a series before the first call.
pub fn preregister_call_metrics() {
    for call_type in ["direct", "group", "unknown"] {
        metrics::counter!("messaging_call_attempt_total", "call_type" => call_type).absolute(0);
        metrics::counter!("messaging_call_connected_total", "call_type" => call_type).absolute(0);
        metrics::counter!("messaging_call_dropped_total", "call_type" => call_type).absolute(0);
        for reason in [
            "permission_denied",
            "call_unavailable",
            "livekit_connection_failure",
            "server_error",
        ] {
            metrics::counter!("messaging_call_failed_total", "call_type" => call_type, "reason" => reason).absolute(0);
        }
        for reason in ["media", "token_refresh"] {
            metrics::counter!("messaging_call_reconnect_total", "call_type" => call_type, "reason" => reason).absolute(0);
        }
        let _ = metrics::histogram!(CALL_SETUP_DURATION, "call_type" => call_type);
        let _ = metrics::histogram!(CALL_AV_SYNC_OFFSET, "call_type" => call_type);
        let _ = metrics::histogram!(CALL_MEDIA_RTT, "call_type" => call_type);
        for media in ["audio", "video"] {
            let _ =
                metrics::histogram!(CALL_JITTER_BUFFER, "call_type" => call_type, "media" => media);
            let _ = metrics::histogram!(CALL_MEDIA_LOSS_RATIO, "call_type" => call_type, "media" => media);
        }
    }
    preregister_meeting_metrics();
}

// ── The label sets of the meeting-lifecycle metrics ──────────────────────────────────────────────────────────────────────────────────
// Identical to Go's `metrics/calls.go` (`AllEndReasons`, `UnexpectedEndReasons`, `CleanupSeries`, `FailureRules`); a script
// (scripts/check-meeting-lifecycle-contract.py) fails if the two drift. Every label value is one of these bounded constants - never an
// id, a user, a call or an error string - so no series count can grow with traffic. Registered at zero at start: a `rate()` over a
// series that does not exist yet is empty, and an alert on an empty result never fires.

/// Every value of the `reason` label on `messaging_meetings_terminated_total`.
pub const ALL_END_REASONS: [&str; 9] = [
    "host_ended",
    "host_left",
    "declined",
    "scheduled_end",
    "one_to_one_gone",
    "abandoned",
    "empty",
    "room_finished",
    "ring_unanswered",
];

/// The reasons nobody asked for - a rule fired, rather than a host acting or the schedule running out. Only these are counted on
/// `messaging_meetings_terminated_unexpectedly_total`.
pub const UNEXPECTED_END_REASONS: [&str; 4] =
    ["one_to_one_gone", "abandoned", "empty", "room_finished"];

/// The `(rule, outcome)` pairs `messaging_meeting_cleanup_operations_total` can carry.
pub const CLEANUP_SERIES: [(&str, &str); 16] = [
    ("overdue", "ended"),
    ("overdue", "error"),
    ("hostless", "ended"),
    ("hostless", "error"),
    ("abandoned", "ended"),
    ("abandoned", "error"),
    ("empty", "ended"),
    ("empty", "error"),
    ("room_finished", "ended"),
    ("room_finished", "deferred"),
    ("room_finished", "error"),
    ("reconcile", "closed"),
    ("reconcile", "marked"),
    ("reconcile", "confirmed"),
    ("reconcile", "sfu_error"),
    ("reconcile", "error"),
];

/// The values of the `rule` label on `messaging_meeting_lifecycle_transition_failures_total`.
pub const FAILURE_RULES: [&str; 8] = [
    "overdue",
    "hostless",
    "abandoned",
    "empty",
    "room_finished",
    "reconcile",
    "participant_joined",
    "participant_left",
];

/// Registers every meeting-lifecycle series at zero (see above). Called from `preregister_call_metrics`.
fn preregister_meeting_metrics() {
    for call_type in ["direct", "group", "unknown"] {
        metrics::counter!("messaging_meeting_heartbeat_timeouts_total", "call_type" => call_type)
            .absolute(0);
        metrics::counter!("messaging_meeting_reconnections_total", "call_type" => call_type, "reason" => "presence_restored").absolute(0);
        for reason in ALL_END_REASONS {
            metrics::counter!("messaging_meetings_terminated_total", "call_type" => call_type, "reason" => reason).absolute(0);
        }
        for reason in UNEXPECTED_END_REASONS {
            metrics::counter!("messaging_meetings_terminated_unexpectedly_total", "call_type" => call_type, "reason" => reason).absolute(0);
        }
    }
    for (rule, outcome) in CLEANUP_SERIES {
        metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => rule, "outcome" => outcome).absolute(0);
    }
    for rule in FAILURE_RULES {
        metrics::counter!("messaging_meeting_lifecycle_transition_failures_total", "rule" => rule)
            .absolute(0);
    }
    metrics::gauge!("messaging_active_meetings").set(0.0);
}

/// Bucket boundaries of the client-reported call-quality histograms. A function of its own so the contract test builds the same
/// configuration `install_recorder` installs (names, buckets) instead of a copy that could drift.
pub(crate) fn with_call_quality_buckets(
    builder: metrics_exporter_prometheus::PrometheusBuilder,
) -> Result<metrics_exporter_prometheus::PrometheusBuilder, BuildError> {
    builder
        .set_buckets_for_metric(
            Matcher::Full(CALL_AV_SYNC_OFFSET.to_owned()),
            &AV_SYNC_BUCKETS,
        )?
        .set_buckets_for_metric(
            Matcher::Full(CALL_JITTER_BUFFER.to_owned()),
            &JITTER_BUFFER_BUCKETS,
        )?
        .set_buckets_for_metric(Matcher::Full(CALL_MEDIA_RTT.to_owned()), &MEDIA_RTT_BUCKETS)?
        .set_buckets_for_metric(
            Matcher::Full(CALL_MEDIA_LOSS_RATIO.to_owned()),
            &LOSS_RATIO_BUCKETS,
        )
}

/// Install the global recorder with the Go HTTP buckets plus this service's histogram buckets (without explicit
/// buckets the exporter would render summaries and the `_bucket` series the alerts read would not exist).
pub fn install_recorder() -> Result<PrometheusHandle, BuildError> {
    let builder = bliss_http_metrics::go::builder()?
        .set_buckets_for_metric(
            Matcher::Full(OUTBOX_PUBLISH_LATENCY.to_owned()),
            &PUBLISH_LATENCY_BUCKETS,
        )?
        .set_buckets_for_metric(
            Matcher::Full(CONSUMER_PROCESS_SECONDS.to_owned()),
            &PROCESS_BUCKETS,
        )?
        .set_buckets_for_metric(
            Matcher::Full(CONSUMER_EVENT_AGE_SECONDS.to_owned()),
            &EVENT_AGE_BUCKETS,
        )?
        .set_buckets_for_metric(Matcher::Full(DELIVERY_ACK_LATENCY.to_owned()), &ACK_BUCKETS)?
        .set_buckets_for_metric(
            Matcher::Full(CALL_SETUP_DURATION.to_owned()),
            &CALL_SETUP_BUCKETS,
        )?;
    with_call_quality_buckets(builder)?.install_recorder()
}

/// Series the Go service creates at start so a dashboard shows a flat zero instead of "no data".
pub fn preinit() {
    metrics::counter!(OUTBOX_PUBLISHED_TOTAL).absolute(0);
    metrics::counter!(OUTBOX_DEAD_LETTERED_TOTAL).absolute(0);
    metrics::gauge!(OUTBOX_LISTENER_UP).set(0.0);
}

pub fn consumer_skipped(consumer: &'static str, reason: &'static str) {
    metrics::counter!(CONSUMER_EVENTS_SKIPPED_TOTAL, "consumer" => consumer, "reason" => reason)
        .increment(1);
}

/// Standing backlog gauges, refreshed every 5 s (`OutboxBacklog`, `DeadLetterCount`, `CountUnresolvedDeadLetters`).
pub fn spawn_backlog_gauges(db: Db, mut shutdown: watch::Receiver<bool>) -> JoinHandle<()> {
    tokio::spawn(async move {
        while !*shutdown.borrow() {
            refresh(&db).await;
            tokio::select! {
                () = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = shutdown.changed() => {}
            }
        }
    })
}

async fn refresh(db: &Db) {
    let backlog = async {
        let mut tx = db.begin_system(SystemPurpose::CrossOrgWorker).await.map_err(|e| e.to_string())?;
        let row = sqlx::query(
            "SELECT count(*) FILTER (WHERE next_attempt_at IS NULL OR next_attempt_at <= now()) AS pending, \
                    count(*) FILTER (WHERE next_attempt_at > now()) AS deferred, \
                    COALESCE(EXTRACT(EPOCH FROM (now() - min(created_at) \
                        FILTER (WHERE next_attempt_at IS NULL OR next_attempt_at <= now()))), 0)::float8 AS oldest \
               FROM outbox WHERE published_at IS NULL AND dead_lettered_at IS NULL",
        )
        .fetch_one(tx.conn())
        .await
        .map_err(|e| e.to_string())?;
        let dead: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE dead_lettered_at IS NOT NULL")
            .fetch_one(tx.conn())
            .await
            .map_err(|e| e.to_string())?;
        let parked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM consumer_dead_letters WHERE consumer = 'task_projector' AND resolved_at IS NULL",
        )
        .fetch_one(tx.conn())
        .await
        .map_err(|e| e.to_string())?;
        let pending: i64 = row.try_get("pending").map_err(|e| e.to_string())?;
        let deferred: i64 = row.try_get("deferred").map_err(|e| e.to_string())?;
        let oldest: f64 = row.try_get("oldest").map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        Ok::<_, String>((pending, deferred, oldest, dead, parked))
    }
    .await;
    match backlog {
        Ok((pending, deferred, oldest, dead, parked)) => {
            metrics::gauge!("messaging_outbox_pending").set(pending as f64);
            metrics::gauge!("messaging_outbox_deferred").set(deferred as f64);
            metrics::gauge!("messaging_outbox_oldest_pending_age_seconds").set(oldest);
            metrics::gauge!("messaging_outbox_dead_lettered").set(dead as f64);
            metrics::gauge!("messaging_consumer_dead_letters", "consumer" => "task_projector")
                .set(parked as f64);
        }
        Err(_) => {
            // `-1` is distinguishable from a genuine zero (the Go convention for a failed read).
            for name in [
                "messaging_outbox_pending",
                "messaging_outbox_deferred",
                "messaging_outbox_oldest_pending_age_seconds",
                "messaging_outbox_dead_lettered",
            ] {
                metrics::gauge!(name).set(-1.0);
            }
            metrics::gauge!("messaging_consumer_dead_letters", "consumer" => "task_projector")
                .set(-1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_lists_are_sorted() {
        for buckets in [
            &PUBLISH_LATENCY_BUCKETS[..],
            &PROCESS_BUCKETS[..],
            &EVENT_AGE_BUCKETS[..],
            &ACK_BUCKETS[..],
        ] {
            assert!(buckets.windows(2).all(|pair| pair[0] < pair[1]));
        }
    }

    /// The meeting-lifecycle series, rendered the way Prometheus will scrape them.
    fn rendered(prepare: impl FnOnce()) -> String {
        let recorder = metrics_exporter_prometheus::PrometheusBuilder::new().build_recorder();
        let handle = recorder.handle();
        metrics::with_local_recorder(&recorder, || {
            preregister_meeting_metrics();
            prepare();
        });
        handle.render()
    }

    fn series<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
        text.lines()
            .filter(|l| l.starts_with(name) && !l.starts_with('#'))
            .collect()
    }

    /// Every one of the seven contracted metrics exists from start, under its exact name, with its exact label names.
    #[test]
    fn the_seven_meeting_metrics_are_exposed_at_zero_with_the_contracted_labels() {
        let text = rendered(|| {});
        for (name, labels) in [
            (
                "messaging_meetings_terminated_total",
                &["call_type", "reason"][..],
            ),
            (
                "messaging_meetings_terminated_unexpectedly_total",
                &["call_type", "reason"][..],
            ),
            (
                "messaging_meeting_reconnections_total",
                &["call_type", "reason"][..],
            ),
            (
                "messaging_meeting_heartbeat_timeouts_total",
                &["call_type"][..],
            ),
            (
                "messaging_meeting_cleanup_operations_total",
                &["rule", "outcome"][..],
            ),
            (
                "messaging_meeting_lifecycle_transition_failures_total",
                &["rule"][..],
            ),
            ("messaging_active_meetings", &[][..]),
        ] {
            let lines = series(&text, name);
            assert!(!lines.is_empty(), "{name} is not exposed at start");
            for line in lines {
                for label in labels {
                    assert!(
                        line.contains(&format!("{label}=\"")),
                        "{name} lost label {label}: {line}"
                    );
                }
                assert!(
                    line.ends_with(" 0") || line.ends_with(" 0.0"),
                    "{name} is not at zero at start: {line}"
                );
            }
        }
    }

    /// No label takes an unbounded value, and the series count is exactly the product of the closed sets.
    #[test]
    fn meeting_label_values_are_bounded_and_the_series_count_is_exact() {
        let text = rendered(|| {});
        assert_eq!(
            series(&text, "messaging_meetings_terminated_total").len(),
            3 * ALL_END_REASONS.len()
        );
        assert_eq!(
            series(&text, "messaging_meetings_terminated_unexpectedly_total").len(),
            3 * UNEXPECTED_END_REASONS.len()
        );
        assert_eq!(
            series(&text, "messaging_meeting_cleanup_operations_total").len(),
            CLEANUP_SERIES.len()
        );
        assert_eq!(
            series(
                &text,
                "messaging_meeting_lifecycle_transition_failures_total"
            )
            .len(),
            FAILURE_RULES.len()
        );
        for line in series(&text, "messaging_meetings_terminated_total") {
            let reason = line
                .split("reason=\"")
                .nth(1)
                .and_then(|r| r.split('"').next())
                .unwrap();
            assert!(
                ALL_END_REASONS.contains(&reason),
                "{reason} is outside the bounded set"
            );
        }
        for (_, outcome) in CLEANUP_SERIES {
            assert!(
                [
                    "ended",
                    "deferred",
                    "error",
                    "closed",
                    "marked",
                    "confirmed",
                    "sfu_error"
                ]
                .contains(&outcome)
            );
        }
    }

    /// The unexpected-termination counter is really emitted by the production path, only for rules, never for a person or the schedule.
    #[test]
    fn unexpected_terminations_are_emitted_for_rules_and_not_for_people_or_the_schedule() {
        let text = rendered(|| {
            for reason in ["empty", "host_ended", "scheduled_end", "room_finished"] {
                crate::calls_sweeper::count_termination("group", reason);
            }
        });
        let value = |name: &str, reason: &str| -> f64 {
            series(&text, name)
                .into_iter()
                .find(|l| {
                    l.contains("call_type=\"group\"") && l.contains(&format!("reason=\"{reason}\""))
                })
                .and_then(|l| l.rsplit(' ').next())
                .and_then(|v| v.parse().ok())
                .unwrap_or(f64::NAN)
        };
        for reason in ["empty", "host_ended", "scheduled_end", "room_finished"] {
            assert_eq!(
                value("messaging_meetings_terminated_total", reason),
                1.0,
                "{reason} not counted as terminated"
            );
        }
        assert_eq!(
            value("messaging_meetings_terminated_unexpectedly_total", "empty"),
            1.0
        );
        assert_eq!(
            value(
                "messaging_meetings_terminated_unexpectedly_total",
                "room_finished"
            ),
            1.0
        );
        for reason in ["host_ended", "scheduled_end"] {
            assert!(
                value("messaging_meetings_terminated_unexpectedly_total", reason).is_nan(),
                "{reason} must never be an unexpected termination"
            );
        }
    }
}
