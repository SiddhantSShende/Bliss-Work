#![allow(clippy::result_large_err)]

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::extract::{Json, State};
use axum::http::{HeaderMap, Request};
use axum::routing::{get, post};
use axum::{Router, http::StatusCode};
use bliss_auth::authenticate::{AuthFailure, Authenticator, Principal};
use bliss_auth::jwks::HttpJwksFetcher;
use bliss_db::{Db, OrgId, Tenant};
use bliss_error::ApiError;
use bliss_redis::{Redis, RedisConfig};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

use crate::config::Config;
use crate::interval_wire::validate_interval_batch;
use crate::intervals::{IntervalAck, ingest_batch};
use crate::ratelimit::{self, RateLimiter};

pub type AuthFlow = Authenticator<HttpJwksFetcher, Redis>;
pub type TelemetryCryptor =
    bliss_crypto::Cryptor<bliss_crypto::DevKekProvider, bliss_crypto::pg::PgDekStore>;

/// Write-path limits from the legacy `settings` (same names and defaults).
#[derive(Clone, Copy, Debug)]
pub struct WriteLimits {
    pub first_beat_max_credit_ms: i64,
    pub max_new_sessions_per_minute: i64,
    pub max_clock_skew_future_seconds: i64,
    pub max_clock_backdate_seconds: i64,
    pub partition_days_ahead: i32,
}

#[derive(Clone)]
pub struct ApiState {
    pub db: Db,
    pub auth: Arc<AuthFlow>,
    pub task_client: reqwest::Client,
    pub task_internal_base: Arc<str>,
    pub task_internal_token: Arc<str>,
    pub auth_internal_base: Arc<str>,
    pub auth_internal_token: Arc<str>,
    pub max_intervals_per_user_day: usize,
    pub max_devices_per_user: usize,
    pub rollup_timezone: Arc<str>,
    pub limits: WriteLimits,
    pub store: crate::reconcile_store::StoreSettings,
    pub visible_window_days: i64,
    pub session_timeout_seconds: i64,
    pub in_app_executables: Arc<[String]>,
    /// Org-DEK cryptor for encrypted columns (beacon detail, session IP / user agent). `None` until
    /// `main` installs it; routes that need it answer 500 without one.
    pub cryptor: Option<Arc<TelemetryCryptor>>,
    /// slowapi-equivalent budgets (see `ratelimit.rs`): the default is enforced by `http_layer`, the route budgets by
    /// the handlers through [`ApiState::enforce_route_limit`].
    pub rate_limiter: RateLimiter,
    /// `WEB_ORIGIN` and the production flag for the CORS layer.
    pub web_origin: Arc<str>,
    pub production: bool,
}

impl ApiState {
    pub fn from_config(
        db: Db,
        auth: Arc<AuthFlow>,
        task_client: reqwest::Client,
        config: &Config,
    ) -> Self {
        let rate_limit_redis = if config.rate_limit_redis_url.is_empty() {
            None
        } else {
            match Redis::open(RedisConfig::guard(config.rate_limit_redis_url.clone())) {
                Ok(redis) => Some(Arc::new(redis)),
                Err(error) => {
                    tracing::warn!(error = %error, "telemetry rate limiter using local fallback");
                    None
                }
            }
        };
        Self {
            db,
            auth,
            task_client,
            task_internal_base: Arc::from(config.task_internal_base.as_str()),
            task_internal_token: Arc::from(config.task_internal_token.as_str()),
            auth_internal_base: Arc::from(config.auth_internal_base.as_str()),
            auth_internal_token: Arc::from(config.auth_internal_token.as_str()),
            max_intervals_per_user_day: config.max_intervals_per_user_day,
            max_devices_per_user: config.max_devices_per_user,
            rollup_timezone: Arc::from(config.rollup_timezone.as_str()),
            limits: WriteLimits {
                first_beat_max_credit_ms: config.first_beat_max_credit_ms,
                max_new_sessions_per_minute: config.max_new_sessions_per_minute,
                max_clock_skew_future_seconds: config.max_clock_skew_future_seconds,
                max_clock_backdate_seconds: config.max_clock_backdate_seconds,
                partition_days_ahead: config.partition_days_ahead,
            },
            store: crate::reconcile_store::StoreSettings {
                meeting_stint_max_hours: config.meeting_stint_max_hours,
                late_keep_days: config
                    .derived_interval_retention_days
                    .min(config.interval_retention_days)
                    - 1,
            },
            visible_window_days: config.visible_window_days,
            session_timeout_seconds: config.session_timeout_seconds,
            in_app_executables: Arc::from(config.in_app_executables.clone()),
            cryptor: None,
            rate_limiter: RateLimiter::new(rate_limit_redis, config.trusted_proxy_hops),
            web_origin: Arc::from(config.web_origin.as_str()),
            production: bliss_config::py::is_production(&config.tb_env),
        }
    }

    /// A route budget (the slowapi decorator): checked by the handler AFTER authentication and request validation.
    /// Over the limit this returns a 429 placeholder; `http_layer` renders the canonical body, `Retry-After: 60` and
    /// the inbound request id. A store failure fails open.
    pub async fn enforce_route_limit(
        &self,
        method: &str,
        template: &str,
        user_id: &str,
        per_minute: u64,
    ) -> Result<(), ApiError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let scope = format!("{}:{template}", method.to_lowercase());
        self.rate_limiter
            .check_route(&scope, user_id, per_minute, now)
            .await
            .map_err(|()| ApiError::new(429, "too many requests").with_header("Retry-After", "60"))
    }

    pub async fn allowed_tasks(
        &self,
        org_id: Uuid,
        user_id: Uuid,
        task_ids: &HashSet<Uuid>,
    ) -> Result<HashSet<Uuid>, ApiError> {
        if task_ids.is_empty() {
            return Ok(HashSet::new());
        }
        if self.task_internal_token.is_empty() {
            tracing::warn!(
                task_count = task_ids.len(),
                "task attribution unavailable because TASK_INTERNAL_TOKEN is unset"
            );
            return Ok(HashSet::new());
        }

        let task_ids: Vec<String> = task_ids.iter().take(100).map(ToString::to_string).collect();
        let requested: HashSet<Uuid> = task_ids
            .iter()
            .filter_map(|task_id| Uuid::parse_str(task_id).ok())
            .collect();
        let response = crate::trace::apply(
            self.task_client
                .post(format!(
                    "{}/api/v1/internal/tasks/attribution",
                    self.task_internal_base.trim_end_matches('/')
                ))
                .header("X-Internal-Token", self.task_internal_token.as_ref())
                .json(&AttributionRequest {
                    org_id: org_id.to_string(),
                    user_id: user_id.to_string(),
                    task_ids,
                }),
        )
        .send()
        .await
        .map_err(|error| {
            tracing::warn!(error = %error, "task attribution request failed");
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE.as_u16(),
                "task validation unavailable, retry",
            )
        })?;
        if response.status() != StatusCode::OK {
            tracing::warn!(
                status = response.status().as_u16(),
                "task attribution rejected"
            );
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE.as_u16(),
                "task validation unavailable, retry",
            ));
        }
        let answer: AttributionResponse = response.json().await.map_err(|error| {
            tracing::warn!(error = %error, "task attribution response was malformed");
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE.as_u16(),
                "task validation unavailable, retry",
            )
        })?;
        let mut allowed = HashSet::new();
        for task_id in answer.allowed {
            let task_id = Uuid::parse_str(&task_id).map_err(|error| {
                tracing::warn!(error = %error, "task attribution response contained an invalid ID");
                ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE.as_u16(),
                    "task validation unavailable, retry",
                )
            })?;
            if requested.contains(&task_id) {
                allowed.insert(task_id);
            }
        }
        Ok(allowed)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AttributionRequest {
    org_id: String,
    user_id: String,
    task_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttributionResponse {
    allowed: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackingSettings {
    pub enabled: bool,
    pub idle_threshold_seconds: i32,
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/telemetry/intervals", post(post_intervals))
        .route("/telemetry/beacon", post(crate::beacon::beacon_route))
        .route(
            "/telemetry/members/{user_id}/summary",
            get(crate::analytics::member_summary_route),
        )
        .route(
            "/telemetry/org/summary",
            get(crate::analytics::org_summary_route),
        )
        .route("/telemetry/export", get(crate::analytics::export_route))
        .route("/telemetry/members", get(crate::timeline::roster_route))
        .route(
            "/telemetry/members/{user_id}/timeline",
            get(crate::timeline::timeline_route),
        )
        .route(
            "/telemetry/members/{user_id}/sessions",
            get(crate::timeline::sessions_route),
        )
        .route(
            "/telemetry/settings",
            get(read_settings).put(crate::settings::write_settings),
        )
        .with_state(state)
}

/// `POST /telemetry/intervals`. FastAPI order: malformed JSON (422) -> authentication (401) -> body validation (422,
/// pydantic shapes, `interval_wire.rs`) -> the slowapi `60/minute` budget (429) -> the handler.
async fn post_intervals(
    State(state): State<ApiState>,
    request: Request<Body>,
) -> Result<Json<IntervalAck>, ApiError> {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, 1 << 20)
        .await
        .map_err(|_| ApiError::new(413, "request entity too large"))?;
    let raw = crate::settings::read_json(&bytes)?;
    let principal = authenticate(&state, &parts.headers, "POST").await?;
    let batch = validate_interval_batch(&raw)?;
    let user_id = parse_claim(&principal.user_id)?;
    state
        .enforce_route_limit(
            "POST",
            "/telemetry/intervals",
            &principal.user_id,
            ratelimit::INTERVALS_PER_MINUTE,
        )
        .await?;
    let org_id = parse_claim(&principal.org_id)?;
    let ack = ingest_batch(
        &state,
        org_id,
        user_id,
        &principal,
        batch,
        chrono::Utc::now(),
    )
    .await?;
    Ok(Json(ack))
}

async fn read_settings(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<TrackingSettings>, ApiError> {
    let principal = authenticate(&state, &headers, "GET").await?;
    let org_id = parse_claim(&principal.org_id)?;
    let mut tx = state
        .db
        .begin(Tenant::new(OrgId::new(org_id)))
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "begin telemetry settings read failed");
            ApiError::internal()
        })?;
    let row = sqlx::query(
        "SELECT interval_tracking_enabled, idle_threshold_seconds \
         FROM org_tracking_settings WHERE org_id = $1",
    )
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| {
        tracing::error!(error = %error, "read telemetry settings failed");
        ApiError::internal()
    })?;
    let settings = match row {
        Some(row) => TrackingSettings {
            enabled: row.try_get("interval_tracking_enabled").map_err(|error| {
                tracing::error!(error = %error, "decode telemetry tracking setting failed");
                ApiError::internal()
            })?,
            idle_threshold_seconds: row.try_get("idle_threshold_seconds").map_err(|error| {
                tracing::error!(error = %error, "decode telemetry idle threshold failed");
                ApiError::internal()
            })?,
        },
        None => TrackingSettings {
            enabled: true,
            idle_threshold_seconds: 300,
        },
    };
    tx.commit().await.map_err(|error| {
        tracing::error!(error = %error, "commit telemetry settings read failed");
        ApiError::internal()
    })?;
    Ok(Json(settings))
}

pub(crate) async fn authenticate(
    state: &ApiState,
    headers: &HeaderMap,
    method: &str,
) -> Result<Principal, ApiError> {
    // `require_principal`: reuse what the principal middleware verified, else verify (which yields the 401/503).
    if let Some(principal) = crate::http_layer::verified_principal() {
        return Ok(principal);
    }
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok());
    let resolved = bliss_error::request_id::current();
    let request_id = Some(resolved.as_str())
        .filter(|id| !id.is_empty())
        .or_else(|| {
            headers
                .get("x-request-id")
                .and_then(|value| value.to_str().ok())
        });
    state
        .auth
        .verify_bearer(authorization, method, request_id)
        .await
        .map_err(auth_error)
}

fn auth_error(error: AuthFailure) -> ApiError {
    tracing::warn!(status = error.status, reason = %error.reason, "telemetry authentication rejected");
    ApiError::new(error.status, error.detail)
}

pub(crate) fn parse_claim(value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|error| {
        tracing::warn!(error = %error, "telemetry JWT contains invalid identity claim");
        ApiError::new(401, "missing claims")
    })
}

pub fn task_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|error| format!("task attribution HTTP client configuration failed: {error}"))
}
