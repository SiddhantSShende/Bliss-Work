//! `http_request_size_bytes` / `http_response_size_bytes`: the two `summary` series that
//! prometheus-fastapi-instrumentator `metrics.default()` registers next to `http_requests_total`.
//!
//! SERVICE-LOCAL STOPGAP. The shared `bliss-http-metrics` crate cannot render a Prometheus `summary` with only
//! `_count`/`_sum` (the `metrics` exporter renders histograms or quantile summaries), so this module keeps a tiny
//! registry of its own and appends its text to `/metrics`. When the shared crate provides the series (spec in
//! `docs/migration/rust/sticky-svc-migration.md (section "Merged record: sticky-svc REQUESTS (for the lead)")`), delete this module and the two call sites (`main.rs` layer, `app.rs::metrics`).
//!
//! Legacy contract (instrumentator `metrics.default`):
//!
//! ```text
//! IN_SIZE.labels(handler).observe(int(request.headers.get("Content-Length", 0)))
//! OUT_SIZE.labels(handler).observe(int(response.headers.get("Content-Length", 0)))   # 0 when absent
//! ```
//!
//! `prometheus_client` renders a Summary as `_count` and `_sum` (plus a `_created` gauge, not reproduced; nothing in
//! the repo reads it). `handler` is the matched route template, `none` when no route matched (same bound as the other
//! series). An axum `Json`/`String` response has no `Content-Length` header yet at middleware time (hyper adds it
//! later), so the exact body size hint is used when the header is absent: that is what Starlette's header would carry.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock, PoisonError};

use axum::body::Body;
use axum::extract::MatchedPath;
use axum::http::{Request, header};
use axum::middleware::Next;
use axum::response::Response;
use http_body::Body as _;

pub const REQUEST_SIZE_BYTES: &str = "http_request_size_bytes";
pub const RESPONSE_SIZE_BYTES: &str = "http_response_size_bytes";

const REQUEST_HELP: &str = "Content length of incoming requests by handler. Only value of header is respected. Otherwise ignored. No percentile calculated. ";
const RESPONSE_HELP: &str = "Content length of outgoing responses by handler. Only value of header is respected. Otherwise ignored. No percentile calculated. ";

type Series = BTreeMap<String, (u64, u64)>;

#[derive(Default)]
struct Summaries {
    request: Series,
    response: Series,
}

fn registry() -> &'static Mutex<Summaries> {
    static REGISTRY: OnceLock<Mutex<Summaries>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Summaries::default()))
}

fn bump(map: &mut Series, handler: &str, bytes: u64) {
    let entry = map.entry(handler.to_owned()).or_insert((0, 0));
    entry.0 = entry.0.saturating_add(1);
    entry.1 = entry.1.saturating_add(bytes);
}

/// One request/response pair for `handler`; both summaries are observed on every request (absent length = 0).
pub fn observe(handler: &str, request_bytes: u64, response_bytes: u64) {
    let mut summaries = registry().lock().unwrap_or_else(PoisonError::into_inner);
    bump(&mut summaries.request, handler, request_bytes);
    bump(&mut summaries.response, handler, response_bytes);
}

/// `int(Content-Length)` for a numeric value; anything else counts as 0 (a hostile header must not poison the sum).
pub fn parse_content_length(value: Option<&str>) -> u64 {
    value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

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

fn render_one(out: &mut String, name: &str, help: &str, series: &Series) {
    if series.is_empty() {
        return;
    }
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} summary");
    for (handler, (count, sum)) in series {
        let label = escape_label(handler);
        let _ = writeln!(out, "{name}_count{{handler=\"{label}\"}} {count}.0");
        let _ = writeln!(out, "{name}_sum{{handler=\"{label}\"}} {sum}.0");
    }
}

/// The two summaries in Prometheus text format; empty until the first request.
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

/// Outermost-layer middleware (apply with `.layer(from_fn(http_size::track))` AFTER `bliss_http_metrics::instrument`).
pub async fn track(request: Request<Body>, next: Next) -> Response {
    let handler = request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "none".to_owned(), |path| path.as_str().to_owned());
    let request_bytes = parse_content_length(
        request
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()),
    );
    let response = next.run(request).await;
    let response_bytes = match response
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
    {
        Some(raw) => parse_content_length(Some(raw)),
        None => response.body().size_hint().exact().unwrap_or(0),
    };
    observe(&handler, request_bytes, response_bytes);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_length_parsing_defaults_to_zero() {
        assert_eq!(parse_content_length(None), 0);
        assert_eq!(parse_content_length(Some("123")), 123);
        assert_eq!(parse_content_length(Some("-5")), 0);
        assert_eq!(parse_content_length(Some("abc")), 0);
    }

    #[test]
    fn rendering_is_count_and_sum_only() {
        observe("/size-test/{id}", 10, 200);
        observe("/size-test/{id}", 5, 0);
        let text = render_summaries();
        assert!(text.contains("# TYPE http_request_size_bytes summary\n"));
        assert!(text.contains("http_request_size_bytes_count{handler=\"/size-test/{id}\"} 2.0\n"));
        assert!(text.contains("http_request_size_bytes_sum{handler=\"/size-test/{id}\"} 15.0\n"));
        assert!(text.contains("http_response_size_bytes_sum{handler=\"/size-test/{id}\"} 200.0\n"));
        assert!(!text.contains("quantile"));
    }
}
