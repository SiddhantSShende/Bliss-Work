//! The HTTP envelope around the routes: request id, security headers, CORS, body-size cap, best-effort principal
//! pre-verification, the default rate limit, and the JSON 404/405 answers. Port of `app/main.py` (middleware order),
//! `app/middleware.py` and the Starlette `CORSMiddleware` configuration.
//!
//! LAYER ORDER. In Starlette the LAST `add_middleware` is OUTERMOST. Legacy order, outermost first: CORS, security
//! headers, request id, body-size cap, `PrincipalMiddleware`, `SlowAPIMiddleware`. [`wrap`] applies them in the
//! reverse order (axum: the last `.layer` is outermost), and `bliss_http_metrics::instrument` is applied by `main`
//! AFTER [`wrap`], so it is the outermost layer and counts the 401/413/429 these layers answer.
//!
//! * Request id: the inbound `X-Request-Id` when non-empty and at most 128 characters, else a fresh uuid4 hex; echoed on
//!   every response and carried in a task-local so error bodies show it. The W3C trace scope (`trace.rs`) is opened here,
//!   inert unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set.
//! * Body cap: a declared `Content-Length` over 1 MiB answers 413 `request entity too large` (plain text), an unparsable
//!   one 400 `invalid content-length`; the check never runs for a request without the header.
//! * Principal pre-verification: a `Bearer` token is verified once, before the limiter, and the result is cached in a
//!   task-local that [`crate::api::authenticate`] reuses (the legacy `request.state.principal`). It NEVER rejects: a bad
//!   or missing token leaves nothing cached and the route's own authentication produces the 401.
//! * Rate limit: see `ratelimit.rs`. The default 600/minute budget is checked here, before authentication; route budgets
//!   are checked by their handlers. This layer also renders the canonical 429 and stamps `X-RateLimit-*` on answers.
//! * 404 / 405: `{"detail":"Not Found"}` / `{"detail":"Method Not Allowed"}` (FastAPI's default handler for Starlette's own
//!   `HTTPException`; the service's custom `{"error":...}` handler is registered for FastAPI's subclass only), with `Allow`
//!   on 405. Known deviation: axum also answers `HEAD` on a `GET` route (FastAPI answers 405).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::Response;
use bliss_auth::authenticate::Principal;
use bliss_error::request_id;

use crate::api::ApiState;
use crate::ratelimit::{self, Policy};
use crate::trace;

pub const MAX_BODY_BYTES: u64 = 1 << 20;

const SECURITY_HEADERS: [(&str, &str); 6] = [
    (
        "strict-transport-security",
        "max-age=31536000; includeSubDomains",
    ),
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "strict-origin-when-cross-origin"),
    (
        "permissions-policy",
        "camera=(), microphone=(), geolocation=()",
    ),
    (
        "content-security-policy",
        "default-src 'none'; frame-ancestors 'none'",
    ),
];
const CORS_METHODS: &str = "DELETE, GET, HEAD, OPTIONS, PATCH, POST, PUT";

tokio::task_local! {
    static VERIFIED: Option<Principal>;
}

/// The principal [`principal_middleware`] verified for this request, if any.
pub(crate) fn verified_principal() -> Option<Principal> {
    VERIFIED.try_with(Clone::clone).ok().flatten()
}

/// Apply the legacy middleware stack to `router` (without the metrics layer, which `main` adds last).
pub fn wrap(router: Router, state: &ApiState) -> Router {
    router
        .fallback(not_found)
        .layer(from_fn(method_not_allowed_middleware))
        .layer(from_fn_with_state(state.clone(), rate_limit_middleware))
        .layer(from_fn_with_state(state.clone(), principal_middleware))
        .layer(from_fn(body_size_middleware))
        .layer(from_fn(request_id_middleware))
        .layer(from_fn(security_headers_middleware))
        .layer(from_fn_with_state(state.clone(), cors_middleware))
}

fn set(headers: &mut HeaderMap, name: &str, value: &str) {
    if let (Ok(name), Ok(value)) = (
        HeaderName::from_bytes(name.as_bytes()),
        HeaderValue::from_str(value),
    ) {
        headers.insert(name, value);
    }
}

fn json_response(status: StatusCode, body: &str) -> Response {
    let mut response = Response::new(Body::from(body.to_owned()));
    *response.status_mut() = status;
    set(response.headers_mut(), "content-type", "application/json");
    response
}

async fn not_found() -> Response {
    json_response(StatusCode::NOT_FOUND, r#"{"detail":"Not Found"}"#)
}

/// axum answers a wrong method on a known path with an empty 405 and an `Allow` header; FastAPI answers
/// `{"detail":"Method Not Allowed"}` with `Allow` listing the route's methods (no `HEAD`: FastAPI does not add it).
async fn method_not_allowed_middleware(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    if response.status() != StatusCode::METHOD_NOT_ALLOWED
        || response.headers().contains_key(header::CONTENT_TYPE)
    {
        return response;
    }
    let allow = response
        .headers()
        .get(header::ALLOW)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|method| !method.is_empty() && *method != "HEAD")
                .collect::<Vec<_>>()
                .join(", ")
        });
    let mut replacement = json_response(
        StatusCode::METHOD_NOT_ALLOWED,
        r#"{"detail":"Method Not Allowed"}"#,
    );
    if let Some(allow) = allow {
        set(replacement.headers_mut(), "allow", &allow);
    }
    replacement
}

// ---------------------------------------------------------------------------------------------
// Request id (+ trace scope)
// ---------------------------------------------------------------------------------------------

async fn request_id_middleware(request: Request, next: Next) -> Response {
    let inbound = request
        .headers()
        .get(request_id::HEADER)
        .and_then(|value| value.to_str().ok());
    let id = request_id::resolve(inbound);
    let traceparent = request
        .headers()
        .get("traceparent")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let tracestate = request
        .headers()
        .get("tracestate")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let echoed = id.clone();
    let mut response = request_id::scope(
        id,
        trace::scope_request(
            traceparent.as_deref(),
            tracestate.as_deref(),
            next.run(request),
        ),
    )
    .await;
    set(response.headers_mut(), "x-request-id", &echoed);
    response
}

// ---------------------------------------------------------------------------------------------
// Security headers
// ---------------------------------------------------------------------------------------------

async fn security_headers_middleware(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    for (name, value) in SECURITY_HEADERS {
        if !response.headers().contains_key(name) {
            set(response.headers_mut(), name, value);
        }
    }
    response
}

// ---------------------------------------------------------------------------------------------
// Body size
// ---------------------------------------------------------------------------------------------

fn plain(status: StatusCode, text: &'static str) -> Response {
    let mut response = Response::new(Body::from(text));
    *response.status_mut() = status;
    set(
        response.headers_mut(),
        "content-type",
        "text/plain; charset=utf-8",
    );
    response
}

async fn body_size_middleware(request: Request, next: Next) -> Response {
    if let Some(value) = request.headers().get(header::CONTENT_LENGTH) {
        // Python `int(cl)`: surrounding whitespace and a sign are accepted.
        match value
            .to_str()
            .ok()
            .and_then(|text| text.trim().parse::<i128>().ok())
        {
            Some(size) if size > i128::from(MAX_BODY_BYTES) => {
                return plain(StatusCode::PAYLOAD_TOO_LARGE, "request entity too large");
            }
            Some(_) => {}
            None => return plain(StatusCode::BAD_REQUEST, "invalid content-length"),
        }
    }
    next.run(request).await
}

// ---------------------------------------------------------------------------------------------
// Principal pre-verification
// ---------------------------------------------------------------------------------------------

async fn principal_middleware(
    State(state): State<ApiState>,
    request: Request,
    next: Next,
) -> Response {
    let authorization = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.to_lowercase().starts_with("bearer "))
        .map(str::to_owned);
    let verified = match authorization {
        Some(authorization) => {
            let id = request_id::current();
            state
                .auth
                .verify_bearer(
                    Some(&authorization),
                    request.method().as_str(),
                    Some(&id).filter(|id| !id.is_empty()).map(String::as_str),
                )
                .await
                .ok()
        }
        None => None,
    };
    VERIFIED.scope(verified, next.run(request)).await
}

// ---------------------------------------------------------------------------------------------
// Rate limit (default budget, 429 rendering, headers)
// ---------------------------------------------------------------------------------------------

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// The slowapi handler's answer: the id in the body is the INBOUND header (or empty), the header is added by the
/// request-id layer.
fn too_many_requests(inbound_request_id: &str) -> Response {
    let body = serde_json::json!({
        "error": {"code": "rate_limited", "message": "too many requests", "requestId": inbound_request_id}
    });
    let mut response = json_response(StatusCode::TOO_MANY_REQUESTS, &body.to_string());
    set(response.headers_mut(), "retry-after", "60");
    set(response.headers_mut(), "x-request-id", inbound_request_id);
    response
}

async fn rate_limit_middleware(
    State(state): State<ApiState>,
    request: Request,
    next: Next,
) -> Response {
    let inbound_id = request
        .headers()
        .get(request_id::HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let template = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    let method = request.method().clone();
    let limiter = state.rate_limiter.clone();
    let default_scope = match (&template, policy(&method, template.as_deref())) {
        (Some(template), Some(Policy::Default)) => {
            Some(format!("{}:{template}", method.as_str().to_lowercase()))
        }
        _ => None,
    };
    let forwarded = request
        .headers()
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip().to_string());

    let (response, decision) = ratelimit::scope(async {
        if let Some(scope) = &default_scope {
            let user = verified_principal().map(|principal| principal.user_id);
            let key = ratelimit::key_for(
                user.as_deref(),
                forwarded.as_deref(),
                peer.as_deref(),
                limiter.hops(),
            );
            if let Some(decision) = limiter.check_default(scope, &key, now_seconds()).await
                && decision.exceeded
            {
                // Placeholder: replaced by the canonical 429 below.
                return plain(StatusCode::TOO_MANY_REQUESTS, "");
            }
        }
        next.run(request).await
    })
    .await;

    match decision {
        Some(decision) if decision.exceeded => too_many_requests(&inbound_id),
        Some(decision) => {
            let mut response = response;
            let headers = response.headers_mut();
            set(headers, "x-ratelimit-limit", &decision.limit.to_string());
            set(
                headers,
                "x-ratelimit-remaining",
                &decision.remaining.to_string(),
            );
            set(headers, "x-ratelimit-reset", &decision.reset.to_string());
            response
        }
        None => response,
    }
}

fn policy(method: &Method, template: Option<&str>) -> Option<Policy> {
    ratelimit::policy_for(method.as_str(), template?)
}

// ---------------------------------------------------------------------------------------------
// CORS (Starlette `CORSMiddleware` with the legacy arguments)
// ---------------------------------------------------------------------------------------------

/// `allow_origins=[WEB_ORIGIN]` plus `allow_origin_regex`: production `^(app://.*|file://.*|null)$`; otherwise also
/// `https?://(localhost|127\.0\.0\.1)(:\d+)?`. (`.` does not match a newline.)
pub fn origin_allowed(origin: &str, web_origin: &str, production: bool) -> bool {
    if origin == web_origin {
        return true;
    }
    if origin == "null" {
        return true;
    }
    if !origin.contains('\n') && (origin.starts_with("app://") || origin.starts_with("file://")) {
        return true;
    }
    if production {
        return false;
    }
    let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    let host_and_port = ["localhost", "127.0.0.1"]
        .iter()
        .find_map(|host| rest.strip_prefix(host));
    match host_and_port {
        Some("") => true,
        Some(tail) => tail
            .strip_prefix(':')
            .is_some_and(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())),
        None => false,
    }
}

async fn cors_middleware(State(state): State<ApiState>, request: Request, next: Next) -> Response {
    let Some(origin) = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
    else {
        return next.run(request).await;
    };
    let allowed = origin_allowed(&origin, &state.web_origin, state.production);

    if request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key("access-control-request-method")
    {
        let requested_method = request
            .headers()
            .get("access-control-request-method")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        let requested_headers = request
            .headers()
            .get("access-control-request-headers")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let mut failures = Vec::new();
        if !allowed {
            failures.push("origin");
        }
        if !CORS_METHODS
            .split(", ")
            .any(|method| method == requested_method)
        {
            failures.push("method");
        }
        let mut response = if failures.is_empty() {
            plain(StatusCode::OK, "OK")
        } else {
            let mut response = Response::new(Body::from(format!(
                "Disallowed CORS {}",
                failures.join(", ")
            )));
            *response.status_mut() = StatusCode::BAD_REQUEST;
            set(
                response.headers_mut(),
                "content-type",
                "text/plain; charset=utf-8",
            );
            response
        };
        let headers = response.headers_mut();
        set(headers, "access-control-allow-methods", CORS_METHODS);
        set(headers, "access-control-max-age", "600");
        set(headers, "access-control-allow-credentials", "true");
        headers.append(header::VARY, HeaderValue::from_static("Origin"));
        if allowed {
            set(headers, "access-control-allow-origin", &origin);
        }
        if let Some(requested) = requested_headers {
            set(headers, "access-control-allow-headers", &requested);
        }
        return response;
    }

    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    set(headers, "access-control-allow-credentials", "true");
    set(
        headers,
        "access-control-expose-headers",
        "X-Request-Id, Retry-After",
    );
    if allowed {
        set(headers, "access-control-allow-origin", &origin);
        headers.append(header::VARY, HeaderValue::from_static("Origin"));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_origins_are_the_web_origin_and_the_desktop_schemes() {
        let web = "https://app.example.com";
        for origin in [web, "null", "app://blisswork", "file:///index.html"] {
            assert!(origin_allowed(origin, web, true), "{origin}");
        }
        for origin in [
            "http://localhost:5173",
            "https://evil.example",
            "https://app.example.com.evil",
            "http://127.0.0.1",
        ] {
            assert!(!origin_allowed(origin, web, true), "{origin}");
        }
    }

    #[test]
    fn development_also_allows_loopback_with_an_optional_numeric_port() {
        let web = "http://localhost:5173";
        for origin in [
            "http://localhost",
            "https://127.0.0.1:8443",
            "http://localhost:3000",
        ] {
            assert!(origin_allowed(origin, web, false), "{origin}");
        }
        for origin in [
            "http://localhost:",
            "http://localhost:80a",
            "http://localhost.evil.com",
            "ftp://localhost",
        ] {
            assert!(!origin_allowed(origin, web, false), "{origin}");
        }
    }
}
