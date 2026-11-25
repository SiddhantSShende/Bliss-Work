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
    }
}

/// Install the global recorder with the Go HTTP buckets plus this service's histogram buckets (without explicit
/// buckets the exporter would render summaries and the `_bucket` series the alerts read would not exist).
pub fn install_recorder() -> Result<PrometheusHandle, BuildError> {
    bliss_http_metrics::go::builder()?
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
        )?
        .install_recorder()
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
}
