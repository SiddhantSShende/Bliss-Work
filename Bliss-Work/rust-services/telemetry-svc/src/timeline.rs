//! Per-member timeline, sessions and the live roster. Port of
//! `services/telemetry-svc/app/routes/timeline.py`, `timeline_helpers.py` and `cursor.py`.
//!
//! * `GET /telemetry/members`                        org_admin: who is here now and how much they worked today
//! * `GET /telemetry/members/{user_id}/timeline`     one member's events, newest first, keyset-paginated
//! * `GET /telemetry/members/{user_id}/sessions`     one member's sessions, newest first, keyset-paginated
//!
//! Keyset, not OFFSET: activity arrives continuously at the head of the timeline, so with OFFSET every new
//! arrival shifts the page boundary and a reader sees a row twice or misses one. Pages are ordered by
//! `(occurred_at DESC, id DESC)` (`(started_at DESC, id DESC)` for sessions) and the cursor is the opaque
//! `base64url("<isoformat>|<uuid>")` of the last row, NOT a security boundary: every query re-filters by org
//! and user, so a forged cursor can only move someone around inside results they could already see.
//!
//! The per-event detail views are the intrusive surfaces (a minute-by-minute record of one named person),
//! so they are clamped SERVER-side to `VISIBLE_WINDOW_DAYS` (default 7): once the query is floored the
//! keyset walk simply runs out of rows and `nextCursor` goes null at the boundary. Aggregates are not bounded
//! by it. Reading ANOTHER member's record is org_admin only (`analytics::resolve_subject`).
//!
//! Filters: a stored `category`, or the `outside` view (what the desktop saw OUTSIDE BlissWork: the `app`
//! category plus the focus/idle action verbs, minus BlissWork's own window). Liveness beats and the derived
//! file `security` mirror rows are hidden except under `category=security` (otherwise every file open would
//! read twice). A row whose detail cannot be decrypted (after a crypto-shred) renders without it.
//!
//! Order of checks (FastAPI): authentication (401) -> query validation (422) -> subject (403) -> cursor
//! (400) -> query. Approximation: `CryptoError` covers store failures too, so a database error while
//! decrypting also drops that row's detail instead of failing the page.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bliss_db::{Db, OrgId, Tenant, Tx};
use bliss_error::ApiError;
use chrono::{DateTime, Duration, FixedOffset, TimeZone, Utc};
use serde::Serialize;
use serde_json::{Map, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::activity::{FILE_SECURITY_ACTIONS, NON_EVENT_ACTIONS};
use crate::analytics::{resolve_subject, today};
use crate::api::{ApiState, TelemetryCryptor, authenticate, parse_claim};
use crate::settings::require_admin;
use crate::validate::{Errors, int_field, string_field};

/// The timeline's "Outside Activity" filter value and the stable action verbs it adds to the `app` category.
pub const OUTSIDE_FILTER: &str = "outside";
pub const OUTSIDE_ACTIONS: [&str; 6] = [
    "app.focus",
    "blur",
    "focus",
    "idle.end",
    "idle.start",
    "os.idle",
];

// ---------------------------------------------------------------------------------------------
// Cursor
// ---------------------------------------------------------------------------------------------

/// `base64url("<isoformat>|<id>")`, unpadded. `iso` is Python's `datetime.isoformat()` of the row's time.
pub fn encode_cursor(iso: &str, row_id: &str) -> String {
    URL_SAFE_NO_PAD.encode(format!("{iso}|{row_id}"))
}

/// Inverse of [`encode_cursor`]. Anything malformed is `None` (the route answers 400, never 500): bad
/// length or alphabet, non-canonical base64, no separator, a timestamp without an offset, a non-UUID id.
pub fn decode_cursor(raw: &str) -> Option<(DateTime<FixedOffset>, Uuid)> {
    if raw.is_empty()
        || raw.len() > 128
        || !raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    // The strict engine also rejects non-canonical trailing bits, which is the legacy re-encode check.
    let bytes = URL_SAFE_NO_PAD.decode(raw).ok()?;
    let decoded = String::from_utf8(bytes).ok()?;
    let (stamp, row_id) = decoded.split_once('|')?;
    if row_id.is_empty() || row_id.contains('|') {
        return None;
    }
    let at = DateTime::parse_from_rfc3339(&stamp.replace(' ', "T")).ok()?; // an offset is REQUIRED
    Some((at, Uuid::parse_str(row_id).ok()?))
}

// ---------------------------------------------------------------------------------------------
// Models
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MemberActivity {
    pub user_id: String,
    pub state: String,
    pub last_seen_at: Option<String>,
    pub last_login_at: Option<String>,
    pub last_logout_at: Option<String>,
    pub today_active_ms: i64,
    pub last7d_active_ms: i64,
    pub sessions_today: i64,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEntry {
    pub id: String,
    pub occurred_at: String,
    pub source: String,
    pub category: String,
    pub action: String,
    pub surface: Option<String>,
    pub target_kind: Option<String>,
    pub target_id: Option<String>,
    pub duration_ms: Option<i64>,
    pub detail: Option<Map<String, Value>>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TimelinePage {
    pub entries: Vec<TimelineEntry>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionDto {
    pub id: String,
    pub source: String,
    pub device_label: String,
    pub started_at: String,
    pub last_seen_at: String,
    pub ended_at: Option<String>,
    pub end_reason: Option<String>,
    pub active_ms: i64,
    pub idle_ms: i64,
    pub ip_prefix: Option<String>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionPage {
    pub sessions: Vec<SessionDto>,
    pub next_cursor: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

fn db_error(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(context, error = %error, "telemetry timeline database operation failed");
    ApiError::internal()
}

fn ms_ts(param: &str) -> String {
    format!("to_timestamp(CAST({param} AS double precision) / 1000.0)")
}

/// SQL for `_iso`/`iso_z`: millisecond precision with a trailing `Z`.
fn iso_z_sql(column: &str) -> String {
    format!("to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')")
}

/// SQL for Python's `datetime.isoformat()` of a UTC-aware value, as a first step (see [`python_iso`]).
fn iso_us_sql(column: &str) -> String {
    format!("to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US')")
}

/// Python `isoformat()`: no fraction when it is zero, `+00:00` offset.
fn python_iso(micros_text: &str) -> String {
    let base = micros_text.strip_suffix(".000000").unwrap_or(micros_text);
    format!("{base}+00:00")
}

fn last_params(params: &[(String, String)]) -> Map<String, Value> {
    let mut map = Map::new();
    for (key, value) in params {
        map.insert(key.clone(), Value::String(value.clone()));
    }
    map
}

/// The roster's three-state presence. A session stays open while a tab is open but the person is away from
/// the keyboard; the sweeper eventually turns that into offline, and `idle` in between is the difference
/// between "their laptop is on" and "they are working".
pub fn presence_state(
    has_open: bool,
    age_seconds: Option<f64>,
    timeout_seconds: i64,
) -> &'static str {
    let Some(age) = age_seconds else {
        return "offline";
    };
    if !has_open || age > timeout_seconds as f64 {
        return "offline"; // the sweeper has not caught it yet, but it is gone
    }
    if age <= 120.0 { "online" } else { "idle" }
}

/// A row's detail, decrypted; `None` when absent, undecryptable (right-to-erasure deletes the org's DEK, so
/// historical blobs become unreadable BY DESIGN and the page still renders), blank, or not a JSON object.
async fn decrypt_detail(
    tx: &mut Tx,
    cryptor: &TelemetryCryptor,
    org_text: &str,
    blob: Option<&[u8]>,
) -> Option<Map<String, Value>> {
    let blob = blob?;
    let raw = match cryptor.decrypt(&mut *tx, org_text, Some(blob)).await {
        Ok(raw) => raw?,
        Err(_) => {
            tracing::info!(org_id = %org_text, "detail_undecryptable");
            return None;
        }
    };
    if raw.is_empty() {
        return None;
    }
    let Value::Object(parsed) = serde_json::from_str::<Value>(&raw).ok()? else {
        return None;
    };
    Some(
        parsed
            .into_iter()
            .map(|(key, value)| {
                let text = match value {
                    Value::String(text) => text,
                    other => other.to_string(),
                };
                (key, Value::String(text))
            })
            .collect(),
    )
}

fn page_params(
    params: &[(String, String)],
    default_limit: i64,
    max_limit: i64,
    with_category: bool,
) -> Result<(Option<String>, i64, Option<String>), ApiError> {
    let map = last_params(params);
    let base = vec![bliss_error::Loc::from("query")];
    let mut errors: Errors = Vec::new();
    let cursor = string_field(&map, &base, "cursor", 0, 128, false, &mut errors);
    let limit =
        int_field(&map, &base, "limit", 1, max_limit, false, &mut errors).unwrap_or(default_limit);
    let category = if with_category {
        string_field(&map, &base, "category", 0, 32, false, &mut errors)
    } else {
        None
    };
    if errors.is_empty() {
        Ok((cursor, limit, category))
    } else {
        Err(ApiError::validation(&errors))
    }
}

fn cursor_or_400(cursor: Option<&str>) -> Result<Option<(DateTime<FixedOffset>, Uuid)>, ApiError> {
    match cursor {
        None => Ok(None),
        Some(raw) => decode_cursor(raw)
            .map(Some)
            .ok_or_else(|| ApiError::new(400, "malformed cursor")),
    }
}

fn floor_ms(now: DateTime<Utc>, window_days: i64) -> i64 {
    (now - Duration::days(window_days)).timestamp_millis()
}

// ---------------------------------------------------------------------------------------------
// Roster
// ---------------------------------------------------------------------------------------------

pub async fn roster_route(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<Vec<MemberActivity>>, ApiError> {
    let principal = authenticate(&state, &headers, "GET").await?;
    require_admin(&principal)?;
    let org = parse_claim(&principal.org_id)?;
    roster(
        &state.db,
        org,
        Utc::now(),
        state.visible_window_days,
        state.session_timeout_seconds,
    )
    .await
    .map(Json)
}

/// Who is here right now and how much they have worked today. User ids only: this service holds no names
/// (the client joins against its cached directory, which also keeps a removed member out of the roster).
pub async fn roster(
    db: &Db,
    org: Uuid,
    now: DateTime<Utc>,
    window_days: i64,
    timeout_seconds: i64,
) -> Result<Vec<MemberActivity>, ApiError> {
    let mut tx = db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(|error| db_error("begin roster", error))?;
    let start_of_today = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map_or(now, |naive| Utc.from_utc_datetime(&naive))
        .timestamp_millis();
    let week = floor_ms(now, window_days);
    let sql = format!(
        "SELECT user_id, {seen} AS last_seen, FLOOR(EXTRACT(EPOCH FROM MAX(last_seen_at)) * 1000)::bigint AS seen_ms, \
                BOOL_OR(ended_at IS NULL) AS has_open, \
                COALESCE(SUM(active_ms) FILTER (WHERE started_at >= {today}), 0)::bigint AS today_active, \
                COALESCE(SUM(active_ms) FILTER (WHERE started_at >= {week}), 0)::bigint AS week_active, \
                COUNT(*) FILTER (WHERE started_at >= {today})::bigint AS sessions_today \
           FROM user_sessions WHERE org_id = $1 AND started_at >= {week} GROUP BY user_id",
        seen = iso_z_sql("MAX(last_seen_at)"),
        today = ms_ts("$2"),
        week = ms_ts("$3"),
    );
    let read = |error: sqlx::Error| db_error("read roster", error);
    let rows = sqlx::query(&sql)
        .bind(org)
        .bind(start_of_today)
        .bind(week)
        .fetch_all(tx.conn())
        .await
        .map_err(read)?;

    // Most recent login and logout per member from the server-observed rows, bounded to the VISIBLE window
    // (a roster showing an 89-day-old sign-in beside a list that stops at 7 days would be inconsistent).
    let logins = sqlx::query(&format!(
        "SELECT user_id, {login} AS last_login, {logout} AS last_logout FROM ( \
             SELECT user_id, MAX(occurred_at) FILTER (WHERE action = 'login') AS l_in, \
                    MAX(occurred_at) FILTER (WHERE action = 'logout') AS l_out \
               FROM activity_events \
              WHERE org_id = $1 AND category = 'auth' AND occurred_at >= {week} GROUP BY user_id) t",
        login = iso_z_sql("l_in"),
        logout = iso_z_sql("l_out"),
        week = ms_ts("$2"),
    ))
    .bind(org)
    .bind(week)
    .fetch_all(tx.conn())
    .await
    .map_err(read)?;
    let mut last_auth: std::collections::HashMap<Uuid, (Option<String>, Option<String>)> =
        Default::default();
    for row in &logins {
        last_auth.insert(
            row.try_get("user_id").map_err(read)?,
            (
                row.try_get("last_login").map_err(read)?,
                row.try_get("last_logout").map_err(read)?,
            ),
        );
    }

    // Reconciled figures replace the summed session counters, which count a second open device twice.
    let day = today();
    let week_day = day
        .checked_sub_days(chrono::Days::new(
            u64::try_from(window_days - 1).unwrap_or(0),
        ))
        .unwrap_or(day);
    let reconciled = sqlx::query(
        "SELECT user_id, \
                COALESCE(SUM(CASE WHEN reconciled_at IS NOT NULL THEN rec_active_ms ELSE active_ms END), 0)::bigint AS week_active, \
                (SUM(rec_active_ms) FILTER (WHERE day = CAST($2 AS date) AND reconciled_at IS NOT NULL))::bigint AS today_active \
           FROM activity_daily \
          WHERE org_id = $1 AND day BETWEEN CAST($3 AS date) AND CAST($2 AS date) \
          GROUP BY user_id HAVING BOOL_OR(reconciled_at IS NOT NULL)",
    )
    .bind(org)
    .bind(day.format("%Y-%m-%d").to_string())
    .bind(week_day.format("%Y-%m-%d").to_string())
    .fetch_all(tx.conn())
    .await
    .map_err(read)?;
    let mut rec: std::collections::HashMap<Uuid, (Option<i64>, i64)> = Default::default();
    for row in &reconciled {
        rec.insert(
            row.try_get("user_id").map_err(read)?,
            (
                row.try_get("today_active").map_err(read)?,
                row.try_get("week_active").map_err(read)?,
            ),
        );
    }
    tx.commit()
        .await
        .map_err(|error| db_error("commit roster", error))?;

    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let user: Uuid = row.try_get("user_id").map_err(read)?;
        let seen_ms: Option<i64> = row.try_get("seen_ms").map_err(read)?;
        let (last_login, last_logout) = last_auth.remove(&user).unwrap_or((None, None));
        let mut today_active: i64 = row.try_get("today_active").map_err(read)?;
        let mut week_active: i64 = row.try_get("week_active").map_err(read)?;
        if let Some((rec_today, rec_week)) = rec.get(&user) {
            week_active = *rec_week;
            if let Some(rec_today) = rec_today {
                today_active = *rec_today;
            }
        }
        out.push(MemberActivity {
            user_id: user.to_string(),
            state: presence_state(
                row.try_get("has_open").map_err(read)?,
                seen_ms.map(|ms| (now.timestamp_millis() - ms) as f64 / 1000.0),
                timeout_seconds,
            )
            .to_owned(),
            last_seen_at: row.try_get("last_seen").map_err(read)?,
            last_login_at: last_login,
            last_logout_at: last_logout,
            today_active_ms: today_active,
            last7d_active_ms: week_active,
            sessions_today: row.try_get("sessions_today").map_err(read)?,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Timeline
// ---------------------------------------------------------------------------------------------

pub async fn timeline_route(
    State(state): State<ApiState>,
    Path(user_id): Path<String>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<TimelinePage>, ApiError> {
    let principal = authenticate(&state, &headers, "GET").await?;
    let (cursor, limit, category) = page_params(&params, 50, 200, true)?;
    let subject = resolve_subject(&principal, Some(&user_id))?;
    let before = cursor_or_400(cursor.as_deref())?;
    let org = parse_claim(&principal.org_id)?;
    let cryptor = state.cryptor.as_ref().ok_or_else(ApiError::internal)?;
    timeline(
        &state.db,
        cryptor,
        org,
        &subject,
        before,
        limit,
        category.as_deref(),
        &state.in_app_executables,
        state.visible_window_days,
        Utc::now(),
    )
    .await
    .map(Json)
}

#[allow(clippy::too_many_arguments)]
pub async fn timeline(
    db: &Db,
    cryptor: &TelemetryCryptor,
    org: Uuid,
    subject: &str,
    before: Option<(DateTime<FixedOffset>, Uuid)>,
    limit: i64,
    category: Option<&str>,
    in_app: &[String],
    window_days: i64,
    now: DateTime<Utc>,
) -> Result<TimelinePage, ApiError> {
    // `outside` is a view over stored rows, not a stored category.
    let outside = category == Some(OUTSIDE_FILTER);
    let category = if outside { None } else { category };
    // An unparsable subject id reaches PostgreSQL in the legacy service and fails there (HTTP 500).
    let user = Uuid::parse_str(subject)
        .map_err(|error| db_error("timeline for a non-UUID user id", error))?;
    let hidden: Vec<&str> = NON_EVENT_ACTIONS.to_vec();
    let mirror: Vec<&str> = {
        let mut names: Vec<&str> = FILE_SECURITY_ACTIONS
            .iter()
            .map(|(_, mirrored)| *mirrored)
            .collect();
        names.sort_unstable();
        names
    };
    let mut tx = db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(|error| db_error("begin timeline", error))?;
    let sql = format!(
        "SELECT id, {occurred_z} AS occurred_z, {occurred_us} AS occurred_us, source, category, action, \
                surface, target_kind, target_id, duration_ms::bigint AS duration_ms, detail_enc \
           FROM activity_events \
          WHERE org_id = $1 AND user_id = $2 \
            AND occurred_at >= {floor} \
            AND NOT (action = ANY(CAST($3 AS text[]))) \
            AND (CAST($4 AS timestamptz) IS NULL \
                 OR (occurred_at, id) < (CAST($4 AS timestamptz), CAST($5 AS uuid))) \
            AND (CAST($6 AS text) IS NULL OR category = $6) \
            AND (NOT (action = ANY(CAST($7 AS text[]))) OR CAST($6 AS text) = 'security') \
            AND (NOT CAST($8 AS boolean) OR category = 'app' OR action = ANY(CAST($9 AS text[]))) \
            AND NOT (CAST($8 AS boolean) AND action = 'app.focus' \
                     AND lower(COALESCE(target_id, '')) = ANY(CAST($10 AS text[]))) \
          ORDER BY occurred_at DESC, id DESC LIMIT $11",
        occurred_z = iso_z_sql("occurred_at"),
        occurred_us = iso_us_sql("occurred_at"),
        floor = ms_ts("$12"),
    );
    let read = |error: sqlx::Error| db_error("read timeline row", error);
    let rows = sqlx::query(&sql)
        .bind(org)
        .bind(user)
        .bind(&hidden)
        .bind(before.map(|(at, _)| at.to_rfc3339_opts(chrono::SecondsFormat::Micros, false)))
        .bind(before.map(|(_, id)| id))
        .bind(category)
        .bind(&mirror)
        .bind(outside)
        .bind(OUTSIDE_ACTIONS.to_vec())
        .bind(in_app)
        .bind(limit + 1)
        .bind(floor_ms(now, window_days))
        .fetch_all(tx.conn())
        .await
        .map_err(read)?;
    let keep = usize::try_from(limit).unwrap_or(usize::MAX);
    let org_text = org.to_string();
    let mut entries = Vec::new();
    let mut last: Option<(String, String)> = None;
    for row in rows.iter().take(keep) {
        let id: Uuid = row.try_get("id").map_err(read)?;
        let blob: Option<Vec<u8>> = row.try_get("detail_enc").map_err(read)?;
        let detail = decrypt_detail(&mut tx, cryptor, &org_text, blob.as_deref()).await;
        last = Some((
            python_iso(&row.try_get::<String, _>("occurred_us").map_err(read)?),
            id.to_string(),
        ));
        entries.push(TimelineEntry {
            id: id.to_string(),
            occurred_at: row.try_get("occurred_z").map_err(read)?,
            source: row.try_get("source").map_err(read)?,
            category: row.try_get("category").map_err(read)?,
            action: row.try_get("action").map_err(read)?,
            surface: row.try_get("surface").map_err(read)?,
            target_kind: row.try_get("target_kind").map_err(read)?,
            target_id: row.try_get("target_id").map_err(read)?,
            duration_ms: row.try_get("duration_ms").map_err(read)?,
            detail,
        });
    }
    tx.commit()
        .await
        .map_err(|error| db_error("commit timeline", error))?;
    let more = rows.len() > keep && !entries.is_empty();
    Ok(TimelinePage {
        entries,
        next_cursor: if more {
            last.map(|(iso, id)| encode_cursor(&iso, &id))
        } else {
            None
        },
    })
}

// ---------------------------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------------------------

pub async fn sessions_route(
    State(state): State<ApiState>,
    Path(user_id): Path<String>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<SessionPage>, ApiError> {
    let principal = authenticate(&state, &headers, "GET").await?;
    let (cursor, limit, _) = page_params(&params, 25, 100, false)?;
    let subject = resolve_subject(&principal, Some(&user_id))?;
    let before = cursor_or_400(cursor.as_deref())?;
    let org = parse_claim(&principal.org_id)?;
    sessions_for(
        &state.db,
        org,
        &subject,
        before,
        limit,
        state.visible_window_days,
        Utc::now(),
    )
    .await
    .map(Json)
}

pub async fn sessions_for(
    db: &Db,
    org: Uuid,
    subject: &str,
    before: Option<(DateTime<FixedOffset>, Uuid)>,
    limit: i64,
    window_days: i64,
    now: DateTime<Utc>,
) -> Result<SessionPage, ApiError> {
    let user = Uuid::parse_str(subject)
        .map_err(|error| db_error("sessions for a non-UUID user id", error))?;
    let mut tx = db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(|error| db_error("begin sessions", error))?;
    let sql = format!(
        "SELECT id, source, device_label, {started_z} AS started_z, {started_us} AS started_us, \
                {seen_z} AS seen_z, {ended_z} AS ended_z, end_reason, active_ms::bigint AS active_ms, \
                idle_ms::bigint AS idle_ms, ip_prefix \
           FROM user_sessions \
          WHERE org_id = $1 AND user_id = $2 AND started_at >= {floor} \
            AND (CAST($3 AS timestamptz) IS NULL \
                 OR (started_at, id) < (CAST($3 AS timestamptz), CAST($4 AS uuid))) \
          ORDER BY started_at DESC, id DESC LIMIT $5",
        started_z = iso_z_sql("started_at"),
        started_us = iso_us_sql("started_at"),
        seen_z = iso_z_sql("last_seen_at"),
        ended_z = iso_z_sql("ended_at"),
        floor = ms_ts("$6"),
    );
    let read = |error: sqlx::Error| db_error("read session row", error);
    let rows = sqlx::query(&sql)
        .bind(org)
        .bind(user)
        .bind(before.map(|(at, _)| at.to_rfc3339_opts(chrono::SecondsFormat::Micros, false)))
        .bind(before.map(|(_, id)| id))
        .bind(limit + 1)
        .bind(floor_ms(now, window_days))
        .fetch_all(tx.conn())
        .await
        .map_err(read)?;
    tx.commit()
        .await
        .map_err(|error| db_error("commit sessions", error))?;
    let keep = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut sessions = Vec::new();
    let mut last: Option<(String, String)> = None;
    for row in rows.iter().take(keep) {
        let id: Uuid = row.try_get("id").map_err(read)?;
        last = Some((
            python_iso(&row.try_get::<String, _>("started_us").map_err(read)?),
            id.to_string(),
        ));
        sessions.push(SessionDto {
            id: id.to_string(),
            source: row.try_get("source").map_err(read)?,
            device_label: row.try_get("device_label").map_err(read)?,
            started_at: row
                .try_get::<Option<String>, _>("started_z")
                .map_err(read)?
                .unwrap_or_default(),
            last_seen_at: row
                .try_get::<Option<String>, _>("seen_z")
                .map_err(read)?
                .unwrap_or_default(),
            ended_at: row.try_get("ended_z").map_err(read)?,
            end_reason: row.try_get("end_reason").map_err(read)?,
            active_ms: row.try_get("active_ms").map_err(read)?,
            idle_ms: row.try_get("idle_ms").map_err(read)?,
            ip_prefix: row.try_get("ip_prefix").map_err(read)?,
        });
    }
    let more = rows.len() > keep && !sessions.is_empty();
    Ok(SessionPage {
        sessions,
        next_cursor: if more {
            last.map(|(iso, id)| encode_cursor(&iso, &id))
        } else {
            None
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_round_trip_unpadded_and_reject_everything_malformed() {
        let id = Uuid::from_u128(0xabcd);
        let cursor = encode_cursor("2026-11-20T12:00:00.123456+00:00", &id.to_string());
        assert!(!cursor.contains('='), "unpadded");
        let (at, decoded) = decode_cursor(&cursor).expect("round trip");
        assert_eq!(decoded, id);
        assert_eq!(at.timestamp_subsec_micros(), 123_456);

        let wrong_alphabet = "a+b/".to_owned();
        let naive = encode_cursor("2026-11-20T12:00:00", &id.to_string());
        let no_id = URL_SAFE_NO_PAD.encode("2026-11-20T12:00:00+00:00|");
        let two_bars = URL_SAFE_NO_PAD.encode(format!("2026-11-20T12:00:00+00:00|{id}|x"));
        let not_uuid = encode_cursor("2026-11-20T12:00:00+00:00", "nope");
        let no_sep = URL_SAFE_NO_PAD.encode("hello");
        let too_long = "A".repeat(129);
        // Non-canonical trailing bits: the final character carries bits that re-encoding would clear. That needs a payload
        // whose length is not a multiple of 3 (this one is 25 + 1 + 36 = 62 bytes, so the last char holds 4 data bits and
        // 2 zero bits); with a 3-aligned payload there are no spare bits and a changed last char is just another cursor.
        let canonical = encode_cursor("2026-11-20T12:00:00+00:00", &id.to_string());
        assert!(decode_cursor(&canonical).is_some());
        let noncanonical = format!("{}B", &canonical[..canonical.len() - 1]);
        assert_ne!(
            noncanonical, canonical,
            "'B' has non-zero low bits, so it can never be the canonical last char"
        );
        for bad in [
            "",
            wrong_alphabet.as_str(),
            naive.as_str(),
            no_id.as_str(),
            two_bars.as_str(),
            not_uuid.as_str(),
            no_sep.as_str(),
            too_long.as_str(),
        ] {
            assert!(decode_cursor(bad).is_none(), "{bad}");
        }
        assert!(
            decode_cursor(&noncanonical).is_none(),
            "non-canonical trailing bits are rejected like the legacy re-encode check"
        );
    }

    #[test]
    fn python_isoformat_drops_a_zero_fraction() {
        assert_eq!(
            python_iso("2026-11-20T12:00:00.000000"),
            "2026-11-20T12:00:00+00:00"
        );
        assert_eq!(
            python_iso("2026-11-20T12:00:00.250000"),
            "2026-11-20T12:00:00.250000+00:00"
        );
    }

    #[test]
    fn presence_has_three_states() {
        assert_eq!(presence_state(true, Some(30.0), 180), "online");
        assert_eq!(presence_state(true, Some(121.0), 180), "idle");
        assert_eq!(
            presence_state(true, Some(181.0), 180),
            "offline",
            "past the timeout it is gone"
        );
        assert_eq!(
            presence_state(false, Some(10.0), 180),
            "offline",
            "no open session"
        );
        assert_eq!(presence_state(true, None, 180), "offline");
    }

    #[test]
    fn page_parameters_follow_the_legacy_bounds() {
        let p = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        assert_eq!(
            page_params(&p(&[]), 50, 200, true).unwrap(),
            (None, 50, None)
        );
        assert_eq!(
            page_params(&p(&[("limit", "200"), ("category", "app")]), 50, 200, true).unwrap(),
            (None, 200, Some("app".to_owned()))
        );
        for (pairs, kind) in [
            (vec![("limit", "0")], "greater_than_equal"),
            (vec![("limit", "201")], "less_than_equal"),
            (vec![("limit", "x")], "int_parsing"),
        ] {
            let error = page_params(&p(&pairs), 50, 200, true).unwrap_err();
            assert_eq!(error.status(), 422);
            assert_eq!(
                error.body("")["error"]["details"]["fields"][0]["type"],
                kind
            );
        }
        let long = "x".repeat(129);
        let error = page_params(&p(&[("cursor", &long)]), 25, 100, false).unwrap_err();
        assert_eq!(
            error.body("")["error"]["details"]["fields"][0]["type"],
            "string_too_long"
        );
        assert_eq!(
            error.body("")["error"]["details"]["fields"][0]["loc"],
            serde_json::json!(["query", "cursor"])
        );
        assert_eq!(
            page_params(&p(&[("limit", "100")]), 25, 100, false)
                .unwrap()
                .1,
            100
        );
        assert!(page_params(&p(&[("limit", "101")]), 25, 100, false).is_err());
    }

    #[test]
    fn a_bad_cursor_is_a_400_with_the_legacy_message() {
        let error = cursor_or_400(Some("%%%")).unwrap_err();
        assert_eq!(
            (
                error.status(),
                error.body("")["error"]["message"].as_str().unwrap()
            ),
            (400, "malformed cursor")
        );
        assert_eq!(cursor_or_400(None).unwrap(), None);
    }

    #[test]
    fn the_outside_filter_is_the_documented_verb_set() {
        assert_eq!(
            OUTSIDE_ACTIONS,
            [
                "app.focus",
                "blur",
                "focus",
                "idle.end",
                "idle.start",
                "os.idle"
            ]
        );
        let mut sorted = OUTSIDE_ACTIONS.to_vec();
        sorted.sort_unstable();
        assert_eq!(
            sorted, OUTSIDE_ACTIONS,
            "bound in sorted order, as the legacy `sorted(...)`"
        );
    }
}
