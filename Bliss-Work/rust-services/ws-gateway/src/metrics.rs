//! Prometheus series of the routed-delivery path, with the names, labels and buckets of
//! `services/ws-gateway/internal/metrics/metrics.go`. Alert rules read many of them
//! (`ws_route_stuck_seconds`, `ws_fanout_parking_enabled`, `ws_fanout_parked_recipients_total`,
//! `ws_route_abandoned_total`, `ws_stage_errors_total`, ...), so a delivery-svc that renamed or dropped one
//! would silently disarm its alert.
//!
//! Only the series the routed-delivery path emits are here; the recorder (and every histogram's buckets) is
//! installed by `ws_metrics::install_recorder`, the single installer shared with the gateway-side series in
//! `ws_metrics.rs`. Series that both files name (`ws_stage_errors_total`, `ws_redis_op_duration_seconds`, ...)
//! are the same Prometheus series; there is one recorder. The gateway-side series (connections, frames,
//! hello, replay, token renewal, TURN, presence) belong with the gateway port and are listed as missing in
//! `docs/migration/rust/SERVICE_MIGRATIONS.md#ws-gateway`.
//!
//! Label values are compile-time constants or the bounded sets Go uses; no user, org or event id is ever a
//! label.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Instant;

pub const EVENTS_CONSUMED: &str = "ws_fanout_events_consumed_total";
pub const RECIPIENTS: &str = "ws_fanout_recipients_total";
pub const OUTBOX_WRITES: &str = "ws_fanout_outbox_writes_total";
pub const EVENTS_SKIPPED: &str = "ws_fanout_events_skipped_total";
pub const ROUTE_RETRIES: &str = "ws_route_retries_total";
pub const ROUTE_ABANDONED: &str = "ws_route_abandoned_total";
pub const ROUTE_STUCK_SECONDS: &str = "ws_route_stuck_seconds";
pub const ROUTE_CACHE: &str = "ws_route_cache_total";
pub const PUSH_SENT: &str = "ws_push_sent_total";
pub const PUSH_REQUESTS: &str = "ws_push_requests_total";
pub const PUSH_UNROUTABLE: &str = "ws_push_unroutable_total";
pub const PUSH_SHED: &str = "ws_push_shed_total";
pub const PUSH_NODE_EXPIRED: &str = "ws_push_node_expired_total";
pub const PUSH_RETRIES: &str = "ws_push_retries_total";
pub const EVENT_AGE: &str = "ws_fanout_event_age_seconds";
pub const DELIVERY_LATENCY: &str = "ws_fanout_delivery_latency_seconds";
pub const PARKED_RECIPIENTS: &str = "ws_fanout_parked_recipients_total";
pub const PARK_FAILURES: &str = "ws_fanout_park_failures_total";
pub const PARKING_ENABLED: &str = "ws_fanout_parking_enabled";
pub const FANOUT_DELIVERED: &str = "ws_fanout_delivered_total";
pub const FANOUT_DISCARDED: &str = "ws_fanout_discarded_total";
pub const PERSIST_DEFERRED: &str = "ws_fanout_persist_deferred_total";
pub const FANOUT_RETRIES: &str = "ws_fanout_retries_total";
pub const COMMIT_OUTSTANDING: &str = "ws_fanout_commit_outstanding_records";
pub const CONSUMER_PAUSED: &str = "ws_fanout_consumer_paused";
pub const PERSIST_BACKLOG: &str = "ws_fanout_persist_backlog";
pub const PERSIST_OLDEST_AGE: &str = "ws_fanout_persist_oldest_age_seconds";
pub const STAGE_ERRORS: &str = "ws_stage_errors_total";
pub const STAGE_TERMINAL: &str = "ws_stage_terminal_failures_total";
pub const REDIS_OPS: &str = "ws_redis_ops_total";
pub const REDIS_OP_DURATION: &str = "ws_redis_op_duration_seconds";

pub const SKIP_UNPARSEABLE: &str = "unparseable";

pub const STAGE_FANOUT_FETCH: &str = "fanout_fetch";
pub const STAGE_FANOUT_PERSIST: &str = "fanout_persist";
pub const STAGE_FANOUT_COMMIT: &str = "fanout_commit";
pub const STAGE_HYDRATE: &str = "hydrate";
pub const STAGE_PUSH: &str = "push";

pub const PURPOSE_OUTBOX: &str = "outbox";
pub const PURPOSE_NODES: &str = "nodes";
pub const PURPOSE_PRESENCE: &str = "presence";

pub const CACHE_NODE_ADDR: &str = "node_addr";
pub const CACHE_HIT: &str = "hit";
pub const CACHE_MISS: &str = "miss";

/// `ok` / `error`: one helper so the label is spelled the same everywhere.
pub fn result_label<T, E>(result: &Result<T, E>) -> &'static str {
    if result.is_ok() { "ok" } else { "error" }
}

/// Count one failed attempt at a pipeline stage; `timeout` separates a slow dependency from a broken one.
pub fn stage_error(stage: &'static str, timed_out: bool) {
    metrics::counter!(STAGE_ERRORS, "stage" => stage, "kind" => if timed_out { "timeout" } else { "error" })
        .increment(1);
}

/// Work a stage gave up on for good: every increment is a delivery that did not happen.
pub fn stage_terminal(stage: &'static str) {
    metrics::counter!(STAGE_TERMINAL, "stage" => stage).increment(1);
}

/// One Redis operation of `purpose` (`outbox`, `nodes`, `presence`).
pub fn observe_redis(purpose: &'static str, started: Instant, ok: bool) {
    metrics::counter!(REDIS_OPS, "purpose" => purpose, "result" => if ok { "ok" } else { "error" })
        .increment(1);
    metrics::histogram!(REDIS_OP_DURATION, "purpose" => purpose)
        .record(started.elapsed().as_secs_f64());
}

/// Create every label combination at 0 so a rate() or absent() alert sees the series before its first event
/// (Go pre-initialises these in `init`).
pub fn init() {
    for name in [
        EVENTS_CONSUMED,
        RECIPIENTS,
        ROUTE_RETRIES,
        ROUTE_ABANDONED,
        PUSH_UNROUTABLE,
        PUSH_SHED,
        PUSH_NODE_EXPIRED,
        PUSH_RETRIES,
        PARK_FAILURES,
    ] {
        metrics::counter!(name).increment(0);
    }
    for result in ["ok", "error"] {
        metrics::counter!(OUTBOX_WRITES, "result" => result).increment(0);
        metrics::counter!(PUSH_SENT, "result" => result).increment(0);
        metrics::counter!(PUSH_REQUESTS, "result" => result).increment(0);
        for purpose in [PURPOSE_PRESENCE, PURPOSE_OUTBOX, PURPOSE_NODES] {
            metrics::counter!(REDIS_OPS, "purpose" => purpose, "result" => result).increment(0);
        }
    }
    // Go pre-creates the histogram children too: a labelled family with no child exports NOTHING, so the
    // WSGatewayRedisSlow alert (it reads `ws_redis_op_duration_seconds_bucket`) would evaluate to empty.
    for purpose in [PURPOSE_PRESENCE, PURPOSE_OUTBOX, PURPOSE_NODES] {
        let _ = metrics::histogram!(REDIS_OP_DURATION, "purpose" => purpose);
    }
    metrics::counter!(EVENTS_SKIPPED, "reason" => SKIP_UNPARSEABLE).increment(0);
    for reason in [crate::park::REASON_REJECTED, crate::park::REASON_TIMEOUT] {
        metrics::counter!(PARKED_RECIPIENTS, "reason" => reason).increment(0);
    }
    for result in [CACHE_HIT, CACHE_MISS] {
        metrics::counter!(ROUTE_CACHE, "cache" => CACHE_NODE_ADDR, "result" => result).increment(0);
    }
    for stage in [
        STAGE_FANOUT_FETCH,
        STAGE_FANOUT_PERSIST,
        STAGE_FANOUT_COMMIT,
        STAGE_HYDRATE,
        STAGE_PUSH,
    ] {
        for kind in ["timeout", "error"] {
            metrics::counter!(STAGE_ERRORS, "stage" => stage, "kind" => kind).increment(0);
        }
    }
    metrics::counter!(STAGE_TERMINAL, "stage" => STAGE_HYDRATE).increment(0);
    metrics::gauge!(ROUTE_STUCK_SECONDS).set(0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_the_go_names_alert_rules_read() {
        for (name, expected) in [
            (ROUTE_STUCK_SECONDS, "ws_route_stuck_seconds"),
            (PARKING_ENABLED, "ws_fanout_parking_enabled"),
            (PARKED_RECIPIENTS, "ws_fanout_parked_recipients_total"),
            (ROUTE_ABANDONED, "ws_route_abandoned_total"),
            (STAGE_ERRORS, "ws_stage_errors_total"),
            (OUTBOX_WRITES, "ws_fanout_outbox_writes_total"),
        ] {
            assert_eq!(name, expected);
        }
    }

    #[test]
    fn result_label_is_ok_or_error() {
        assert_eq!(result_label::<(), ()>(&Ok(())), "ok");
        assert_eq!(result_label::<(), ()>(&Err(())), "error");
    }
}
