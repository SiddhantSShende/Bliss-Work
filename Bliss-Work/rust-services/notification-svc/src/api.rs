//! The HTTP API, a port of `internal/httpapi/*.go` (chi) and of `shared/jwtauth` (the bearer middleware).
//!
//! Routes (all under `/api/v1` need a verified bearer token; the rest are open):
//!
//! | Route | Handler |
//! |---|---|
//! | `GET /healthz`, `GET /readyz`, `GET /metrics` | open |
//! | `GET /api/v1/notifications` | list (legacy array when neither `limit` nor `cursor` is given, else a page) |
//! | `GET /api/v1/notifications/unread-count` | `{"unreadCount","tasksUnreadCount"}` |
//! | `POST /api/v1/notifications/read-all` | 204 |
//! | `POST /api/v1/notifications/read-by-tasks` | `{"updated":n}` |
//! | `POST /api/v1/notifications/read-by-target` | `{"updated":n}` |
//! | `POST /api/v1/notifications/{id}/read` | 204 / 404 |
//! | `POST /api/v1/devices`, `DELETE /api/v1/devices` | `{"pushEnabled":b}` / 204 |
//!
//! There are NO internal (`X-Internal-Token`) routes and NO rate limiter in the legacy service (D-06 does not
//! apply: there is no bucket to reproduce); none is added.
//!
//! Contract details kept from the legacy, because clients read them:
//! * errors from handlers are `{"error":{"code","message","requestId"}}` (NOT the pydantic `{"detail"}` shape);
//! * errors from the bearer middleware are Go `http.Error` bodies: `text/plain; charset=utf-8`,
//!   `{"error":"missing bearer token"}` / `{"error":"invalid token"}` / `{"error":"<authz code>"}` plus a newline;
//! * every JSON body ends with a newline and is HTML-escaped as `encoding/json` writes it;
//! * the middleware order is request id, security headers, CORS, then auth for `/api/v1` only; the metrics
//!   layer is OUTERMOST (a documented difference: legacy metrics sat inside CORS, so a preflight `OPTIONS`
//!   was not counted, a difference the brief's "instrument last" rule introduces).
//!
//! Not ported: the legacy panic recoverer (`tower-http` `CatchPanic` is not a dependency; handlers contain no
//! panicking code), the per-request `authdiag` log lines (marked TEMPORARY in the legacy), the 10 s
//! `ReadHeaderTimeout`, OpenTelemetry request spans.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Extension, Path, RawQuery, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::HttpJwksFetcher;
use bliss_config::go::atoi;
use bliss_observability::time::UtcTime;
use bliss_redis::Redis;
use metrics_exporter_prometheus::PrometheusHandle;
use uuid::Uuid;

use crate::access::Access;
use crate::events::{self, TOPIC_NOTIFICATION};
use crate::gojson::{self, GoObject};
use crate::repo::{Device, NotificationRow, ReadScope, RepoError, Repository};
use crate::rfc3339;

pub type AuthFlow = Authenticator<HttpJwksFetcher, Redis>;

pub const REQUEST_ID_HEADER: &str = "X-Request-Id";
pub const DEFAULT_PAGE_SIZE: i64 = 10;
pub const MAX_PAGE_SIZE: i64 = 50;
/// A list with neither `limit` nor `cursor` is the legacy array of up to this many rows.
pub const LEGACY_ARRAY_LIMIT: i64 = 200;
pub const MAX_READ_BY_TASKS: usize = 200;
const MAX_DEVICE_BODY: usize = 8 << 10;

/// Go `base64.RawURLEncoding`: unpadded, and (unlike the `base64` crate default) tolerant of non-zero
/// trailing bits.
const CURSOR_ENGINE: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true),
);

pub struct AppState {
    pub repo: Repository,
    pub auth: AuthFlow,
    pub web_origin: String,
    pub push_enabled: AtomicBool,
    pub image_tag: String,
    pub metrics: PrometheusHandle,
}

#[derive(Clone, Debug)]
pub struct RequestId(pub String);

/// The verified caller. Identity comes from the token only, never from a header or the body.
#[derive(Clone, Debug)]
pub struct Claims {
    pub user_id: String,
    pub org_id: String,
}

// ---- responses ------------------------------------------------------------------------------------

fn json_response(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

fn code_for_status(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 => "bad_request",
        401 => "unauthorized",
        403 => "forbidden",
        404 => "not_found",
        409 => "conflict",
        422 => "validation_error",
        429 => "rate_limited",
        504 => "gateway_timeout",
        503 => "service_unavailable",
        s if s >= 500 => "internal_error",
        _ => "bad_request",
    }
}

/// Legacy `writeError`: the canonical envelope.
pub fn api_error(status: StatusCode, message: &str, request_id: &str) -> Response {
    let body = format!(
        "{{\"error\":{{\"code\":{},\"message\":{},\"requestId\":{}}}}}\n",
        gojson::string(code_for_status(status)),
        gojson::string(message),
        gojson::string(request_id)
    );
    json_response(status, body)
}

fn internal(request_id: &RequestId) -> Response {
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal error",
        &request_id.0,
    )
}

/// Go `http.Error(w, body, status)`.
fn http_error(status: StatusCode, body: &str) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        format!("{body}\n"),
    )
        .into_response()
}

// ---- query parsing (Go `url.Values`) ------------------------------------------------------------------

fn go_unescape(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = |b: u8| (b as char).to_digit(16);
                let hi = hex(*bytes.get(i + 1)?)?;
                let lo = hex(*bytes.get(i + 2)?)?;
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// `r.URL.Query().Get(key)`: the first value among the pairs Go keeps (a pair with `;` or a bad escape is
/// dropped, the rest still count).
pub fn query_get(raw: &str, key: &str) -> String {
    for pair in raw.split('&') {
        if pair.is_empty() || pair.contains(';') {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (Some(k), Some(v)) = (go_unescape(k), go_unescape(v)) else {
            continue;
        };
        if k == key {
            return v;
        }
    }
    String::new()
}

// ---- cursor ---------------------------------------------------------------------------------------------

/// `encodeNotificationCursor`: base64url(`{"createdAt":"<RFC3339Nano UTC>","id":"<uuid>"}`).
pub fn encode_cursor(created_us: &str, id: Uuid) -> String {
    // `created_us` is `YYYY-MM-DDTHH:MM:SS.ffffff` (UTC); Go's RFC3339Nano trims trailing zeros.
    let (whole, fraction) = created_us.split_once('.').unwrap_or((created_us, ""));
    let fraction = fraction.trim_end_matches('0');
    let created = if fraction.is_empty() {
        format!("{whole}Z")
    } else {
        format!("{whole}.{fraction}Z")
    };
    let payload = format!(
        "{{\"createdAt\":{},\"id\":{}}}",
        gojson::string(&created),
        gojson::string(&id.to_string())
    );
    CURSOR_ENGINE.encode(payload.as_bytes())
}

/// `decodeNotificationCursor`: (canonical UTC timestamp text for PostgreSQL, id); `None` is a 400.
pub fn decode_cursor(raw: &str) -> Option<(String, Uuid)> {
    let payload = CURSOR_ENGINE.decode(raw).ok()?;
    let object = GoObject::from_bytes(&payload).ok()?;
    let created = object.string("createdAt").ok()?;
    let id = Uuid::parse_str(&object.string("id").ok()?).ok()?;
    let parsed = rfc3339::parse(&created)?;
    if parsed.unix == rfc3339::GO_ZERO_UNIX {
        return None; // `cursor.CreatedAt.IsZero()`
    }
    Some((rfc3339::canonical_utc(&parsed)?, id))
}

fn notification_json(n: &NotificationRow) -> String {
    let opt = |u: &Option<Uuid>| gojson::opt_string(u.map(|u| u.to_string()).as_deref());
    format!(
        "{{\"id\":{},\"kind\":{},\"text\":{},\"taskId\":{},\"channelId\":{},\"conversationId\":{},\"messageId\":{},\"callId\":{},\"read\":{},\"createdAt\":{}}}",
        gojson::string(&n.id.to_string()),
        gojson::string(&n.kind),
        gojson::string(&n.text),
        opt(&n.task_id),
        opt(&n.channel_id),
        opt(&n.conversation_id),
        opt(&n.message_id),
        opt(&n.call_id),
        n.read,
        gojson::string(&n.created_ms),
    )
}

/// Everything `handleList` answers, given the fetched rows (`limit + 1` of them at most).
pub fn list_body(rows: &[NotificationRow], limit: usize, legacy_array: bool) -> String {
    let shown = &rows[..rows.len().min(limit)];
    let items = format!(
        "[{}]",
        shown
            .iter()
            .map(notification_json)
            .collect::<Vec<_>>()
            .join(",")
    );
    if legacy_array {
        return format!("{items}\n");
    }
    let next = match (rows.len() > limit, shown.last()) {
        (true, Some(last)) => gojson::string(&encode_cursor(&last.created_us, last.id)),
        _ => "null".to_owned(),
    };
    format!("{{\"items\":{items},\"nextCursor\":{next}}}\n")
}

// ---- middleware -------------------------------------------------------------------------------------------

async fn request_id_layer(mut request: Request, next: Next) -> Response {
    let inbound = request
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let id = if inbound.is_empty() || inbound.len() > 128 {
        Uuid::new_v4().to_string()
    } else {
        inbound.to_owned()
    };
    request.extensions_mut().insert(RequestId(id.clone()));
    let mut response = next.run(request).await;
    if let Ok(value) = HeaderValue::from_str(&id) {
        response
            .headers_mut()
            .insert(HeaderName::from_static("x-request-id"), value);
    }
    response
}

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

async fn security_headers_layer(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    for (name, value) in SECURITY_HEADERS {
        let name = HeaderName::from_static(name);
        if !response.headers().contains_key(&name) {
            response
                .headers_mut()
                .insert(name, HeaderValue::from_static(value));
        }
    }
    response
}

/// `^(app://.*|file://.*|null)$`
fn is_desktop_origin(origin: &str) -> bool {
    origin.starts_with("app://") || origin.starts_with("file://") || origin == "null"
}

/// `^https?://(localhost|127\.0\.0\.1)(:\d+)?$`
fn is_localhost_origin(origin: &str) -> bool {
    let Some(rest) = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
    else {
        return false;
    };
    let Some(port) = rest
        .strip_prefix("localhost")
        .or_else(|| rest.strip_prefix("127.0.0.1"))
    else {
        return false;
    };
    match port.strip_prefix(':') {
        None => port.is_empty(),
        Some(digits) => !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()),
    }
}

/// Credentialed CORS: echo the specific origin. Loopback origins only while the web origin is not https.
pub fn origin_allowed(origin: &str, web_origin: &str) -> bool {
    let allow_localhost = !web_origin.starts_with("https://");
    !origin.is_empty()
        && (origin == web_origin
            || is_desktop_origin(origin)
            || (allow_localhost && is_localhost_origin(origin)))
}

async fn cors_layer(State(state): State<Arc<AppState>>, request: Request, next: Next) -> Response {
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let requested = request
        .headers()
        .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let preflight = request.method() == Method::OPTIONS;
    let mut response = if preflight {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    if origin_allowed(&origin, &state.web_origin) {
        if let Ok(value) = HeaderValue::from_str(&origin) {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
        }
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
        );
        let allow = if requested.is_empty() {
            "Authorization, Content-Type".to_owned()
        } else {
            requested
        };
        if let Ok(value) = HeaderValue::from_str(&allow) {
            headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, value);
        }
    }
    if preflight {
        headers.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static("600"),
        );
    }
    response
}

/// `shared/jwtauth` `Verifier.Middleware`, for `/api/v1` only. The authorization-version guard runs inside
/// `verify_bearer` with `allow_admins` (owners/administrators of a SUSPENDED organisation still get in so
/// they can see billing notices; members stay refused).
async fn api_auth_layer(
    State(state): State<Arc<AppState>>,
    mut request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if path != "/api/v1" && !path.starts_with("/api/v1/") {
        return next.run(request).await;
    }
    let authorization = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    if !authorization.starts_with("Bearer ") {
        return http_error(
            StatusCode::UNAUTHORIZED,
            r#"{"error":"missing bearer token"}"#,
        );
    }
    let request_id = request.extensions().get::<RequestId>().map(|r| r.0.clone());
    let method = request.method().as_str().to_owned();
    match state
        .auth
        .verify_bearer(Some(&authorization), &method, request_id.as_deref())
        .await
    {
        Ok(principal) => {
            request.extensions_mut().insert(Claims {
                user_id: principal.user_id,
                org_id: principal.org_id,
            });
            next.run(request).await
        }
        Err(failure) => {
            tracing::debug!(status = failure.status, reason = %failure.reason, "bearer rejected");
            // Authz-guard refusals keep their machine code and status; every token problem is the same
            // 401 `invalid token` (Go: a failed parse, including an unreachable JWKS, never says why).
            match failure.detail.as_str() {
                code @ ("stale_authorization"
                | "organization_suspended"
                | "authorization_unavailable") => {
                    let status =
                        StatusCode::from_u16(failure.status).unwrap_or(StatusCode::UNAUTHORIZED);
                    http_error(status, &format!("{{\"error\":\"{code}\"}}"))
                }
                _ => http_error(StatusCode::UNAUTHORIZED, r#"{"error":"invalid token"}"#),
            }
        }
    }
}

// ---- open routes ------------------------------------------------------------------------------------------------

async fn healthz(State(state): State<Arc<AppState>>) -> Response {
    json_response(
        StatusCode::OK,
        format!(
            "{{\"status\":\"ok\",\"version\":{}}}\n",
            gojson::string(&state.image_tag)
        ),
    )
}

async fn readyz(
    State(state): State<Arc<AppState>>,
    Extension(rid): Extension<RequestId>,
) -> Response {
    match tokio::time::timeout(Duration::from_secs(3), state.repo.ping()).await {
        Ok(Ok(())) => (
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            "ready",
        )
            .into_response(),
        Ok(Err(error)) => {
            tracing::error!(error = %error, "readiness check failed");
            api_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "database unreachable",
                &rid.0,
            )
        }
        Err(_) => {
            tracing::error!("readiness check timed out");
            api_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "database unreachable",
                &rid.0,
            )
        }
    }
}

async fn metrics_route(State(state): State<Arc<AppState>>) -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        state.metrics.render(),
    )
        .into_response()
}

async fn not_found() -> Response {
    http_error_plain_404()
}

fn http_error_plain_404() -> Response {
    (
        StatusCode::NOT_FOUND,
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (HeaderName::from_static("x-content-type-options"), "nosniff"),
        ],
        "404 page not found\n",
    )
        .into_response()
}

// ---- notifications ---------------------------------------------------------------------------------------------

fn parse_user(claims: &Claims) -> Result<Uuid, RepoError> {
    Uuid::parse_str(&claims.user_id).map_err(|e| RepoError::invalid_input(e.to_string()))
}

async fn list(
    State(state): State<Arc<AppState>>,
    Extension(rid): Extension<RequestId>,
    Extension(claims): Extension<Claims>,
    RawQuery(raw): RawQuery,
) -> Response {
    let raw = raw.unwrap_or_default();
    let raw_limit = query_get(&raw, "limit");
    let raw_cursor = query_get(&raw, "cursor");
    let legacy_array = raw_limit.is_empty() && raw_cursor.is_empty();
    let mut limit = if legacy_array {
        LEGACY_ARRAY_LIMIT
    } else {
        DEFAULT_PAGE_SIZE
    };
    if !raw_limit.is_empty() {
        match atoi(&raw_limit) {
            Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => limit = n,
            _ => {
                return api_error(
                    StatusCode::BAD_REQUEST,
                    "invalid notification page size",
                    &rid.0,
                );
            }
        }
    }
    let read = match query_get(&raw, "read").as_str() {
        "" => None,
        "true" => Some(true),
        "false" => Some(false),
        _ => return api_error(StatusCode::BAD_REQUEST, "invalid read filter", &rid.0),
    };
    let cursor = if raw_cursor.is_empty() {
        None
    } else {
        match decode_cursor(&raw_cursor) {
            Some(c) => Some(c),
            None => {
                return api_error(
                    StatusCode::BAD_REQUEST,
                    "invalid notification cursor",
                    &rid.0,
                );
            }
        }
    };
    let result: Result<Vec<NotificationRow>, RepoError> = async {
        let user = parse_user(&claims)?;
        let mut tx = state
            .repo
            .begin(&Access::User {
                org_id: &claims.org_id,
                user_id: &claims.user_id,
            })
            .await?;
        let rows = state
            .repo
            .list(
                &mut tx,
                user,
                cursor.as_ref().map(|(ts, id)| (ts.as_str(), *id)),
                limit + 1,
                read,
            )
            .await?;
        tx.commit().await?;
        Ok(rows)
    }
    .await;
    match result {
        Ok(rows) => json_response(
            StatusCode::OK,
            list_body(&rows, limit as usize, legacy_array),
        ),
        Err(error) => {
            tracing::error!(error = %error, "list notifications query failed");
            internal(&rid)
        }
    }
}

async fn unread_count(
    State(state): State<Arc<AppState>>,
    Extension(rid): Extension<RequestId>,
    Extension(claims): Extension<Claims>,
) -> Response {
    let result: Result<(i64, i64), RepoError> = async {
        let user = parse_user(&claims)?;
        let mut tx = state
            .repo
            .begin(&Access::User {
                org_id: &claims.org_id,
                user_id: &claims.user_id,
            })
            .await?;
        let counts = state.repo.unread_counts(&mut tx, user).await?;
        tx.commit().await?;
        Ok(counts)
    }
    .await;
    match result {
        Ok((all, tasks)) => json_response(
            StatusCode::OK,
            format!("{{\"unreadCount\":{all},\"tasksUnreadCount\":{tasks}}}\n"),
        ),
        Err(error) => {
            tracing::error!(error = %error, "unread count query failed");
            internal(&rid)
        }
    }
}

/// `publishNotificationRead`: enqueue a `notification.read` outbox row on the caller's transaction.
async fn publish_notification_read(
    repo: &Repository,
    tx: &mut bliss_db::Tx,
    org_id: &str,
    recipient_id: &str,
    notification_id: Option<&str>,
) -> Result<(), RepoError> {
    let out_id = Uuid::now_v7();
    let org = Uuid::parse_str(org_id).map_err(|e| RepoError::invalid_input(e.to_string()))?;
    let payload = events::notification_read_json(
        &out_id.to_string(),
        org_id,
        &UtcTime::now().rfc3339_millis(),
        recipient_id,
        notification_id,
    );
    repo.enqueue_outbox(tx, out_id, TOPIC_NOTIFICATION, recipient_id, org, &payload)
        .await
}

async fn read_one(
    State(state): State<Arc<AppState>>,
    Extension(rid): Extension<RequestId>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = Uuid::parse_str(&id) else {
        return api_error(StatusCode::BAD_REQUEST, "invalid notification id", &rid.0);
    };
    let result: Result<bool, RepoError> = async {
        let user = parse_user(&claims)?;
        let mut tx = state
            .repo
            .begin(&Access::User {
                org_id: &claims.org_id,
                user_id: &claims.user_id,
            })
            .await?;
        // Exactly one event per REAL change; an idempotent re-read changes nothing and announces nothing.
        let state_of_row = state.repo.mark_read(&mut tx, id, user).await?;
        match state_of_row {
            None => return Ok(false),
            Some(true) => {
                publish_notification_read(
                    &state.repo,
                    &mut tx,
                    &claims.org_id,
                    &claims.user_id,
                    Some(&id.to_string()),
                )
                .await?;
            }
            Some(false) => {}
        }
        tx.commit().await?;
        Ok(true)
    }
    .await;
    match result {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => api_error(StatusCode::NOT_FOUND, "notification not found", &rid.0),
        Err(error) => {
            tracing::error!(error = %error, "mark read failed");
            internal(&rid)
        }
    }
}

async fn read_all(
    State(state): State<Arc<AppState>>,
    Extension(rid): Extension<RequestId>,
    Extension(claims): Extension<Claims>,
) -> Response {
    let result: Result<(), RepoError> = async {
        let user = parse_user(&claims)?;
        let mut tx = state
            .repo
            .begin(&Access::User {
                org_id: &claims.org_id,
                user_id: &claims.user_id,
            })
            .await?;
        // One event (no id) for the whole bulk change, and none when nothing changed.
        if state.repo.mark_all_read(&mut tx, user).await? > 0 {
            publish_notification_read(&state.repo, &mut tx, &claims.org_id, &claims.user_id, None)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
    .await;
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "mark all read failed");
            internal(&rid)
        }
    }
}

async fn read_body(body: Body, limit: usize) -> Option<Vec<u8>> {
    axum::body::to_bytes(body, limit)
        .await
        .ok()
        .map(|b| b.to_vec())
}

/// One scoped mark-read: ONE event per row that actually flipped (other sessions answer an id-less event by
/// marking everything read, which would be wrong for a scoped change).
async fn mark_scoped_and_announce(
    state: &AppState,
    claims: &Claims,
    scope: ReadScope,
    targets: &[Uuid],
) -> Result<usize, RepoError> {
    let user = parse_user(claims)?;
    let mut tx = state
        .repo
        .begin(&Access::User {
            org_id: &claims.org_id,
            user_id: &claims.user_id,
        })
        .await?;
    let flipped = state
        .repo
        .mark_read_scoped(&mut tx, scope, user, targets)
        .await?;
    for id in &flipped {
        publish_notification_read(
            &state.repo,
            &mut tx,
            &claims.org_id,
            &claims.user_id,
            Some(&id.to_string()),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(flipped.len())
}

fn updated_json(n: usize) -> String {
    format!("{{\"updated\":{n}}}\n")
}

async fn read_by_tasks(
    State(state): State<Arc<AppState>>,
    Extension(rid): Extension<RequestId>,
    Extension(claims): Extension<Claims>,
    body: Body,
) -> Response {
    let bad_body = || api_error(StatusCode::BAD_REQUEST, "invalid request body", &rid.0);
    let Some(bytes) = read_body(body, 64 << 10).await else {
        return bad_body();
    };
    let Ok(object) = GoObject::from_first_value(&bytes) else {
        return bad_body();
    };
    let Ok(raw_ids) = object.string_list("taskIds") else {
        return bad_body();
    };
    if raw_ids.len() > MAX_READ_BY_TASKS {
        return api_error(StatusCode::BAD_REQUEST, "too many task ids", &rid.0);
    }
    let mut task_ids = Vec::with_capacity(raw_ids.len());
    for raw in &raw_ids {
        match Uuid::parse_str(raw) {
            Ok(id) => task_ids.push(id),
            Err(_) => return api_error(StatusCode::BAD_REQUEST, "invalid task id", &rid.0),
        }
    }
    let mut updated = 0;
    if !task_ids.is_empty() {
        match mark_scoped_and_announce(&state, &claims, ReadScope::Tasks, &task_ids).await {
            Ok(n) => updated = n,
            Err(error) => {
                tracing::error!(error = %error, "mark read by tasks failed");
                return internal(&rid);
            }
        }
    }
    json_response(StatusCode::OK, updated_json(updated))
}

async fn read_by_target(
    State(state): State<Arc<AppState>>,
    Extension(rid): Extension<RequestId>,
    Extension(claims): Extension<Claims>,
    body: Body,
) -> Response {
    let bad_body = || api_error(StatusCode::BAD_REQUEST, "invalid request body", &rid.0);
    let Some(bytes) = read_body(body, 4 << 10).await else {
        return bad_body();
    };
    let Ok(object) = GoObject::from_first_value(&bytes) else {
        return bad_body();
    };
    let (Ok(conversation), Ok(channel), Ok(call)) = (
        object.opt_string("conversationId"),
        object.opt_string("channelId"),
        object.opt_string("callId"),
    ) else {
        return bad_body();
    };
    // Exactly ONE target: there is deliberately no way to name none or several, so this can never be a read-all.
    let mut named = Vec::new();
    if let Some(v) = conversation {
        named.push((ReadScope::Conversation, v));
    }
    if let Some(v) = channel {
        named.push((ReadScope::Channel, v));
    }
    if let Some(v) = call {
        named.push((ReadScope::Call, v));
    }
    if named.len() != 1 {
        return api_error(
            StatusCode::BAD_REQUEST,
            "exactly one of conversationId, channelId or callId is required",
            &rid.0,
        );
    }
    let (scope, raw) = named.remove(0);
    let Ok(target) = Uuid::parse_str(&raw) else {
        return api_error(StatusCode::BAD_REQUEST, "invalid target id", &rid.0);
    };
    match mark_scoped_and_announce(&state, &claims, scope, &[target]).await {
        Ok(n) => json_response(StatusCode::OK, updated_json(n)),
        Err(error) => {
            tracing::error!(error = %error, "mark read by target failed");
            internal(&rid)
        }
    }
}

// ---- devices -----------------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub struct RegisterDevice {
    pub device_id: String,
    pub token: String,
    pub platform: String,
    pub app_version: String,
}

/// `parseRegisterDevice`: the 400 message, in the legacy validation order. Identity is never read from the body.
pub fn parse_register_device(body: &[u8]) -> Result<RegisterDevice, &'static str> {
    let object = GoObject::from_first_value(body).map_err(|_| "invalid JSON body")?;
    let field = |name| object.string(name).map_err(|_| "invalid JSON body");
    let (device_id, token, platform, app_version) = (
        field("deviceId")?,
        field("token")?,
        field("platform")?,
        field("appVersion")?,
    );
    let req = RegisterDevice {
        device_id: device_id.trim().to_owned(),
        token: token.trim().to_owned(),
        platform: platform.trim().to_lowercase(),
        app_version: app_version.trim().to_owned(),
    };
    if req.device_id.len() < 8 || req.device_id.len() > 128 {
        return Err("deviceId must be 8-128 characters");
    }
    if req.token.len() < 20 || req.token.len() > 4096 || req.token.contains([' ', '\t', '\r', '\n'])
    {
        return Err("token is not a valid FCM registration token");
    }
    if req.platform != "android" {
        return Err("platform must be \"android\"");
    }
    if req.app_version.len() > 64 {
        return Err("appVersion is too long");
    }
    Ok(req)
}

async fn register_device(
    State(state): State<Arc<AppState>>,
    Extension(rid): Extension<RequestId>,
    Extension(claims): Extension<Claims>,
    body: Body,
) -> Response {
    // Legacy `io.LimitReader(8 KiB)`; a larger body is refused here instead of being silently truncated.
    let Some(bytes) = read_body(body, MAX_DEVICE_BODY).await else {
        return api_error(StatusCode::BAD_REQUEST, "invalid JSON body", &rid.0);
    };
    let req = match parse_register_device(&bytes) {
        Ok(r) => r,
        Err(message) => return api_error(StatusCode::BAD_REQUEST, message, &rid.0),
    };
    let result: Result<(), RepoError> = async {
        let user = parse_user(&claims)?;
        let org =
            Uuid::parse_str(&claims.org_id).map_err(|e| RepoError::invalid_input(e.to_string()))?;
        let mut tx = state
            .repo
            .begin(&Access::User {
                org_id: &claims.org_id,
                user_id: &claims.user_id,
            })
            .await?;
        state
            .repo
            .register_device(
                &mut tx,
                &Device {
                    org_id: org,
                    user_id: user,
                    device_id: &req.device_id,
                    token: &req.token,
                    platform: &req.platform,
                    app_version: &req.app_version,
                },
            )
            .await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if let Err(error) = result {
        tracing::error!(error = %error, "register device failed");
        return internal(&rid);
    }
    let enabled = state.push_enabled.load(Ordering::Relaxed);
    tracing::info!(user_id = %claims.user_id, platform = %req.platform, app_version = %req.app_version, push_enabled = enabled, "push device registered");
    // A stored token proves nothing about delivery: tell the app whether a push can actually arrive.
    json_response(StatusCode::OK, format!("{{\"pushEnabled\":{enabled}}}\n"))
}

async fn unregister_device(
    State(state): State<Arc<AppState>>,
    Extension(rid): Extension<RequestId>,
    Extension(claims): Extension<Claims>,
    body: Body,
) -> Response {
    let bad = || api_error(StatusCode::BAD_REQUEST, "invalid JSON body", &rid.0);
    let Some(bytes) = read_body(body, MAX_DEVICE_BODY).await else {
        return bad();
    };
    let Ok(object) = GoObject::from_first_value(&bytes) else {
        return bad();
    };
    let (Ok(device_id), Ok(token)) = (object.string("deviceId"), object.string("token")) else {
        return bad();
    };
    let (device_id, token) = (device_id.trim().to_owned(), token.trim().to_owned());
    if device_id.is_empty() && token.is_empty() {
        return api_error(
            StatusCode::BAD_REQUEST,
            "deviceId or token is required",
            &rid.0,
        );
    }
    let result: Result<(), RepoError> = async {
        let user = parse_user(&claims)?;
        let mut tx = state
            .repo
            .begin(&Access::User {
                org_id: &claims.org_id,
                user_id: &claims.user_id,
            })
            .await?;
        state
            .repo
            .unregister_device(&mut tx, user, &device_id, &token)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    match result {
        // Idempotent: removing a registration that is already gone is success.
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => {
            tracing::error!(error = %error, "unregister device failed");
            internal(&rid)
        }
    }
}

// ---- the router -----------------------------------------------------------------------------------------------------

pub fn router(state: Arc<AppState>) -> Router {
    let routes = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics_route))
        .route("/api/v1/notifications", get(list))
        .route("/api/v1/notifications/unread-count", get(unread_count))
        .route("/api/v1/notifications/read-all", post(read_all))
        .route("/api/v1/notifications/read-by-tasks", post(read_by_tasks))
        .route("/api/v1/notifications/read-by-target", post(read_by_target))
        .route("/api/v1/notifications/{id}/read", post(read_one))
        .route(
            "/api/v1/devices",
            post(register_device).delete(unregister_device),
        )
        .fallback(not_found)
        .with_state(Arc::clone(&state))
        // Layers added later are OUTER: auth innermost, then CORS, security headers, request id.
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            api_auth_layer,
        ))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            cors_layer,
        ))
        .layer(middleware::from_fn(security_headers_layer))
        .layer(middleware::from_fn(request_id_layer));
    // The metrics layer must be the LAST (outermost) layer so 401s from auth are counted.
    bliss_http_metrics::go::instrument(routes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u128, us: &str) -> NotificationRow {
        NotificationRow {
            id: Uuid::from_u128(id),
            kind: "TASK_ASSIGNED".into(),
            text: "a<b".into(),
            task_id: None,
            channel_id: None,
            conversation_id: None,
            message_id: None,
            call_id: None,
            read: false,
            created_ms: "2026-11-23T10:00:00.123Z".into(),
            created_us: us.into(),
        }
    }

    #[test]
    fn cursor_round_trips_and_trims_zeros_like_rfc3339nano() {
        let id = Uuid::from_u128(7);
        let c = encode_cursor("2026-11-23T10:00:00.123400", id);
        let json = String::from_utf8(CURSOR_ENGINE.decode(&c).unwrap()).unwrap();
        assert_eq!(
            json,
            format!("{{\"createdAt\":\"2026-11-23T10:00:00.1234Z\",\"id\":\"{id}\"}}")
        );
        assert_eq!(
            decode_cursor(&c).unwrap(),
            ("2026-11-23T10:00:00.1234Z".to_owned(), id)
        );
        let whole = encode_cursor("2026-11-23T10:00:00.000000", id);
        assert!(
            String::from_utf8(CURSOR_ENGINE.decode(&whole).unwrap())
                .unwrap()
                .contains("\"2026-11-23T10:00:00Z\"")
        );
    }

    #[test]
    fn bad_cursors_are_rejected() {
        let enc = |s: &str| CURSOR_ENGINE.encode(s.as_bytes());
        for bad in [
            "!!!".to_owned(),
            enc("nope"),
            enc("[]"),
            enc("{}"),
            enc(r#"{"createdAt":"2026-11-23T10:00:00Z"}"#),
            enc(
                r#"{"createdAt":"0001-01-01T00:00:00Z","id":"00000000-0000-0000-0000-000000000001"}"#,
            ),
            enc(r#"{"createdAt":"yesterday","id":"00000000-0000-0000-0000-000000000001"}"#),
            enc(r#"{"createdAt":"2026-11-23T10:00:00Z","id":"x"}"#),
        ] {
            assert!(decode_cursor(&bad).is_none(), "{bad}");
        }
        assert!(decode_cursor(&enc(r#"{"CreatedAt":"2026-11-23T10:00:00+01:00","ID":"00000000-0000-0000-0000-000000000001"}"#)).is_some());
    }

    #[test]
    fn query_values_follow_go_rules() {
        assert_eq!(query_get("limit=5&limit=6", "limit"), "5");
        assert_eq!(query_get("a=1;b=2&limit=3", "limit"), "3");
        assert_eq!(query_get("a=%zz&limit=3", "limit"), "3");
        assert_eq!(query_get("read=tr%75e", "read"), "true");
        assert_eq!(query_get("x", "limit"), "");
        assert_eq!(query_get("limit=+5", "limit"), " 5");
    }

    #[test]
    fn a_page_carries_a_cursor_only_when_there_is_more() {
        let rows = vec![
            row(1, "2026-11-23T10:00:00.123000"),
            row(2, "2026-11-23T09:00:00.000000"),
            row(3, "2026-11-23T08:00:00.000000"),
        ];
        let page = list_body(&rows, 2, false);
        assert!(page.starts_with("{\"items\":[{\"id\":\"00000000-0000-0000-0000-000000000001\""));
        assert!(page.contains("\"text\":\"a\\u003cb\""));
        assert!(!page.contains("\"nextCursor\":null"));
        assert!(page.ends_with("}\n"));
        assert!(list_body(&rows[..2], 2, false).ends_with("\"nextCursor\":null}\n"));
        assert_eq!(list_body(&[], 10, true), "[]\n");
        assert!(list_body(&rows, 2, true).starts_with("[{"));
    }

    #[test]
    fn registration_validation_matches_the_legacy_table() {
        let token = "a".repeat(60);
        let ok = format!(
            r#"{{"deviceId":"device-12345","token":"{token}","platform":"Android","appVersion":" 0.1.0 "}}"#
        );
        let parsed = parse_register_device(ok.as_bytes()).unwrap();
        assert_eq!(
            (parsed.platform.as_str(), parsed.app_version.as_str()),
            ("android", "0.1.0")
        );
        let bad = |body: String| parse_register_device(body.as_bytes()).unwrap_err();
        assert_eq!(bad("nope".into()), "invalid JSON body");
        assert_eq!(bad("{}".into()), "deviceId must be 8-128 characters");
        assert_eq!(
            bad(format!(
                r#"{{"deviceId":"x","token":"{token}","platform":"android"}}"#
            )),
            "deviceId must be 8-128 characters"
        );
        assert_eq!(
            bad(r#"{"deviceId":"device-12345","token":"abc","platform":"android"}"#.into()),
            "token is not a valid FCM registration token"
        );
        assert_eq!(
            bad(format!(
                r#"{{"deviceId":"device-12345","token":"{} {}","platform":"android"}}"#,
                "a".repeat(30),
                "b".repeat(30)
            )),
            "token is not a valid FCM registration token"
        );
        assert_eq!(
            bad(format!(
                r#"{{"deviceId":"device-12345","token":"{token}","platform":"ios"}}"#
            )),
            "platform must be \"android\""
        );
        assert_eq!(
            bad(format!(
                r#"{{"deviceId":"device-12345","token":"{token}"}}"#
            )),
            "platform must be \"android\""
        );
        assert_eq!(
            bad(format!(
                r#"{{"deviceId":"device-12345","token":"{token}","platform":"android","appVersion":"{}"}}"#,
                "1".repeat(100)
            )),
            "appVersion is too long"
        );
        // identity in the body is ignored
        assert!(parse_register_device(format!(r#"{{"deviceId":"device-12345","token":"{token}","platform":"android","userId":"x","orgId":"y"}}"#).as_bytes()).is_ok());
    }

    #[test]
    fn cors_origin_rules() {
        assert!(origin_allowed(
            "http://localhost:5173",
            "http://localhost:5173"
        ));
        assert!(origin_allowed(
            "http://127.0.0.1:3000",
            "http://localhost:5173"
        ));
        assert!(!origin_allowed(
            "http://localhost:3000",
            "https://app.example.com"
        ));
        assert!(origin_allowed(
            "https://app.example.com",
            "https://app.example.com"
        ));
        assert!(origin_allowed("app://bliss", "https://app.example.com"));
        assert!(origin_allowed("file:///x", "https://app.example.com"));
        assert!(origin_allowed("null", "https://app.example.com"));
        assert!(!origin_allowed("", "https://app.example.com"));
        assert!(!origin_allowed("http://localhost:", "http://x"));
        assert!(!origin_allowed(
            "http://evil.com",
            "https://app.example.com"
        ));
    }

    #[test]
    fn the_error_envelope_is_the_canonical_one() {
        let r = api_error(StatusCode::NOT_FOUND, "notification not found", "rid");
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(code_for_status(StatusCode::BAD_GATEWAY), "internal_error");
        assert_eq!(code_for_status(StatusCode::IM_A_TEAPOT), "bad_request");
    }
}
