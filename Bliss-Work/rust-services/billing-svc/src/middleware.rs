//! HTTP middleware (`app/middleware.py` and the `CORSMiddleware` configured in `app/main.py`).
//!
//! * `request_id_middleware`: accept an inbound `X-Request-Id` (non-empty, <= 128 chars) else mint a uuid4 hex;
//!   it is carried in a task-local for error bodies and logs and echoed on the response.
//! * `body_size_middleware`: declared `Content-Length` only (no streaming limit, as legacy): > 1 MiB is a plain
//!   text `413 request entity too large`; an unparseable value is a plain text `400 invalid content-length`.
//!   These are answered OUTSIDE the request-id layer (no `X-Request-Id`), as legacy.
//! * `cors_middleware`: Starlette's `CORSMiddleware(allow_origins=[WEB_ORIGIN], allow_credentials=True,
//!   allow_methods=["*"], allow_headers=["*"])`, reproduced behaviour-for-behaviour.
//!
//! Legacy billing has NO security-headers middleware and no rate limiter; none is added (D-01/D-06).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use axum::middleware::Next;
use bliss_error::request_id;

pub const MAX_BODY_BYTES: i64 = 1 << 20;

const ALL_METHODS: &str = "DELETE, GET, HEAD, OPTIONS, PATCH, POST, PUT";

pub async fn request_id_middleware(request: Request<Body>, next: Next) -> Response<Body> {
    let inbound = request
        .headers()
        .get(request_id::HEADER)
        .and_then(|value| value.to_str().ok());
    let id = request_id::resolve(inbound);
    request_id::scope(id.clone(), async move {
        let mut response = next.run(request).await;
        if let Ok(value) = HeaderValue::from_str(&id) {
            response
                .headers_mut()
                .insert(HeaderName::from_static("x-request-id"), value);
        }
        response
    })
    .await
}

fn plain(status: StatusCode, body: &'static str) -> Response<Body> {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response
}

pub async fn body_size_middleware(request: Request<Body>, next: Next) -> Response<Body> {
    if let Some(value) = request.headers().get("content-length") {
        // `int(cl)` (Python accepts surrounding whitespace, a sign and `_` separators).
        match value.to_str().ok().and_then(bliss_config::py::parse_int) {
            None => return plain(StatusCode::BAD_REQUEST, "invalid content-length"),
            Some(size) if size > MAX_BODY_BYTES => {
                return plain(StatusCode::PAYLOAD_TOO_LARGE, "request entity too large");
            }
            Some(_) => {}
        }
    }
    next.run(request).await
}

#[derive(Clone)]
pub struct Cors {
    pub web_origin: Arc<str>,
}

fn put(headers: &mut axum::http::HeaderMap, name: &'static str, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        headers.insert(HeaderName::from_static(name), value);
    }
}

pub async fn cors_middleware(
    State(cors): State<Cors>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let Some(origin) = request
        .headers()
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    else {
        return next.run(request).await;
    };
    let allowed = origin == *cors.web_origin;

    if request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key("access-control-request-method")
    {
        let requested_method = request
            .headers()
            .get("access-control-request-method")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let requested_headers = request
            .headers()
            .get("access-control-request-headers")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);

        let mut failures: Vec<&str> = Vec::new();
        if !allowed {
            failures.push("origin");
        }
        if !ALL_METHODS.split(", ").any(|m| m == requested_method) {
            failures.push("method");
        }
        let (status, body) = if failures.is_empty() {
            (StatusCode::OK, "OK".to_owned())
        } else {
            (
                StatusCode::BAD_REQUEST,
                format!("Disallowed CORS {}", failures.join(", ")),
            )
        };
        let mut response = Response::new(Body::from(body));
        *response.status_mut() = status;
        let headers = response.headers_mut();
        put(headers, "content-type", "text/plain; charset=utf-8");
        put(headers, "vary", "Origin");
        put(headers, "access-control-allow-methods", ALL_METHODS);
        put(headers, "access-control-max-age", "600");
        put(headers, "access-control-allow-credentials", "true");
        if allowed {
            put(headers, "access-control-allow-origin", &origin);
        }
        if let Some(requested) = requested_headers {
            put(headers, "access-control-allow-headers", &requested);
        }
        return response;
    }

    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    put(headers, "access-control-allow-credentials", "true");
    if allowed {
        put(headers, "access-control-allow-origin", &origin);
        headers.append(
            HeaderName::from_static("vary"),
            HeaderValue::from_static("Origin"),
        );
    }
    response
}
