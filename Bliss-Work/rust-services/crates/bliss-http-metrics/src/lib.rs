//! HTTP RED metrics for the Rust services, matching what the Python services expose through
//! `Instrumentator(should_group_status_codes=False)` (prometheus-fastapi-instrumentator).
//!
//! Nine Prometheus alert expressions read `http_requests_total`; a Rust service that does not publish it
//! silently drops out of every one of them. So the legacy names are kept:
//!
//! * `http_requests_total{handler,method,status}`: the exact numeric status (so credential stuffing, 401,
//!   stays distinguishable from rate limiting, 429).
//! * `http_request_duration_seconds{handler,method}`: histogram, buckets 0.1 / 0.5 / 1.
//! * `http_request_duration_highr_seconds`: label-free histogram with the instrumentator's high-resolution
//!   buckets.
//! * `http_requests_inprogress{handler,method}`: gauge.
//!
//! `handler` is the matched route TEMPLATE (`/api/v1/sticky/pins/{task_id}`), never the concrete path, so the
//! label set stays bounded; a request that matched no route is `none`, as in the instrumentator.
//!
//! NOT ported: `http_request_size_bytes` / `http_response_size_bytes` summaries (no alert reads them).
//!
//! WIRING. Call [`instrument`] LAST, after every other `.layer(..)`, so it is the OUTERMOST layer:
//! ```ignore
//! let app = router(state).layer(auth).layer(rate_limit).layer(cors);
//! let app = bliss_http_metrics::instrument(app);
//! ```
//! In axum 0.8 the router sets `MatchedPath` before a route's layer stack runs and `Router::layer` also wraps
//! the fallback, so one outermost layer sees the route template of every matched request, `none` for an
//! unmatched one, and the 401 / 429 / 413 answered by the auth, rate-limit and body-size middleware. (A
//! `route_layer` placed inside those middlewares would silently miss exactly the responses the
//! credential-stuffing and rate-limit alerts count.) Install the recorder with [`install_recorder`], which
//! sets the histogram buckets (without them the Prometheus exporter would render summaries).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Instant;

use axum::body::Body;
use axum::extract::MatchedPath;
use axum::http::Request;
use axum::middleware::Next;
use axum::response::Response;
use metrics_exporter_prometheus::{BuildError, Matcher, PrometheusBuilder, PrometheusHandle};

pub const REQUESTS_TOTAL: &str = "http_requests_total";
pub const DURATION_SECONDS: &str = "http_request_duration_seconds";
pub const DURATION_HIGHR_SECONDS: &str = "http_request_duration_highr_seconds";
pub const IN_PROGRESS: &str = "http_requests_inprogress";

/// `Instrumentator` defaults.
pub const DURATION_BUCKETS: [f64; 3] = [0.1, 0.5, 1.0];
pub const DURATION_HIGHR_BUCKETS: [f64; 21] = [
    0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 4.5, 5.0,
    7.5, 10.0, 30.0, 60.0,
];

/// Install the global recorder with the instrumentator's histogram buckets.
pub fn install_recorder() -> Result<PrometheusHandle, BuildError> {
    builder()?.install_recorder()
}

/// The configured builder, for callers that need more than the default install.
pub fn builder() -> Result<PrometheusBuilder, BuildError> {
    PrometheusBuilder::new()
        .set_buckets_for_metric(
            Matcher::Full(DURATION_SECONDS.to_owned()),
            &DURATION_BUCKETS,
        )?
        .set_buckets_for_metric(
            Matcher::Full(DURATION_HIGHR_SECONDS.to_owned()),
            &DURATION_HIGHR_BUCKETS,
        )
}

/// The `handler` label of a request: its route template, or `none`.
fn handler_label(request: &Request<Body>) -> String {
    request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "none".to_owned(), |path| path.as_str().to_owned())
}

/// Wrap a router in the metrics layer. Must be the last layer applied (see the module docs).
pub fn instrument<S>(router: axum::Router<S>) -> axum::Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    router.layer(axum::middleware::from_fn(track))
}

/// Axum middleware recording the metrics above; prefer [`instrument`].
pub async fn track(request: Request<Body>, next: Next) -> Response {
    let method = request.method().as_str().to_owned();
    let handler = handler_label(&request);
    let in_flight = metrics::gauge!(
        IN_PROGRESS,
        "method" => method.clone(),
        "handler" => handler.clone()
    );
    in_flight.increment(1.0);
    let started = Instant::now();
    let response = next.run(request).await;
    let elapsed = started.elapsed().as_secs_f64();
    in_flight.decrement(1.0);
    metrics::counter!(
        REQUESTS_TOTAL,
        "handler" => handler.clone(),
        "method" => method.clone(),
        "status" => response.status().as_u16().to_string()
    )
    .increment(1);
    metrics::histogram!(DURATION_SECONDS, "handler" => handler, "method" => method).record(elapsed);
    metrics::histogram!(DURATION_HIGHR_SECONDS).record(elapsed);
    response
}

/// The Go services' request metrics (`services/ws-gateway/internal/server/metrics.go`), which differ from the
/// Python instrumentator's: the route label is `path` (not `handler`), unmatched requests are `unmatched` (not
/// `none`), the method label is bounded to the seven standard methods plus `OTHER`, the latency histogram uses the
/// Prometheus client's default buckets, `/metrics` is never instrumented, and a long-lived `/ws` is counted but
/// NOT observed in the latency histogram (a socket open for hours would dominate the buckets).
///
/// Alerts read only `status` and `job` (`status="429"`, `status=~"5.."`), but the label names are kept so
/// existing dashboards keep working. Same wiring rule as above: [`go::instrument`] as the LAST layer.
pub mod go {
    use std::time::Instant;

    use axum::body::Body;
    use axum::extract::MatchedPath;
    use axum::http::Request;
    use axum::middleware::Next;
    use axum::response::Response;
    use metrics_exporter_prometheus::{BuildError, Matcher, PrometheusBuilder, PrometheusHandle};

    pub const REQUESTS_TOTAL: &str = "http_requests_total";
    pub const DURATION_SECONDS: &str = "http_request_duration_seconds";
    pub const METRICS_PATH: &str = "/metrics";
    pub const WS_PATH: &str = "/ws";
    pub const UNMATCHED: &str = "unmatched";
    /// `prometheus.DefBuckets`.
    pub const DEFAULT_BUCKETS: [f64; 11] = [
        0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
    ];

    /// Bounds the `method` label: HTTP accepts any token as a method, so passing it through would let a client
    /// mint series at will.
    pub fn method_label(method: &str) -> &'static str {
        match method {
            "GET" => "GET",
            "HEAD" => "HEAD",
            "POST" => "POST",
            "PUT" => "PUT",
            "PATCH" => "PATCH",
            "DELETE" => "DELETE",
            "OPTIONS" => "OPTIONS",
            _ => "OTHER",
        }
    }

    /// The configured builder (request-duration buckets), for callers that add their own histogram buckets.
    pub fn builder() -> Result<PrometheusBuilder, BuildError> {
        PrometheusBuilder::new()
            .set_buckets_for_metric(Matcher::Full(DURATION_SECONDS.to_owned()), &DEFAULT_BUCKETS)
    }

    pub fn install_recorder() -> Result<PrometheusHandle, BuildError> {
        builder()?.install_recorder()
    }

    /// Wrap a router in the Go-style metrics layer. Must be the last layer applied.
    pub fn instrument<S>(router: axum::Router<S>) -> axum::Router<S>
    where
        S: Clone + Send + Sync + 'static,
    {
        router.layer(axum::middleware::from_fn(track))
    }

    /// Records `http_requests_total{method,path,status}` and `http_request_duration_seconds{method,path}`.
    pub async fn track(request: Request<Body>, next: Next) -> Response {
        if request.uri().path() == METRICS_PATH {
            // Never instrument the scrape endpoint.
            return next.run(request).await;
        }
        let method = method_label(request.method().as_str());
        let path = request.extensions().get::<MatchedPath>().map_or_else(
            || UNMATCHED.to_owned(),
            |matched| matched.as_str().to_owned(),
        );
        let started = Instant::now();
        let response = next.run(request).await;
        if path != WS_PATH {
            metrics::histogram!(DURATION_SECONDS, "method" => method, "path" => path.clone())
                .record(started.elapsed().as_secs_f64());
        }
        metrics::counter!(
            REQUESTS_TOTAL,
            "method" => method,
            "path" => path,
            "status" => response.status().as_u16().to_string()
        )
        .increment(1);
        response
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_standard_methods_are_labels() {
            for method in ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
                assert_eq!(method_label(method), method);
            }
            assert_eq!(method_label("PROPFIND"), "OTHER");
            assert_eq!(method_label("get"), "OTHER");
        }

        #[test]
        fn the_default_buckets_are_the_prometheus_client_defaults() {
            assert_eq!(DEFAULT_BUCKETS.len(), 11);
            assert!(DEFAULT_BUCKETS.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(builder().is_ok());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_the_instrumentator_defaults_and_sorted() {
        assert_eq!(DURATION_BUCKETS, [0.1, 0.5, 1.0]);
        assert!(
            DURATION_HIGHR_BUCKETS
                .windows(2)
                .all(|pair| pair[0] < pair[1])
        );
        assert_eq!(DURATION_HIGHR_BUCKETS.len(), 21);
        assert!(builder().is_ok());
    }

    #[test]
    fn an_unmatched_request_is_labelled_none() {
        let request = Request::builder().uri("/x").body(Body::empty()).unwrap();
        assert_eq!(handler_label(&request), "none");
    }
}
