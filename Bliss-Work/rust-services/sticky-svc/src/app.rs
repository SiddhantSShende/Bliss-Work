#![allow(clippy::result_large_err)]

use std::sync::Arc;

use axum::extract::{Extension, Path, State};
use axum::http::{StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bliss_auth::authenticate::{AuthFailure, Authenticator, Principal};
use bliss_auth::jwks::HttpJwksFetcher;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, OrgId, Tenant, UserId};
use bliss_error::{ApiError, FieldError, Loc};
use bliss_outbox::{DEFAULT_BATCH_SIZE, DEFAULT_MAX_PUBLISH_ATTEMPTS};
use bliss_redis::Redis;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::domain::{self, UserPinChange};
use crate::workers::OutboxWorker;

const TASK_TOPIC: &str = "task.events.v1";
const INTERNAL_MAX_LIMIT: i64 = 500;
const MAX_NUDGES: i32 = 12;

pub type AuthFlow = Authenticator<HttpJwksFetcher, Redis>;
pub type AuthResult = Result<Principal, AuthFailure>;

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub auth: Arc<AuthFlow>,
    pub internal_token: Arc<str>,
    pub image_tag: Arc<str>,
    pub web_origin: Arc<str>,
    pub production: bool,
    pub trusted_proxy_hops: usize,
    pub metrics: metrics_exporter_prometheus::PrometheusHandle,
    pub rate_limiter: Arc<crate::middleware::RateLimiter>,
    pub brokers: Vec<String>,
    pub kafka_security: bliss_kafka::security::SecurityConfig,
}

#[derive(Clone, Debug)]
pub struct RequestId(pub String);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickyPinDto {
    pub task_id: String,
    pub org_id: String,
    pub assignee_id: String,
    pub sender_id: Option<String>,
    pub assignee_status: String,
    pub status_version: i32,
    pub opened_at: String,
    pub last_delivered_at: Option<String>,
    pub pin_state: String,
    pub pin_state_updated_at: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PinStateDto {
    pub task_id: String,
    pub state: String,
    pub pin_state: String,
    pub status: String,
    pub updated_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndeliveredPinDto {
    pub task_id: String,
    pub org_id: String,
    pub assignee_id: String,
    pub opened_at: String,
    pub delivery_attempts: i32,
}

pub fn router(state: AppState) -> Router {
    let public = Router::new()
        .route("/sticky/pins", get(list_pins))
        .route("/sticky/pins/{task_id}/ack-delivery", post(ack_delivery))
        .route("/sticky/pins/{task_id}", put(pin_task).delete(unpin_task));
    let mut router = Router::new()
        .nest("/api/v1", public)
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics))
        .route("/internal/pins/undelivered", get(undelivered));
    if !state.production {
        // Legacy: `docs_url`/`redoc_url`/`openapi_url` are None in production (plain 404 there).
        router = router
            .route(
                "/openapi.json",
                get(|| async { Json(crate::docs::openapi()) }),
            )
            .route(
                "/docs",
                get(|| async { axum::response::Html(crate::docs::swagger_html()) }),
            )
            .route(
                "/redoc",
                get(|| async { axum::response::Html(crate::docs::redoc_html()) }),
            );
    }
    router
        .fallback(not_found_or_redirect)
        .layer(axum::middleware::map_response(json_405))
        .with_state(state)
}

/// axum answers a wrong method on a KNOWN path with an empty 405 from the per-route method router (never
/// reaching the fallback). Starlette answers `{"detail": "Method Not Allowed"}` with a sorted `Allow` that
/// lists no implicit HEAD. (Same shape as integrations-svc; its differential covered it.)
async fn json_405(response: axum::response::Response) -> axum::response::Response {
    if response.status() == StatusCode::METHOD_NOT_ALLOWED
        && !response.headers().contains_key("content-type")
    {
        let allow = response
            .headers()
            .get("allow")
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                let mut methods: Vec<&str> = v
                    .split(',')
                    .map(str::trim)
                    .filter(|m| *m != "HEAD")
                    .collect();
                methods.sort_unstable();
                methods.join(", ")
            })
            .and_then(|v| axum::http::HeaderValue::from_str(&v).ok());
        let mut replaced = (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({"detail": "Method Not Allowed"})),
        )
            .into_response();
        if let Some(allow) = allow {
            replaced.headers_mut().insert("allow", allow);
        }
        return replaced;
    }
    response
}

/// Routes the legacy app answers (so a trailing-slash request can be redirected to them).
fn known_path(path: &str, production: bool) -> bool {
    const FIXED: [&str; 5] = [
        "/healthz",
        "/readyz",
        "/metrics",
        "/api/v1/sticky/pins",
        "/internal/pins/undelivered",
    ];
    if FIXED.contains(&path) {
        return true;
    }
    if !production && ["/docs", "/redoc", "/openapi.json"].contains(&path) {
        return true;
    }
    match path.strip_prefix("/api/v1/sticky/pins/") {
        Some(rest) if !rest.is_empty() => {
            let mut segments = rest.split('/');
            let first = segments.next().unwrap_or_default();
            match (segments.next(), segments.next()) {
                (None, _) => !first.is_empty(),
                (Some("ack-delivery"), None) => !first.is_empty(),
                _ => false,
            }
        }
        _ => false,
    }
}

/// Unknown path: `{"detail": "Not Found"}`. Starlette's `redirect_slashes` first: a path with trailing slashes
/// whose stripped form is a route answers 307 to `scheme://host/stripped?query` (scheme is `http`: uvicorn only
/// rewrites it from `X-Forwarded-Proto` for trusted peers, which this does not model).
async fn not_found_or_redirect(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    uri: Uri,
) -> impl IntoResponse {
    let path = uri.path();
    if path != "/" && path.ends_with('/') {
        let stripped = path.trim_end_matches('/');
        if !stripped.is_empty() && known_path(stripped, state.production) {
            let host = headers
                .get("host")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("localhost");
            let query = uri.query().map_or_else(String::new, |q| format!("?{q}"));
            if let Ok(location) =
                axum::http::HeaderValue::from_str(&format!("http://{host}{stripped}{query}"))
            {
                let mut response = StatusCode::TEMPORARY_REDIRECT.into_response();
                response.headers_mut().insert("location", location);
                return response;
            }
        }
    }
    (StatusCode::NOT_FOUND, Json(json!({"detail": "Not Found"}))).into_response()
}

async fn healthz(State(state): State<AppState>) -> Json<Value> {
    Json(json!({"status": "ok", "version": state.image_tag.as_ref()}))
}

async fn readyz(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let check = async {
        let mut tx = state
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|_| ApiError::new(503, "database unavailable"))?;
        sqlx::query("SELECT 1")
            .execute(tx.conn())
            .await
            .map_err(|_| ApiError::new(503, "database unavailable"))?;
        tx.commit()
            .await
            .map_err(|_| ApiError::new(503, "database unavailable"))?;
        Ok::<(), ApiError>(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), check)
        .await
        .map_err(|_| ApiError::new(503, "database unavailable"))??;
    Ok(Json(json!({"status": "ready"})))
}

async fn metrics(
    State(state): State<AppState>,
) -> ([(axum::http::header::HeaderName, &'static str); 1], String) {
    // prometheus_client's content type; the two size summaries are appended (see `http_size.rs`).
    let mut body = state.metrics.render();
    body.push_str(&crate::http_size::render_summaries());
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
}

pub async fn list_pins(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthResult>,
    uri: Uri,
) -> Result<Json<Vec<StickyPinDto>>, ApiError> {
    let principal = authenticated(auth)?;
    let values = parse_query(uri.query().unwrap_or_default());
    let (limit, offset, include_unpinned) = parse_list_query(&values)?;
    let org = parse_org(&principal.org_id)?;
    let user = parse_user(&principal.user_id)?;
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(internal_db)?;
    let rows = sqlx::query(
        "SELECT task_id, org_id, assignee_id, sender_id, assignee_status, status_version, \
                to_char(opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS') || \
                    CASE WHEN opened_at = date_trunc('second', opened_at) THEN '' \
                         ELSE '.' || to_char(opened_at AT TIME ZONE 'UTC', 'US') END || 'Z', \
                CASE WHEN last_delivered_at IS NULL THEN NULL ELSE \
                    to_char(last_delivered_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS') || \
                        CASE WHEN last_delivered_at = date_trunc('second', last_delivered_at) THEN '' \
                             ELSE '.' || to_char(last_delivered_at AT TIME ZONE 'UTC', 'US') END || 'Z' END, \
                pin_state, \
                CASE WHEN pin_state_updated_at IS NULL THEN NULL ELSE \
                    to_char(pin_state_updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS') || \
                        CASE WHEN pin_state_updated_at = date_trunc('second', pin_state_updated_at) THEN '' \
                             ELSE '.' || to_char(pin_state_updated_at AT TIME ZONE 'UTC', 'US') END || 'Z' END \
           FROM sticky_pins \
          WHERE org_id = $1 AND assignee_id = $2 AND status = 'OPEN' \
            AND ($3 OR pin_state = 'PINNED') \
          ORDER BY opened_at ASC, task_id ASC LIMIT $4 OFFSET $5",
    )
    .bind(org.as_uuid())
    .bind(user.as_uuid())
    .bind(include_unpinned)
    .bind(limit)
    .bind(offset)
    .fetch_all(tx.conn())
    .await
    .map_err(internal_db)?;
    let pins = rows
        .into_iter()
        .map(|row| {
            let sender_id: Option<Uuid> = row.try_get(3).map_err(internal_db)?;
            let last_delivered_at: Option<String> = row.try_get(7).map_err(internal_db)?;
            let pin_state_updated_at: Option<String> = row.try_get(9).map_err(internal_db)?;
            Ok(StickyPinDto {
                task_id: row.try_get::<Uuid, _>(0).map_err(internal_db)?.to_string(),
                org_id: row.try_get::<Uuid, _>(1).map_err(internal_db)?.to_string(),
                assignee_id: row.try_get::<Uuid, _>(2).map_err(internal_db)?.to_string(),
                sender_id: sender_id.map(|id| id.to_string()),
                assignee_status: row.try_get(4).map_err(internal_db)?,
                status_version: row.try_get(5).map_err(internal_db)?,
                opened_at: row.try_get(6).map_err(internal_db)?,
                last_delivered_at,
                pin_state: row.try_get(8).map_err(internal_db)?,
                pin_state_updated_at,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    tx.commit().await.map_err(internal_db)?;
    Ok(Json(pins))
}

pub async fn ack_delivery(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthResult>,
    Path(task_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let principal = authenticated(auth)?;
    // The legacy path parameter is a plain `str` handed straight to PostgreSQL, so a malformed id is an
    // unhandled driver error (HTTP 500), not a validation error. (PUT/DELETE declare `uuid.UUID` and do 422.)
    let task = Uuid::parse_str(&task_id).map_err(|error| {
        tracing::error!(error = %error, "ack_delivery_invalid_task_id");
        ApiError::internal()
    })?;
    let org = parse_org(&principal.org_id)?;
    let user = parse_user(&principal.user_id)?;
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(internal_db)?;
    sqlx::query(
        "UPDATE sticky_pins SET last_delivered_at = now() \
         WHERE org_id = $1 AND assignee_id = $2 AND task_id = $3 AND status = 'OPEN'",
    )
    .bind(org.as_uuid())
    .bind(user.as_uuid())
    .bind(task)
    .execute(tx.conn())
    .await
    .map_err(internal_db)?;
    tx.commit().await.map_err(internal_db)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn pin_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthResult>,
    Path(task_id): Path<String>,
) -> Result<Json<PinStateDto>, ApiError> {
    change_pin(state, auth, task_id, domain::PINNED).await
}

pub async fn unpin_task(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthResult>,
    Path(task_id): Path<String>,
) -> Result<Json<PinStateDto>, ApiError> {
    change_pin(state, auth, task_id, domain::UNPINNED).await
}

async fn change_pin(
    state: AppState,
    auth: AuthResult,
    task_id: String,
    want: &str,
) -> Result<Json<PinStateDto>, ApiError> {
    let principal = authenticated(auth)?;
    let task = parse_path_uuid(&task_id)?;
    let org = parse_org(&principal.org_id)?;
    let user = parse_user(&principal.user_id)?;
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(internal_db)?;
    let selected = sqlx::query(
        "SELECT status, pin_state, \
                to_char(pin_state_updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS') || \
                    CASE WHEN pin_state_updated_at = date_trunc('second', pin_state_updated_at) THEN '' \
                         ELSE '.' || to_char(pin_state_updated_at AT TIME ZONE 'UTC', 'US') END || 'Z' \
           FROM sticky_pins WHERE org_id = $1 AND assignee_id = $2 AND task_id = $3 FOR UPDATE",
    )
    .bind(org.as_uuid())
    .bind(user.as_uuid())
    .bind(task)
    .fetch_optional(tx.conn())
    .await
    .map_err(internal_db)?;
    let Some(row) = selected else {
        tx.rollback().await.map_err(internal_db)?;
        return Err(ApiError::new(404, "task not found"));
    };
    let status: String = row.try_get(0).map_err(internal_db)?;
    let current_pin_state: String = row.try_get(1).map_err(internal_db)?;
    let initial_updated_at: String = row.try_get(2).map_err(internal_db)?;
    let transition = domain::plan_user_pin(&status, &current_pin_state, want);
    if transition == UserPinChange::Closed && want == domain::PINNED {
        tx.rollback().await.map_err(internal_db)?;
        return Err(ApiError::new(409, "task is no longer open"));
    }

    let (result_state, updated_at) = match transition {
        UserPinChange::Closed => (domain::CLOSED.to_owned(), initial_updated_at),
        UserPinChange::Unchanged => (want.to_owned(), initial_updated_at),
        UserPinChange::Changed => {
            let updated_at: String = sqlx::query_scalar(
                "UPDATE sticky_pins SET pin_state = $1, pin_state_updated_at = now(), \
                    last_delivered_at = CASE WHEN $2 THEN NULL ELSE last_delivered_at END, \
                    delivery_attempts = CASE WHEN $2 THEN 0 ELSE delivery_attempts END, \
                    next_eligible_at = CASE WHEN $2 THEN now() ELSE next_eligible_at END \
                 WHERE org_id = $3 AND assignee_id = $4 AND task_id = $5 \
                 RETURNING to_char(pin_state_updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS') || \
                    CASE WHEN pin_state_updated_at = date_trunc('second', pin_state_updated_at) THEN '' \
                         ELSE '.' || to_char(pin_state_updated_at AT TIME ZONE 'UTC', 'US') END || 'Z'",
            )
            .bind(want)
            .bind(want == domain::PINNED)
            .bind(org.as_uuid())
            .bind(user.as_uuid())
            .bind(task)
            .fetch_one(tx.conn())
            .await
            .map_err(internal_db)?;
            let occurred_at: String = sqlx::query_scalar(
                "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', \
                    'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
            )
            .fetch_one(tx.conn())
            .await
            .map_err(internal_db)?;
            let event_id = Uuid::now_v7();
            let kafka_key = user.to_string();
            let payload = json!({
                "type": "sticky.pin.changed",
                "eventId": event_id.to_string(),
                "orgId": org.to_string(),
                "occurredAt": occurred_at,
                "assigneeId": user.to_string(),
                "taskId": task.to_string(),
                "pinState": want,
            });
            bliss_outbox::OutboxTx::insert(
                tx.conn(),
                Uuid::now_v7(),
                TASK_TOPIC,
                Some(&kafka_key),
                &payload,
            )
            .await
            .map_err(|error| {
                tracing::error!(error = %error, "outbox_insert_failed");
                ApiError::internal()
            })?;
            (want.to_owned(), updated_at)
        }
    };
    tx.commit().await.map_err(internal_db)?;
    Ok(Json(PinStateDto {
        task_id: task.to_string(),
        state: result_state,
        pin_state: if status == domain::CLOSED {
            current_pin_state
        } else {
            want.to_owned()
        },
        status,
        updated_at,
    }))
}

async fn undelivered(
    State(state): State<AppState>,
    uri: Uri,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<UndeliveredPinDto>>, ApiError> {
    let values = parse_query(uri.query().unwrap_or_default());
    let (age, limit) = parse_internal_query(&values)?;
    let token = headers
        .get("x-internal-token")
        .and_then(|value| value.to_str().ok());
    if !bliss_internal_auth::matches(token, &state.internal_token) {
        return Err(ApiError::new(403, "invalid internal token"));
    }
    let mut tx = state
        .db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(internal_db)?;
    let rows = sqlx::query(
        "UPDATE sticky_pins SET \
            delivery_attempts = delivery_attempts + 1, \
            next_eligible_at = now() + CASE \
                WHEN delivery_attempts + 1 <= 1 THEN interval '5 minutes' \
                WHEN delivery_attempts + 1 = 2 THEN interval '15 minutes' \
                ELSE interval '60 minutes' END \
         WHERE (org_id, assignee_id, task_id) IN ( \
             SELECT org_id, assignee_id, task_id FROM sticky_pins \
              WHERE status = 'OPEN' AND pin_state = 'PINNED' \
                AND last_delivered_at IS NULL \
                AND opened_at < now() - make_interval(secs => $1) \
                AND next_eligible_at <= now() AND delivery_attempts < $2 \
              ORDER BY opened_at ASC LIMIT $3 FOR UPDATE SKIP LOCKED \
         ) \
         RETURNING task_id, org_id, assignee_id, \
             to_char(opened_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS') || \
                 CASE WHEN opened_at = date_trunc('second', opened_at) THEN '' \
                      ELSE '.' || to_char(opened_at AT TIME ZONE 'UTC', 'US') END || 'Z', \
             delivery_attempts",
    )
    .bind(age)
    .bind(MAX_NUDGES)
    .bind(limit)
    .fetch_all(tx.conn())
    .await
    .map_err(internal_db)?;
    let pins = rows
        .into_iter()
        .map(|row| {
            Ok(UndeliveredPinDto {
                task_id: row.try_get::<Uuid, _>(0).map_err(internal_db)?.to_string(),
                org_id: row.try_get::<Uuid, _>(1).map_err(internal_db)?.to_string(),
                assignee_id: row.try_get::<Uuid, _>(2).map_err(internal_db)?.to_string(),
                opened_at: row.try_get(3).map_err(internal_db)?,
                delivery_attempts: row.try_get(4).map_err(internal_db)?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    tx.commit().await.map_err(internal_db)?;
    Ok(Json(pins))
}

fn authenticated(result: AuthResult) -> Result<Principal, ApiError> {
    result.map_err(|error| {
        tracing::warn!(reason = %error.reason, status = error.status, "authentication_rejected");
        ApiError::new(error.status, error.detail)
    })
}

fn parse_org(value: &str) -> Result<OrgId, ApiError> {
    OrgId::parse(value).map_err(|_| ApiError::new(401, "missing claims"))
}

fn parse_user(value: &str) -> Result<UserId, ApiError> {
    UserId::parse(value).map_err(|_| ApiError::new(401, "missing claims"))
}

fn parse_path_uuid(value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|error| {
        // pydantic-core builds this message from the same `uuid` crate error text.
        ApiError::validation(&[FieldError::new(
            "uuid_parsing",
            vec![Loc::from("path"), Loc::from("task_id")],
            format!("Input should be a valid UUID, {error}"),
            json!(value),
        )])
    })
}

fn parse_list_query(
    values: &std::collections::HashMap<String, String>,
) -> Result<(i64, i64, bool), ApiError> {
    let limit = parse_bounded_int(values.get("limit"), "limit", 50, 1, 100)?;
    let offset = parse_bounded_int(values.get("offset"), "offset", 0, 0, i64::MAX)?;
    let include_unpinned = match values.get("includeUnpinned") {
        None => false,
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            // pydantic-core `str_as_bool`: 0/off/f/false/n/no and 1/on/t/true/y/yes, case-insensitive.
            "1" | "true" | "on" | "yes" | "t" | "y" => true,
            "0" | "false" | "off" | "no" | "f" | "n" => false,
            _ => {
                return Err(ApiError::validation(&[FieldError::new(
                    "bool_parsing",
                    vec![Loc::from("query"), Loc::from("includeUnpinned")],
                    "Input should be a valid boolean, unable to interpret input",
                    json!(raw),
                )]));
            }
        },
    };
    Ok((limit, offset, include_unpinned))
}

fn parse_internal_query(
    values: &std::collections::HashMap<String, String>,
) -> Result<(i32, i64), ApiError> {
    let age = parse_bounded_int(values.get("older_than_s"), "older_than_s", 300, 0, 86_400)?;
    let limit = parse_bounded_int(values.get("limit"), "limit", 100, 1, INTERNAL_MAX_LIMIT)?;
    Ok((age as i32, limit))
}

fn parse_query(query: &str) -> std::collections::HashMap<String, String> {
    form_urlencoded::parse(query.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

fn parse_bounded_int(
    value: Option<&String>,
    field: &str,
    default: i64,
    minimum: i64,
    maximum: i64,
) -> Result<i64, ApiError> {
    let Some(raw) = value else {
        return Ok(default);
    };
    let parsed = parse_decimal_integer(raw).ok_or_else(|| {
        ApiError::validation(&[FieldError::new(
            "int_parsing",
            vec![Loc::from("query"), Loc::from(field)],
            "Input should be a valid integer, unable to parse string as an integer",
            json!(raw),
        )])
    })?;
    if parsed < i128::from(minimum) {
        let mut ctx = serde_json::Map::new();
        ctx.insert("ge".to_owned(), json!(minimum));
        return Err(ApiError::validation(&[FieldError::new(
            "greater_than_equal",
            vec![Loc::from("query"), Loc::from(field)],
            format!("Input should be greater than or equal to {minimum}"),
            json!(raw),
        )
        .with_ctx(ctx)]));
    }
    if parsed > i128::from(maximum) {
        let mut ctx = serde_json::Map::new();
        ctx.insert("le".to_owned(), json!(maximum));
        return Err(ApiError::validation(&[FieldError::new(
            "less_than_equal",
            vec![Loc::from("query"), Loc::from(field)],
            format!("Input should be less than or equal to {maximum}"),
            json!(raw),
        )
        .with_ctx(ctx)]));
    }
    i64::try_from(parsed).map_err(|_| {
        let mut ctx = serde_json::Map::new();
        ctx.insert("le".to_owned(), json!(maximum));
        ApiError::validation(&[FieldError::new(
            "less_than_equal",
            vec![Loc::from("query"), Loc::from(field)],
            format!("Input should be less than or equal to {maximum}"),
            json!(raw),
        )
        .with_ctx(ctx)])
    })
}

fn parse_decimal_integer(raw: &str) -> Option<i128> {
    let value = raw.trim();
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let start = usize::from(matches!(bytes[0], b'+' | b'-'));
    if start == bytes.len() {
        return None;
    }
    let digits = &bytes[start..];
    if !digits[0].is_ascii_digit()
        || !digits[digits.len() - 1].is_ascii_digit()
        || digits.windows(2).any(|pair| pair == b"__")
        || digits.iter().enumerate().any(|(index, byte)| {
            !byte.is_ascii_digit()
                && (*byte != b'_'
                    || index == 0
                    || index + 1 == digits.len()
                    || !digits[index - 1].is_ascii_digit()
                    || !digits[index + 1].is_ascii_digit())
        })
    {
        return None;
    }
    let normalized: String = value
        .chars()
        .filter(|character| *character != '_')
        .collect();
    Some(normalized.parse().unwrap_or_else(|_| {
        if normalized.starts_with('-') {
            i128::MIN
        } else {
            i128::MAX
        }
    }))
}

fn internal_db(error: impl std::fmt::Display) -> ApiError {
    tracing::error!(error = %error, "database_operation_failed");
    ApiError::internal()
}

pub fn outbox_config() -> bliss_outbox::OutboxConfig {
    let mut config = bliss_outbox::OutboxConfig::new("taskboard:sticky:outbox-drain");
    config.batch_size = DEFAULT_BATCH_SIZE;
    config.max_payload_bytes = 1 << 20;
    config
}

pub fn outbox_worker(state: AppState) -> OutboxWorker {
    OutboxWorker::new(
        state.db,
        state.brokers,
        state.kafka_security,
        outbox_config(),
        DEFAULT_MAX_PUBLISH_ATTEMPTS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_limit_validation_runs_before_secret_precedence() {
        let values = [("limit".to_owned(), "501".to_owned())]
            .into_iter()
            .collect();
        assert_eq!(parse_internal_query(&values).unwrap_err().status(), 422);
    }

    #[test]
    fn query_numbers_accept_python_decimal_spacing_and_underscore_forms() {
        assert_eq!(parse_decimal_integer("  +1_000 "), Some(1000));
        assert_eq!(parse_decimal_integer("-0"), Some(0));
        assert_eq!(parse_decimal_integer("1__0"), None);
        assert_eq!(parse_decimal_integer("_1"), None);
        assert_eq!(parse_decimal_integer("1_"), None);
        assert_eq!(parse_decimal_integer("1.0"), None);
    }

    #[test]
    fn list_query_defaults_and_boolean_spellings_match_fastapi() {
        let empty = std::collections::HashMap::new();
        assert_eq!(parse_list_query(&empty).unwrap(), (50, 0, false));
        for value in ["true", "1", "on", "yes", "TRUE", "t", "Y"] {
            let query = [("includeUnpinned".to_owned(), value.to_owned())]
                .into_iter()
                .collect();
            assert!(parse_list_query(&query).unwrap().2, "{value}");
        }
        for value in ["false", "0", "off", "no", "FALSE", "f", "N"] {
            let query = [("includeUnpinned".to_owned(), value.to_owned())]
                .into_iter()
                .collect();
            assert!(!parse_list_query(&query).unwrap().2, "{value}");
        }
    }

    #[test]
    fn trailing_slash_redirects_only_for_known_routes() {
        assert!(known_path("/api/v1/sticky/pins", true));
        assert!(known_path("/api/v1/sticky/pins/abc", true));
        assert!(known_path("/api/v1/sticky/pins/abc/ack-delivery", true));
        assert!(!known_path("/api/v1/sticky/pins/abc/other", true));
        assert!(!known_path("/api/v1/sticky/pins/a/b/c", true));
        assert!(!known_path("/docs", true));
        assert!(known_path("/docs", false));
        assert!(!known_path("/nope", false));
    }

    #[test]
    fn list_query_limits_reject_both_sides_of_the_contract() {
        for (field, value) in [("limit", "0"), ("limit", "101"), ("offset", "-1")] {
            let query = [(field.to_owned(), value.to_owned())].into_iter().collect();
            assert_eq!(parse_list_query(&query).unwrap_err().status(), 422);
        }
        let query = [("limit".to_owned(), "100".to_owned())]
            .into_iter()
            .collect();
        assert_eq!(parse_list_query(&query).unwrap().0, 100);
    }
}
