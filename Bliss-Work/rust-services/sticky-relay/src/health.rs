//! `/healthz` and `/metrics` on `METRICS_PORT` (8010), the only HTTP surface. Prometheus scrapes
//! `/metrics`; the orchestrator probes `/healthz`. There is nothing to be "ready" for (the
//! service serves no traffic), so liveness is the whole of it.
//!
//! Mirrors Go's `serveHealth`: a `ServeMux` with two exact paths that accept any method, the
//! mux's own 404 for everything else, a 5 s header-read timeout, and a 5 s drain on shutdown.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::header::{CONTENT_TYPE, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use tokio::net::TcpListener;

use crate::metrics::Metrics;
use crate::relay::Shutdown;

const READ_HEADER_TIMEOUT: Duration = Duration::from_secs(5);
const DRAIN: Duration = Duration::from_secs(5);

/// Listen on `:port` like Go's `ListenAndServe(":" + port)`, with Go's error text for the two
/// ways a port string can be wrong.
pub async fn bind(port: &str) -> Result<TcpListener, String> {
    let Ok(n) = port.parse::<u32>() else {
        return Err(format!("listen tcp: lookup tcp/{port}: unknown port"));
    };
    let Ok(n) = u16::try_from(n) else {
        return Err(format!("listen tcp: address {port}: invalid port"));
    };
    TcpListener::bind(("0.0.0.0", n))
        .await
        .map_err(|e| format!("listen tcp :{port}: bind: {}", e.to_string().to_lowercase()))
}

type Resp = Response<Full<Bytes>>;

fn respond(status: StatusCode, content_type: &'static str, body: impl Into<Bytes>) -> Resp {
    let mut r = Response::new(Full::new(body.into()));
    *r.status_mut() = status;
    r.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    r
}

/// The routing table, separated from the socket handling so it can be tested directly.
pub fn route(path: &str, metrics: &Metrics) -> Resp {
    match path {
        "/healthz" => respond(
            StatusCode::OK,
            "application/json",
            Bytes::from_static(br#"{"status":"ok"}"#),
        ),
        "/metrics" => respond(
            StatusCode::OK,
            bliss_observability::metrics::CONTENT_TYPE,
            metrics.render(),
        ),
        _ => {
            // net/http's NotFound.
            let mut r = respond(
                StatusCode::NOT_FOUND,
                "text/plain; charset=utf-8",
                Bytes::from_static(b"404 page not found\n"),
            );
            r.headers_mut().insert(
                "x-content-type-options",
                HeaderValue::from_static("nosniff"),
            );
            r
        }
    }
}

async fn handle(req: Request<Incoming>, metrics: Arc<Metrics>) -> Result<Resp, Infallible> {
    Ok(route(req.uri().path(), &metrics))
}

/// Serve until shutdown, then drain in-flight connections for up to 5 s.
pub async fn serve(listener: TcpListener, metrics: Arc<Metrics>, mut shutdown: Shutdown) {
    let graceful = GracefulShutdown::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _peer)) = accepted else { continue };
                let metrics = Arc::clone(&metrics);
                // Go writes canonical header names (`Content-Type`); hyper writes them lower-case
                // unless asked, and a scraper or a byte-comparing test should see the same bytes.
                let conn = http1::Builder::new()
                    .title_case_headers(true)
                    .timer(TokioTimer::new())
                    .header_read_timeout(READ_HEADER_TIMEOUT)
                    .serve_connection(TokioIo::new(stream), service_fn(move |req| handle(req, Arc::clone(&metrics))));
                let conn = graceful.watch(conn);
                tokio::spawn(async move {
                    let _ = conn.await;
                });
            }
            () = shutdown.cancelled() => break,
        }
    }
    let _ = tokio::time::timeout(DRAIN, graceful.shutdown()).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    async fn body(r: Resp) -> String {
        String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
    }

    #[tokio::test]
    async fn routes() {
        let m = Metrics::new();
        let h = route("/healthz", &m);
        assert_eq!(
            (h.status(), h.headers()[CONTENT_TYPE].to_str().unwrap()),
            (StatusCode::OK, "application/json")
        );
        assert_eq!(body(h).await, r#"{"status":"ok"}"#);

        let r = route("/metrics", &m);
        assert_eq!(r.headers()[CONTENT_TYPE], "text/plain; version=0.0.4");
        assert!(
            body(r)
                .await
                .starts_with("# HELP sticky_relay_sweeps_total Total sweep ticks run.\n")
        );

        for path in ["/", "/healthz/", "/metrics/", "/HEALTHZ", "/internal/pins"] {
            let r = route(path, &m);
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
            assert_eq!(body(r).await, "404 page not found\n");
        }
    }

    #[tokio::test]
    async fn bind_errors_read_like_gos() {
        assert_eq!(
            bind("http").await.unwrap_err(),
            "listen tcp: lookup tcp/http: unknown port"
        );
        assert_eq!(
            bind("70000").await.unwrap_err(),
            "listen tcp: address 70000: invalid port"
        );
        assert!(bind("0").await.is_ok());
    }
}
