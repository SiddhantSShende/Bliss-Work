//! `HttpJwksFetcher` against a local HTTP server: what is transient (retried, counts toward the
//! breaker) and what is not, exactly as `resilience.is_transient` classifies httpx errors:
//! transport errors and HTTP 5xx are transient; any other non-2xx (4xx, and 3xx because redirects
//! are NOT followed), and a body that is not JSON, are not.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bliss_auth::jwks::{HttpJwksFetcher, JwksFetcher};
use bytes::Bytes;
use http_body_util::Full;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::json;
use tokio::net::TcpListener;

type Seen = Arc<Mutex<Vec<Option<String>>>>;

async fn serve(
    status: u16,
    body: &'static str,
    delay: Duration,
    location: Option<&'static str>,
) -> (String, Seen) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("http://{}/jwks.json", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let s2 = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let seen = Arc::clone(&s2);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<hyper::body::Incoming>| {
                    let seen = Arc::clone(&seen);
                    async move {
                        seen.lock().unwrap().push(
                            req.headers()
                                .get("x-request-id")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned),
                        );
                        tokio::time::sleep(delay).await;
                        let mut r = Response::new(Full::new(Bytes::from_static(body.as_bytes())));
                        *r.status_mut() = StatusCode::from_u16(status).unwrap();
                        if let Some(l) = location {
                            r.headers_mut().insert("location", l.parse().unwrap());
                        }
                        Ok::<_, Infallible>(r)
                    }
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
    (url, seen)
}

#[tokio::test]
async fn a_200_json_document_is_returned_and_the_request_id_is_forwarded() {
    let (url, seen) = serve(200, r#"{"keys":[]}"#, Duration::ZERO, None).await;
    let f = HttpJwksFetcher::new(url, Duration::from_secs(3));
    assert_eq!(f.fetch(Some("rid-42")).await.unwrap(), json!({"keys": []}));
    assert_eq!(f.fetch(None).await.unwrap(), json!({"keys": []}));
    assert_eq!(
        *seen.lock().unwrap(),
        [Some("rid-42".to_owned()), None],
        "X-Request-Id only when there is one"
    );
}

#[tokio::test]
async fn status_classes() {
    for (status, transient) in [
        (500, true),
        (502, true),
        (503, true),
        (599, true),
        (404, false),
        (403, false),
        (429, false),
        (400, false),
    ] {
        let (url, _) = serve(status, "{}", Duration::ZERO, None).await;
        let e = HttpJwksFetcher::new(url, Duration::from_secs(3))
            .fetch(None)
            .await
            .unwrap_err();
        assert_eq!(e.transient, transient, "HTTP {status}: {}", e.message);
    }
}

#[tokio::test]
async fn redirects_are_not_followed_and_are_not_transient() {
    let (url, seen) = serve(
        302,
        "",
        Duration::ZERO,
        Some("http://127.0.0.1:1/elsewhere"),
    )
    .await;
    let e = HttpJwksFetcher::new(url, Duration::from_secs(3))
        .fetch(Some("r"))
        .await
        .unwrap_err();
    assert!(!e.transient && e.message.contains("302"), "{e:?}");
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "exactly one request: the redirect was not followed"
    );
}

#[tokio::test]
async fn a_body_that_is_not_json_is_not_transient() {
    let (url, _) = serve(200, "<html>nope</html>", Duration::ZERO, None).await;
    let e = HttpJwksFetcher::new(url, Duration::from_secs(3))
        .fetch(None)
        .await
        .unwrap_err();
    assert!(!e.transient, "{e:?}");
}

#[tokio::test]
async fn a_server_that_never_answers_times_out_and_is_transient() {
    let (url, _) = serve(200, "{}", Duration::from_secs(30), None).await;
    let started = Instant::now();
    let e = HttpJwksFetcher::new(url, Duration::from_millis(300))
        .fetch(None)
        .await
        .unwrap_err();
    assert!(e.transient, "{e:?}");
    assert!(
        started.elapsed() >= Duration::from_millis(250)
            && started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_refused_connection_is_transient() {
    let e = HttpJwksFetcher::new("http://127.0.0.1:1/jwks.json", Duration::from_secs(3))
        .fetch(None)
        .await
        .unwrap_err();
    assert!(e.transient, "{e:?}");
}
