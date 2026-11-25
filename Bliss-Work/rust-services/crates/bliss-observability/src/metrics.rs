//! Prometheus text exposition format 0.0.4, hand-rolled like the Go services do (no client
//! library), with the legacy metric names kept by the services that use it.
//!
//! Scope: counters and gauges, which is what the first services need. Labelled series and
//! histograms (sticky-svc's `http_request_duration_seconds`, `db_pool_*`) are added with sticky-svc,
//! when there is a real exposition to compare against.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

/// `Content-Type` of the exposition: what the Go services send.
pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4";

/// A monotonically increasing count.
#[derive(Debug, Default)]
pub struct Counter(AtomicU64);

impl Counter {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    pub fn inc(&self) {
        self.add(1);
    }

    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }

    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// An integer gauge (a timestamp, a queue depth).
#[derive(Debug, Default)]
pub struct Gauge(AtomicI64);

impl Gauge {
    pub const fn new() -> Self {
        Self(AtomicI64::new(0))
    }

    pub fn set(&self, v: i64) {
        self.0.store(v, Ordering::Relaxed);
    }

    pub fn get(&self) -> i64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// Builds an exposition: `# HELP`, `# TYPE`, then the sample, per metric, in call order.
#[derive(Debug, Default)]
pub struct Exposition {
    buf: String,
}

impl Exposition {
    pub fn new() -> Self {
        Self::default()
    }

    fn header(&mut self, name: &str, kind: &str, help: &str) {
        let _ = write!(
            self.buf,
            "# HELP {name} {}\n# TYPE {name} {kind}\n",
            escape_help(help)
        );
    }

    pub fn counter(&mut self, name: &str, help: &str, value: u64) -> &mut Self {
        self.header(name, "counter", help);
        let _ = writeln!(self.buf, "{name} {value}");
        self
    }

    pub fn gauge_int(&mut self, name: &str, help: &str, value: i64) -> &mut Self {
        self.header(name, "gauge", help);
        let _ = writeln!(self.buf, "{name} {value}");
        self
    }

    /// A gauge printed with a fixed number of decimals (Go's `%.3f`).
    pub fn gauge_fixed(
        &mut self,
        name: &str,
        help: &str,
        value: f64,
        decimals: usize,
    ) -> &mut Self {
        self.header(name, "gauge", help);
        let _ = writeln!(self.buf, "{name} {value:.decimals$}");
        self
    }

    pub fn finish(self) -> Vec<u8> {
        self.buf.into_bytes()
    }
}

/// `HELP` text escapes only backslash and newline (exposition format 0.0.4).
fn escape_help(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposition_has_the_layout_of_the_go_renderer() {
        let mut e = Exposition::new();
        e.counter("sticky_relay_sweeps_total", "Total sweep ticks run.", 7)
            .gauge_int(
                "sticky_relay_last_successful_sweep_timestamp_seconds",
                "Unix timestamp.",
                1_794_909_600,
            )
            .gauge_fixed(
                "sticky_relay_uptime_seconds",
                "Seconds since this process started.",
                12.3456,
                3,
            );
        assert_eq!(
            String::from_utf8(e.finish()).unwrap(),
            "# HELP sticky_relay_sweeps_total Total sweep ticks run.\n# TYPE sticky_relay_sweeps_total counter\nsticky_relay_sweeps_total 7\n\
             # HELP sticky_relay_last_successful_sweep_timestamp_seconds Unix timestamp.\n# TYPE sticky_relay_last_successful_sweep_timestamp_seconds gauge\nsticky_relay_last_successful_sweep_timestamp_seconds 1794909600\n\
             # HELP sticky_relay_uptime_seconds Seconds since this process started.\n# TYPE sticky_relay_uptime_seconds gauge\nsticky_relay_uptime_seconds 12.346\n"
        );
    }

    #[test]
    fn go_printf_fixed_rounds_like_rust() {
        // Go's %.3f and Rust's {:.3} both round the exact binary value half-to-even on the decimal
        // expansion; spot-check values that sit near a tie.
        for (v, want) in [
            (0.0, "0.000"),
            (1.0005, "1.000"),
            (2.0005, "2.001"),
            (0.0004, "0.000"),
            (59.9996, "60.000"),
            (1e7 + 0.123456, "10000000.123"),
        ] {
            assert_eq!(format!("{v:.3}"), want, "{v}");
        }
    }

    #[test]
    fn counters_are_thread_safe() {
        let c = std::sync::Arc::new(Counter::new());
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let c = c.clone();
                std::thread::spawn(move || (0..10_000).for_each(|_| c.inc()))
            })
            .collect();
        hs.into_iter().for_each(|h| h.join().unwrap());
        assert_eq!(c.get(), 80_000);
    }

    #[test]
    fn help_text_is_escaped() {
        let mut e = Exposition::new();
        e.counter("x_total", "a\\b\nc", 1);
        assert!(
            String::from_utf8(e.finish())
                .unwrap()
                .starts_with("# HELP x_total a\\\\b\\nc\n")
        );
    }
}
