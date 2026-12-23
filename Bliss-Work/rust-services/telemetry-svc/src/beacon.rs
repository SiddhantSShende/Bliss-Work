//! Client beacon ingest: the Rust port of `services/telemetry-svc/app/routes/ingest.py` (the beacon
//! route) with `sessions.py`, `ingest.py`, `security_mirror.py` and the legacy-derived half of
//! `intervals.py`.
//!
//! `POST /telemetry/beacon` accepts one batch from a client instance and advances its session. Every
//! row is SELF-REPORTED: the JWT proves who is speaking, nothing proves what they say. So the body is
//! trusted for its shape only: org and user come from the verified token, the timestamp is clamped,
//! categories a client may claim are `navigation, engagement, app, site, security` (anything else becomes
//! `navigation`), the file `file.*` actions are DERIVED server-side and a client naming one is dropped, and
//! every field length is bounded. Time credited to the session is decided by the server (see
//! `sessions.rs`), and a retried batch (`clientEventId`) is not credited twice (`beacon_batches`).
//!
//! What may be stored is decided by `tracking::classify` (audit MSA-08): with the org's tracking switch off, only
//! security/audit records are stored (the OS-capture actions `app.focus` / `os.idle` never). Dropped events are
//! silent (no error, not in `accepted`) and feed nothing downstream.
//!
//! In ONE tenant-scoped transaction: claim the batch, open/touch the session, insert the events and
//! their security mirrors, restate the beacon as legacy-derived intervals (skipped when the org has
//! interval tracking off, so switching it off really does stop it), close the session if `ended`, commit.
//! AFTER the commit every file act is also reported to auth-svc's audit log; a failure there fails the
//! beacon (503) so the client resends and the report is retried (auth-svc writes one row per eventId).
//!
//! Order of checks (FastAPI): malformed JSON (422) -> authentication (401) -> body validation (422).
//!
//! The slowapi `120/minute` budget is enforced after validation (`ratelimit.rs`; bucket compatibility with slowapi is
//! owner decision D-06). Approximations of the pydantic error text for JSON syntax errors and of
//! `datetime.fromisoformat` (see `activity.rs`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, State};
use axum::http::Request;
use bliss_auth::authenticate::Principal;
use bliss_db::{Db, OrgId, Tenant};
use bliss_error::{ApiError, FieldError, Loc};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::activity::{
    ActivityRow, clamp_occurred_at, insert_events, is_security_mirror_action,
    parse_client_timestamp, security_mirror_of,
};
use crate::api::{ApiState, TelemetryCryptor, WriteLimits, authenticate, parse_claim};
use crate::audit::{file_audit_event, forward_file_events};
use crate::intervals::INTERVAL_NAMESPACE;
use crate::sessions::{Beat, close, open_or_touch_detail};
use crate::settings::{AuditError, client_ip, header, read_json};
use crate::tracking::{Disposition, classify, load_state};
use crate::validate::{
    Errors, bool_field, custom_error, index_loc, int_field, loc_of, object_at, required_string,
    string_field, value_error,
};

const MAX_BODY_BYTES: usize = 1 << 20;
/// Categories a CLIENT may claim: `server` is reserved for Kafka-derived rows and `auth` for auth-svc's.
pub const CLIENT_CATEGORIES: [&str; 5] = ["navigation", "engagement", "app", "site", "security"];

const DETAIL_MAX_KEYS: usize = 16;
const DETAIL_MAX_KEY_CHARS: usize = 64;
const DETAIL_MAX_VALUE_CHARS: usize = 1024;
const DETAIL_MAX_EVENT_BYTES: usize = 4096;
const DETAIL_MAX_BATCH_BYTES: usize = 32 * 1024;
const MAX_DURATION_MS: i64 = 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct BeaconEvent {
    pub action: String,
    pub category: String,
    pub occurred_at: Option<String>,
    pub surface: Option<String>,
    pub target_kind: Option<String>,
    pub target_id: Option<String>,
    pub duration_ms: Option<i64>,
    pub detail: Option<BTreeMap<String, String>>,
    pub client_event_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Beacon {
    pub session_id: Option<Uuid>,
    pub source: String,
    pub active_ms: i64,
    pub idle_ms: i64,
    pub ended: bool,
    pub events: Vec<BeaconEvent>,
    pub client_event_id: Option<String>,
    pub device_id: Option<Uuid>,
}

#[derive(Debug, Clone, Default)]
pub struct RequestFacts {
    pub user_agent: Option<String>,
    pub ip: Option<String>,
    pub request_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct BeaconAck {
    pub session_id: Uuid,
    pub accepted: usize,
}

pub async fn beacon_route(
    State(state): State<ApiState>,
    request: Request<Body>,
) -> Result<Json<Value>, ApiError> {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, MAX_BODY_BYTES)
        .await
        .map_err(|_| ApiError::new(413, "request entity too large"))?;
    let raw = read_json(&bytes)?;
    let principal = authenticate(&state, &parts.headers, "POST").await?;
    let beacon = validate_beacon(&raw)?;
    // slowapi `120/minute` (decorator: after authentication and validation, before the handler body).
    state
        .enforce_route_limit(
            "POST",
            "/telemetry/beacon",
            &principal.user_id,
            crate::ratelimit::BEACON_PER_MINUTE,
        )
        .await?;
    let cryptor = state.cryptor.as_ref().ok_or_else(|| {
        tracing::error!("beacon refused: no cryptor installed");
        ApiError::internal()
    })?;
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip().to_string());
    let facts = RequestFacts {
        user_agent: header(&parts.headers, "user-agent"),
        ip: client_ip(&parts.headers, peer.as_deref()),
        request_id: header(&parts.headers, "x-request-id"),
    };
    let ack = process_beacon(
        &state.db,
        cryptor,
        &state.limits,
        &state.task_client,
        &state.auth_internal_base,
        &state.auth_internal_token,
        &principal,
        beacon,
        &facts,
        Utc::now(),
    )
    .await?;
    Ok(Json(
        json!({"sessionId": ack.session_id.to_string(), "accepted": ack.accepted}),
    ))
}

// ---------------------------------------------------------------------------------------------
// The workflow
// ---------------------------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub async fn process_beacon(
    db: &Db,
    cryptor: &TelemetryCryptor,
    limits: &WriteLimits,
    client: &reqwest::Client,
    auth_base: &str,
    auth_token: &str,
    principal: &Principal,
    beacon: Beacon,
    facts: &RequestFacts,
    now: DateTime<Utc>,
) -> Result<BeaconAck, ApiError> {
    let org = parse_claim(&principal.org_id)?;
    let user = parse_claim(&principal.user_id)?;
    let db_error = |context: &'static str, error: &dyn std::fmt::Display| {
        tracing::error!(context, error = %error, "telemetry beacon database operation failed");
        ApiError::internal()
    };
    let mut tx = db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(|error| db_error("begin beacon", &error))?;

    // Claim this batch's active/idle delta before accruing it: a retry of the exact same batch (same
    // clientEventId) must not add the same time twice. No clientEventId (an older client) means no claim.
    let (mut active_ms, mut idle_ms) = (beacon.active_ms, beacon.idle_ms);
    if let Some(batch_id) = &beacon.client_event_id {
        let claimed = sqlx::query(
            "INSERT INTO beacon_batches (org_id, user_id, client_event_id) \
             VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(org)
        .bind(user)
        .bind(batch_id)
        .execute(tx.conn())
        .await
        .map_err(|error| db_error("claim beacon batch", &error))?;
        if claimed.rows_affected() == 0 {
            tracing::info!(client_event_id = %batch_id, "beacon_batch_duplicate_skipped");
            (active_ms, idle_ms) = (0, 0);
        }
    }

    let touched = open_or_touch_detail(
        &mut tx,
        cryptor,
        limits,
        &Beat {
            session_id: beacon.session_id,
            org_id: org,
            user_id: user,
            source: &beacon.source,
            at: now,
            active_ms,
            idle_ms,
            user_agent: facts.user_agent.as_deref(),
            ip: facts.ip.as_deref(),
            device_id: beacon.device_id,
        },
    )
    .await?;
    let session_id = touched.session_id;

    // The file security actions are derived below, never accepted: a client naming one is dropped.
    let offered: Vec<&BeaconEvent> = beacon
        .events
        .iter()
        .filter(|event| !is_security_mirror_action(&event.action))
        .collect();
    if offered.len() != beacon.events.len() {
        tracing::info!(
            dropped = beacon.events.len() - offered.len(),
            "beacon_reserved_action_dropped"
        );
    }
    let candidates: Vec<ActivityRow> = offered
        .iter()
        .map(|event| ActivityRow {
            org_id: org,
            user_id: user,
            session_id: Some(session_id),
            occurred_at: clamp_occurred_at(
                parse_timestamp(event.occurred_at.as_deref()),
                now,
                false,
                limits,
            ),
            source: beacon.source.clone(),
            category: if CLIENT_CATEGORIES.contains(&event.category.as_str()) {
                event.category.clone()
            } else {
                "navigation".to_owned()
            },
            action: event.action.clone(),
            surface: event.surface.clone(),
            target_kind: event.target_kind.clone(),
            target_id: event.target_id.clone(),
            duration_ms: event.duration_ms,
            detail: event.detail.clone().unwrap_or_default(),
            client_event_id: event.client_event_id.clone(),
        })
        .collect();
    // What may be STORED is decided here, before anything is written, from the org's tracking switch, read now
    // (a switch-off applies to the next request). See `tracking::classify` for the rule. A dropped event is dropped silently: no error, not counted in `accepted`, and (because
    // every later step starts from `rows`) never an interval, a rollup input or a session. Only counts are
    // logged, never what the events said.
    let tracking = load_state(&mut tx, org).await;
    let mut rows: Vec<ActivityRow> = Vec::with_capacity(candidates.len());
    // File open/download sources kept ONLY as their derived security row (org tracking off).
    let mut audit_only: Vec<ActivityRow> = Vec::new();
    let mut dropped = 0usize;
    for row in candidates {
        match classify(&row.action, &row.category, tracking) {
            Disposition::Store => rows.push(row),
            Disposition::MirrorOnly => audit_only.push(row),
            Disposition::Drop => dropped += 1,
        }
    }
    if dropped > 0 || !audit_only.is_empty() {
        tracing::info!(
            dropped,
            audit_only = audit_only.len(),
            org_enabled = tracking.org_enabled,
            "beacon_tracking_events_filtered"
        );
    }
    // One security row per file open/download, written in the SAME call so the pair lands (or is
    // skipped as a retry) together.
    let mirrors: Vec<ActivityRow> = rows
        .iter()
        .chain(audit_only.iter())
        .filter_map(security_mirror_of)
        .collect();
    let mut all = rows.clone();
    all.extend(mirrors.iter().cloned());
    let inserted = insert_events(&mut tx, cryptor, limits, &all).await?;
    // `accepted` counts what the client OFFERED that landed; derived rows are ours.
    let landed_offered: Vec<_> = inserted
        .iter()
        .filter(|row| row.index < rows.len())
        .collect();
    let accepted = landed_offered.len();

    // The same beacon, restated as intervals so it can be reconciled with the cursor engine's. Built
    // from what the server CREDITED, never from what the client claimed, and only from events that
    // actually landed (a retried batch derives nothing twice).
    if tracking.org_enabled {
        let batch_key = beacon
            .client_event_id
            .clone()
            .unwrap_or_else(|| format!("{session_id}@{}", now.timestamp_millis()));
        let mut derived = legacy_from_counters(
            touched.prev_seen,
            now,
            touched.credited_active_ms,
            touched.credited_idle_ms,
            &batch_key,
        );
        for landed in &landed_offered {
            let row = &rows[landed.index];
            if let Some(item) = legacy_from_event(
                row.client_event_id.as_deref(),
                &landed.id.to_string(),
                &row.action,
                row.target_kind.as_deref(),
                row.occurred_at.with_timezone(&Utc),
                row.duration_ms,
            ) {
                derived.push(item);
            }
        }
        write_derived(
            &mut tx,
            principal,
            org,
            user,
            beacon.device_id,
            session_id,
            &derived,
        )
        .await?;
    }

    if beacon.ended {
        // The client said goodbye (pagehide / sign-out): close precisely rather than leave it for the
        // sweeper three minutes later.
        close(&mut tx, session_id, org, user, "disconnect", now).await?;
    }
    tx.commit()
        .await
        .map_err(|error| db_error("commit beacon", &error))?;

    // Every file act is ALSO reported to auth-svc's audit log, after the commit so a failed audit call
    // cannot roll back the activity rows, and a failure fails the beacon so the client resends.
    let inserted_ids: HashMap<usize, Uuid> =
        inserted.iter().map(|row| (row.index, row.id)).collect();
    let audit_events: Vec<Value> = mirrors
        .iter()
        .enumerate()
        .filter_map(|(position, mirror)| {
            let event_id = mirror.client_event_id.clone().or_else(|| {
                inserted_ids
                    .get(&(rows.len() + position))
                    .map(Uuid::to_string)
            })?;
            Some(file_audit_event(
                mirror,
                &event_id,
                principal.session_id.as_deref(),
                facts.ip.as_deref(),
                facts.user_agent.as_deref(),
                facts.request_id.as_deref(),
            ))
        })
        .collect();
    match forward_file_events(
        client,
        auth_base,
        auth_token,
        &principal.org_id,
        &audit_events,
    )
    .await
    {
        Ok(()) => {}
        Err(AuditError::Unavailable | AuditError::Refused) => {
            return Err(ApiError::new(503, "audit record unavailable, retry"));
        }
        Err(AuditError::Unhandled) => return Err(ApiError::internal()),
    }
    Ok(BeaconAck {
        session_id,
        accepted,
    })
}

fn parse_timestamp(value: Option<&str>) -> Option<DateTime<chrono::FixedOffset>> {
    let text = value.filter(|text| !text.is_empty())?;
    let parsed = parse_client_timestamp(text);
    if parsed.is_none() {
        tracing::info!(value = %text.chars().take(40).collect::<String>(), "beacon_bad_timestamp");
    }
    parsed
}

// ---------------------------------------------------------------------------------------------
// Legacy-derived intervals
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    /// `legacy_os` or `legacy_renderer`.
    pub source: &'static str,
    /// `ACTIVE` or `IDLE`.
    pub state: &'static str,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub confidence: i32,
    /// Stable per source observation: the idempotency seed.
    pub key: String,
}

/// The legacy renderer's credited counters, laid out as intervals. The counters say HOW MUCH of the
/// elapsed time was active and idle, not WHEN, so the active time is placed first and the idle time
/// after it: a reconstruction, which is why these carry low confidence (30) and only fill instants the
/// cursor engine did not observe. Totals are the server-credited ones.
pub fn legacy_from_counters(
    prev_seen: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    active_ms: i64,
    idle_ms: i64,
    key: &str,
) -> Vec<Derived> {
    let span = active_ms + idle_ms;
    if span <= 0 {
        return Vec::new();
    }
    let begin = prev_seen.unwrap_or_else(|| now - Duration::milliseconds(span));
    let mut out = Vec::new();
    let mut cursor = begin;
    if active_ms > 0 {
        let next = cursor + Duration::milliseconds(active_ms);
        out.push(Derived {
            source: "legacy_renderer",
            state: "ACTIVE",
            start: cursor,
            end: next,
            confidence: 30,
            key: format!("{key}:a"),
        });
        cursor = next;
    }
    if idle_ms > 0 {
        let next = cursor + Duration::milliseconds(idle_ms);
        out.push(Derived {
            source: "legacy_renderer",
            state: "IDLE",
            start: cursor,
            end: next,
            confidence: 30,
            key: format!("{key}:i"),
        });
    }
    out
}

/// A desktop OS-tracker span (`app.focus` / `os.idle`) as an interval: real, OS-derived, but blind to
/// which window is used for what, so it ranks above the renderer's counters and below the cursor engine.
pub fn legacy_from_event(
    client_event_id: Option<&str>,
    row_id: &str,
    action: &str,
    target_kind: Option<&str>,
    occurred_at: DateTime<Utc>,
    duration_ms: Option<i64>,
) -> Option<Derived> {
    let duration = duration_ms.filter(|duration| *duration > 0)?;
    let (state, confidence) = match (action, target_kind) {
        ("app.focus", Some("app")) => ("ACTIVE", 60),
        ("os.idle", _) => ("IDLE", 70),
        _ => return None,
    };
    Some(Derived {
        source: "legacy_os",
        state,
        start: occurred_at,
        end: occurred_at + Duration::milliseconds(duration.min(MAX_DURATION_MS)),
        confidence,
        key: client_event_id.unwrap_or(row_id).to_owned(),
    })
}

/// Deterministic id: the same observation always maps to the same row, and two tenants can never
/// collide on a client-chosen key. Same namespace and text as the cursor-engine intervals.
pub fn legacy_interval_uuid(
    org_id: &str,
    user_id: &str,
    device_id: Option<Uuid>,
    source: &str,
    key: &str,
) -> Uuid {
    let device = device_id.map_or_else(|| "-".to_owned(), |id| id.to_string());
    Uuid::new_v5(
        &INTERVAL_NAMESPACE,
        format!("{org_id}:{user_id}:{device}:{source}:{key}").as_bytes(),
    )
}

/// Store the legacy-derived intervals (the caller gates on the org's tracking switch). Returns how many
/// actually landed; a repeat is a no-op (`ON CONFLICT (id) DO NOTHING`).
pub async fn write_derived(
    tx: &mut bliss_db::Tx,
    principal: &Principal,
    org: Uuid,
    user: Uuid,
    device_id: Option<Uuid>,
    session_id: Uuid,
    derived: &[Derived],
) -> Result<usize, ApiError> {
    let mut written = 0;
    for item in derived {
        if item.end <= item.start {
            continue;
        }
        let id = legacy_interval_uuid(
            &principal.org_id,
            &principal.user_id,
            device_id,
            item.source,
            &item.key,
        );
        let evidence: Vec<String> = if item.source == "legacy_os" {
            vec!["os_idle".to_owned()]
        } else {
            Vec::new()
        };
        let landed = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO activity_intervals ( \
                 id, org_id, user_id, device_id, session_id, source, state, started_at, ended_at, \
                 confidence, evidence, reason, task_id, platform, clock_offset_ms) \
             VALUES ($1, $2, $3, CAST($4 AS uuid), CAST($5 AS uuid), $6, $7, \
                     CAST($8 AS timestamptz), CAST($9 AS timestamptz), $10, CAST($11 AS text[]), \
                     NULL, NULL, NULL, 0) \
             ON CONFLICT (id) DO NOTHING \
             RETURNING id",
        )
        .bind(id)
        .bind(org)
        .bind(user)
        .bind(device_id)
        .bind(session_id)
        .bind(item.source)
        .bind(item.state)
        .bind(
            item.start
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        )
        .bind(
            item.end
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        )
        .bind(item.confidence)
        .bind(&evidence)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "write legacy-derived intervals failed");
            ApiError::internal()
        })?;
        if landed.is_some() {
            written += 1;
        }
    }
    Ok(written)
}

// ---------------------------------------------------------------------------------------------
// Request validation (`Beacon` / `BeaconEvent`)
// ---------------------------------------------------------------------------------------------

fn detail_bytes(detail: Option<&BTreeMap<String, String>>) -> usize {
    detail.map_or(0, |detail| {
        detail
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum()
    })
}

fn too_large(loc: Vec<Loc>, what: &str, limit: usize, input: &Value) -> FieldError {
    custom_error(
        "detail_too_large",
        loc,
        format!("detail {what} exceeds {limit}"),
        input,
        &[("what", json!(what)), ("limit", json!(limit))],
    )
}

fn parse_detail(
    map: &serde_json::Map<String, Value>,
    base: &[Loc],
    errors: &mut Errors,
) -> Option<BTreeMap<String, String>> {
    let value = map.get("detail")?;
    if value.is_null() {
        return None;
    }
    let loc = loc_of(base, "detail");
    let Value::Object(object) = value else {
        errors.push(FieldError::new(
            "dict_type",
            loc,
            "Input should be a valid dictionary",
            value.clone(),
        ));
        return None;
    };
    let mut parsed = BTreeMap::new();
    let mut clean = true;
    for (key, item) in object {
        match item {
            Value::String(text) => {
                parsed.insert(key.clone(), text.clone());
            }
            other => {
                clean = false;
                errors.push(FieldError::new(
                    "string_type",
                    loc_of(&loc, key),
                    "Input should be a valid string",
                    other.clone(),
                ));
            }
        }
    }
    if !clean {
        return None;
    }
    // The after-validator raises on the first rule that fails.
    let violation = if parsed.len() > DETAIL_MAX_KEYS {
        Some(("key count", DETAIL_MAX_KEYS))
    } else if parsed
        .keys()
        .any(|key| key.chars().count() > DETAIL_MAX_KEY_CHARS)
    {
        Some(("key length (characters)", DETAIL_MAX_KEY_CHARS))
    } else if parsed
        .values()
        .any(|text| text.chars().count() > DETAIL_MAX_VALUE_CHARS)
    {
        Some(("value length (characters)", DETAIL_MAX_VALUE_CHARS))
    } else if detail_bytes(Some(&parsed)) > DETAIL_MAX_EVENT_BYTES {
        Some(("size per event (bytes)", DETAIL_MAX_EVENT_BYTES))
    } else {
        None
    };
    if let Some((what, limit)) = violation {
        errors.push(too_large(loc, what, limit, value));
        return None;
    }
    Some(parsed)
}

fn parse_event(value: &Value, base: Vec<Loc>, errors: &mut Errors) -> Option<BeaconEvent> {
    let map = object_at(value, base.clone(), errors)?;
    let before = errors.len();
    let action = required_string(map, &base, "action", 1, 64, errors);
    let category = if map.contains_key("category") {
        string_field(map, &base, "category", 0, 32, false, errors)
    } else {
        Some("navigation".to_owned())
    };
    let occurred_at = string_field(map, &base, "occurredAt", 0, 40, true, errors);
    let surface = string_field(map, &base, "surface", 0, 32, true, errors);
    let target_kind = string_field(map, &base, "targetKind", 0, 32, true, errors);
    let target_id = string_field(map, &base, "targetId", 0, 128, true, errors);
    let duration_ms = int_field(map, &base, "durationMs", 0, 86_400_000, true, errors);
    let detail = parse_detail(map, &base, errors);
    let client_event_id = string_field(map, &base, "clientEventId", 1, 64, true, errors);
    if errors.len() > before {
        return None;
    }
    Some(BeaconEvent {
        action: action?,
        category: category?,
        occurred_at,
        surface,
        target_kind,
        target_id,
        duration_ms,
        detail,
        client_event_id,
    })
}

/// `Beacon`: field bounds, a `Literal["web", "desktop"]` source, canonical UUIDs for `sessionId` and
/// `deviceId`, up to 100 events, and a 32 KiB cap on the summed `detail` bytes of the batch.
pub fn validate_beacon(raw: &Option<Value>) -> Result<Beacon, ApiError> {
    let mut errors: Errors = Vec::new();
    let body_loc = vec![Loc::from("body")];
    let Some(root) = raw else {
        return Err(ApiError::validation(&[FieldError::new(
            "missing",
            body_loc,
            "Field required",
            Value::Null,
        )]));
    };
    let Some(map) = object_at(root, body_loc.clone(), &mut errors) else {
        return Err(ApiError::validation(&errors));
    };

    let session_id =
        string_field(map, &body_loc, "sessionId", 0, 36, true, &mut errors).and_then(|text| {
            Uuid::parse_str(&text).ok().or_else(|| {
                errors.push(value_error(
                    loc_of(&body_loc, "sessionId"),
                    "sessionId must be a UUID",
                    &map["sessionId"],
                ));
                None
            })
        });
    let source = match map.get("source") {
        None => "web".to_owned(),
        Some(Value::String(text)) if text == "web" || text == "desktop" => text.clone(),
        Some(other) => {
            errors.push(custom_error(
                "literal_error",
                loc_of(&body_loc, "source"),
                "Input should be 'web' or 'desktop'".to_owned(),
                other,
                &[("expected", json!("'web' or 'desktop'"))],
            ));
            "web".to_owned()
        }
    };
    let active_ms = int_field(
        map,
        &body_loc,
        "activeMs",
        0,
        86_400_000,
        false,
        &mut errors,
    )
    .unwrap_or(0);
    let idle_ms =
        int_field(map, &body_loc, "idleMs", 0, 86_400_000, false, &mut errors).unwrap_or(0);
    let ended = bool_field(map, &body_loc, "ended", &mut errors).unwrap_or(false);

    let mut events = Vec::new();
    match map.get("events") {
        None => {}
        Some(Value::Array(items)) => {
            let events_loc = loc_of(&body_loc, "events");
            let before = errors.len();
            for (index, item) in items.iter().enumerate() {
                if let Some(event) = parse_event(item, index_loc(&events_loc, index), &mut errors) {
                    events.push(event);
                }
            }
            if errors.len() == before && items.len() > 100 {
                let mut details = serde_json::Map::new();
                details.insert("field_type".to_owned(), json!("List"));
                details.insert("max_length".to_owned(), json!(100));
                details.insert("actual_length".to_owned(), json!(items.len()));
                errors.push(
                    FieldError::new(
                        "too_long",
                        events_loc,
                        format!(
                            "List should have at most 100 items after validation, not {}",
                            items.len()
                        ),
                        map["events"].clone(),
                    )
                    .with_ctx(details),
                );
            }
        }
        Some(other) => errors.push(FieldError::new(
            "list_type",
            loc_of(&body_loc, "events"),
            "Input should be a valid list",
            other.clone(),
        )),
    }
    let client_event_id = string_field(map, &body_loc, "clientEventId", 1, 64, true, &mut errors);
    let device_id =
        string_field(map, &body_loc, "deviceId", 0, 36, true, &mut errors).and_then(|text| {
            Uuid::parse_str(&text).ok().or_else(|| {
                errors.push(custom_error(
                    "device_id",
                    loc_of(&body_loc, "deviceId"),
                    "deviceId must be a UUID".to_owned(),
                    &map["deviceId"],
                    &[],
                ));
                None
            })
        });

    // The model-level (after) validator runs only when every field validated.
    if errors.is_empty() {
        let total: usize = events
            .iter()
            .map(|event| detail_bytes(event.detail.as_ref()))
            .sum();
        if total > DETAIL_MAX_BATCH_BYTES {
            errors.push(too_large(
                body_loc,
                "size per beacon (bytes)",
                DETAIL_MAX_BATCH_BYTES,
                root,
            ));
        }
    }
    if !errors.is_empty() {
        return Err(ApiError::validation(&errors));
    }
    Ok(Beacon {
        session_id,
        source,
        active_ms,
        idle_ms,
        ended,
        events,
        client_event_id,
        device_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(error: &ApiError) -> Vec<String> {
        error.body("")["error"]["details"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["type"].as_str().unwrap().to_owned())
            .collect()
    }

    fn locs(error: &ApiError) -> Vec<Value> {
        error.body("")["error"]["details"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["loc"].clone())
            .collect()
    }

    #[test]
    fn a_minimal_and_a_full_beacon_validate_with_defaults() {
        let minimal = validate_beacon(&Some(json!({}))).unwrap();
        assert_eq!(
            (
                minimal.source.as_str(),
                minimal.active_ms,
                minimal.idle_ms,
                minimal.ended
            ),
            ("web", 0, 0, false)
        );
        assert!(minimal.events.is_empty());
        let id = Uuid::from_u128(7);
        let full = validate_beacon(&Some(json!({
            "sessionId": id.to_string().to_uppercase(), "source": "desktop", "activeMs": 1500, "idleMs": "20",
            "ended": true, "clientEventId": "batch-1", "deviceId": Uuid::from_u128(8).to_string(),
            "events": [{"action": "page.view", "detail": {"route": "/x"}, "durationMs": 10}]
        })))
        .unwrap();
        assert_eq!(full.session_id, Some(id), "sessionId becomes canonical");
        assert_eq!(
            (
                full.source.as_str(),
                full.active_ms,
                full.idle_ms,
                full.ended
            ),
            ("desktop", 1500, 20, true)
        );
        assert_eq!(full.events[0].category, "navigation", "category defaults");
        assert_eq!(full.events[0].detail.as_ref().unwrap()["route"], "/x");
    }

    #[test]
    fn refusals_are_reported_per_field_with_nested_locations() {
        let error = validate_beacon(&Some(json!({
            "sessionId": "nope", "source": "mobile", "activeMs": 86_400_001, "deviceId": "x",
            "clientEventId": "", "events": [{"action": ""}, {"category": 5, "action": "a"}]
        })))
        .unwrap_err();
        assert_eq!(error.status(), 422);
        assert_eq!(
            kinds(&error),
            [
                "value_error",
                "literal_error",
                "less_than_equal",
                "string_too_short",
                "string_type",
                "string_too_short",
                "device_id"
            ],
            "errors follow the model's field order, events in index order"
        );
        let locations = locs(&error);
        assert!(locations.contains(&json!(["body", "events", 0, "action"])));
        assert!(locations.contains(&json!(["body", "events", 1, "category"])));
        assert!(locations.contains(&json!(["body", "sessionId"])));
    }

    #[test]
    fn detail_bounds_and_batch_cap_use_the_custom_error_type() {
        let too_many: serde_json::Map<String, Value> =
            (0..17).map(|n| (format!("k{n}"), json!("v"))).collect();
        let error = validate_beacon(&Some(
            json!({"events": [{"action": "a", "detail": too_many}]}),
        ))
        .unwrap_err();
        assert_eq!(kinds(&error), ["detail_too_large"]);
        assert_eq!(
            error.body("")["error"]["details"]["fields"][0]["msg"],
            "detail key count exceeds 16"
        );

        // Each event is under its own 4 KiB cap, but together they exceed the batch's 32 KiB.
        let big = "x".repeat(1000);
        let events: Vec<Value> = (0..9)
            .map(|n| json!({"action": format!("a{n}"), "detail": {"a": big, "b": big, "c": big, "d": big}}))
            .collect();
        let error = validate_beacon(&Some(json!({"events": events}))).unwrap_err();
        assert_eq!(kinds(&error), ["detail_too_large"]);
        assert_eq!(locs(&error), [json!(["body"])]);
        assert_eq!(
            error.body("")["error"]["details"]["fields"][0]["msg"],
            "detail size per beacon (bytes) exceeds 32768"
        );
    }

    #[test]
    fn counters_are_laid_out_active_first_with_low_confidence() {
        let now = DateTime::parse_from_rfc3339("2026-11-20T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let prev = now - Duration::seconds(60);
        let derived = legacy_from_counters(Some(prev), now, 40_000, 20_000, "batch");
        assert_eq!(derived.len(), 2);
        assert_eq!(
            (
                derived[0].state,
                derived[0].key.as_str(),
                derived[0].confidence
            ),
            ("ACTIVE", "batch:a", 30)
        );
        assert_eq!(
            (derived[0].start, derived[0].end),
            (prev, prev + Duration::seconds(40))
        );
        assert_eq!(
            (derived[1].state, derived[1].start, derived[1].end),
            ("IDLE", prev + Duration::seconds(40), now)
        );
        assert!(legacy_from_counters(Some(prev), now, 0, 0, "x").is_empty());
        // A session opened by this beat has no earlier beat: the span ends now.
        let fresh = legacy_from_counters(None, now, 30_000, 0, "x");
        assert_eq!(
            (fresh[0].start, fresh[0].end),
            (now - Duration::seconds(30), now)
        );
    }

    #[test]
    fn os_tracker_events_rank_between_the_renderer_and_the_cursor_engine() {
        let at = DateTime::parse_from_rfc3339("2026-11-20T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let focus = legacy_from_event(Some("c1"), "row", "app.focus", Some("app"), at, Some(5_000))
            .unwrap();
        assert_eq!(
            (focus.state, focus.confidence, focus.key.as_str()),
            ("ACTIVE", 60, "c1")
        );
        let idle =
            legacy_from_event(None, "row", "os.idle", None, at, Some(9_999_999_999)).unwrap();
        assert_eq!(
            (idle.state, idle.confidence, idle.key.as_str()),
            ("IDLE", 70, "row")
        );
        assert_eq!(
            idle.end - idle.start,
            Duration::hours(1),
            "capped at an hour"
        );
        assert!(legacy_from_event(None, "r", "app.focus", Some("site"), at, Some(5)).is_none());
        assert!(legacy_from_event(None, "r", "page.view", None, at, Some(5)).is_none());
        assert!(legacy_from_event(None, "r", "os.idle", None, at, Some(0)).is_none());
        assert!(legacy_from_event(None, "r", "os.idle", None, at, None).is_none());
    }

    #[test]
    fn derived_ids_are_deterministic_and_tenant_scoped() {
        let device = Some(Uuid::from_u128(5));
        let a = legacy_interval_uuid("org1", "user1", device, "legacy_os", "k");
        assert_eq!(
            a,
            legacy_interval_uuid("org1", "user1", device, "legacy_os", "k")
        );
        assert_ne!(
            a,
            legacy_interval_uuid("org2", "user1", device, "legacy_os", "k")
        );
        assert_ne!(
            a,
            legacy_interval_uuid("org1", "user1", None, "legacy_os", "k")
        );
    }
}
