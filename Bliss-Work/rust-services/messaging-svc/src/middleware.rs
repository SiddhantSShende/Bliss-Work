//! HTTP middleware of `internal/middleware/*` and the router prologue of `internal/api/api.go`:
//! request id + security headers (`requestid.go`, `security.go`), CORS (go-chi/cors options of `Router`),
//! the token-bucket limiter (`ratelimit*.go`, in-process half), and the Idempotency-Key claim
//! (`idempotency*.go`).
//!
//! DIFFERENCES (recorded in the migration doc): the fleet-wide Redis bucket is not ported (needs an EVAL helper in
//! `bliss-redis`; the legacy limiter also degrades to the in-process buckets whenever Redis cannot answer); there is
//! no panic recoverer (the workspace denies `panic`, and a panicking handler task is not caught here).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use serde_json::json;
use sqlx::Row;

use crate::apierror::{ApiError, ErrorStatus};
use crate::auth::Claims;
use crate::gojson::http_error;
use crate::{reqctx, slog};

// ---------------------------------------------------------------------------------------------------------
// request id + security headers + CORS
// ---------------------------------------------------------------------------------------------------------

/// `SecurityHeaderSet` (set only when the handler did not already set the header).
pub const SECURITY_HEADERS: [(&str, &str); 6] = [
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

#[derive(Clone)]
pub struct CorsConfig {
    pub web_origin: String,
}

/// `AllowOriginFunc`: the web origin itself, desktop origins (`file://...`, `app://...`, the literal `null`), and
/// loopback origins only when the web origin is not an `https://` one.
pub fn origin_allowed(web_origin: &str, origin: &str) -> bool {
    if origin == web_origin
        || origin.starts_with("file://")
        || origin.starts_with("app://")
        || origin == "null"
    {
        return true;
    }
    if web_origin.starts_with("https://") {
        return false;
    }
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"));
    let Some(rest) = rest else { return false };
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    (host == "localhost" || host == "127.0.0.1")
        && port.is_none_or(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
}

/// Outermost application layer (inside `bliss_http_metrics::go::instrument`): request id, CORS, security headers,
/// and the temporary 403 `authdiag` line of `mapErrR`.
pub async fn request_context(
    State(cors): State<CorsConfig>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let rid = reqctx::resolve(
        request
            .headers()
            .get(reqctx::HEADER)
            .and_then(|value| value.to_str().ok()),
    );
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let origin = request
        .headers()
        .get("origin")
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned);
    let preflight = method == Method::OPTIONS
        && request
            .headers()
            .contains_key("access-control-request-method");
    let requested_headers = request
        .headers()
        .get("access-control-request-headers")
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned);
    let requested_method = request
        .headers()
        .get("access-control-request-method")
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned);
    let allowed_origin = origin.filter(|origin| origin_allowed(&cors.web_origin, origin));

    let mut response = if preflight {
        // go-chi/cors answers the preflight itself (204) before any route or auth runs.
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NO_CONTENT;
        if let Some(origin) = &allowed_origin {
            let headers = response.headers_mut();
            set(headers, "access-control-allow-origin", origin);
            set(headers, "access-control-allow-credentials", "true");
            if let Some(method) = &requested_method {
                set(headers, "access-control-allow-methods", method);
            }
            if let Some(requested) = &requested_headers {
                set(headers, "access-control-allow-headers", requested);
            }
            set(headers, "access-control-max-age", "600");
            set(
                headers,
                "vary",
                "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
            );
        }
        response
    } else {
        let mut response = reqctx::scope(rid.clone(), next.run(request)).await;
        if let Some(origin) = &allowed_origin {
            let headers = response.headers_mut();
            set(headers, "access-control-allow-origin", origin);
            set(headers, "access-control-allow-credentials", "true");
            set(
                headers,
                "access-control-expose-headers",
                "X-Request-Id, Retry-After",
            );
            headers.append("vary", HeaderValue::from_static("Origin"));
        }
        response
    };
    if response
        .extensions()
        .get::<ErrorStatus>()
        .is_some_and(|status| status.0 == 403)
    {
        // The only chokepoint of 403s: authenticated, then refused authorization (never a bearer problem).
        slog::info(
            "authdiag",
            &[
                ("method", json!(method.as_str())),
                ("path", json!(path)),
                ("request_id", json!(rid)),
                ("status", json!(403)),
            ],
        );
    }
    let headers = response.headers_mut();
    set(headers, reqctx::HEADER, &rid);
    for (name, value) in SECURITY_HEADERS {
        if !headers.contains_key(name) {
            headers.insert(name, HeaderValue::from_static(value));
        }
    }
    response
}

fn set(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        headers.insert(name, value);
    }
}

// ---------------------------------------------------------------------------------------------------------
// rate limiting (in-process token buckets)
// ---------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub ip_per_minute: u32,
    pub user_reads_per_minute: u32,
    pub user_writes_per_minute: u32,
}

/// `DefaultLimits`.
pub const DEFAULT_LIMITS: Limits = Limits {
    ip_per_minute: 300,
    user_reads_per_minute: 600,
    user_writes_per_minute: 120,
};
pub const INTERNAL_PER_MINUTE: u32 = 6000;
pub const LIVEKIT_PER_MINUTE: u32 = 3000;

const NUM_SHARDS: usize = 64;
const MAX_PER_SHARD: usize = 1024;
const BUCKET_TTL: Duration = Duration::from_secs(300);
const EVICT_SAMPLE: usize = 8;

struct Bucket {
    tokens: f64,
    refilled: Instant,
    touched: Instant,
    rate_per_second: f64,
    burst: f64,
}

pub struct Limiter {
    pub limits: Limits,
    shards: Vec<Mutex<HashMap<String, Bucket>>>,
    trusted_proxy_hops: usize,
}

fn fnv1a(key: &str) -> u32 {
    let mut hash: u32 = 2_166_136_261;
    for byte in key.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    hash
}

impl Limiter {
    pub fn new(limits: Limits, trusted_proxy_hops: usize) -> Self {
        Self {
            limits,
            shards: (0..NUM_SHARDS)
                .map(|_| Mutex::new(HashMap::new()))
                .collect(),
            trusted_proxy_hops,
        }
    }

    /// `Allow`: one token from the in-process bucket for `key`; burst = rate per minute, refill `per_minute / 60` per
    /// second (`rate.Every(time.Minute/perMin)`).
    pub fn allow(&self, key: &str, per_minute: u32) -> bool {
        self.allow_at(key, per_minute, Instant::now())
    }

    fn allow_at(&self, key: &str, per_minute: u32, now: Instant) -> bool {
        if per_minute == 0 {
            return false;
        }
        let shard = &self.shards[(fnv1a(key) as usize) % NUM_SHARDS];
        let mut map = shard.lock().unwrap_or_else(PoisonError::into_inner);
        if !map.contains_key(key) && map.len() >= MAX_PER_SHARD {
            evict_one(&mut map, now);
        }
        let burst = f64::from(per_minute);
        let bucket = map.entry(key.to_owned()).or_insert(Bucket {
            tokens: burst,
            refilled: now,
            touched: now,
            rate_per_second: burst / 60.0,
            burst,
        });
        bucket.touched = now;
        let elapsed = now.saturating_duration_since(bucket.refilled).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * bucket.rate_per_second).min(bucket.burst);
        bucket.refilled = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// `sweep`: drop buckets idle for more than five minutes.
    pub fn sweep(&self, now: Instant) {
        for shard in &self.shards {
            let mut map = shard.lock().unwrap_or_else(PoisonError::into_inner);
            map.retain(|_, bucket| now.saturating_duration_since(bucket.touched) <= BUCKET_TTL);
        }
    }

    pub fn spawn_sweeper(self: &Arc<Self>) {
        let limiter = Arc::clone(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            loop {
                tick.tick().await;
                limiter.sweep(Instant::now());
            }
        });
    }

    /// `clientIP`: the entry `trusted_proxy_hops` from the RIGHT of `X-Forwarded-For`, else the peer address.
    pub fn client_ip(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
        client_ip(self.trusted_proxy_hops, headers, peer)
    }
}

/// Approximately-LRU eviction: prefer an expired entry, else the oldest of the first 8 inspected.
fn evict_one(map: &mut HashMap<String, Bucket>, now: Instant) {
    let mut victim: Option<(String, Instant)> = None;
    for (seen, (key, bucket)) in map.iter().enumerate() {
        if now.saturating_duration_since(bucket.touched) > BUCKET_TTL {
            let key = key.clone();
            map.remove(&key);
            return;
        }
        if victim
            .as_ref()
            .is_none_or(|(_, touched)| bucket.touched < *touched)
        {
            victim = Some((key.clone(), bucket.touched));
        }
        if seen + 1 >= EVICT_SAMPLE {
            break;
        }
    }
    if let Some((key, _)) = victim {
        map.remove(&key);
    }
}

pub fn client_ip(hops: usize, headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    if hops > 0
        && let Some(forwarded) = headers
            .get("x-forwarded-for")
            .and_then(|value| value.to_str().ok())
    {
        let parts: Vec<&str> = forwarded
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() >= hops {
            let candidate = parts[parts.len() - hops];
            if !candidate.is_empty() {
                return candidate.to_owned();
            }
        }
    }
    peer.map_or_else(String::new, |peer| peer.ip().to_string())
}

fn is_write(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

/// Which budget a limiter layer applies.
#[derive(Clone)]
pub enum LimitKind {
    /// `PerIPMiddleware`.
    PerIp,
    /// `PerIPBudget(name, perMinute)`.
    IpBudget(&'static str, u32),
    /// `PerUserMiddleware` (after auth; no claims -> pass through).
    PerUser,
}

#[derive(Clone)]
pub struct LimitState {
    pub limiter: Arc<Limiter>,
    pub kind: LimitKind,
}

pub async fn rate_limit(
    State(state): State<LimitState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let limiter = &state.limiter;
    let allowed = match &state.kind {
        LimitKind::PerIp | LimitKind::IpBudget(..) => {
            let peer = request
                .extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .map(|info| info.0);
            let ip = limiter.client_ip(request.headers(), peer);
            match &state.kind {
                LimitKind::IpBudget(name, per_minute) => {
                    limiter.allow(&format!("{name}:{ip}"), *per_minute)
                }
                _ => limiter.allow(&format!("ip:{ip}"), limiter.limits.ip_per_minute),
            }
        }
        LimitKind::PerUser => match request.extensions().get::<Claims>() {
            None => true,
            Some(claims) if claims.user_id.is_empty() => true,
            Some(claims) => {
                if is_write(request.method()) {
                    limiter.allow(
                        &format!("user:{}:w", claims.user_id),
                        limiter.limits.user_writes_per_minute,
                    )
                } else {
                    limiter.allow(
                        &format!("user:{}:r", claims.user_id),
                        limiter.limits.user_reads_per_minute,
                    )
                }
            }
        },
    };
    if allowed {
        next.run(request).await
    } else {
        ApiError::rate_limited().into_response()
    }
}

// ---------------------------------------------------------------------------------------------------------
// request body cap
// ---------------------------------------------------------------------------------------------------------

/// `smallBody`: 1 MiB for ordinary JSON routes.
pub const SMALL_BODY: usize = 1 << 20;

/// Read a body with a hard cap. Over the cap is the Go `MaxBytesReader` behaviour: the decode fails and the handler
/// answers `400 invalid body`.
#[allow(
    clippy::result_unit_err,
    reason = "the unit error is a deliberate reject signal; callers only branch on it"
)]
pub async fn read_capped(body: Body, cap: usize) -> Result<Vec<u8>, ()> {
    axum::body::to_bytes(body, cap)
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|_| ())
}

// ---------------------------------------------------------------------------------------------------------
// Idempotency-Key
// ---------------------------------------------------------------------------------------------------------

pub const STALE_CLAIM_SECONDS: f64 = 120.0;
pub const MAX_STORED_RESPONSE: usize = 64 << 10;
const CLAIM_ATTEMPTS: usize = 3;

#[derive(Debug, PartialEq, Eq)]
enum Claim {
    Fresh,
    Replay(Option<Stored>),
    InFlight,
    OtherRoute,
}

#[derive(Debug, PartialEq, Eq, Clone)]
struct Stored {
    status: u16,
    content_type: Option<String>,
    body: Vec<u8>,
}

#[derive(Clone)]
pub struct IdempotencyState {
    pub db: Db,
}

async fn claim(db: &Db, user: &str, key: &str, route: &str) -> Result<Claim, String> {
    let user = uuid::Uuid::parse_str(user).map_err(|e| e.to_string())?;
    for _ in 0..CLAIM_ATTEMPTS {
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| e.to_string())?;
        let claimed: Option<bool> = sqlx::query_scalar(
            "INSERT INTO idempotency_keys AS k (user_id, key, route, state, updated_at) \
             VALUES ($1, $2, $3, 'in_progress', now()) \
             ON CONFLICT (user_id, key) DO UPDATE SET updated_at = now() \
              WHERE k.state = 'in_progress' AND k.route = EXCLUDED.route \
                AND k.updated_at < now() - make_interval(secs => $4) \
             RETURNING true",
        )
        .bind(user)
        .bind(key)
        .bind(route)
        .bind(STALE_CLAIM_SECONDS)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| e.to_string())?;
        if claimed.is_some() {
            tx.commit().await.map_err(|e| e.to_string())?;
            return Ok(Claim::Fresh);
        }
        let held = sqlx::query(
            "SELECT route, state, response_status, response_type, response_body \
               FROM idempotency_keys WHERE user_id = $1 AND key = $2",
        )
        .bind(user)
        .bind(key)
        .fetch_optional(tx.conn())
        .await
        .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        let Some(row) = held else { continue };
        let held_route: String = row.try_get("route").map_err(|e| e.to_string())?;
        let state: String = row.try_get("state").map_err(|e| e.to_string())?;
        if !held_route.is_empty() && held_route != route {
            return Ok(Claim::OtherRoute);
        }
        if state == "in_progress" {
            return Ok(Claim::InFlight);
        }
        let status: Option<i32> = row.try_get("response_status").map_err(|e| e.to_string())?;
        let content_type: Option<String> =
            row.try_get("response_type").map_err(|e| e.to_string())?;
        let body: Option<Vec<u8>> = row.try_get("response_body").map_err(|e| e.to_string())?;
        return Ok(Claim::Replay(status.map(|status| Stored {
            status: status as u16,
            content_type,
            body: body.unwrap_or_default(),
        })));
    }
    Ok(Claim::InFlight)
}

async fn complete(
    db: &Db,
    user: &str,
    key: &str,
    route: &str,
    stored: Option<&Stored>,
) -> Result<(), String> {
    let user = uuid::Uuid::parse_str(user).map_err(|e| e.to_string())?;
    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query(
        "UPDATE idempotency_keys SET state = 'done', updated_at = now(), \
                response_status = $4, response_type = $5, response_body = $6 \
          WHERE user_id = $1 AND key = $2 AND route = $3 AND state = 'in_progress'",
    )
    .bind(user)
    .bind(key)
    .bind(route)
    .bind(stored.map(|s| i32::from(s.status)))
    .bind(stored.and_then(|s| s.content_type.clone()))
    .bind(stored.map(|s| s.body.clone()))
    .execute(tx.conn())
    .await
    .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())
}

async fn release(db: &Db, user: &str, key: &str) -> Result<(), String> {
    let user = uuid::Uuid::parse_str(user).map_err(|e| e.to_string())?;
    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(|e| e.to_string())?;
    sqlx::query(
        "DELETE FROM idempotency_keys WHERE user_id = $1 AND key = $2 AND state = 'in_progress'",
    )
    .bind(user)
    .bind(key)
    .execute(tx.conn())
    .await
    .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())
}

fn replay(stored: Option<Stored>) -> Response {
    let mut response = match stored {
        Some(stored) if stored.status != 0 && stored.status != 204 => {
            let mut response = Response::new(Body::from(stored.body));
            *response.status_mut() = StatusCode::from_u16(stored.status).unwrap_or(StatusCode::OK);
            if let Some(content_type) = stored
                .content_type
                .as_deref()
                .and_then(|v| HeaderValue::from_str(v).ok())
            {
                response.headers_mut().insert("content-type", content_type);
            }
            response
        }
        _ => {
            let mut response = Response::new(Body::empty());
            *response.status_mut() = StatusCode::NO_CONTENT;
            response
        }
    };
    response
        .headers_mut()
        .insert("idempotent-replayed", HeaderValue::from_static("true"));
    response
}

/// `Idempotency`: header absent -> pass through; present -> claim, run, then record (2xx) or release (anything else).
pub async fn idempotency(
    State(state): State<IdempotencyState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let Some(key) = request
        .headers()
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
    else {
        return next.run(request).await;
    };
    if key.len() > 128 {
        return http_error(400, "{\"error\":\"idempotency key too long\"}");
    }
    let Some(claims) = request.extensions().get::<Claims>().cloned() else {
        return http_error(401, "{\"error\":\"missing auth context\"}");
    };
    let route = format!("{} {}", request.method(), request.uri().path());
    let user = claims.user_id;
    match claim(&state.db, &user, &key, &route).await {
        Err(error) => {
            slog::error(
                "idempotency claim failed",
                &[
                    ("user", json!(user)),
                    ("key_len", json!(key.len())),
                    ("err", json!(error)),
                ],
            );
            return http_error(500, "{\"error\":\"internal error\"}");
        }
        Ok(Claim::Replay(stored)) => return replay(stored),
        Ok(Claim::InFlight) => {
            let mut response = envelope(
                409,
                "conflict",
                "a request with this idempotency key is still being processed",
            );
            response
                .headers_mut()
                .insert("retry-after", HeaderValue::from_static("1"));
            return response;
        }
        Ok(Claim::OtherRoute) => {
            return envelope(
                422,
                "validation_error",
                "this idempotency key was already used for a different request",
            );
        }
        Ok(Claim::Fresh) => {}
    }
    let response = next.run(request).await;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        if let Err(error) = release(&state.db, &user, &key).await {
            slog::error(
                "idempotency release failed",
                &[("user", json!(user)), ("err", json!(error))],
            );
        }
        return response;
    }
    let (parts, body) = response.into_parts();
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) => bytes,
        Err(_) => {
            let _ = release(&state.db, &user, &key).await;
            return ApiError::internal().into_response();
        }
    };
    let stored = (bytes.len() <= MAX_STORED_RESPONSE).then(|| Stored {
        status,
        content_type: parts
            .headers
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned),
        body: bytes.to_vec(),
    });
    if let Err(error) = complete(&state.db, &user, &key, &route, stored.as_ref()).await {
        // The key stays in_progress and is taken over after the stale window; the handler is idempotent at the data layer.
        slog::error(
            "idempotency complete failed",
            &[("user", json!(user)), ("err", json!(error))],
        );
    }
    Response::from_parts(parts, Body::from(bytes))
}

/// The canonical envelope with an explicit code (`writeIdempotencyError`).
fn envelope(status: u16, code: &'static str, message: &str) -> Response {
    ApiError::with_code(status, code, message).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cors_origin_rules() {
        let web = "https://app.blisswork.example";
        assert!(origin_allowed(web, web));
        assert!(origin_allowed(web, "file:///x/index.html"));
        assert!(origin_allowed(web, "app://bliss"));
        assert!(origin_allowed(web, "null"));
        assert!(
            !origin_allowed(web, "http://localhost:5173"),
            "loopback is refused behind an https web origin"
        );
        assert!(!origin_allowed(web, "https://evil.example"));
        assert!(origin_allowed(
            "http://localhost:5173",
            "http://127.0.0.1:3000"
        ));
        assert!(origin_allowed("http://localhost:5173", "http://localhost"));
        assert!(!origin_allowed(
            "http://localhost:5173",
            "http://localhost:abc"
        ));
    }

    #[test]
    fn client_ip_counts_hops_from_the_right() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.1.1.1, 2.2.2.2, 3.3.3.3"),
        );
        let peer: SocketAddr = "9.9.9.9:1234".parse().unwrap();
        assert_eq!(client_ip(1, &headers, Some(peer)), "3.3.3.3");
        assert_eq!(client_ip(2, &headers, Some(peer)), "2.2.2.2");
        assert_eq!(
            client_ip(4, &headers, Some(peer)),
            "9.9.9.9",
            "fewer entries than hops falls back to the peer"
        );
        assert_eq!(client_ip(0, &headers, Some(peer)), "9.9.9.9");
    }

    #[test]
    fn token_bucket_allows_a_burst_then_refuses_and_refills() {
        let limiter = Limiter::new(DEFAULT_LIMITS, 1);
        let start = Instant::now();
        for _ in 0..120 {
            assert!(limiter.allow_at("user:a:w", 120, start));
        }
        assert!(!limiter.allow_at("user:a:w", 120, start));
        assert!(
            limiter.allow_at("user:a:w", 120, start + Duration::from_secs(1)),
            "2 tokens/second refill"
        );
        assert!(
            limiter.allow_at("user:b:w", 120, start),
            "buckets are per key"
        );
    }

    #[test]
    fn a_full_shard_evicts_instead_of_growing() {
        let limiter = Limiter::new(DEFAULT_LIMITS, 1);
        let now = Instant::now();
        for i in 0..(MAX_PER_SHARD * NUM_SHARDS * 2) {
            limiter.allow_at(&format!("ip:{i}"), 10, now);
        }
        let total: usize = limiter.shards.iter().map(|s| s.lock().unwrap().len()).sum();
        assert!(total <= MAX_PER_SHARD * NUM_SHARDS);
    }

    #[test]
    fn replay_of_a_bare_claim_is_204_with_the_replayed_header() {
        let response = replay(None);
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(response.headers()["idempotent-replayed"], "true");
        let stored = Stored {
            status: 200,
            content_type: Some("application/json".into()),
            body: b"{}".to_vec(),
        };
        assert_eq!(replay(Some(stored)).status(), StatusCode::OK);
    }
}
