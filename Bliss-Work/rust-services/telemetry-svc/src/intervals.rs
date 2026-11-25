#![allow(clippy::result_large_err)]

use std::collections::{BTreeSet, HashSet};

use axum::http::StatusCode;
use bliss_db::{OrgId, Tenant};
use bliss_error::ApiError;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::api::{ApiState, TrackingSettings};

const MAX_BATCH: usize = 200;
const MAX_DURATION_MS: i64 = 60 * 60 * 1000;
const MAX_FUTURE_SKEW_MS: i64 = 5 * 60 * 1000;
const MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const SKEW_CORRECTION_THRESHOLD_MS: i64 = 120 * 1000;
const DEVICE_WINDOW_DAYS: i64 = 30;
pub(crate) const INTERVAL_NAMESPACE: Uuid = Uuid::from_u128(0x0b8f2c6e7d5a4c3e9a415f2e8a1d7c90);

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntervalBatch {
    pub device_id: Uuid,
    pub batch_id: Uuid,
    pub client_now: DateTime<Utc>,
    pub platform: Platform,
    pub intervals: Vec<WireInterval>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireInterval {
    pub id: Uuid,
    pub state: IntervalState,
    pub source: IntervalSource,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub confidence: u8,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    pub task_id: Option<Uuid>,
    pub reason: Option<AwayReason>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IntervalState {
    Active,
    Idle,
    Away,
    Meeting,
    Focus,
}

impl IntervalState {
    fn wire(self) -> &'static str {
        match self {
            Self::Active => "ACTIVE",
            Self::Idle => "IDLE",
            Self::Away => "AWAY",
            Self::Meeting => "MEETING",
            Self::Focus => "FOCUS",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Pointer,
    Click,
    Scroll,
    Key,
    OsIdle,
    Meeting,
    Lock,
    Suspend,
    Break,
    Quit,
}

impl Evidence {
    fn wire(self) -> &'static str {
        match self {
            Self::Pointer => "pointer",
            Self::Click => "click",
            Self::Scroll => "scroll",
            Self::Key => "key",
            Self::OsIdle => "os_idle",
            Self::Meeting => "meeting",
            Self::Lock => "lock",
            Self::Suspend => "suspend",
            Self::Break => "break",
            Self::Quit => "quit",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwayReason {
    Lock,
    Suspend,
    Break,
    Quit,
}

impl AwayReason {
    fn wire(self) -> &'static str {
        match self {
            Self::Lock => "lock",
            Self::Suspend => "suspend",
            Self::Break => "break",
            Self::Quit => "quit",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Windows,
    Macos,
    Linux,
    Web,
}

impl Platform {
    fn wire(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
            Self::Web => "web",
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntervalAck {
    pub accepted: usize,
    pub duplicates: usize,
    pub unattributed: Vec<String>,
    pub rejected: Vec<Rejection>,
    pub server_now: String,
}

#[derive(Debug, Serialize)]
pub struct Rejection {
    pub id: String,
    pub reason: &'static str,
}

struct Candidate {
    client_id: Uuid,
    id: Uuid,
    state: IntervalState,
    started_at: DateTime<Utc>,
    ended_at: DateTime<Utc>,
    confidence: u8,
    evidence: Vec<&'static str>,
    reason: Option<&'static str>,
    task_id: Option<Uuid>,
}

pub async fn ingest_batch(
    state: &ApiState,
    org_id: Uuid,
    user_id: Uuid,
    principal: &bliss_auth::authenticate::Principal,
    batch: IntervalBatch,
    now: DateTime<Utc>,
) -> Result<IntervalAck, ApiError> {
    validate_batch(&batch)?;
    let org = OrgId::new(org_id);
    let mut tx = state.db.begin(Tenant::new(org)).await.map_err(|error| {
        tracing::error!(error = %error, "begin interval ingest failed");
        ApiError::internal()
    })?;

    let settings = read_settings(&mut tx, org_id).await?;
    if !settings.enabled {
        let ack = rejected_all(
            batch.intervals.iter().map(|interval| interval.id),
            "tracking_disabled",
            now,
        );
        tx.commit().await.map_err(|error| {
            tracing::error!(error = %error, "commit disabled interval ingest failed");
            ApiError::internal()
        })?;
        return Ok(ack);
    }

    let device_refusal = register_device(
        &mut tx,
        org_id,
        user_id,
        &batch,
        now,
        state.max_devices_per_user,
    )
    .await?;
    if let Some(reason) = device_refusal {
        let ack = rejected_all(
            batch.intervals.iter().map(|interval| interval.id),
            reason,
            now,
        );
        update_ingest_counters(
            &mut tx,
            org_id,
            user_id,
            state.rollup_timezone.as_ref(),
            now,
            0,
            ack.rejected.len(),
            0,
        )
        .await?;
        tx.commit().await.map_err(|error| {
            tracing::error!(error = %error, "commit device-limit interval ingest failed");
            ApiError::internal()
        })?;
        return Ok(ack);
    }

    let mut ack = IntervalAck {
        accepted: 0,
        duplicates: 0,
        unattributed: Vec::new(),
        rejected: Vec::new(),
        server_now: now.to_rfc3339_opts(SecondsFormat::Micros, false),
    };
    let now_ms = now.timestamp_millis();
    let client_ms = batch.client_now.timestamp_millis();
    if (now_ms - client_ms).abs() > MAX_AGE_MS {
        ack.rejected = batch
            .intervals
            .iter()
            .map(|interval| Rejection {
                id: interval.id.to_string(),
                reason: "clock_unusable",
            })
            .collect();
    } else {
        let offset_ms = if (now_ms - client_ms).abs() > SKEW_CORRECTION_THRESHOLD_MS {
            now_ms - client_ms
        } else {
            0
        };
        let mut candidates = Vec::with_capacity(batch.intervals.len());
        for interval in &batch.intervals {
            match validate_interval(interval, now, offset_ms) {
                Ok((started_at, ended_at)) => candidates.push(Candidate {
                    client_id: interval.id,
                    id: interval_uuid(
                        org_id,
                        user_id,
                        batch.device_id,
                        interval.source,
                        interval.id,
                    ),
                    state: interval.state,
                    started_at,
                    ended_at,
                    confidence: interval.confidence,
                    evidence: interval
                        .evidence
                        .iter()
                        .map(|evidence| evidence.wire())
                        .filter(|evidence| *evidence != "meeting")
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect(),
                    reason: interval.reason.map(AwayReason::wire),
                    task_id: interval.task_id,
                }),
                Err(reason) => ack.rejected.push(Rejection {
                    id: interval.id.to_string(),
                    reason,
                }),
            }
        }

        let used = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM activity_intervals \
             WHERE org_id = $1 AND user_id = $2 AND source = 'cursor_primary' \
               AND received_at >= $3::timestamptz",
        )
        .bind(org_id)
        .bind(user_id)
        .bind((now - Duration::days(1)).to_rfc3339())
        .fetch_one(tx.conn())
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "read interval daily quota failed");
            ApiError::internal()
        })?;
        let room = state
            .max_intervals_per_user_day
            .saturating_sub(usize::try_from(used).unwrap_or(usize::MAX));
        if candidates.len() > room {
            for candidate in candidates.drain(room..) {
                ack.rejected.push(Rejection {
                    id: candidate.client_id.to_string(),
                    reason: "daily_quota",
                });
            }
            tracing::warn!(used, offered = room, "interval daily quota reached");
        }

        let named_tasks: HashSet<Uuid> = candidates
            .iter()
            .filter_map(|candidate| candidate.task_id)
            .collect();
        let allowed = state.allowed_tasks(org_id, user_id, &named_tasks).await?;
        for candidate in &mut candidates {
            if candidate
                .task_id
                .is_some_and(|task_id| !allowed.contains(&task_id))
            {
                candidate.task_id = None;
                if candidate.state == IntervalState::Focus {
                    candidate.state = IntervalState::Active;
                }
                ack.unattributed.push(candidate.client_id.to_string());
            }
        }
        if !candidates.is_empty() {
            ack.accepted = insert_candidates(
                &mut tx,
                org_id,
                user_id,
                batch.device_id,
                batch.platform,
                offset_ms,
                principal,
                &candidates,
            )
            .await?;
            ack.duplicates = candidates.len().saturating_sub(ack.accepted);
        }
        if offset_ms != 0 {
            tracing::info!(
                offset_ms,
                device_id = %batch.device_id,
                "interval clock skew corrected"
            );
        }
    }

    let quota_hits = usize::from(
        ack.rejected
            .iter()
            .any(|rejection| rejection.reason == "daily_quota"),
    );
    update_ingest_counters(
        &mut tx,
        org_id,
        user_id,
        state.rollup_timezone.as_ref(),
        now,
        ack.accepted + ack.duplicates,
        ack.rejected.len(),
        quota_hits,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        tracing::error!(error = %error, "commit interval ingest failed");
        ApiError::internal()
    })?;
    Ok(ack)
}

fn validate_batch(batch: &IntervalBatch) -> Result<(), ApiError> {
    if batch.intervals.is_empty() || batch.intervals.len() > MAX_BATCH {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY.as_u16(),
            "interval batch must contain between 1 and 200 intervals",
        ));
    }
    for interval in &batch.intervals {
        if interval.evidence.len() > 10 {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY.as_u16(),
                "interval evidence contains too many values",
            ));
        }
        if interval.confidence > 100 {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY.as_u16(),
                "confidence must be between 0 and 100",
            ));
        }
        if (interval.state == IntervalState::Away) != interval.reason.is_some() {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY.as_u16(),
                "reason is required for AWAY and forbidden otherwise",
            ));
        }
        if interval.state == IntervalState::Focus && interval.task_id.is_none() {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY.as_u16(),
                "FOCUS requires a taskId",
            ));
        }
        if !matches!(interval.state, IntervalState::Active | IntervalState::Focus)
            && interval.task_id.is_some()
        {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY.as_u16(),
                "taskId is only meaningful on ACTIVE/FOCUS",
            ));
        }
    }
    Ok(())
}

fn validate_interval(
    interval: &WireInterval,
    now: DateTime<Utc>,
    offset_ms: i64,
) -> Result<(DateTime<Utc>, DateTime<Utc>), &'static str> {
    if interval.state == IntervalState::Meeting {
        return Err("meeting_server_authoritative");
    }
    let start = interval.started_at + Duration::milliseconds(offset_ms);
    let end = interval.ended_at + Duration::milliseconds(offset_ms);
    let duration = end.timestamp_millis() - start.timestamp_millis();
    if duration <= 0 {
        return Err("non_positive_duration");
    }
    if duration > MAX_DURATION_MS {
        return Err("duration_too_long");
    }
    let now_ms = now.timestamp_millis();
    if end.timestamp_millis() > now_ms + MAX_FUTURE_SKEW_MS {
        return Err("ends_in_future");
    }
    if start.timestamp_millis() < now_ms - MAX_AGE_MS {
        return Err("too_old");
    }
    Ok((start, end))
}

fn interval_uuid(
    org_id: Uuid,
    user_id: Uuid,
    device_id: Uuid,
    source: IntervalSource,
    client_id: Uuid,
) -> Uuid {
    let seed = format!(
        "{org_id}:{user_id}:{device_id}:{}:{client_id}",
        source.wire()
    );
    Uuid::new_v5(&INTERVAL_NAMESPACE, seed.as_bytes())
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntervalSource {
    CursorPrimary,
}

impl IntervalSource {
    fn wire(self) -> &'static str {
        match self {
            Self::CursorPrimary => "cursor_primary",
        }
    }
}

async fn read_settings(tx: &mut bliss_db::Tx, org_id: Uuid) -> Result<TrackingSettings, ApiError> {
    let row = sqlx::query(
        "SELECT interval_tracking_enabled, idle_threshold_seconds \
         FROM org_tracking_settings WHERE org_id = $1",
    )
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| {
        tracing::error!(error = %error, "read interval tracking settings failed");
        ApiError::internal()
    })?;
    match row {
        Some(row) => Ok(TrackingSettings {
            enabled: row.try_get("interval_tracking_enabled").map_err(|error| {
                tracing::error!(error = %error, "decode interval tracking setting failed");
                ApiError::internal()
            })?,
            idle_threshold_seconds: row.try_get("idle_threshold_seconds").map_err(|error| {
                tracing::error!(error = %error, "decode interval idle threshold failed");
                ApiError::internal()
            })?,
        }),
        None => Ok(TrackingSettings {
            enabled: true,
            idle_threshold_seconds: 300,
        }),
    }
}

async fn register_device(
    tx: &mut bliss_db::Tx,
    org_id: Uuid,
    user_id: Uuid,
    batch: &IntervalBatch,
    now: DateTime<Utc>,
    max_devices: usize,
) -> Result<Option<&'static str>, ApiError> {
    let known = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM activity_devices \
         WHERE org_id = $1 AND user_id = $2 AND device_id = $3)",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(batch.device_id)
    .fetch_one(tx.conn())
    .await
    .map_err(|error| {
        tracing::error!(error = %error, "check telemetry device registration failed");
        ApiError::internal()
    })?;
    if !known {
        let count = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM activity_devices \
             WHERE org_id = $1 AND user_id = $2 AND last_seen_at > $3::timestamptz",
        )
        .bind(org_id)
        .bind(user_id)
        .bind((now - Duration::days(DEVICE_WINDOW_DAYS)).to_rfc3339())
        .fetch_one(tx.conn())
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "count telemetry devices failed");
            ApiError::internal()
        })?;
        if usize::try_from(count).unwrap_or(usize::MAX) >= max_devices {
            return Ok(Some("device_limit"));
        }
    }
    sqlx::query(
        "INSERT INTO activity_devices (org_id, user_id, device_id, platform) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (org_id, user_id, device_id) DO UPDATE \
         SET last_seen_at = now(), platform = EXCLUDED.platform",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(batch.device_id)
    .bind(batch.platform.wire())
    .execute(tx.conn())
    .await
    .map_err(|error| {
        tracing::error!(error = %error, "register telemetry device failed");
        ApiError::internal()
    })?;
    Ok(None)
}

async fn insert_candidates(
    tx: &mut bliss_db::Tx,
    org_id: Uuid,
    user_id: Uuid,
    device_id: Uuid,
    platform: Platform,
    offset_ms: i64,
    principal: &bliss_auth::authenticate::Principal,
    candidates: &[Candidate],
) -> Result<usize, ApiError> {
    let rows: Vec<Value> = candidates
        .iter()
        .map(|candidate| {
            json!({
                "id": candidate.id,
                "state": candidate.state.wire(),
                "startedAt": candidate.started_at.to_rfc3339(),
                "endedAt": candidate.ended_at.to_rfc3339(),
                "confidence": candidate.confidence,
                "evidence": candidate.evidence,
                "reason": candidate.reason,
                "taskId": candidate.task_id,
            })
        })
        .collect();
    let rows = serde_json::to_string(&rows).map_err(|error| {
        tracing::error!(error = %error, "serialize telemetry intervals failed");
        ApiError::internal()
    })?;
    let auth_session_id = principal
        .session_id
        .as_deref()
        .and_then(|session_id| Uuid::parse_str(session_id).ok());
    let inserted = sqlx::query(
        "INSERT INTO activity_intervals (\
             id, org_id, user_id, device_id, session_id, source, state, started_at, ended_at, \
             confidence, evidence, reason, task_id, platform,                           clock_offset_ms, auth_session_id) \
         SELECT (r->>'id')::uuid, $1, $2, $3, NULL, 'cursor_primary', r->>'state', \
                (r->>'startedAt')::timestamptz, (r->>'endedAt')::timestamptz, \
                (r->>'confidence')::smallint, \
                ARRAY(SELECT jsonb_array_elements_text(r->'evidence')), \
                r->>'reason', NULLIF(r->>'taskId', '')::uuid, $4, $5, $6::uuid \
           FROM jsonb_array_elements(CAST($7 AS jsonb)) AS r \
         ON CONFLICT (id) DO NOTHING \
         RETURNING id",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(device_id)
    .bind(platform.wire())
    .bind(offset_ms)
    .bind(auth_session_id)
    .bind(rows)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| {
        tracing::error!(error = %error, "insert telemetry intervals failed");
        ApiError::internal()
    })?;
    Ok(inserted.len())
}

async fn update_ingest_counters(
    tx: &mut bliss_db::Tx,
    org_id: Uuid,
    user_id: Uuid,
    timezone: &str,
    now: DateTime<Utc>,
    accepted: usize,
    rejected: usize,
    quota_hits: usize,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO activity_ingest_counters (org_id, user_id, day, accepted, rejected, quota_hits) \
         VALUES ($1, $2, ($3::timestamptz AT TIME ZONE $4)::date, $5, $6, $7) \
         ON CONFLICT (org_id, user_id, day) DO UPDATE SET \
             accepted = activity_ingest_counters.accepted + EXCLUDED.accepted, \
             rejected = activity_ingest_counters.rejected + EXCLUDED.rejected, \
             quota_hits = activity_ingest_counters.quota_hits + EXCLUDED.quota_hits",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(now.to_rfc3339())
    .bind(timezone)
    .bind(i32::try_from(accepted).unwrap_or(i32::MAX))
    .bind(i32::try_from(rejected).unwrap_or(i32::MAX))
    .bind(i32::try_from(quota_hits).unwrap_or(i32::MAX))
    .execute(tx.conn())
    .await
    .map_err(|error| {
        tracing::error!(error = %error, "update telemetry ingest counters failed");
        ApiError::internal()
    })?;
    Ok(())
}

fn rejected_all(
    ids: impl Iterator<Item = Uuid>,
    reason: &'static str,
    now: DateTime<Utc>,
) -> IntervalAck {
    IntervalAck {
        accepted: 0,
        duplicates: 0,
        unattributed: Vec::new(),
        rejected: ids
            .map(|id| Rejection {
                id: id.to_string(),
                reason,
            })
            .collect(),
        server_now: now.to_rfc3339_opts(SecondsFormat::Micros, false),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn interval(state: IntervalState) -> WireInterval {
        WireInterval {
            id: Uuid::from_u128(1),
            state,
            source: IntervalSource::CursorPrimary,
            started_at: DateTime::from_timestamp_millis(1_000).unwrap(),
            ended_at: DateTime::from_timestamp_millis(2_000).unwrap(),
            confidence: 90,
            evidence: vec![Evidence::Key],
            task_id: None,
            reason: None,
        }
    }

    #[test]
    fn stable_ids_are_tenant_user_and_device_scoped() {
        let org = Uuid::from_u128(1);
        let user = Uuid::from_u128(2);
        let device = Uuid::from_u128(3);
        let client_id = Uuid::from_u128(4);
        let id = interval_uuid(org, user, device, IntervalSource::CursorPrimary, client_id);
        assert_eq!(
            id,
            interval_uuid(org, user, device, IntervalSource::CursorPrimary, client_id)
        );
        assert_ne!(
            id,
            interval_uuid(
                Uuid::from_u128(5),
                user,
                device,
                IntervalSource::CursorPrimary,
                client_id
            )
        );
        assert_ne!(
            id,
            interval_uuid(
                org,
                user,
                Uuid::from_u128(6),
                IntervalSource::CursorPrimary,
                client_id
            )
        );
    }

    #[test]
    fn interval_validation_preserves_legacy_rejection_reasons() {
        let now = DateTime::from_timestamp_millis(1_000_000_000).unwrap();
        let mut too_long = interval(IntervalState::Active);
        too_long.started_at = now - Duration::hours(3);
        too_long.ended_at = now - Duration::hours(1);
        assert_eq!(
            validate_interval(&too_long, now, 0).unwrap_err(),
            "duration_too_long"
        );
        let mut meeting = interval(IntervalState::Meeting);
        meeting.started_at = now - Duration::minutes(2);
        meeting.ended_at = now - Duration::minutes(1);
        assert_eq!(
            validate_interval(&meeting, now, 0).unwrap_err(),
            "meeting_server_authoritative"
        );
    }

    #[test]
    fn interval_batch_enforces_state_and_task_coherence() {
        let mut focus = interval(IntervalState::Focus);
        assert!(
            validate_batch(&IntervalBatch {
                device_id: Uuid::from_u128(3),
                batch_id: Uuid::from_u128(4),
                client_now: DateTime::from_timestamp_millis(2_000).unwrap(),
                platform: Platform::Windows,
                intervals: vec![focus],
            })
            .is_err()
        );
        focus = interval(IntervalState::Away);
        assert!(
            validate_batch(&IntervalBatch {
                device_id: Uuid::from_u128(3),
                batch_id: Uuid::from_u128(4),
                client_now: DateTime::from_timestamp_millis(2_000).unwrap(),
                platform: Platform::Windows,
                intervals: vec![focus],
            })
            .is_err()
        );
    }
}
