//! In-process counters exposed as Prometheus text exposition format 0.0.4.
//!
//! Hand-rolled on purpose, exactly like the original: the metric names, label
//! order, bucket labels and number formatting are a contract with the existing
//! scrape config and dashboards, and a metrics library would render them
//! differently. Only counts, codes and durations are recorded — never a filename,
//! document text, or anything from the converted bytes.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use crate::pyquirks::py_float_repr;

/// Bucket upper bounds in seconds and their `le` labels (Python's `str()` of the
/// original tuple `(0.5, 1, 2, 5, 10, 15, 30, 60, 90, inf)`).
const BUCKETS: [(f64, &str); 10] = [
    (0.5, "0.5"),
    (1.0, "1"),
    (2.0, "2"),
    (5.0, "5"),
    (10.0, "10"),
    (15.0, "15"),
    (30.0, "30"),
    (60.0, "60"),
    (90.0, "90"),
    (f64::INFINITY, "+Inf"),
];

#[derive(Default)]
struct Hist {
    buckets: [u64; 10],
    sum: f64,
    count: u64,
}

#[derive(Default)]
struct Inner {
    requests: BTreeMap<(String, String), u64>,
    hist: BTreeMap<String, Hist>,
    in_progress: i64,
}

pub struct Metrics {
    inner: Mutex<Inner>,
    started: Instant,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            started: Instant::now(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic elsewhere must not take the metrics page down with it.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn record_request(&self, kind: &str, result: &str, duration_seconds: f64) {
        let mut g = self.lock();
        *g.requests
            .entry((kind.to_owned(), result.to_owned()))
            .or_insert(0) += 1;
        let h = g.hist.entry(kind.to_owned()).or_default();
        for (i, (upper, _)) in BUCKETS.iter().enumerate() {
            if duration_seconds <= *upper {
                h.buckets[i] += 1; // cumulative, as Prometheus histograms are
            }
        }
        h.sum += duration_seconds;
        h.count += 1;
    }

    pub fn mark_in_progress(&self, delta: i64) {
        self.lock().in_progress += delta;
    }

    pub fn render(&self) -> String {
        self.render_with_uptime(self.started.elapsed().as_secs_f64())
    }

    pub fn render_with_uptime(&self, uptime_seconds: f64) -> String {
        let mut o = String::new();
        o.push_str("# HELP doc_converter_requests_total Total convert requests, by document kind and result code.\n");
        o.push_str("# TYPE doc_converter_requests_total counter\n");
        o.push_str("# HELP doc_converter_jobs_in_progress Convert jobs currently holding a concurrency slot.\n");
        o.push_str("# TYPE doc_converter_jobs_in_progress gauge\n");
        o.push_str("# HELP doc_converter_request_duration_seconds Convert job wall-clock duration, by document kind.\n");
        o.push_str("# TYPE doc_converter_request_duration_seconds histogram\n");
        o.push_str("# HELP doc_converter_uptime_seconds Seconds since this process started.\n");
        o.push_str("# TYPE doc_converter_uptime_seconds gauge\n");

        let g = self.lock();
        for ((kind, result), count) in &g.requests {
            let _ = writeln!(
                o,
                "doc_converter_requests_total{{kind=\"{kind}\",result=\"{result}\"}} {count}"
            );
        }
        let _ = writeln!(o, "doc_converter_jobs_in_progress {}", g.in_progress);
        for (kind, h) in &g.hist {
            for ((_, le), count) in BUCKETS.iter().zip(h.buckets) {
                let _ = writeln!(
                    o,
                    "doc_converter_request_duration_seconds_bucket{{kind=\"{kind}\",le=\"{le}\"}} {count}"
                );
            }
            let _ = writeln!(
                o,
                "doc_converter_request_duration_seconds_sum{{kind=\"{kind}\"}} {}",
                py_float_repr(h.sum)
            );
            let _ = writeln!(
                o,
                "doc_converter_request_duration_seconds_count{{kind=\"{kind}\"}} {}",
                h.count
            );
        }
        let _ = writeln!(o, "doc_converter_uptime_seconds {uptime_seconds:.3}");
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_registry_renders_only_headers_gauge_and_uptime() {
        let out = Metrics::new().render_with_uptime(1.5);
        assert!(
            out.ends_with("doc_converter_jobs_in_progress 0\ndoc_converter_uptime_seconds 1.500\n"),
            "{out}"
        );
        assert!(!out.contains("requests_total{"));
    }

    #[test]
    fn counters_buckets_sum_and_count_for_known_observations() {
        let m = Metrics::new();
        m.record_request("docx", "ok", 0.3);
        m.record_request("docx", "ok", 4.0);
        m.record_request("docx", "limit", 100.0);
        m.record_request("xls", "busy", 0.0);
        m.mark_in_progress(1);
        let out = m.render_with_uptime(0.0);
        for want in [
            "doc_converter_requests_total{kind=\"docx\",result=\"limit\"} 1",
            "doc_converter_requests_total{kind=\"docx\",result=\"ok\"} 2",
            "doc_converter_requests_total{kind=\"xls\",result=\"busy\"} 1",
            "doc_converter_jobs_in_progress 1",
            "doc_converter_request_duration_seconds_bucket{kind=\"docx\",le=\"0.5\"} 1",
            "doc_converter_request_duration_seconds_bucket{kind=\"docx\",le=\"5\"} 2",
            "doc_converter_request_duration_seconds_bucket{kind=\"docx\",le=\"90\"} 2",
            "doc_converter_request_duration_seconds_bucket{kind=\"docx\",le=\"+Inf\"} 3",
            "doc_converter_request_duration_seconds_sum{kind=\"docx\"} 104.3",
            "doc_converter_request_duration_seconds_count{kind=\"docx\"} 3",
            "doc_converter_request_duration_seconds_bucket{kind=\"xls\",le=\"0.5\"} 1",
            "doc_converter_request_duration_seconds_sum{kind=\"xls\"} 0.0",
        ] {
            assert!(
                out.lines().any(|l| l == want),
                "missing `{want}` in:\n{out}"
            );
        }
    }

    #[test]
    fn series_are_sorted_by_kind_then_result() {
        let m = Metrics::new();
        for (k, r) in [
            ("xlsx", "ok"),
            ("doc", "unsupported"),
            ("doc", "ok"),
            ("docx", "ok"),
        ] {
            m.record_request(k, r, 1.0);
        }
        let order: Vec<_> = m
            .render_with_uptime(0.0)
            .lines()
            .filter(|l| l.starts_with("doc_converter_requests_total{"))
            .map(|l| l.split('}').next().unwrap().to_owned())
            .collect();
        assert_eq!(
            order,
            [
                "doc_converter_requests_total{kind=\"doc\",result=\"ok\"",
                "doc_converter_requests_total{kind=\"doc\",result=\"unsupported\"",
                "doc_converter_requests_total{kind=\"docx\",result=\"ok\"",
                "doc_converter_requests_total{kind=\"xlsx\",result=\"ok\""
            ]
        );
    }

    #[test]
    fn the_legacy_golden_has_the_same_shape_line_for_line() {
        // Golden captured from the running Python service: every line must be one
        // this renderer can produce (names, labels, bucket set), whatever the values.
        let golden = include_str!("../tests/parity/golden/python-metrics.txt");
        let m = Metrics::new();
        for (k, r, d) in [
            ("doc", "ok", 1.0),
            ("docx", "ok", 1.0),
            ("ppt", "ok", 1.0),
            ("pptx", "ok", 1.0),
            ("xls", "ok", 1.0),
            ("xlsx", "ok", 1.0),
        ] {
            m.record_request(k, r, d);
        }
        let ours = m.render_with_uptime(0.0);
        let shape = |s: &str| -> Vec<String> {
            s.lines()
                .filter(|l| {
                    l.starts_with('#')
                        || l.contains("_bucket{")
                        || l.contains("_sum{")
                        || l.contains("_count{")
                        || l.contains("jobs_in_progress")
                })
                .map(|l| {
                    if l.starts_with('#') {
                        l.to_owned()
                    } else {
                        l.rsplit_once(' ').map_or(l, |(a, _)| a).to_owned()
                    }
                })
                .collect()
        };
        assert_eq!(shape(&ours), shape(golden));
    }
}
