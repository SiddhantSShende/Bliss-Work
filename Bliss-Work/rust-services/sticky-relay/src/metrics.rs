//! This process's counters as Prometheus text exposition 0.0.4, with the Go service's metric
//! names, help strings and layout (`internal/metrics/metrics.go`).
//!
//! sticky-relay serves no request traffic: it is a single-replica background sweeper, so what is
//! worth exposing is sweep-loop health.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use bliss_observability::metrics::{Counter, Exposition, Gauge};

pub struct Metrics {
    sweeps_total: Counter,
    fetch_failures_total: Counter,
    publish_failures_total: Counter,
    nudges_published_total: Counter,
    pins_claimed_total: Counter,
    last_success_unix: Gauge,
    started_at: Instant,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub fn new() -> Self {
        Self {
            sweeps_total: Counter::new(),
            fetch_failures_total: Counter::new(),
            publish_failures_total: Counter::new(),
            nudges_published_total: Counter::new(),
            pins_claimed_total: Counter::new(),
            last_success_unix: Gauge::new(),
            started_at: Instant::now(),
        }
    }

    pub fn record_sweep(&self) {
        self.sweeps_total.inc();
    }

    pub fn record_fetch_failure(&self) {
        self.fetch_failures_total.inc();
    }

    pub fn record_publish_failure(&self) {
        self.publish_failures_total.inc();
    }

    /// Non-positive counts are ignored, like the Go original.
    pub fn record_nudges_published(&self, n: usize) {
        if n > 0 {
            self.nudges_published_total.add(n as u64);
        }
    }

    pub fn record_pins_claimed(&self, n: usize) {
        if n > 0 {
            self.pins_claimed_total.add(n as u64);
        }
    }

    /// A sweep tick that reached the end without a fetch or publish failure (a no-op tick with
    /// nothing to do counts).
    pub fn record_success(&self) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        self.last_success_unix.set(secs);
    }

    /// The exposition body.
    pub fn render(&self) -> Vec<u8> {
        let mut e = Exposition::new();
        e.counter("sticky_relay_sweeps_total", "Total sweep ticks run.", self.sweeps_total.get())
            .counter("sticky_relay_fetch_failures_total", "Sweep ticks that failed fetching undelivered pins from sticky-svc.", self.fetch_failures_total.get())
            .counter("sticky_relay_publish_failures_total", "Sweep ticks that failed publishing refresh nudges to Kafka.", self.publish_failures_total.get())
            .counter("sticky_relay_nudges_published_total", "Total refresh nudges successfully published.", self.nudges_published_total.get())
            .counter("sticky_relay_pins_claimed_total", "Total undelivered pins claimed from sticky-svc (one delivery attempt spent each).", self.pins_claimed_total.get())
            .gauge_int(
                "sticky_relay_last_successful_sweep_timestamp_seconds",
                "Unix timestamp of the last sweep tick that completed without a fetch or publish failure. 0 if none yet.",
                self.last_success_unix.get(),
            )
            .gauge_fixed("sticky_relay_uptime_seconds", "Seconds since this process started.", self.started_at.elapsed().as_secs_f64(), 3);
        e.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_exposition_has_every_series_in_order_with_zeros() {
        let m = Metrics::new();
        let text = String::from_utf8(m.render()).unwrap();
        let names: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("# TYPE"))
            .map(|l| l.split(' ').nth(2).unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "sticky_relay_sweeps_total",
                "sticky_relay_fetch_failures_total",
                "sticky_relay_publish_failures_total",
                "sticky_relay_nudges_published_total",
                "sticky_relay_pins_claimed_total",
                "sticky_relay_last_successful_sweep_timestamp_seconds",
                "sticky_relay_uptime_seconds"
            ]
        );
        assert!(text.contains("sticky_relay_last_successful_sweep_timestamp_seconds 0\n"));
        assert!(text.contains("sticky_relay_sweeps_total 0\n"));
    }

    #[test]
    fn recording_moves_the_right_series() {
        let m = Metrics::new();
        m.record_sweep();
        m.record_sweep();
        m.record_fetch_failure();
        m.record_publish_failure();
        m.record_nudges_published(3);
        m.record_nudges_published(0);
        m.record_pins_claimed(7);
        m.record_success();
        let text = String::from_utf8(m.render()).unwrap();
        for want in [
            "sticky_relay_sweeps_total 2\n",
            "sticky_relay_fetch_failures_total 1\n",
            "sticky_relay_publish_failures_total 1\n",
            "sticky_relay_nudges_published_total 3\n",
            "sticky_relay_pins_claimed_total 7\n",
        ] {
            assert!(text.contains(want), "{want}\n{text}");
        }
        assert!(!text.contains("last_successful_sweep_timestamp_seconds 0\n"));
    }
}
