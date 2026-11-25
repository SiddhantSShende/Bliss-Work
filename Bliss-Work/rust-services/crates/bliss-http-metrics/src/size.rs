//! `http_request_size_bytes` and `http_response_size_bytes`: the two `summary` series that
//! prometheus-fastapi-instrumentator 8.0.2 `metrics.default()` registers next to `http_requests_total`.
//!
//! Legacy contract (read from the instrumentator's `metrics.default`, the version pinned in every Python
//! service's requirements.txt; the package is not installed on this host, so this is from the library source as
//! known, not re-read here):
//!
//! ```text
//! IN_SIZE  = Summary("http_request_size_bytes",  labelnames=("handler",))
//! OUT_SIZE = Summary("http_response_size_bytes", labelnames=("handler",))
//! IN_SIZE.labels(handler).observe(int(request.headers.get("Content-Length", 0)))
//! OUT_SIZE.labels(handler).observe(int(response.headers.get("Content-Length", 0)))   # 0 when no header
//! ```
//!
//! A prometheus_client `Summary` exposes exactly `<name>_count` and `<name>_sum` (no quantiles: the HELP text
//! says "No percentile calculated"), plus a `<name>_created` timestamp series. The `metrics` crate and its
//! Prometheus exporter cannot render that: a `metrics` histogram is exported either as `_bucket` series or as a
//! summary WITH quantile series (the quantile list may not be empty). So these two series are kept in a small
//! registry of their own and appended to the exporter output by [`crate::render`]; nothing else in this crate
//! changes.
//!
//! Nothing in the repo (alert rules, recording rules, dashboards under `infra/observability`) reads these two
//! series; they are exported only so a Rust service's `/metrics` carries the same series set as the Python one.
//!
//! NOT reproduced: the `_created` series (a process-start timestamp per label set). It is a gauge-like helper
//! prometheus_client adds to counters/histograms/summaries; no query in this repo uses it.
//!
//! `handler` has the same cardinality bound as the other series: the matched route template, `none` when no
//! route matched, so a client cannot mint label values.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock, PoisonError};

pub const REQUEST_SIZE_BYTES: &str = "http_request_size_bytes";
pub const RESPONSE_SIZE_BYTES: &str = "http_response_size_bytes";

/// HELP strings of the instrumentator, trailing space included (the library writes them that way).
const REQUEST_HELP: &str = "Content length of incoming requests by handler. Only value of header is respected. Otherwise ignored. No percentile calculated. ";
const RESPONSE_HELP: &str = "Content length of outgoing responses by handler. Only value of header is respected. Otherwise ignored. No percentile calculated. ";

#[derive(Default)]
struct Summaries {
    /// handler -> (count, sum of bytes)
    request: BTreeMap<String, (u64, u64)>,
    response: BTreeMap<String, (u64, u64)>,
}

fn registry() -> &'static Mutex<Summaries> {
    static REGISTRY: OnceLock<Mutex<Summaries>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Summaries::default()))
}

fn bump(map: &mut BTreeMap<String, (u64, u64)>, handler: &str, bytes: u64) {
    let entry = map.entry(handler.to_owned()).or_insert((0, 0));
    entry.0 = entry.0.saturating_add(1);
    entry.1 = entry.1.saturating_add(bytes);
}

/// One request/response pair for `handler`. Both summaries are observed on every request, as the
/// instrumentator does (a missing `Content-Length` is observed as 0, not skipped).
pub fn observe(handler: &str, request_bytes: u64, response_bytes: u64) {
    let mut summaries = registry().lock().unwrap_or_else(PoisonError::into_inner);
    bump(&mut summaries.request, handler, request_bytes);
    bump(&mut summaries.response, handler, response_bytes);
}

/// `int(headers.get("Content-Length", 0))` for a value that parses; anything else counts as 0.
/// (Python would raise on a non-numeric header; a negative number would be observed as negative. Neither is
/// reproduced: a hostile header must not be able to poison the sum.)
pub fn parse_content_length(value: Option<&str>) -> u64 {
    value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

/// Escape a label value as the Prometheus text format requires (`\`, `"`, newline).
fn escape_label(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out
}

fn render_one(
    out: &mut String,
    name: &str,
    help: &str,
    series: &BTreeMap<String, (u64, u64)>,
) {
    if series.is_empty() {
        return;
    }
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} summary");
    for (handler, (count, sum)) in series {
        let label = escape_label(handler);
        // prometheus_client prints float samples; integers with ".0" are the same numbers.
        let _ = writeln!(out, "{name}_count{{handler=\"{label}\"}} {count}.0");
        let _ = writeln!(out, "{name}_sum{{handler=\"{label}\"}} {sum}.0");
    }
}

/// The two summaries in Prometheus text exposition format, empty until the first request.
pub fn render_summaries() -> String {
    let summaries = registry().lock().unwrap_or_else(PoisonError::into_inner);
    let mut out = String::new();
    render_one(
        &mut out,
        REQUEST_SIZE_BYTES,
        REQUEST_HELP,
        &summaries.request,
    );
    render_one(
        &mut out,
        RESPONSE_SIZE_BYTES,
        RESPONSE_HELP,
        &summaries.response,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_length_parsing_defaults_to_zero() {
        assert_eq!(parse_content_length(None), 0);
        assert_eq!(parse_content_length(Some("123")), 123);
        assert_eq!(parse_content_length(Some(" 7 ")), 7);
        assert_eq!(parse_content_length(Some("-5")), 0);
        assert_eq!(parse_content_length(Some("abc")), 0);
    }

    #[test]
    fn rendering_is_a_two_series_summary_per_handler() {
        // The registry is process-global: use handler names no other test uses.
        observe("/size-test/{id}", 10, 200);
        observe("/size-test/{id}", 5, 0);
        let text = render_summaries();
        assert!(text.contains("# TYPE http_request_size_bytes summary\n"));
        assert!(text.contains("# TYPE http_response_size_bytes summary\n"));
        assert!(text.contains("http_request_size_bytes_count{handler=\"/size-test/{id}\"} 2.0\n"));
        assert!(text.contains("http_request_size_bytes_sum{handler=\"/size-test/{id}\"} 15.0\n"));
        assert!(text.contains("http_response_size_bytes_count{handler=\"/size-test/{id}\"} 2.0\n"));
        assert!(text.contains("http_response_size_bytes_sum{handler=\"/size-test/{id}\"} 200.0\n"));
        assert!(!text.contains("quantile"));
    }

    #[test]
    fn label_values_are_escaped() {
        assert_eq!(escape_label("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }
}
