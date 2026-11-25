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

use crate::app::{AppState, AuthResult, Caller, RequestId};

const MAX_BODY_BYTES: u64 = 1 << 20;
const RATE_LIMIT: u64 = 600;
const RATE_WINDOW_SECONDS: u64 = 60;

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

    async fn increment(&self, key: &str, window: u64) -> Option<u64> {
        if let Some(redis) = &self.redis {
            return redis
                .increment_with_expiry(key, RATE_WINDOW_SECONDS + 1)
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

pub async fn auth_middleware(
    State(state): State<AppState>,
    mut request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let authorization = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok());
    let request_id = request
        .extensions()
        .get::<RequestId>()
        .map(|value| value.0.as_str());
    // Mirrors PrincipalMiddleware: verify once, cache the answer; routes that need an identity
    // turn a failure into the canonical 401/403/503. Public routes never look at it.
    let auth: AuthResult = state
        .auth
        .verify_bearer_with_claims(authorization, request.method().as_str(), request_id)
        .await
        .map(|(principal, claims)| Caller {
            plan: match claims.get("plan") {
                Some(value) if bliss_authz::truthy(value) => bliss_authz::py_str(value),
                _ => "free".to_owned(),
            },
            principal,
        });
    request.extensions_mut().insert(auth);
    next.run(request).await
}

pub async fn rate_limit_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    // slowapi's middleware only limits a request that matches a registered route (`handler is None` =>
    // `call_next`): a 404 for an unknown path never spends budget. The router sets `MatchedPath` for matches.
    if request.extensions().get::<MatchedPath>().is_none() {
        return next.run(request).await;
    }
    let window = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / RATE_WINDOW_SECONDS;
    let user = request
        .extensions()
        .get::<AuthResult>()
        .and_then(|result| result.as_ref().ok())
        .map(|caller| caller.principal.user_id.as_str());
    let bucket = user.map_or_else(
        || rate_limit_ip(&request, state.trusted_proxy_hops),
        |user_id| format!("user:{user_id}"),
    );
    let redis_key = format!("integrations-svc:ratelimit:{bucket}:{window}");
    let count = state.rate_limiter.increment(&redis_key, window).await;
    if let Some(count) = count
        && count > RATE_LIMIT
    {
        metrics::counter!("http_rate_limited_total", "service" => "integrations-svc").increment(1);
        let mut response = error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many requests",
            request
                .extensions()
                .get::<RequestId>()
                .map_or("", |id| id.0.as_str()),
        );
        response
            .headers_mut()
            .insert("retry-after", HeaderValue::from_static("60"));
        response
            .headers_mut()
            .insert("x-ratelimit-limit", HeaderValue::from_static("600"));
        response
            .headers_mut()
            .insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        return response;
    }
    let mut response = next.run(request).await;
    if let Some(count) = count {
        if crate::legacy_exact::D_I2_RETRY_AFTER_ON_SUCCESS {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let reset = window.saturating_add(1) * RATE_WINDOW_SECONDS;
            insert_header(
                response.headers_mut(),
                "retry-after",
                &reset.saturating_sub(now).to_string(),
            );
        }
        insert_header(response.headers_mut(), "x-ratelimit-limit", "600");
        insert_header(
            response.headers_mut(),
            "x-ratelimit-remaining",
            &RATE_LIMIT.saturating_sub(count).to_string(),
        );
        insert_header(
            response.headers_mut(),
            "x-ratelimit-reset",
            &(window.saturating_add(1) * RATE_WINDOW_SECONDS).to_string(),
        );
    }
    response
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
    let allowed_origin =
        origin.filter(|value| allowed_origin(value, &state.web_origin, state.production));
    if request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key("access-control-request-method")
    {
        // Starlette CORSMiddleware preflight: a plain-text 200 "OK" for an allowed origin, a plain-text
        // 400 "Disallowed CORS origin" otherwise. Credentials, methods and max-age are always sent;
        // the origin and (echoed) requested headers only for an allowed origin.
        let allowed = allowed_origin.is_some();
        let mut response = Response::new(Body::from(if allowed {
            "OK"
        } else {
            "Disallowed CORS origin"
        }));
        *response.status_mut() = if allowed {
            StatusCode::OK
        } else {
            StatusCode::BAD_REQUEST
        };
        let headers = response.headers_mut();
        insert_header(headers, "content-type", "text/plain; charset=utf-8");
        insert_header(
            headers,
            "access-control-allow-methods",
            "DELETE, GET, HEAD, OPTIONS, PATCH, POST, PUT, QUERY",
        );
        insert_header(headers, "access-control-max-age", "600");
        insert_header(headers, "access-control-allow-credentials", "true");
        headers.append(
            "vary",
            HeaderValue::from_static(
                "Origin, Access-Control-Request-Method, Access-Control-Request-Headers, Access-Control-Request-Private-Network",
            ),
        );
        if let Some(origin) = allowed_origin {
            insert_header(headers, "access-control-allow-origin", &origin);
            if let Some(requested) = request
                .headers()
                .get("access-control-request-headers")
                .and_then(|v| v.to_str().ok())
            {
                insert_header(headers, "access-control-allow-headers", requested);
            }
        }
        return response;
    }
    let mut response = next.run(request).await;
    // Starlette's CORSMiddleware (credentials + explicit origins) stamps `Vary: Origin` on every
    // response, with or without an Origin header.
    response
        .headers_mut()
        .append("vary", HeaderValue::from_static("Origin"));
    if let Some(origin) = allowed_origin {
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
        let Ok(raw) = value.to_str() else {
            return raw_error(StatusCode::BAD_REQUEST, "invalid content-length");
        };
        let Ok(size) = raw.parse::<u64>() else {
            return raw_error(StatusCode::BAD_REQUEST, "invalid content-length");
        };
        if size > MAX_BODY_BYTES {
            // Drain (a bounded amount of) the body before answering: replying while the client is
            // still sending resets the connection, and the client sees a broken pipe, not a 413.
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                axum::body::to_bytes(request.into_body(), 16 << 20),
            )
            .await;
            return raw_error(StatusCode::PAYLOAD_TOO_LARGE, "request entity too large");
        }
    }
    next.run(request).await
}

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
            .filter(|s| !s.is_empty())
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
        .map(|ConnectInfo(addr)| addr.ip().to_string())
        .unwrap_or_else(|| "unknown".to_owned());
    format!("ip:{peer}")
}

fn allowed_origin(origin: &str, web_origin: &str, production: bool) -> bool {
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

fn set_cors_headers(headers: &mut HeaderMap, origin: &str, _request_headers: &HeaderMap) {
    // Simple (non-preflight) responses: Starlette adds only these.
    insert_header(headers, "access-control-allow-origin", origin);
    insert_header(headers, "access-control-allow-credentials", "true");
    insert_header(
        headers,
        "access-control-expose-headers",
        "X-Request-Id, Retry-After",
    );
}

fn error_response(
    status: StatusCode,
    code: &str,
    message: &str,
    request_id: &str,
) -> Response<Body> {
    let body = serde_json::json!({
        "error": { "code": code, "message": message, "requestId": request_id }
    });
    let mut response = Response::new(Body::from(body.to_string()));
    *response.status_mut() = status;
    insert_header(response.headers_mut(), "content-type", "application/json");
    if let Ok(value) = HeaderValue::from_str(request_id) {
        response.headers_mut().insert("x-request-id", value);
    }
    response
}

fn raw_error(status: StatusCode, body: &'static str) -> Response<Body> {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response
}

fn insert_header(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let (Ok(name), Ok(value)) = (
        HeaderName::from_bytes(name.as_bytes()),
        HeaderValue::from_str(value),
    ) {
        headers.insert(name, value);
    }
}

/// axum attaches `Allow` to a 405 AFTER the layers of the router that produced it, so rewriting it has
/// to happen from a layer on an OUTER router that treats the whole application as its fallback.
pub fn wrap_allow(inner: axum::Router) -> axum::Router {
    axum::Router::new()
        .fallback_service(inner)
        .layer(axum::middleware::from_fn(allow_header_middleware))
}

/// Outermost: make `Allow` look like Starlette's (sorted, `", "`-separated, no implicit HEAD) on every
/// 405, and never present on a CORS preflight answer.
pub async fn allow_header_middleware(request: Request<Body>, next: Next) -> Response<Body> {
    let preflight = request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key("access-control-request-method");
    let mut response = next.run(request).await;
    if preflight {
        response.headers_mut().remove("allow");
    } else if response.status() == StatusCode::METHOD_NOT_ALLOWED
        && let Some(raw) = response
            .headers()
            .get("allow")
            .and_then(|v| v.to_str().ok())
    {
        let mut methods: Vec<&str> = raw
            .split(',')
            .map(str::trim)
            .filter(|m| *m != "HEAD")
            .collect();
        methods.sort_unstable();
        if let Ok(value) = HeaderValue::from_str(&methods.join(", ")) {
            response.headers_mut().insert("allow", value);
        }
    }
    response
}

#[cfg(test)]
mod allow_tests {
    use super::*;
    use axum::Router;
    use axum::routing::get;
    use tower::ServiceExt as _;

    async fn call(method: Method, preflight: bool) -> Response<Body> {
        let app = wrap_allow(Router::new().route("/x", get(|| async { "ok" })));
        let mut builder = Request::builder().method(method).uri("/x");
        if preflight {
            builder = builder.header("access-control-request-method", "GET");
        }
        app.oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn allow_matches_starlette_on_405_and_is_absent_on_preflight() {
        let r = call(Method::POST, false).await;
        assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(r.headers()["allow"], "GET");
        let r = call(Method::OPTIONS, true).await;
        assert!(r.headers().get("allow").is_none());
    }
}
