//! The sandbox's whole HTTP surface: `POST /convert` and `GET /healthz`, plus
//! `GET /metrics` for Prometheus.
//!
//! Only the artifact (plus kind and duration headers) or a closed-enum error code
//! ever leaves this process. It listens on an internal-only network and is not
//! published anywhere.
//!
//! Dispatch is by hand rather than through a router on purpose: the original
//! decides method first, then path, answers every unknown path with the same 415
//! `{"code": "unsupported"}`, and reads `Content-Length` itself. A router's 404/405
//! behaviour would change that.

use std::convert::Infallible;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HeaderName, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::config::Config;
use crate::convert::{JobDir, convert};
use crate::errors::ConvertError;
use crate::metrics::Metrics;
use crate::pyquirks::{py_int, py_query_first, py_url_path};
use crate::spec::{Spec, lookup};

/// Socket read timeout, so a stalled upload cannot pin a slot.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How long shutdown waits for in-flight requests and conversions.
const DRAIN: Duration = Duration::from_secs(8);

pub struct App {
    pub cfg: Config,
    pub metrics: Metrics,
    pub slots: Arc<Semaphore>,
}

impl App {
    pub fn new(cfg: Config) -> Arc<Self> {
        let slots = Arc::new(Semaphore::new(cfg.concurrency));
        Arc::new(Self {
            cfg,
            metrics: Metrics::new(),
            slots,
        })
    }
}

type Resp = Response<Full<Bytes>>;

/// One structured log line on stderr: counts, codes and timings only — never a
/// filename or any document text.
pub fn log_line(line: &str) {
    eprintln!("{line}");
}

pub fn convert_log(kind: &str, result: &str, in_bytes: u64, out_bytes: usize, ms: u64) -> String {
    format!(
        "{{\"event\":\"convert\",\"kind\":\"{kind}\",\"result\":\"{result}\",\"in_bytes\":{in_bytes},\"out_bytes\":{out_bytes},\"ms\":{ms}}}"
    )
}

fn reply(
    status: u16,
    body: Vec<u8>,
    ctype: &str,
    extra: &[(&'static str, String)],
    close: bool,
) -> Resp {
    let len = body.len();
    let mut r = Response::new(Full::new(Bytes::from(body)));
    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let h = r.headers_mut();
    if let Ok(v) = HeaderValue::from_str(ctype) {
        h.insert(CONTENT_TYPE, v);
    }
    h.insert(CONTENT_LENGTH, HeaderValue::from(len));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    for (k, v) in extra {
        if let Ok(v) = HeaderValue::from_str(v) {
            h.insert(HeaderName::from_static(k), v);
        }
    }
    if close {
        // The request body may be unread, so the connection must not be reused.
        h.insert(CONNECTION, HeaderValue::from_static("close"));
    }
    r
}

fn fail(err: ConvertError) -> Resp {
    reply(
        err.status(),
        format!("{{\"code\": \"{}\"}}", err.code()).into_bytes(),
        "application/json",
        &[],
        true,
    )
}

/// What `http.server` answers for a method the handler does not implement.
fn unsupported_method(method: &str) -> Resp {
    let esc = method
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let body = format!(
        "<!DOCTYPE HTML>\n<html lang=\"en\">\n    <head>\n        <meta charset=\"utf-8\">\n        <title>Error response</title>\n    </head>\n    <body>\n        <h1>Error response</h1>\n        <p>Error code: 501</p>\n        <p>Message: Unsupported method ('{esc}').</p>\n        <p>Error code explanation: 501 - Server does not support this operation.</p>\n    </body>\n</html>\n"
    );
    let mut r = reply(501, body.into_bytes(), "text/html;charset=utf-8", &[], true);
    // `http.server`'s own error page does not carry the sandbox's nosniff header.
    r.headers_mut().remove("x-content-type-options");
    r
}

pub async fn handle(app: Arc<App>, req: Request<Incoming>) -> Result<Resp, Infallible> {
    Ok(match *req.method() {
        Method::GET => do_get(&app, &req),
        Method::POST => do_post(app, req).await,
        ref other => unsupported_method(other.as_str()),
    })
}

fn do_get(app: &App, req: &Request<Incoming>) -> Resp {
    match py_url_path(&req.uri().to_string()).as_str() {
        "/healthz" => reply(200, b"ok".to_vec(), "text/plain", &[], false),
        "/metrics" => reply(
            200,
            app.metrics.render().into_bytes(),
            "text/plain; version=0.0.4",
            &[],
            false,
        ),
        _ => fail(ConvertError::Unsupported),
    }
}

/// Decrements the in-progress gauge when the job is finished, even on a panic.
struct InFlight(Arc<App>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.metrics.mark_in_progress(-1);
    }
}

async fn do_post(app: Arc<App>, req: Request<Incoming>) -> Resp {
    if py_url_path(&req.uri().to_string()) != "/convert" {
        return fail(ConvertError::Unsupported);
    }
    let Some(spec) = lookup(&py_query_first(req.uri().query().unwrap_or(""), "kind")) else {
        return fail(ConvertError::Unsupported);
    };
    // The length is parsed here, not by the HTTP layer, so every malformed or
    // missing value gets the same closed answer.
    let length = req
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(py_int);
    let Some(length) = length.filter(|n| *n > 0).map(|n| n as u64) else {
        return fail(ConvertError::Unsupported);
    };
    if length > app.cfg.max_input_bytes {
        return fail(ConvertError::TooLarge);
    }
    let Ok(permit) = app.slots.clone().try_acquire_owned() else {
        app.metrics
            .record_request(spec.kind, ConvertError::Busy.code(), 0.0);
        return fail(ConvertError::Busy);
    };
    app.metrics.mark_in_progress(1);
    let in_flight = InFlight(app.clone());

    // The job runs in its own task, so it finishes and cleans up even if the
    // client disconnects and this handler is dropped.
    let body = req.into_body();
    let task = tokio::spawn(run_job(app, spec, length, body, permit, in_flight));
    task.await.unwrap_or_else(|_| fail(ConvertError::Internal))
}

async fn read_body(
    mut body: Incoming,
    path: &std::path::Path,
    length: u64,
) -> Result<(), ConvertError> {
    let mut file = tokio::fs::File::create(path)
        .await
        .map_err(|_| ConvertError::Internal)?;
    let mut remaining = length;
    while remaining > 0 {
        let frame = match tokio::time::timeout(READ_TIMEOUT, body.frame()).await {
            Err(_) => return Err(ConvertError::Internal), // a stalled client
            Ok(None) => return Err(ConvertError::Unconvertible), // closed before sending it all
            // The client went away or sent a broken body. The original answered
            // `unconvertible` when the stream ended early; a reset (which it reported
            // as `internal`) is indistinguishable here and unobservable, since the
            // client is gone and nothing can be sent to it.
            Ok(Some(Err(_))) => return Err(ConvertError::Unconvertible),
            Ok(Some(Ok(f))) => f,
        };
        if let Ok(data) = frame.into_data() {
            let take = usize::try_from(remaining).map_or(data.len(), |r| r.min(data.len()));
            file.write_all(&data[..take])
                .await
                .map_err(|_| ConvertError::Internal)?;
            remaining -= take as u64;
        }
    }
    file.flush().await.map_err(|_| ConvertError::Internal)
}

async fn run_job(
    app: Arc<App>,
    spec: &'static Spec,
    length: u64,
    body: Incoming,
    permit: OwnedSemaphorePermit,
    in_flight: InFlight,
) -> Resp {
    let started = Instant::now();
    let result = match JobDir::create(&app.cfg.jobs_root) {
        Err(_) => Err(ConvertError::Internal),
        Ok(job) => {
            let in_path = job.input_path(spec);
            let r = async {
                read_body(body, &in_path, length).await?;
                convert(&app.cfg, spec, job.path(), &in_path).await
            }
            .await;
            // The input and every intermediate file are destroyed BEFORE anything is
            // sent back, and the slot is freed only once the disk is clean.
            job.remove().await;
            r
        }
    };
    drop(permit);
    drop(in_flight);

    let duration = started.elapsed();
    let ms = (duration.as_secs_f64() * 1000.0) as u64;
    let (code, out_len) = match &result {
        Ok((_, data)) => ("ok", data.len()),
        Err(e) => (e.code(), 0),
    };
    app.metrics
        .record_request(spec.kind, code, duration.as_secs_f64());
    log_line(&convert_log(spec.kind, code, length, out_len, ms));
    match result {
        Err(e) => fail(e),
        Ok((artifact, data)) => reply(
            200,
            data,
            artifact.content_type(),
            &[
                ("x-preview-kind", artifact.kind().to_owned()),
                ("x-preview-duration-ms", ms.to_string()),
            ],
            false,
        ),
    }
}

/// Accept connections until `shutdown` resolves, then stop accepting, let
/// in-flight requests and conversions finish (bounded by [`DRAIN`]) and return.
pub async fn serve(listener: TcpListener, app: Arc<App>, shutdown: impl Future<Output = ()>) {
    let graceful = GracefulShutdown::new();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let _ = stream.set_nodelay(true);
                    let app = app.clone();
                    let conn = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(READ_TIMEOUT)
                        .serve_connection(TokioIo::new(stream), service_fn(move |req| handle(app.clone(), req)));
                    let conn = graceful.watch(conn);
                    tokio::spawn(async move {
                        let _ = conn.await;
                    });
                }
                // e.g. EMFILE: back off instead of spinning.
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            },
            () = &mut shutdown => break,
        }
    }
    drop(listener);
    let deadline = Instant::now() + DRAIN;
    let _ = tokio::time::timeout(DRAIN, graceful.shutdown()).await;
    // Conversions run in their own tasks: wait for every slot to come back so their
    // workspaces are wiped before the process exits.
    let all = u32::try_from(app.cfg.concurrency).unwrap_or(u32::MAX);
    let _ = tokio::time::timeout(
        deadline.saturating_duration_since(Instant::now()),
        app.slots.acquire_many(all),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_line_is_compact_json_in_the_legacy_field_order() {
        assert_eq!(
            convert_log("docx", "ok", 4990, 18773, 2175),
            r#"{"event":"convert","kind":"docx","result":"ok","in_bytes":4990,"out_bytes":18773,"ms":2175}"#
        );
    }

    #[test]
    fn error_page_matches_http_server_byte_for_byte() {
        let r = unsupported_method("PUT");
        let golden = include_str!("../tests/parity/golden/python-501.html");
        assert_eq!(r.status(), 501);
        let body = futures_lite_block(r);
        assert_eq!(body, golden);
        let escaped = futures_lite_block(unsupported_method("<b>&"));
        assert!(
            escaped.contains("Unsupported method ('&lt;b&gt;&amp;')."),
            "{escaped}"
        );
    }

    // Collect a `Full<Bytes>` body synchronously (it is already in memory).
    fn futures_lite_block(r: Resp) -> String {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let bytes = rt.block_on(async { r.into_body().collect().await.unwrap().to_bytes() });
        String::from_utf8(bytes.to_vec()).unwrap()
    }
}
