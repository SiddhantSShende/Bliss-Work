//! Reads `activity_intervals` (and session heartbeats, meeting stints and ingest counters), runs
//! `reconcile.rs`, and stores the result as `activity_daily`'s `rec_*` columns. Port of
//! `services/telemetry-svc/app/reconcile_store.py`.
//!
//! The reconciled numbers are DERIVED, recomputable from the stored intervals at any time, and written into
//! NEW columns only. A day that was never reconciled keeps `rec_*` NULL and keeps reading its legacy
//! columns, so nothing historical is ever rewritten.
//!
//! Every read JOINs the real table against `unnest(orgs, uids)`: a genuine PAIRWISE (org, user) match, not
//! two independent array filters, so a user id that ever appeared under two orgs cannot leak the other
//! org's rows. One round trip per table covers every pair in a chunk of up to 25 people.
//!
//! Timestamps cross the SQL boundary as epoch milliseconds (`FLOOR(EXTRACT(EPOCH ...) * 1000)`), as the
//! legacy `_ms()` truncates, so no date-time crate feature is needed in the database layer.
//!
//! Known difference: `Totals::by_task` is ordered by task id (a `BTreeMap`) where Python keeps insertion
//! order, so the top-20 cut on EXACT ties between tasks may differ.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};

use bliss_db::Tx;
use bliss_error::ApiError;
use chrono::NaiveDate;
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::anomaly::{DetectInput, detect, uncorroborated_ms};
use crate::reconcile::{Iv, Totals, ZoneRules, day_window, reconcile, summarize};

/// Users per query when rolling up a whole day: bounds memory regardless of org size.
pub const CHUNK: usize = 25;
/// Heartbeat coverage is the server's own inference, the weakest thing that can say anything about a minute.
const SERVER_CONFIDENCE: i32 = 20;
/// The call roster is the authority on who was in a call.
const MEETING_CONFIDENCE: i32 = 95;
/// An interval overlapping a window started at most this long before it.
const MAX_DURATION_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * 3_600_000;

/// Settings the store needs from the service configuration.
#[derive(Debug, Clone, Copy)]
pub struct StoreSettings {
    pub meeting_stint_max_hours: i64,
    /// `min(derived_interval_retention_days, interval_retention_days) - 1`: how far back a late-arrival
    /// re-reconcile may look without seeing less input than the original did.
    pub late_keep_days: i64,
}

type Pair = (Uuid, Uuid);

pub struct IntervalRow {
    pub org: Uuid,
    pub user: Uuid,
    pub device: Option<Uuid>,
    pub session: Option<Uuid>,
    pub source: String,
    pub state: String,
    pub started: i64,
    pub ended: i64,
    pub confidence: i32,
    pub reason: Option<String>,
    pub task: Option<Uuid>,
    pub received: i64,
}

pub struct SessionRow {
    pub org: Uuid,
    pub user: Uuid,
    pub id: Uuid,
    pub device: Option<Uuid>,
    pub started: i64,
    pub stop: i64,
}

pub struct StintRow {
    pub org: Uuid,
    pub user: Uuid,
    pub joined: i64,
    pub left: Option<i64>,
}

#[derive(Default, Clone, Copy)]
pub struct CounterRow {
    pub accepted: i64,
    pub rejected: i64,
    pub quota_hits: i64,
}

pub struct Loaded {
    pub intervals: Vec<IntervalRow>,
    pub sessions: Vec<SessionRow>,
    pub stints: Vec<StintRow>,
    pub open_until: Option<i64>,
    pub counters: HashMap<Pair, CounterRow>,
    pub shared: HashMap<Pair, i64>,
}

fn db_error(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(context, error = %error, "telemetry reconcile store operation failed");
    ApiError::internal()
}

fn ts(param: &str) -> String {
    format!("to_timestamp(CAST({param} AS double precision) / 1000.0)")
}

fn epoch_ms(column: &str) -> String {
    format!("FLOOR(EXTRACT(EPOCH FROM {column}) * 1000)::bigint")
}

fn day_text(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

/// Everything one chunk of people needs, one query per table.
pub async fn fetch(
    tx: &mut Tx,
    pairs: &[Pair],
    w0: i64,
    w1: i64,
    day: NaiveDate,
) -> Result<Loaded, ApiError> {
    if pairs.is_empty() {
        return Ok(Loaded {
            intervals: Vec::new(),
            sessions: Vec::new(),
            stints: Vec::new(),
            open_until: None,
            counters: HashMap::new(),
            shared: HashMap::new(),
        });
    }
    let orgs: Vec<Uuid> = pairs.iter().map(|pair| pair.0).collect();
    let users: Vec<Uuid> = pairs.iter().map(|pair| pair.1).collect();
    let open_until: Option<i64> = sqlx::query_scalar::<_, Option<i64>>(&format!(
        "SELECT {} FROM meeting_sync_state WHERE id = 1",
        epoch_ms("last_ok_at")
    ))
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| db_error("read meeting sync state", error))?
    .flatten();

    let read = |error: sqlx::Error| db_error("read reconcile rows", error);
    let interval_sql = format!(
        "SELECT t.org_id, t.user_id, t.device_id, t.session_id, t.source::text AS source, \
                t.state::text AS state, {started} AS started_ms, {ended} AS ended_ms, \
                t.confidence::int4 AS confidence, t.reason::text AS reason, t.task_id, \
                {received} AS received_ms \
           FROM unnest(CAST($1 AS uuid[]), CAST($2 AS uuid[])) AS p(org_id, user_id) \
           JOIN activity_intervals t ON t.org_id = p.org_id AND t.user_id = p.user_id \
          WHERE t.started_at >= {lo} AND t.started_at < {hi} AND t.ended_at > {s}",
        started = epoch_ms("t.started_at"),
        ended = epoch_ms("t.ended_at"),
        received = epoch_ms("t.received_at"),
        lo = ts("$3"),
        hi = ts("$4"),
        s = ts("$5"),
    );
    let mut intervals = Vec::new();
    for row in sqlx::query(&interval_sql)
        .bind(&orgs[..])
        .bind(&users[..])
        .bind(w0 - MAX_DURATION_MS)
        .bind(w1)
        .bind(w0)
        .fetch_all(tx.conn())
        .await
        .map_err(read)?
    {
        intervals.push(IntervalRow {
            org: row.try_get("org_id").map_err(read)?,
            user: row.try_get("user_id").map_err(read)?,
            device: row.try_get("device_id").map_err(read)?,
            session: row.try_get("session_id").map_err(read)?,
            source: row.try_get("source").map_err(read)?,
            state: row.try_get("state").map_err(read)?,
            started: row.try_get("started_ms").map_err(read)?,
            ended: row.try_get("ended_ms").map_err(read)?,
            confidence: row.try_get("confidence").map_err(read)?,
            reason: row.try_get("reason").map_err(read)?,
            task: row.try_get("task_id").map_err(read)?,
            received: row.try_get("received_ms").map_err(read)?,
        });
    }

    let session_sql = format!(
        "SELECT t.org_id, t.user_id, t.id, t.device_id, {started} AS started_ms, \
                {stop} AS stop_ms \
           FROM unnest(CAST($1 AS uuid[]), CAST($2 AS uuid[])) AS p(org_id, user_id) \
           JOIN user_sessions t ON t.org_id = p.org_id AND t.user_id = p.user_id \
          WHERE t.started_at < {hi} AND COALESCE(t.ended_at, t.last_seen_at) > {s}",
        started = epoch_ms("t.started_at"),
        stop = epoch_ms("COALESCE(t.ended_at, t.last_seen_at)"),
        hi = ts("$3"),
        s = ts("$4"),
    );
    let mut sessions = Vec::new();
    for row in sqlx::query(&session_sql)
        .bind(&orgs[..])
        .bind(&users[..])
        .bind(w1)
        .bind(w0)
        .fetch_all(tx.conn())
        .await
        .map_err(read)?
    {
        sessions.push(SessionRow {
            org: row.try_get("org_id").map_err(read)?,
            user: row.try_get("user_id").map_err(read)?,
            id: row.try_get("id").map_err(read)?,
            device: row.try_get("device_id").map_err(read)?,
            started: row.try_get("started_ms").map_err(read)?,
            stop: row.try_get("stop_ms").map_err(read)?,
        });
    }

    let stint_sql = format!(
        "SELECT t.org_id, t.user_id, {joined} AS joined_ms, {left} AS left_ms \
           FROM unnest(CAST($1 AS uuid[]), CAST($2 AS uuid[])) AS p(org_id, user_id) \
           JOIN meeting_stints t ON t.org_id = p.org_id AND t.user_id = p.user_id \
          WHERE t.joined_at < {hi} AND COALESCE(t.left_at, {open}) > {s}",
        joined = epoch_ms("t.joined_at"),
        left = epoch_ms("t.left_at"),
        hi = ts("$3"),
        open = ts("$4"),
        s = ts("$5"),
    );
    let mut stints = Vec::new();
    for row in sqlx::query(&stint_sql)
        .bind(&orgs[..])
        .bind(&users[..])
        .bind(w1)
        .bind(open_until.unwrap_or(w0))
        .bind(w0)
        .fetch_all(tx.conn())
        .await
        .map_err(read)?
    {
        stints.push(StintRow {
            org: row.try_get("org_id").map_err(read)?,
            user: row.try_get("user_id").map_err(read)?,
            joined: row.try_get("joined_ms").map_err(read)?,
            left: row.try_get("left_ms").map_err(read)?,
        });
    }

    let mut counters = HashMap::new();
    for row in sqlx::query(
        "SELECT t.org_id, t.user_id, t.accepted::bigint AS accepted, t.rejected::bigint AS rejected, \
                t.quota_hits::bigint AS quota_hits \
           FROM unnest(CAST($1 AS uuid[]), CAST($2 AS uuid[])) AS p(org_id, user_id) \
           JOIN activity_ingest_counters t ON t.org_id = p.org_id AND t.user_id = p.user_id \
          WHERE t.day = CAST($3 AS date)",
    )
    .bind(&orgs[..])
    .bind(&users[..])
    .bind(day_text(day))
    .fetch_all(tx.conn())
    .await
    .map_err(read)?
    {
        let key = (
            row.try_get("org_id").map_err(read)?,
            row.try_get("user_id").map_err(read)?,
        );
        counters.insert(
            key,
            CounterRow {
                accepted: row.try_get("accepted").map_err(read)?,
                rejected: row.try_get("rejected").map_err(read)?,
                quota_hits: row.try_get("quota_hits").map_err(read)?,
            },
        );
    }

    // People whose device id is ALSO registered to someone else in the same organisation.
    let mut shared = HashMap::new();
    for row in sqlx::query(
        "SELECT d.org_id, d.user_id, count(*)::bigint AS n \
           FROM unnest(CAST($1 AS uuid[]), CAST($2 AS uuid[])) AS p(org_id, user_id) \
           JOIN activity_devices d ON d.org_id = p.org_id AND d.user_id = p.user_id \
          WHERE EXISTS (SELECT 1 FROM activity_devices o \
                         WHERE o.org_id = d.org_id AND o.device_id = d.device_id \
                           AND o.user_id <> d.user_id) \
          GROUP BY d.org_id, d.user_id",
    )
    .bind(&orgs[..])
    .bind(&users[..])
    .fetch_all(tx.conn())
    .await
    .map_err(read)?
    {
        let key = (
            row.try_get("org_id").map_err(read)?,
            row.try_get("user_id").map_err(read)?,
        );
        shared.insert(key, row.try_get::<i64, _>("n").map_err(read)?);
    }
    Ok(Loaded {
        intervals,
        sessions,
        stints,
        open_until,
        counters,
        shared,
    })
}

fn to_iv(row: &IntervalRow) -> Iv {
    Iv {
        source: row.source.clone(),
        state: row.state.clone(),
        start: row.started,
        end: row.ended,
        device: row.device.map(|id| id.to_string()),
        session: row.session.map(|id| id.to_string()),
        confidence: row.confidence,
        task: row.task.map(|id| id.to_string()),
        reason: row.reason.clone(),
        // Never read from the client's evidence: meeting time is the SERVER's (stints, below). A stored
        // `meeting` token on an old row carries no authority.
        meeting: false,
    }
}

/// Rows -> intervals per person. Only people who HAVE intervals are reconciled; a session adds the
/// "connected but unobserved" floor under them, and meeting stints are an overlay on people who ARE
/// reconciled (they never create a reconciled day on their own).
pub fn rows_to_intervals(loaded: &Loaded, meeting_stint_max_hours: i64) -> Vec<(Pair, Vec<Iv>)> {
    let mut order: Vec<Pair> = Vec::new();
    let mut out: HashMap<Pair, Vec<Iv>> = HashMap::new();
    for row in &loaded.intervals {
        let key = (row.org, row.user);
        if !out.contains_key(&key) {
            order.push(key);
        }
        out.entry(key).or_default().push(to_iv(row));
    }
    for row in &loaded.sessions {
        if let Some(list) = out.get_mut(&(row.org, row.user))
            && row.stop > row.started
        {
            list.push(Iv {
                source: "server_derived".into(),
                state: "UNKNOWN".into(),
                start: row.started,
                end: row.stop,
                device: row.device.map(|id| id.to_string()),
                session: Some(row.id.to_string()),
                confidence: SERVER_CONFIDENCE,
                task: None,
                reason: None,
                meeting: false,
            });
        }
    }
    let cap = meeting_stint_max_hours * 3_600_000;
    for row in &loaded.stints {
        let Some(list) = out.get_mut(&(row.org, row.user)) else {
            continue;
        };
        let end = match (row.left, loaded.open_until) {
            (Some(left), _) => left,
            // Still in the call as of the last successful pull, and no further.
            (None, Some(open_until)) => open_until.min(row.joined + cap),
            (None, None) => continue,
        };
        if end > row.joined {
            list.push(Iv {
                source: "server_meeting".into(),
                state: "MEETING".into(),
                start: row.joined,
                end,
                device: Some("~meeting".into()),
                session: None,
                confidence: MEETING_CONFIDENCE,
                task: None,
                reason: None,
                meeting: false,
            });
        }
    }
    order
        .into_iter()
        .filter_map(|key| out.remove(&key).map(|list| (key, list)))
        .collect()
}

/// Per person, the facts anomaly detection needs that the reconciled timeline cannot carry.
fn meta(intervals: &[IntervalRow]) -> HashMap<Pair, (i64, HashSet<Uuid>)> {
    let mut out: HashMap<Pair, (i64, HashSet<Uuid>)> = HashMap::new();
    for row in intervals
        .iter()
        .filter(|row| row.source == "cursor_primary")
    {
        let entry = out.entry((row.org, row.user)).or_default();
        if matches!(row.state.as_str(), "ACTIVE" | "FOCUS")
            && let Some(device) = row.device
        {
            entry.1.insert(device);
        }
        if row.received - row.ended > DAY_MS {
            entry.0 += row.ended - row.started;
        }
    }
    out
}

/// Pure CPU: rows -> intervals -> sweep -> totals -> indicators, per person.
pub fn compute(
    loaded: &Loaded,
    w0: i64,
    w1: i64,
    zone: &dyn ZoneRules,
    settings: &StoreSettings,
) -> HashMap<Pair, Totals> {
    let meta = meta(&loaded.intervals);
    let mut out = HashMap::new();
    for (key, ivs) in rows_to_intervals(loaded, settings.meeting_stint_max_hours) {
        let segments = reconcile(&ivs, w0, w1);
        let mut totals = summarize(&segments, zone, w0);
        let cursor: Vec<(i64, i64)> = segments
            .iter()
            .filter(|s| {
                s.source == "cursor_primary" && matches!(s.state.as_str(), "ACTIVE" | "FOCUS")
            })
            .map(|s| (s.start, s.end))
            .collect();
        let connections: Vec<(i64, i64)> = ivs
            .iter()
            .filter(|iv| iv.source == "server_derived")
            .map(|iv| (iv.start, iv.end))
            .collect();
        let (late, devices) = meta
            .get(&key)
            .map_or((0, 0), |(late, devices)| (*late, devices.len() as i64));
        let counters = loaded.counters.get(&key).copied().unwrap_or_default();
        totals.anomalies = detect(&DetectInput {
            segments: &segments,
            totals: &totals,
            cursor_active_ms: cursor.iter().map(|(s, e)| e - s).sum(),
            uncorroborated_active_ms: uncorroborated_ms(&cursor, &connections),
            late_bulk_ms: late,
            active_devices: devices,
            shared_devices: loaded.shared.get(&key).copied().unwrap_or(0),
            accepted: counters.accepted,
            rejected: counters.rejected,
            quota_hits: counters.quota_hits,
        })
        .iter()
        .map(crate::anomaly::Indicator::as_json)
        .collect();
        out.insert(key, totals);
    }
    out
}

async fn load(
    tx: &mut Tx,
    pairs: &[Pair],
    w0: i64,
    w1: i64,
    day: NaiveDate,
    zone: &dyn ZoneRules,
    settings: &StoreSettings,
) -> Result<HashMap<Pair, Totals>, ApiError> {
    let loaded = fetch(tx, pairs, w0, w1, day).await?;
    Ok(compute(&loaded, w0, w1, zone, settings))
}

/// One person's reconciled day, computed live from the stored intervals; `None` when they have no
/// intervals that day (nothing to reconcile).
pub async fn reconcile_user_day(
    tx: &mut Tx,
    zone: &dyn ZoneRules,
    settings: &StoreSettings,
    org: Uuid,
    user: Uuid,
    day: NaiveDate,
) -> Result<Option<Totals>, ApiError> {
    let (w0, w1) = day_window(day, zone);
    Ok(load(tx, &[(org, user)], w0, w1, day, zone, settings)
        .await?
        .remove(&(org, user)))
}

/// Batched `reconcile_user_day` for an org's members.
pub async fn reconcile_users_day(
    tx: &mut Tx,
    zone: &dyn ZoneRules,
    settings: &StoreSettings,
    org: Uuid,
    users: &[Uuid],
    day: NaiveDate,
) -> Result<HashMap<Uuid, Totals>, ApiError> {
    if users.is_empty() {
        return Ok(HashMap::new());
    }
    let (w0, w1) = day_window(day, zone);
    let pairs: Vec<Pair> = users.iter().map(|user| (org, *user)).collect();
    Ok(load(tx, &pairs, w0, w1, day, zone, settings)
        .await?
        .into_iter()
        .map(|((_, user), totals)| (user, totals))
        .collect())
}

/// Every observed instant once: the union that replaces the summed `online_ms`.
pub fn online_ms(totals: &Totals) -> i64 {
    totals
        .by_source
        .values()
        .flat_map(|per_state| per_state.values())
        .sum()
}

/// The jsonb columns' values, exactly as the legacy `_write` serialises them.
pub fn totals_json(totals: &Totals) -> (Value, Value, Value, Value) {
    let by_hour: serde_json::Map<String, Value> = totals
        .by_hour
        .iter()
        .enumerate()
        .filter(|(_, ms)| **ms != 0)
        .map(|(hour, ms)| (hour.to_string(), json!(ms)))
        .collect();
    let mut tasks: Vec<(&String, &i64)> = totals.by_task.iter().collect();
    tasks.sort_by_key(|(_, ms)| std::cmp::Reverse(**ms)); // stable, like Python's sorted(key=-ms)
    let by_task: serde_json::Map<String, Value> = tasks
        .into_iter()
        .take(20)
        .map(|(task, ms)| (task.clone(), json!(ms)))
        .collect();
    (
        json!(totals.by_source),
        Value::Object(by_hour),
        Value::Object(by_task),
        Value::Array(totals.anomalies.clone()),
    )
}

/// `rec_by_slot`: the sparse `{"<slot index>": ms}` of ACTIVE time per 30-minute slot of the day window,
/// the same convention as `rec_by_hour`. Slot 0 starts at the window start (00:00 UTC in production).
pub fn slots_json(totals: &Totals) -> Value {
    Value::Object(
        totals
            .by_slot
            .iter()
            .enumerate()
            .filter(|(_, ms)| **ms != 0)
            .map(|(slot, ms)| (slot.to_string(), json!(ms)))
            .collect(),
    )
}

async fn write(
    tx: &mut Tx,
    org: Uuid,
    user: Uuid,
    day: NaiveDate,
    totals: &Totals,
) -> Result<(), ApiError> {
    let (by_source, by_hour, by_task, anomalies) = totals_json(totals);
    sqlx::query(
        "INSERT INTO activity_daily ( \
             org_id, user_id, day, rec_active_ms, rec_idle_ms, rec_away_ms, rec_meeting_ms, \
             rec_task_active_ms, rec_unknown_ms, rec_online_ms, rec_by_source, rec_by_hour, \
             rec_by_task, rec_anomalies, rec_by_slot, reconciled_at, computed_at) \
         VALUES ($1, $2, CAST($3 AS date), $4, $5, $6, $7, $8, $9, $10, CAST($11 AS jsonb), \
                 CAST($12 AS jsonb), CAST($13 AS jsonb), CAST($14 AS jsonb), CAST($15 AS jsonb), \
                 now(), now()) \
         ON CONFLICT (org_id, user_id, day) DO UPDATE SET \
             rec_active_ms = EXCLUDED.rec_active_ms, rec_idle_ms = EXCLUDED.rec_idle_ms, \
             rec_away_ms = EXCLUDED.rec_away_ms, rec_meeting_ms = EXCLUDED.rec_meeting_ms, \
             rec_task_active_ms = EXCLUDED.rec_task_active_ms, rec_unknown_ms = EXCLUDED.rec_unknown_ms, \
             rec_online_ms = EXCLUDED.rec_online_ms, rec_by_source = EXCLUDED.rec_by_source, \
             rec_by_hour = EXCLUDED.rec_by_hour, rec_by_task = EXCLUDED.rec_by_task, \
             rec_anomalies = EXCLUDED.rec_anomalies, rec_by_slot = EXCLUDED.rec_by_slot, \
             reconciled_at = now()",
    )
    .bind(org)
    .bind(user)
    .bind(day_text(day))
    .bind(totals.active_ms)
    .bind(totals.idle_ms)
    .bind(totals.away_ms)
    .bind(totals.meeting_ms)
    .bind(totals.task_active_ms)
    .bind(totals.unknown_ms)
    .bind(online_ms(totals))
    .bind(by_source.to_string())
    .bind(by_hour.to_string())
    .bind(by_task.to_string())
    .bind(anomalies.to_string())
    .bind(slots_json(totals).to_string())
    .execute(tx.conn())
    .await
    .map(|_| ())
    .map_err(|error| db_error("upsert reconciled day", error))
}

/// Reconcile every person who has intervals on `day`. Runs under the cross-org system scope (it spans
/// orgs), after the legacy rollups. Idempotent upsert; returns how many person-days were written.
pub async fn rollup_reconciled(
    tx: &mut Tx,
    zone: &dyn ZoneRules,
    settings: &StoreSettings,
    day: NaiveDate,
) -> Result<usize, ApiError> {
    let (w0, w1) = day_window(day, zone);
    let sql = format!(
        "SELECT DISTINCT org_id, user_id FROM activity_intervals \
          WHERE started_at >= {lo} AND started_at < {hi} AND ended_at > {s} \
          ORDER BY org_id, user_id",
        lo = ts("$1"),
        hi = ts("$2"),
        s = ts("$3"),
    );
    let pairs: Vec<Pair> = sqlx::query_as::<_, Pair>(&sql)
        .bind(w0 - MAX_DURATION_MS)
        .bind(w1)
        .bind(w0)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| db_error("list day users", error))?;
    let mut written = 0;
    for chunk in pairs.chunks(CHUNK) {
        for ((org, user), totals) in load(tx, chunk, w0, w1, day, zone, settings).await? {
            write(tx, org, user, day, &totals).await?;
            written += 1;
        }
    }
    Ok(written)
}

/// Re-reconcile person-days that received intervals AFTER they were reconciled (the server accepts
/// intervals up to 7 days old: a laptop closed over a weekend delivers Friday's on Monday, but the
/// periodic roller only revisits today and yesterday). `since_ms` bounds how far back to look for such
/// arrivals; a day whose derived rows may already be pruned is never recomputed.
pub async fn rollup_late(
    tx: &mut Tx,
    zone: &dyn ZoneRules,
    zone_name: &str,
    settings: &StoreSettings,
    since_ms: i64,
) -> Result<usize, ApiError> {
    let sql = format!(
        "SELECT i.org_id, i.user_id, to_char((i.started_at AT TIME ZONE $2)::date, 'YYYY-MM-DD') AS day \
           FROM activity_intervals i \
           JOIN activity_daily a \
             ON a.org_id = i.org_id AND a.user_id = i.user_id \
            AND a.day = (i.started_at AT TIME ZONE $2)::date \
          WHERE i.received_at > {since} \
            AND a.reconciled_at IS NOT NULL AND a.reconciled_at < i.received_at \
            AND i.started_at > now() - make_interval(days => $3) \
          GROUP BY 1, 2, 3",
        since = ts("$1"),
    );
    let rows = sqlx::query_as::<_, (Uuid, Uuid, String)>(&sql)
        .bind(since_ms)
        .bind(zone_name)
        .bind(i32::try_from(settings.late_keep_days).unwrap_or(i32::MAX))
        .fetch_all(tx.conn())
        .await
        .map_err(|error| db_error("list late arrivals", error))?;
    let mut by_day: Vec<(NaiveDate, Vec<Pair>)> = Vec::new();
    for (org, user, day) in rows {
        let Ok(date) = NaiveDate::parse_from_str(&day, "%Y-%m-%d") else {
            continue;
        };
        match by_day.iter_mut().find(|(existing, _)| *existing == date) {
            Some((_, pairs)) => pairs.push((org, user)),
            None => by_day.push((date, vec![(org, user)])),
        }
    }
    let mut written = 0;
    for (day, pairs) in by_day {
        let (w0, w1) = day_window(day, zone);
        for chunk in pairs.chunks(CHUNK) {
            for ((org, user), totals) in load(tx, chunk, w0, w1, day, zone, settings).await? {
                write(tx, org, user, day, &totals).await?;
                written += 1;
            }
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reconcile::UtcZone;

    const MIN: i64 = 60_000;
    const SETTINGS: StoreSettings = StoreSettings {
        meeting_stint_max_hours: 8,
        late_keep_days: 6,
    };

    fn interval(
        org: u128,
        user: u128,
        source: &str,
        state: &str,
        start: i64,
        end: i64,
    ) -> IntervalRow {
        IntervalRow {
            org: Uuid::from_u128(org),
            user: Uuid::from_u128(user),
            device: Some(Uuid::from_u128(99)),
            session: None,
            source: source.into(),
            state: state.into(),
            started: start * MIN,
            ended: end * MIN,
            confidence: 90,
            reason: None,
            task: None,
            received: end * MIN,
        }
    }

    fn loaded(intervals: Vec<IntervalRow>) -> Loaded {
        Loaded {
            intervals,
            sessions: Vec::new(),
            stints: Vec::new(),
            open_until: None,
            counters: HashMap::new(),
            shared: HashMap::new(),
        }
    }

    #[test]
    fn only_people_with_intervals_are_reconciled_and_sessions_floor_them() {
        let mut data = loaded(vec![interval(1, 1, "cursor_primary", "ACTIVE", 10, 20)]);
        data.sessions.push(SessionRow {
            org: Uuid::from_u128(1),
            user: Uuid::from_u128(1),
            id: Uuid::from_u128(5),
            device: None,
            started: 0,
            stop: 60 * MIN,
        });
        // A session for someone with NO intervals never creates a reconciled day.
        data.sessions.push(SessionRow {
            org: Uuid::from_u128(1),
            user: Uuid::from_u128(2),
            id: Uuid::from_u128(6),
            device: None,
            started: 0,
            stop: 60 * MIN,
        });
        let totals = compute(&data, 0, 60 * MIN, &UtcZone, &SETTINGS);
        assert_eq!(totals.len(), 1);
        let person = &totals[&(Uuid::from_u128(1), Uuid::from_u128(1))];
        assert_eq!((person.active_ms, person.unknown_ms), (10 * MIN, 50 * MIN));
        assert_eq!(online_ms(person), 60 * MIN);
    }

    #[test]
    fn meeting_stints_are_capped_overlaid_and_need_a_sync_watermark_when_open() {
        let mut data = loaded(vec![interval(1, 1, "cursor_primary", "IDLE", 0, 600)]);
        let key = (Uuid::from_u128(1), Uuid::from_u128(1));
        data.stints.push(StintRow {
            org: key.0,
            user: key.1,
            joined: 60 * MIN,
            left: Some(90 * MIN),
        });
        data.stints.push(StintRow {
            org: key.0,
            user: key.1,
            joined: 120 * MIN,
            left: None,
        });
        // Without a successful sync watermark an open stint is skipped.
        let no_watermark = compute(&data, 0, 600 * MIN, &UtcZone, &SETTINGS);
        assert_eq!(no_watermark[&key].meeting_ms, 30 * MIN);
        // With one it runs only as far as the watermark, and never past the 8 hour cap.
        data.open_until = Some(150 * MIN);
        assert_eq!(
            compute(&data, 0, 600 * MIN, &UtcZone, &SETTINGS)[&key].meeting_ms,
            60 * MIN
        );
        data.open_until = Some(700 * MIN);
        assert_eq!(
            compute(&data, 0, 600 * MIN, &UtcZone, &SETTINGS)[&key].meeting_ms,
            30 * MIN + 8 * 60 * MIN,
            "an open stint is capped at 8 hours even when the watermark is later"
        );
        // A stint for someone with no intervals is ignored.
        data.stints.push(StintRow {
            org: key.0,
            user: Uuid::from_u128(7),
            joined: 0,
            left: Some(60 * MIN),
        });
        assert_eq!(compute(&data, 0, 600 * MIN, &UtcZone, &SETTINGS).len(), 1);
    }

    #[test]
    fn late_bulk_and_devices_feed_the_indicators() {
        let mut late = interval(1, 1, "cursor_primary", "ACTIVE", 0, 180);
        late.received = late.ended + 2 * DAY_MS;
        let mut data = loaded(vec![late]);
        data.counters.insert(
            (Uuid::from_u128(1), Uuid::from_u128(1)),
            CounterRow {
                accepted: 5,
                rejected: 0,
                quota_hits: 1,
            },
        );
        data.shared
            .insert((Uuid::from_u128(1), Uuid::from_u128(1)), 1);
        let totals = compute(&data, 0, 600 * MIN, &UtcZone, &SETTINGS);
        let codes: Vec<String> = totals[&(Uuid::from_u128(1), Uuid::from_u128(1))]
            .anomalies
            .iter()
            .map(|a| a["code"].as_str().unwrap().to_owned())
            .collect();
        assert!(
            codes.contains(&"late_bulk_delivery".to_owned()),
            "{codes:?}"
        );
        assert!(codes.contains(&"daily_quota_reached".to_owned()));
        assert!(codes.contains(&"shared_device".to_owned()));
        assert!(
            codes.contains(&"active_without_connection".to_owned()),
            "no session corroborates the activity"
        );
    }

    #[test]
    fn stored_json_matches_the_legacy_serialisation() {
        let mut totals = Totals::default();
        totals.by_hour[9] = 5;
        totals.by_hour[10] = 0;
        for index in 0..25 {
            totals.by_task.insert(format!("t{index:02}"), 100 + index);
        }
        totals
            .by_source
            .entry("cursor_primary".into())
            .or_default()
            .insert("ACTIVE".into(), 5);
        let (by_source, by_hour, by_task, anomalies) = totals_json(&totals);
        assert_eq!(by_source, json!({"cursor_primary": {"ACTIVE": 5}}));
        assert_eq!(
            by_hour,
            json!({"9": 5}),
            "only non-zero hours, keyed by hour number"
        );
        assert_eq!(by_task.as_object().unwrap().len(), 20, "the top 20 tasks");
        totals.by_slot = vec![0; 48];
        totals.by_slot[18] = 1_800_000;
        totals.by_slot[19] = 7;
        assert_eq!(
            slots_json(&totals),
            json!({"18": 1_800_000, "19": 7}),
            "sparse, keyed by slot index like rec_by_hour"
        );
        assert!(by_task.get("t24").is_some() && by_task.get("t04").is_none());
        assert_eq!(anomalies, json!([]));
    }
}
