//! HTTP middleware stack (`app/main.py::_configure_middleware`, `middleware.py`, `rate_limit.py`,
//! `billing/suspension.py`, `authz_publish.py`).
//!
//! Legacy order (outermost first): CORS, body-size limit, security headers, request id, sensitive per-IP limiter,
//! principal (best-effort bearer verification, never rejects), suspended-organization gate, default limiter,
//! authorization-publish (after a successful mutating request, before the response leaves). In axum the FIRST `.layer`
//! call is innermost, so [`apply`] adds them in the reverse of that list and then wraps the router in
//! `bliss_http_metrics::instrument` LAST (outermost) so 401/429/413 answered here are counted.
//!
//! Differences recorded in the migration doc: a request body that exceeds 1 MiB WITHOUT a `Content-Length` is cut by
//! axum's body limit rather than by the streaming check (status 413 either way; body text differs).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::OnceLock;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::IntoResponse;
use regex::Regex;
use serde_json::json;
use std::net::SocketAddr;

use crate::authz_publish::{Publisher, is_billing_path, is_safe_method};
use crate::ratelimit::{DEFAULT_LIMIT, DEFAULT_WINDOW_SECONDS, sensitive_rule};
use crate::security::{CachedPrincipal, client_ip, verify_bearer};
use crate::state::AppState;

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

/// Assemble the stack around `router` (state already attached with `with_state`).
pub fn apply(router: Router, state: AppState) -> Router {
    let router = router
        .layer(from_fn_with_state(state.clone(), authz_publish_middleware))
        .layer(from_fn_with_state(
            state.clone(),
            default_rate_limit_middleware,
        ))
        .layer(from_fn_with_state(state.clone(), suspended_org_middleware))
        .layer(from_fn_with_state(state.clone(), principal_middleware))
        .layer(from_fn_with_state(
            state.clone(),
            sensitive_rate_limit_middleware,
        ))
        .layer(from_fn(request_id_middleware))
        .layer(from_fn(security_headers_middleware))
        .layer(from_fn(body_size_middleware))
        .layer(from_fn_with_state(state, cors_middleware));
    bliss_http_metrics::instrument(router)
}

fn set(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        headers.insert(HeaderName::from_static(name), v);
    }
}

fn inbound_request_id(headers: &HeaderMap) -> String {
    headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned()
}

fn plain(status: StatusCode, body: &'static str) -> Response<Body> {
    let mut r = Response::new(Body::from(body));
    *r.status_mut() = status;
    set(r.headers_mut(), "content-type", "text/plain; charset=utf-8");
    r
}

fn rate_limited(request_id: &str, retry_after: i64) -> Response<Body> {
    let body = json!({"error": {"code": "rate_limited", "message": "too many requests", "requestId": request_id}});
    let mut r = Response::new(Body::from(body.to_string()));
    *r.status_mut() = StatusCode::TOO_MANY_REQUESTS;
    set(r.headers_mut(), "content-type", "application/json");
    set(r.headers_mut(), "retry-after", &retry_after.to_string());
    set(r.headers_mut(), "x-request-id", request_id);
    r
}

// ── request id / security headers / body size ───────────────────────────────

pub async fn request_id_middleware(mut request: Request<Body>, next: Next) -> Response<Body> {
    let inbound = request
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok());
    let id = bliss_error::request_id::resolve(inbound);
    request.extensions_mut().insert(RequestIdExt(id.clone()));
    bliss_error::request_id::scope(id.clone(), async move {
        let mut response = next.run(request).await;
        if let Ok(v) = HeaderValue::from_str(&id) {
            response
                .headers_mut()
                .insert(HeaderName::from_static("x-request-id"), v);
        }
        response
    })
    .await
}

#[derive(Clone, Debug)]
pub struct RequestIdExt(pub String);

pub async fn security_headers_middleware(request: Request<Body>, next: Next) -> Response<Body> {
    let mut response = next.run(request).await;
    for (name, value) in SECURITY_HEADERS {
        if !response.headers().contains_key(name)
            && let (Ok(n), Ok(v)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            )
        {
            response.headers_mut().insert(n, v);
        }
    }
    response
}

pub async fn body_size_middleware(request: Request<Body>, next: Next) -> Response<Body> {
    if let Some(value) = request.headers().get("content-length") {
        let parsed = value
            .to_str()
            .ok()
            .and_then(|s| s.trim().parse::<i128>().ok());
        match parsed {
            None => return plain(StatusCode::BAD_REQUEST, "invalid content-length"),
            Some(n) if n < 0 => return plain(StatusCode::BAD_REQUEST, "invalid content-length"),
            Some(n) if n as u128 > u128::from(MAX_BODY_BYTES) => {
                return plain(StatusCode::PAYLOAD_TOO_LARGE, "request entity too large");
            }
            _ => {}
        }
    }
    next.run(request).await
}

// ── CORS ─────────────────────────────────────────────────────────────────────

fn cors_origin_allowed(origin: &str, web_origin: &str, production: bool) -> bool {
    static PROD: OnceLock<Regex> = OnceLock::new();
    static DEV: OnceLock<Regex> = OnceLock::new();
    if origin == web_origin {
        return true;
    }
    #[allow(
        clippy::expect_used,
        reason = "constant pattern, compiled once; exercised by the origin unit tests"
    )]
    let re = if production {
        PROD.get_or_init(|| Regex::new(r"^(app://.*|file://.*|null)$").expect("static regex"))
    } else {
        DEV.get_or_init(|| {
            Regex::new(r"^(app://.*|file://.*|null|https?://(localhost|127\.0\.0\.1)(:\d+)?)$")
                .expect("static regex")
        })
    };
    re.is_match(origin)
}

pub async fn cors_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let origin = request
        .headers()
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let allowed =
        origin.filter(|o| cors_origin_allowed(o, &state.settings.web_origin, state.production()));
    let is_preflight = request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key("access-control-request-method");
    if is_preflight {
        let mut response = plain(StatusCode::OK, "OK");
        if let Some(origin) = allowed {
            cors_headers(
                response.headers_mut(),
                &origin,
                request
                    .headers()
                    .get("access-control-request-headers")
                    .and_then(|v| v.to_str().ok()),
            );
        } else {
            *response.status_mut() = StatusCode::BAD_REQUEST;
            *response.body_mut() = Body::from("Disallowed CORS origin");
        }
        return response;
    }
    let mut response = next.run(request).await;
    if let Some(origin) = allowed {
        let h = response.headers_mut();
        set(h, "access-control-allow-origin", &origin);
        set(h, "access-control-allow-credentials", "true");
        set(
            h,
            "access-control-expose-headers",
            "X-Request-Id, Retry-After",
        );
        h.append("vary", HeaderValue::from_static("Origin"));
    }
    response
}

fn cors_headers(h: &mut HeaderMap, origin: &str, requested: Option<&str>) {
    set(h, "access-control-allow-origin", origin);
    set(h, "access-control-allow-credentials", "true");
    set(
        h,
        "access-control-allow-methods",
        "DELETE, GET, HEAD, OPTIONS, PATCH, POST, PUT",
    );
    set(h, "access-control-max-age", "600");
    if let Some(r) = requested {
        set(h, "access-control-allow-headers", r);
    }
    h.append("vary", HeaderValue::from_static("Origin"));
}

// ── sensitive per-endpoint limiter ───────────────────────────────────────────

pub async fn sensitive_rate_limit_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    let Some((limit, window)) =
        sensitive_rule(&method, &path, state.settings.captcha_rate_limit_per_minute)
    else {
        return next.run(request).await;
    };
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    let ip = client_ip(
        request.headers(),
        peer.as_ref(),
        state.settings.trusted_proxy_hops,
    );
    let (allowed, retry_after) = state
        .limiter
        .check_sensitive(&method, &path, &ip, limit, window)
        .await;
    if !allowed {
        return rate_limited(&inbound_request_id(request.headers()), retry_after);
    }
    next.run(request).await
}

// ── principal (never rejects) ────────────────────────────────────────────────

pub async fn principal_middleware(
    State(state): State<AppState>,
    mut request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let authorization = request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let principal = match authorization
        .as_deref()
        .filter(|a| a.to_lowercase().starts_with("bearer "))
    {
        Some(auth) => {
            let rid = bliss_error::request_id::current();
            verify_bearer(
                &state,
                Some(auth),
                request.method().as_str(),
                Some(rid.as_str()).filter(|r| !r.is_empty()),
            )
            .await
            .ok()
            .map(|(p, _)| p)
        }
        None => None,
    };
    request.extensions_mut().insert(CachedPrincipal(principal));
    next.run(request).await
}

// ── suspended organization ───────────────────────────────────────────────────

fn admin_allowlist() -> &'static [(Method, Regex)] {
    static LIST: OnceLock<Vec<(Method, Regex)>> = OnceLock::new();
    LIST.get_or_init(|| {
        [
            (Method::GET, r"^/auth/billing/status$"),
            (Method::POST, r"^/auth/billing/(handover|refresh)$"),
            (Method::GET, r"^/auth/me$"),
            (Method::GET, r"^/auth/orgs$"),
            (Method::POST, r"^/auth/refresh$"),
            (Method::POST, r"^/auth/logout$"),
            (Method::POST, r"^/auth/orgs/[^/]+/switch$"),
            // The second factor an org switch asked for: credentialed by the pending token in the BODY, while the
            // Bearer sent with it belongs to the org being LEFT. The switch is allowlisted just above; without
            // this a suspended source org could start a switch it could never finish (parity with the Python
            // `billing/suspension.py` allowlist, incident 2026-12-23).
            (Method::POST, r"^/auth/mfa/challenge/verify$"),
            // The client's own kill-switch / minimum-version document (read-only); not the org's data.
            (Method::GET, r"^/config/client$"),
            (Method::GET, r"^/auth/sessions$"),
            (Method::GET, r"^/\.well-known/[^/]+$"),
            (Method::GET, r"^/(healthz|readyz)$"),
        ]
        .into_iter()
        .filter_map(|(m, p)| Regex::new(p).ok().map(|r| (m, r)))
        .collect()
    })
}

/// `admin_path_allowed`.
pub fn admin_path_allowed(method: &Method, path: &str) -> bool {
    admin_allowlist()
        .iter()
        .any(|(m, re)| m == method && re.is_match(path))
}

pub async fn suspended_org_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let principal = request
        .extensions()
        .get::<CachedPrincipal>()
        .and_then(|c| c.0.clone());
    if let Some(p) = principal
        && !p.is_super_admin()
        && !admin_path_allowed(request.method(), request.uri().path())
        && state.guard.org_suspended(&p.org_id).await
    {
        let body = json!({"error": {"code": "ORG_SUSPENDED", "message": "this organization's subscription is suspended; renew it from Settings \u{2192} Subscription"}});
        let mut r = Response::new(Body::from(body.to_string()));
        *r.status_mut() = StatusCode::FORBIDDEN;
        set(r.headers_mut(), "content-type", "application/json");
        return r;
    }
    next.run(request).await
}

// ── default limiter (slowapi 120/minute, D-06) ───────────────────────────────

pub async fn default_rate_limit_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let principal = request
        .extensions()
        .get::<CachedPrincipal>()
        .and_then(|c| c.0.clone());
    let bucket = match principal {
        Some(p) if !p.user_id.is_empty() => format!("user:{}", p.user_id),
        _ => {
            let peer = request
                .extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0);
            format!(
                "ip:{}",
                client_ip(
                    request.headers(),
                    peer.as_ref(),
                    state.settings.trusted_proxy_hops
                )
            )
        }
    };
    let hit = state.limiter.hit_default(&bucket).await;
    if let Some((count, _)) = hit
        && count > DEFAULT_LIMIT
    {
        metrics::counter!("http_rate_limited_total", "service" => "auth-svc").increment(1);
        return rate_limited(&inbound_request_id(request.headers()), 60);
    }
    let mut response = next.run(request).await;
    if let Some((count, window)) = hit {
        let h = response.headers_mut();
        set(h, "x-ratelimit-limit", &DEFAULT_LIMIT.to_string());
        set(
            h,
            "x-ratelimit-remaining",
            &DEFAULT_LIMIT.saturating_sub(count).to_string(),
        );
        set(
            h,
            "x-ratelimit-reset",
            &((window + 1) * DEFAULT_WINDOW_SECONDS).to_string(),
        );
    }
    response
}

// ── authorization publish ────────────────────────────────────────────────────

pub async fn authz_publish_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    let response = next.run(request).await;
    if is_safe_method(&method) || response.status().as_u16() >= 400 || !state.publisher.enabled() {
        return response;
    }
    let outcome = async {
        state.publisher.flush_pending().await?;
        if is_billing_path(&path) {
            state.publisher.sync_org_suspensions().await?;
        }
        Ok::<(), crate::authz_publish::PublishError>(())
    }
    .await;
    match outcome {
        Ok(()) => response,
        Err(error) => {
            Publisher::record_request_failure();
            tracing::error!(path = %path, error = %error, "authz_publish_failed");
            let body = json!({"error": {"code": "AUTHZ_PROPAGATION_PENDING", "message": "the change was saved but could not be enforced everywhere yet; retry shortly"}});
            let mut r = Response::new(Body::from(body.to_string()));
            *r.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
            set(r.headers_mut(), "content-type", "application/json");
            set(r.headers_mut(), "retry-after", "5");
            r.into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_allowlist_is_anchored() {
        assert!(admin_path_allowed(&Method::GET, "/auth/me"));
        assert!(!admin_path_allowed(&Method::GET, "/auth/members"));
        assert!(admin_path_allowed(&Method::POST, "/auth/orgs/abc/switch"));
        assert!(!admin_path_allowed(&Method::POST, "/auth/me"));
        assert!(admin_path_allowed(&Method::GET, "/.well-known/jwks.json"));
    }

    #[test]
    fn the_challenge_that_completes_a_switch_and_the_client_config_are_allowlisted_only_as_such() {
        assert!(admin_path_allowed(&Method::POST, "/auth/mfa/challenge/verify"));
        assert!(!admin_path_allowed(&Method::GET, "/auth/mfa/challenge/verify"));
        assert!(!admin_path_allowed(&Method::POST, "/auth/mfa/disable"));
        assert!(admin_path_allowed(&Method::GET, "/config/client"));
        assert!(!admin_path_allowed(&Method::POST, "/config/client"));
    }

    #[test]
    fn cors_origin_rules() {
        assert!(cors_origin_allowed("https://app.x", "https://app.x", true));
        assert!(cors_origin_allowed("null", "https://app.x", true));
        assert!(!cors_origin_allowed(
            "http://localhost:3000",
            "https://app.x",
            true
        ));
        assert!(cors_origin_allowed(
            "http://localhost:3000",
            "https://app.x",
            false
        ));
        assert!(!cors_origin_allowed(
            "https://evil.x",
            "https://app.x",
            false
        ));
    }
}
