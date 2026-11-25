//! Metrics.
//!
//! PARITY: the legacy worker has no Prometheus client and no listener (`infra/observability/prometheus.yml`:
//! "NOT SCRAPED: email-worker"; its dead-letters are watched through the `email-worker-dlq` topic offset). So
//! NO listener is started by default.
//!
//! ADDED (the shared stuck-consumer gauges): both consumers publish
//! `kafka_consumer_oldest_inflight_event_age_seconds` / `kafka_consumer_last_commit_timestamp_seconds`
//! (`bliss_kafka::stuck::StuckTracker`) so the `PythonConsumerStuckOnOneEvent` alert can see them. Gauges are
//! only visible if something serves them, so an OPT-IN exporter starts when `METRICS_PORT` is set
//! (`GET /metrics` on that port; nothing else). Scraping it needs a prometheus job (not in this tree's scope).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::net::SocketAddr;

use bliss_config::Env;

/// Start the opt-in exporter. `Ok(false)` = not requested (legacy parity).
pub fn install_if_requested(env: &Env) -> Result<bool, String> {
    let Some(raw) = env.get_ci("METRICS_PORT").filter(|v| !v.is_empty()) else {
        return Ok(false);
    };
    let port: u16 = raw
        .parse()
        .map_err(|_| "METRICS_PORT is not a valid port".to_owned())?;
    metrics_exporter_prometheus::PrometheusBuilder::new()
        .with_http_listener(SocketAddr::from(([0, 0, 0, 0], port)))
        .install()
        .map_err(|e| format!("metrics exporter: {e}"))?;
    tracing::info!(port, "metrics_exporter_started");
    Ok(true)
}

/// `StuckTracker` labels are `&'static str`; the group names are configuration, so leak the two small strings
/// once at startup.
pub fn static_str(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}
