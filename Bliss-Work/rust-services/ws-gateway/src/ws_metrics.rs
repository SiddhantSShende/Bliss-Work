//! ws-gateway Prometheus metrics, the port of `services/ws-gateway/internal/metrics/metrics.go`: the `ws_*`
//! series that `infra/observability` alerts and dashboards read, with the same names, labels and buckets.
//!
//! Only the series the ported modules emit have helpers here; the rest of the Go catalogue is added with the
//! Go code that feeds it (fan-out consumer, presence, renewal, ...). Each helper is a thin wrapper so a metric
//! name is spelled once.
//!
//! * [`install_recorder`] installs the recorder with every histogram's buckets (without them the exporter would
//!   render summaries, and `ws_redis_op_duration_seconds_bucket` would never exist for the WSGatewayRedisSlow
//!   alert).
//! * [`preinit`] creates the label combinations the Go service pre-creates, so a dashboard shows a flat zero
//!   rather than "no data" before the first occurrence.
//!
//! STATUS: written without a compiler; never compiled or executed.

use metrics_exporter_prometheus::{BuildError, Matcher, PrometheusHandle};

pub const STAGE_FANOUT_FETCH: &str = "fanout_fetch";
pub const STAGE_FANOUT_PERSIST: &str = "fanout_persist";
pub const STAGE_FANOUT_COMMIT: &str = "fanout_commit";
pub const STAGE_ACK_POST: &str = "ack_post";
pub const STAGE_HYDRATE: &str = "hydrate";
pub const STAGE_HELLO: &str = "hello";
pub const STAGE_FRAME: &str = "frame_handler";
pub const STAGE_PUSH: &str = "push";

pub const STAGE_ERRORS_TOTAL: &str = "ws_stage_errors_total";
pub const STAGE_TERMINAL_TOTAL: &str = "ws_stage_terminal_failures_total";
pub const FRAMES_REJECTED_TOTAL: &str = "ws_frames_rejected_total";
pub const FRAME_ABUSE_CLOSES_TOTAL: &str = "ws_frame_abuse_closes_total";
pub const HELLO_DURATION_SECONDS: &str = "ws_hello_duration_seconds";
pub const ACK_POST_DURATION_SECONDS: &str = "ws_ack_post_duration_seconds";
pub const REPLAY_OUTCOMES_TOTAL: &str = "ws_replay_outcomes_total";
pub const CONNECTIONS_REJECTED_TOTAL: &str = "ws_connections_rejected_total";
pub const CONNECTIONS_SHED_TOTAL: &str = "ws_connections_shed_total";
pub const SEND_BUFFER_DEPTH: &str = "ws_send_buffer_depth";
pub const TURN_CREDENTIALS_TOTAL: &str = "ws_turn_credentials_total";
pub const TOKEN_RENEW_LEAD_SECONDS: &str = "ws_token_renew_lead_seconds";
pub const AUTHZ_ANNOUNCEMENT_CLOSES_TOTAL: &str = "ws_authz_announcement_closes_total";
pub const REPLAY_TRUNCATED_TOTAL: &str = "ws_replay_truncated_total";
pub const NODE_FANOUT_REQUESTS_TOTAL: &str = "ws_node_fanout_requests_total";
pub const NODE_FANOUT_RECIPIENTS_TOTAL: &str = "ws_node_fanout_recipients_total";
pub const NODE_FANOUT_UNROUTABLE_TOTAL: &str = "ws_node_fanout_unroutable_total";
pub const PRESENCE_OFFLINE_TOTAL: &str = "ws_presence_offline_total";
pub const PRESENCE_TRANSITIONS_TOTAL: &str = "ws_presence_transitions_total";
pub const PRESENCE_SNAPSHOT_READS_TOTAL: &str = "ws_presence_snapshot_reads_total";
pub const TOKEN_RENEW_REQUESTS_TOTAL: &str = "ws_token_renew_requests_total";
pub const TOKEN_RENEWALS_TOTAL: &str = "ws_token_renewals_total";
pub const TOKEN_EXPIRY_CLOSES_TOTAL: &str = "ws_token_expiry_closes_total";
pub const AUTHZ_CLOSES_TOTAL: &str = "ws_authz_closes_total";
pub const REDIS_OP_DURATION_SECONDS: &str = "ws_redis_op_duration_seconds";
pub const FANOUT_EVENT_AGE_SECONDS: &str = "ws_fanout_event_age_seconds";
pub const FANOUT_DELIVERY_LATENCY_SECONDS: &str = "ws_fanout_delivery_latency_seconds";
pub const PRESENCE_EVENT_RECIPIENTS: &str = "ws_presence_event_recipients";

/// `turn` label values of `ws_turn_credentials_total`.
pub const TURN_OFFERED: &str = "offered";
pub const TURN_UNAVAILABLE: &str = "unavailable";

/// `outcome` label values of `ws_replay_outcomes_total`.
pub const REPLAY_OUTCOMES: [&str; 6] = [
    "ok",
    "unavailable",
    "auth",
    "bad_request",
    "too_soon",
    "cancelled",
];

const SEND_BUFFER_BUCKETS: [f64; 12] = [
    0.0, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 48.0, 64.0, 128.0, 256.0, 512.0,
];
const REDIS_OP_BUCKETS: [f64; 11] = [
    0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0,
];
const EVENT_AGE_BUCKETS: [f64; 12] = [
    0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 15.0, 60.0, 300.0, 1800.0,
];
const DELIVERY_LATENCY_BUCKETS: [f64; 11] = [
    0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 15.0, 60.0, 300.0,
];
const ACK_POST_BUCKETS: [f64; 8] = [0.005, 0.025, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0];
const HELLO_BUCKETS: [f64; 10] = [0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0];
const PRESENCE_RECIPIENT_BUCKETS: [f64; 8] =
    [1.0, 5.0, 25.0, 100.0, 500.0, 2000.0, 10000.0, 50000.0];

/// Install the global recorder with the request-duration buckets and every `ws_*` histogram's buckets.
pub fn install_recorder() -> Result<PrometheusHandle, BuildError> {
    let mut builder = bliss_http_metrics::go::builder()?;
    for (name, buckets) in [
        (SEND_BUFFER_DEPTH, &SEND_BUFFER_BUCKETS[..]),
        (REDIS_OP_DURATION_SECONDS, &REDIS_OP_BUCKETS[..]),
        (FANOUT_EVENT_AGE_SECONDS, &EVENT_AGE_BUCKETS[..]),
        (
            FANOUT_DELIVERY_LATENCY_SECONDS,
            &DELIVERY_LATENCY_BUCKETS[..],
        ),
        (ACK_POST_DURATION_SECONDS, &ACK_POST_BUCKETS[..]),
        (HELLO_DURATION_SECONDS, &HELLO_BUCKETS[..]),
        (PRESENCE_EVENT_RECIPIENTS, &PRESENCE_RECIPIENT_BUCKETS[..]),
    ] {
        builder = builder.set_buckets_for_metric(Matcher::Full(name.to_owned()), buckets)?;
    }
    builder.install_recorder()
}

/// Create the label combinations that matter at zero (the subset whose Go feeders are ported).
pub fn preinit() {
    for reason in ["node", "per_user"] {
        metrics::counter!(CONNECTIONS_REJECTED_TOTAL, "reason" => reason).absolute(0);
    }
    for outcome in REPLAY_OUTCOMES {
        metrics::counter!(REPLAY_OUTCOMES_TOTAL, "outcome" => outcome).absolute(0);
    }
    for reason in [
        "binary",
        "malformed",
        "oversize",
        "rate_limited",
        "duplicate",
        "queue_full",
        "user_hello_budget",
    ] {
        metrics::counter!(FRAMES_REJECTED_TOTAL, "reason" => reason).absolute(0);
    }
    for stage in [
        STAGE_FANOUT_FETCH,
        STAGE_FANOUT_PERSIST,
        STAGE_FANOUT_COMMIT,
        STAGE_ACK_POST,
        STAGE_HYDRATE,
        STAGE_HELLO,
        STAGE_FRAME,
        STAGE_PUSH,
    ] {
        for kind in ["timeout", "error"] {
            metrics::counter!(STAGE_ERRORS_TOTAL, "stage" => stage, "kind" => kind).absolute(0);
        }
    }
    for stage in [STAGE_ACK_POST, STAGE_HYDRATE] {
        metrics::counter!(STAGE_TERMINAL_TOTAL, "stage" => stage).absolute(0);
    }
    for turn in [TURN_OFFERED, TURN_UNAVAILABLE] {
        metrics::counter!(TURN_CREDENTIALS_TOTAL, "turn" => turn).absolute(0);
    }
    metrics::counter!(FRAME_ABUSE_CLOSES_TOTAL).absolute(0);
    metrics::counter!(TOKEN_RENEW_REQUESTS_TOTAL).absolute(0);
    metrics::counter!(CONNECTIONS_SHED_TOTAL).absolute(0);
    // `ws_connections` exists from the first scrape (Go: a gauge function over the hub).
    metrics::gauge!("ws_connections").set(0.0);
    metrics::counter!(AUTHZ_ANNOUNCEMENT_CLOSES_TOTAL).absolute(0);
    metrics::counter!(REPLAY_TRUNCATED_TOTAL).absolute(0);
    metrics::counter!(NODE_FANOUT_UNROUTABLE_TOTAL).absolute(0);
    for result in ["ok", "error"] {
        metrics::counter!(NODE_FANOUT_REQUESTS_TOTAL, "result" => result).absolute(0);
    }
    for location in ["local", "remote"] {
        metrics::counter!(NODE_FANOUT_RECIPIENTS_TOTAL, "where" => location).absolute(0);
    }
    for outcome in ["broadcast", "suppressed"] {
        metrics::counter!(PRESENCE_OFFLINE_TOTAL, "outcome" => outcome).absolute(0);
    }
    for outcome in ["sent", "coalesced", "lookup_failed"] {
        metrics::counter!(PRESENCE_TRANSITIONS_TOTAL, "outcome" => outcome).absolute(0);
    }
    for result in ["hit", "miss", "shared", "uncached"] {
        metrics::counter!(PRESENCE_SNAPSHOT_READS_TOTAL, "result" => result).absolute(0);
    }
    metrics::counter!(TOKEN_EXPIRY_CLOSES_TOTAL).absolute(0);
    for result in [
        "success",
        "invalid",
        "identity_mismatch",
        "session_mismatch",
        "authorization_changed",
    ] {
        metrics::counter!(TOKEN_RENEWALS_TOTAL, "result" => result).absolute(0);
    }
}

/// Sockets closed at once by an `authz:changed` announcement (the fast path), as opposed to the ping-tick
/// backstop counted in `ws_authz_closes_total`.
pub fn authz_announcement_closes(count: u64) {
    metrics::counter!(AUTHZ_ANNOUNCEMENT_CLOSES_TOTAL).increment(count);
}

/// A replay whose cursor was older than anything the outbox still holds: the client was sent the most recent
/// part and told `truncated: true`.
pub fn replay_truncated() {
    metrics::counter!(REPLAY_TRUNCATED_TOTAL).increment(1);
}

/// A socket dropped for being too slow to drain its outbound buffer.
pub fn connection_shed() {
    metrics::counter!(CONNECTIONS_SHED_TOTAL).increment(1);
}

/// Queued messages on a connection's outbound buffer at enqueue time.
pub fn send_buffer_depth(depth: f64) {
    metrics::histogram!(SEND_BUFFER_DEPTH).record(depth);
}

/// Peer fan-out recipients by where they were served: `local` (in-process) or `remote` (pushed to a peer).
pub fn node_fanout_recipients(location: &'static str, count: u64) {
    metrics::counter!(NODE_FANOUT_RECIPIENTS_TOTAL, "where" => location).increment(count);
}

/// Recipients reachable nowhere: no socket here and no registered node holding them. On a fleet with no
/// advertised address this is EVERY non-local recipient, and this counter is the only thing that says so.
pub fn node_fanout_unroutable(count: u64) {
    metrics::counter!(NODE_FANOUT_UNROUTABLE_TOTAL).increment(count);
}

/// One per-node peer push, by result (`ok`|`error`).
pub fn node_fanout_request(result: &'static str) {
    metrics::counter!(NODE_FANOUT_REQUESTS_TOTAL, "result" => result).increment(1);
}

/// What became of a deferred `presence.offline`: `broadcast` (the person stayed away for the whole grace
/// period) or `suppressed` (they reconnected within it: a flap that no longer reaches anybody).
pub fn presence_offline(outcome: &'static str) {
    metrics::counter!(PRESENCE_OFFLINE_TOTAL, "outcome" => outcome).increment(1);
}

/// What became of presence transitions: `sent`, `coalesced` (merged into a later one) or `lookup_failed`.
pub fn presence_transition(outcome: &'static str, count: u64) {
    metrics::counter!(PRESENCE_TRANSITIONS_TOTAL, "outcome" => outcome).increment(count);
}

pub fn presence_recipients(audience: f64) {
    metrics::histogram!(PRESENCE_EVENT_RECIPIENTS).record(audience);
}

/// How a hello's snapshot was served: `hit`, `miss`, `shared` (joined a concurrent read) or `uncached`.
pub fn presence_snapshot_read(result: &'static str) {
    metrics::counter!(PRESENCE_SNAPSHOT_READS_TOTAL, "result" => result).increment(1);
}

/// A server-initiated `token.refresh.required` nudge (roughly one per live socket per token lifetime is
/// healthy).
pub fn token_renew_request() {
    metrics::counter!(TOKEN_RENEW_REQUESTS_TOTAL).increment(1);
}

/// An `auth.renew` outcome: `success` or a failure reason.
pub fn token_renewal(result: &'static str) {
    metrics::counter!(TOKEN_RENEWALS_TOTAL, "result" => result).increment(1);
}

/// A socket closed because its token expired un-renewed; a sustained non-zero rate means clients are not
/// answering the renewal request.
pub fn token_expiry_close() {
    metrics::counter!(TOKEN_EXPIRY_CLOSES_TOTAL).increment(1);
}

/// A socket closed because the holder's authorization changed (`stale_authorization`) or could not be vouched
/// for with Redis down (`authorization_unavailable`).
pub fn authz_close(reason: &str) {
    metrics::counter!(AUTHZ_CLOSES_TOTAL, "reason" => reason.to_owned()).increment(1);
}

/// One failed attempt at a pipeline stage; a deadline or network timeout is `timeout`, anything else `error`.
pub fn stage_error(stage: &'static str, timeout: bool) {
    let kind = if timeout { "timeout" } else { "error" };
    metrics::counter!(STAGE_ERRORS_TOTAL, "stage" => stage, "kind" => kind).increment(1);
}

/// Work a stage gave up on for good: every increment is a delivery that did not happen.
pub fn stage_terminal(stage: &'static str) {
    metrics::counter!(STAGE_TERMINAL_TOTAL, "stage" => stage).increment(1);
}

pub fn frame_rejected(reason: &'static str) {
    metrics::counter!(FRAMES_REJECTED_TOTAL, "reason" => reason).increment(1);
}

pub fn frame_abuse_close() {
    metrics::counter!(FRAME_ABUSE_CLOSES_TOTAL).increment(1);
}

pub fn replay_outcome(outcome: &'static str) {
    metrics::counter!(REPLAY_OUTCOMES_TOTAL, "outcome" => outcome).increment(1);
}

pub fn hello_duration(seconds: f64) {
    metrics::histogram!(HELLO_DURATION_SECONDS).record(seconds);
}

pub fn ack_post_duration(seconds: f64) {
    metrics::histogram!(ACK_POST_DURATION_SECONDS).record(seconds);
}

pub fn turn_credentials(outcome: &'static str) {
    metrics::counter!(TURN_CREDENTIALS_TOTAL, "turn" => outcome).increment(1);
}

pub fn connection_rejected(reason: &'static str) {
    metrics::counter!(CONNECTIONS_REJECTED_TOTAL, "reason" => reason).increment(1);
}

pub fn token_renew_lead(seconds: f64) {
    metrics::gauge!(TOKEN_RENEW_LEAD_SECONDS).set(seconds);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_histogram_bucket_list_is_sorted() {
        for buckets in [
            &SEND_BUFFER_BUCKETS[..],
            &REDIS_OP_BUCKETS[..],
            &EVENT_AGE_BUCKETS[..],
            &DELIVERY_LATENCY_BUCKETS[..],
            &ACK_POST_BUCKETS[..],
            &HELLO_BUCKETS[..],
            &PRESENCE_RECIPIENT_BUCKETS[..],
        ] {
            assert!(buckets.windows(2).all(|pair| pair[0] < pair[1]));
        }
    }

    #[test]
    fn the_names_are_the_go_series_the_alerts_read() {
        assert_eq!(STAGE_ERRORS_TOTAL, "ws_stage_errors_total");
        assert_eq!(STAGE_TERMINAL_TOTAL, "ws_stage_terminal_failures_total");
        assert_eq!(FRAMES_REJECTED_TOTAL, "ws_frames_rejected_total");
        assert_eq!(REPLAY_OUTCOMES_TOTAL, "ws_replay_outcomes_total");
        assert_eq!(REDIS_OP_DURATION_SECONDS, "ws_redis_op_duration_seconds");
        assert_eq!(REPLAY_OUTCOMES.len(), 6);
    }
}
