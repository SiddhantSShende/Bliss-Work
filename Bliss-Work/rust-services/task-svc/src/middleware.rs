//! HTTP middleware stack of task-svc, ported from `services/task-svc/app/{middleware,rate_limit,main}.py`.
//!
//! Legacy stack, OUTERMOST first: Instrumentator (metrics), CORS, body-size limit, security headers,
//! request id, principal (bearer verified once, never rejects), slowapi, router. Here the same order is
//! applied in `main.rs` (`bliss_http_metrics::instrument` last, i.e. outermost).
//!
//! * Request id: inbound `X-Request-Id` accepted when 1..=128 characters, else a fresh uuid4 hex.
//! * Security headers: the six legacy headers, never overriding one the handler set.
//! * Body size: declared `Content-Length` above 1 MiB answers 413 `request entity too large`, an
//!   unparsable one 400 `invalid content-length` (plain text, as Starlette's `Response(str)`).
//! * CORS: `WEB_ORIGIN` exactly, plus `app://*`, `file://*`, `null` always, and loopback origins outside
//!   production; credentials allowed; exposed headers `X-Request-Id, Retry-After`; preflight max-age 600.
//! * Principal: [`auth_middleware`] verifies the bearer token ONCE per request, stores the result as an
//!   extension and in a task-local so [`crate::app::CachedAuth`] hands the same result to the handlers
//!   (legacy: `require_principal` reuses `request.state.principal`; without this the guard would run
//!   twice per request and double-count `authz_check_total`).
//! * Rate limiting (owner decision D-06 still open): NOT bucket-compatible with slowapi (a fixed-window
//!   Redis `INCR` per `<key>:<minute>`, the same algorithm as sticky-svc / integrations-svc). It reproduces
//!   the legacy NUMBERS and SCOPE: default `600/minute` per key on every matched route, `15/minute` on
//!   `GET /tasks/export`, `60/minute` on `POST /tasks/availability/hidden` and on
//!   `DELETE /tasks/availability/hidden/{user_id}` (each its own bucket, as slowapi keys include the
//!   endpoint), key = `user:<id>` for a verified principal else `ip:<client ip>` skipping
//!   `TRUSTED_PROXY_HOPS` entries from the right of `X-Forwarded-For`; 429 body
//!   `{"error":{"code":"rate_limited","message":"too many requests","requestId":..}}` with
//!   `Retry-After: 60`; `X-RateLimit-*` headers on every limited route; Redis failure FAILS OPEN; no
//!   Redis configured = in-process per-replica buckets. Assumption (slowapi source not in the repository):
//!   a route with its own `@limiter.limit` is NOT additionally charged against the default bucket.
//! * 404/405: Starlette answers unknown paths `404 {"detail":"Not Found"}` and a known path with the
//!   wrong method `405 {"detail":"Method Not Allowed"}` (+ `Allow`); [`json_not_found_middleware`] turns
//!   axum's empty-bodied 404/405 into that.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::connect_info::ConnectInfo;
use axum::extract::{MatchedPath, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use axum::middleware::Next;
use bliss_error::request_id;
use bliss_redis::Redis;

use crate::app::{AppState, AuthResult, VERIFIED};

const MAX_BODY_BYTES: u64 = 1 << 20;
const WINDOW_SECONDS: u64 = 60;
pub const DEFAULT_LIMIT: u64 = 600;
pub const EXPORT_LIMIT: u64 = 15;
pub const AVAILABILITY_LIMIT: u64 = 60;

#[derive(Clone, Debug)]
pub struct RequestId(pub String);

/// `(bucket label, per-minute limit)` for a matched route (`None` = unmatched: slowapi does not limit
/// a request no route handles).
pub fn limit_for(method: &Method, matched_path: &str) -> (&'static str, u64) {
    match (method.as_str(), matched_path) {
        ("GET", "/api/v1/tasks/export") => ("export", EXPORT_LIMIT),
        ("POST", "/api/v1/tasks/availability/hidden") => ("availability-hide", AVAILABILITY_LIMIT),
        ("DELETE", "/api/v1/tasks/availability/hidden/{user_id}") => {
            ("availability-unhide", AVAILABILITY_LIMIT)
        }
        _ => ("default", DEFAULT_LIMIT),
    }
}

#[derive(Clone)]
pub struct RateLimiter {
    redis: Option<Arc<Redis>>,
    local: Arc<Mutex<HashMap<String, (u64, u64)>>>,
}

impl RateLimiter {
    pub fn new(redis: Option<Redis>) -> Self {
        Self {
            redis: redis.map(Arc::new),
            local: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// The count after this hit, or `None` when the store failed (fail OPEN, `swallow_errors=True`).
    async fn increment(&self, key: &str, window: u64) -> Option<u64> {
        if let Some(redis) = &self.redis {
            return redis
                .increment_with_expiry(key, WINDOW_SECONDS + 1)
                .await
                .ok();
        }
        let mut buckets = self.local.lock().ok()?;
        if buckets.len() > 4096 {
            buckets.retain(|_, (stored_window, _)| *stored_window == window);
        }
        let (stored_window, count) = buckets.entry(key.to_owned()).or_insert((window, 0));
        if *stored_window != window {
            *stored_window = window;
            *count = 0;
        }
        *count = count.saturating_add(1);
        Some(*count)
    }
}

pub async fn request_id_middleware(mut request: Request<Body>, next: Next) -> Response<Body> {
    let inbound = request
        .headers()
        .get(request_id::HEADER)
        .and_then(|value| value.to_str().ok());
    let id = request_id::resolve(inbound);
    request.extensions_mut().insert(RequestId(id.clone()));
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

/// `PrincipalMiddleware`: verify once, never reject.
pub async fn auth_middleware(
    State(state): State<AppState>,
    mut request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let authorization = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let method = request.method().as_str().to_owned();
    let rid = request
        .extensions()
        .get::<RequestId>()
        .map(|id| id.0.clone());
    let auth: AuthResult = state
        .auth
        .inner
        .verify_bearer(authorization.as_deref(), &method, rid.as_deref())
        .await;
    request.extensions_mut().insert(auth.clone());
    VERIFIED
        .scope((authorization, method, auth), next.run(request))
        .await
}

pub async fn rate_limit_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let Some(matched) = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned())
    else {
        return next.run(request).await;
    };
    let (label, limit) = limit_for(request.method(), &matched);
    let window = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / WINDOW_SECONDS;
    let user = request
        .extensions()
        .get::<AuthResult>()
        .and_then(|result| result.as_ref().ok())
        .map(|principal| principal.user_id.as_str());
    let bucket = user.map_or_else(
        || rate_limit_ip(&request, state.trusted_proxy_hops),
        |id| format!("user:{id}"),
    );
    let key = format!("task-svc:ratelimit:{label}:{bucket}:{window}");
    let count = state.rate_limiter.increment(&key, window).await;
    let reset = (window + 1) * WINDOW_SECONDS;
    if let Some(count) = count
        && count > limit
    {
        let rid = request
            .extensions()
            .get::<RequestId>()
            .map_or("", |id| id.0.as_str())
            .to_owned();
        let mut response = error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many requests",
            &rid,
        );
        let headers = response.headers_mut();
        insert_header(headers, "retry-after", "60");
        insert_header(headers, "x-ratelimit-limit", &limit.to_string());
        insert_header(headers, "x-ratelimit-remaining", "0");
        insert_header(headers, "x-ratelimit-reset", &reset.to_string());
        return response;
    }
    let mut response = next.run(request).await;
    if let Some(count) = count {
        let headers = response.headers_mut();
        insert_header(headers, "x-ratelimit-limit", &limit.to_string());
        insert_header(
            headers,
            "x-ratelimit-remaining",
            &limit.saturating_sub(count).to_string(),
        );
        insert_header(headers, "x-ratelimit-reset", &reset.to_string());
    }
    response
}

/// Innermost layer: Starlette's JSON bodies for the router's own 404 / 405.
pub async fn json_not_found_middleware(request: Request<Body>, next: Next) -> Response<Body> {
    let response = next.run(request).await;
    let status = response.status();
    if !matches!(
        status,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
    ) || response.headers().contains_key("content-type")
    {
        return response;
    }
    let detail = if status == StatusCode::NOT_FOUND {
        "Not Found"
    } else {
        "Method Not Allowed"
    };
    let (mut parts, _) = response.into_parts();
    parts
        .headers
        .insert("content-type", HeaderValue::from_static("application/json"));
    parts.headers.remove("content-length");
    let mut out = Response::from_parts(parts, Body::from(format!(r#"{{"detail":"{detail}"}}"#)));
    *out.status_mut() = status;
    out
}

pub async fn cors_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let origin = request
        .headers()
        .get("origin")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let allowed = origin.filter(|value| allowed_origin(value, &state.web_origin, state.production));
    if request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key("access-control-request-method")
    {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::OK;
        if let Some(origin) = allowed {
            set_cors_headers(response.headers_mut(), &origin, request.headers());
        }
        return response;
    }
    let mut response = next.run(request).await;
    if let Some(origin) = allowed {
        set_cors_headers(response.headers_mut(), &origin, &HeaderMap::new());
    }
    response
}

pub async fn security_headers_middleware(request: Request<Body>, next: Next) -> Response<Body> {
    let mut response = next.run(request).await;
    for (name, value) in [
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
    ] {
        if !response.headers().contains_key(name) {
            insert_header(response.headers_mut(), name, value);
        }
    }
    response
}

pub async fn body_size_middleware(request: Request<Body>, next: Next) -> Response<Body> {
    if let Some(value) = request.headers().get("content-length") {
        let size = value.to_str().ok().and_then(|raw| raw.parse::<u64>().ok());
        match size {
            None => return raw_error(StatusCode::BAD_REQUEST, "invalid content-length"),
            Some(size) if size > MAX_BODY_BYTES => {
                return raw_error(StatusCode::PAYLOAD_TOO_LARGE, "request entity too large");
            }
            Some(_) => {}
        }
    }
    next.run(request).await
}

/// `client_ip.client_ip`: skip `hops` entries from the RIGHT of `X-Forwarded-For`, else the peer.
fn rate_limit_ip(request: &Request<Body>, hops: usize) -> String {
    let forwarded = request
        .headers()
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok());
    if hops > 0
        && let Some(header) = forwarded
    {
        let parts: Vec<&str> = header
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() >= hops
            && let Some(value) = parts
                .get(parts.len() - hops)
                .filter(|value| !value.is_empty())
        {
            return format!("ip:{value}");
        }
    }
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or_else(
            || "unknown".to_owned(),
            |ConnectInfo(addr)| addr.ip().to_string(),
        );
    format!("ip:{peer}")
}

/// `^(app://.*|file://.*|null|https?://(localhost|127\.0\.0\.1)(:\d+)?)$` (loopback only outside
/// production) or the exact `WEB_ORIGIN`.
pub fn allowed_origin(origin: &str, web_origin: &str, production: bool) -> bool {
    if origin == web_origin
        || origin == "null"
        || origin.starts_with("app://")
        || origin.starts_with("file://")
    {
        return true;
    }
    if production {
        return false;
    }
    [
        "http://localhost",
        "https://localhost",
        "http://127.0.0.1",
        "https://127.0.0.1",
    ]
    .iter()
    .any(|prefix| {
        origin == *prefix
            || origin.strip_prefix(prefix).is_some_and(|tail| {
                tail.strip_prefix(':').is_some_and(|port| {
                    !port.is_empty() && port.chars().all(|c| c.is_ascii_digit())
                })
            })
    })
}

fn set_cors_headers(headers: &mut HeaderMap, origin: &str, request_headers: &HeaderMap) {
    insert_header(headers, "access-control-allow-origin", origin);
    insert_header(headers, "access-control-allow-credentials", "true");
    insert_header(
        headers,
        "access-control-expose-headers",
        "X-Request-Id, Retry-After",
    );
    insert_header(headers, "access-control-max-age", "600");
    match request_headers
        .get("access-control-request-headers")
        .and_then(|value| value.to_str().ok())
    {
        Some(requested) => insert_header(headers, "access-control-allow-headers", requested),
        None => insert_header(headers, "access-control-allow-headers", "*"),
    }
    insert_header(
        headers,
        "access-control-allow-methods",
        "GET, HEAD, POST, PUT, DELETE, OPTIONS, PATCH",
    );
    headers.append("vary", HeaderValue::from_static("Origin"));
}

fn error_response(
    status: StatusCode,
    code: &str,
    message: &str,
    request_id: &str,
) -> Response<Body> {
    let body =
        serde_json::json!({"error": {"code": code, "message": message, "requestId": request_id}});
    let mut response = Response::new(Body::from(body.to_string()));
    *response.status_mut() = status;
    insert_header(response.headers_mut(), "content-type", "application/json");
    insert_header(response.headers_mut(), "x-request-id", request_id);
    response
}

fn raw_error(status: StatusCode, body: &'static str) -> Response<Body> {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response
}

fn insert_header(headers: &mut HeaderMap, name: &str, value: &str) {
    if let (Ok(name), Ok(value)) = (
        HeaderName::from_bytes(name.as_bytes()),
        HeaderValue::from_str(value),
    ) {
        headers.insert(name, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budgets_match_the_legacy_decorators() {
        assert_eq!(
            limit_for(&Method::GET, "/api/v1/tasks/export"),
            ("export", 15)
        );
        assert_eq!(
            limit_for(&Method::POST, "/api/v1/tasks/availability/hidden"),
            ("availability-hide", 60)
        );
        assert_eq!(
            limit_for(
                &Method::DELETE,
                "/api/v1/tasks/availability/hidden/{user_id}"
            ),
            ("availability-unhide", 60)
        );
        assert_eq!(
            limit_for(&Method::GET, "/api/v1/tasks/inbox"),
            ("default", 600)
        );
        assert_eq!(limit_for(&Method::GET, "/healthz"), ("default", 600));
    }

    #[test]
    fn origins_follow_the_legacy_regex() {
        let web = "https://app.example.com";
        assert!(allowed_origin(web, web, true));
        assert!(allowed_origin("null", web, true));
        assert!(allowed_origin("app://desktop", web, true));
        assert!(allowed_origin("file:///x/index.html", web, true));
        assert!(!allowed_origin("http://localhost:5173", web, true));
        assert!(allowed_origin("http://localhost:5173", web, false));
        assert!(allowed_origin("https://127.0.0.1", web, false));
        assert!(!allowed_origin("http://localhost:abc", web, false));
        assert!(!allowed_origin("http://localhost.evil.com", web, false));
    }

    #[test]
    fn client_ip_skips_trusted_hops_from_the_right() {
        let request = |xff: &str| {
            Request::builder()
                .header("x-forwarded-for", xff)
                .body(Body::empty())
                .unwrap()
        };
        assert_eq!(
            rate_limit_ip(&request("1.1.1.1, 2.2.2.2, 3.3.3.3"), 1),
            "ip:3.3.3.3"
        );
        assert_eq!(
            rate_limit_ip(&request("1.1.1.1, 2.2.2.2, 3.3.3.3"), 2),
            "ip:2.2.2.2"
        );
        // Fewer entries than hops: the peer (unknown here), never a client-chosen value.
        assert_eq!(rate_limit_ip(&request("9.9.9.9"), 2), "ip:unknown");
        assert_eq!(rate_limit_ip(&request("9.9.9.9"), 0), "ip:unknown");
    }

    #[tokio::test]
    async fn local_buckets_count_per_window() {
        let limiter = RateLimiter::new(None);
        assert_eq!(limiter.increment("k", 1).await, Some(1));
        assert_eq!(limiter.increment("k", 1).await, Some(2));
        assert_eq!(limiter.increment("k", 2).await, Some(1));
        assert_eq!(limiter.increment("other", 2).await, Some(1));
    }
}
