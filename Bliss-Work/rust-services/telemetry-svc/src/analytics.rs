//! Aggregates: per-member summary, org-wide summary and the spreadsheet export feed. Port of
//! `services/telemetry-svc/app/routes/analytics.py`, `analytics_dto.py` and `analytics_sql.py`.
//!
//! * `GET /telemetry/members/{user_id}/summary?from=&to=`  one member (self, or any member for org_admin)
//! * `GET /telemetry/org/summary?from=&to=`                every member's totals (org_admin only)
//! * `GET /telemetry/export?scope=member|org&userId=&from=&to=`  flat per-member-per-day rows
//!
//! They read the daily rollups, then top up TODAY from the raw stream: today has not been rolled up yet,
//! and a dashboard that showed nothing until tomorrow would be useless on the day anyone looks. A member's
//! own summary reconciles today LIVE from stored intervals (`reconcile_store`), and substitutes it as a row
//! so totals, heatmap, source breakdown and task split all come from the same figures. Every other day in
//! the retention window is guaranteed a rollup because the prune job refuses to drop a never-rolled-up day.
//!
//! A reconciled day reads its `rec_*` columns (the deduplicated cursor-primary figures); any other day
//! reads the legacy counters exactly as recorded: history is never reinterpreted.
//!
//! Dates are the CLIENT's absolute dates (computed in the viewer's time zone); the server never
//! interprets "last week". "Today" and day boundaries are in the rollup time zone, which this port only
//! supports as UTC (owner decision D-T1; see `config.rs`).
//!
//! The slowapi `10/minute` budget on `/telemetry/export` is enforced (`ratelimit.rs`; bucket compatibility is owner
//! decision D-06). Approximation:
//! `from`/`to` accept `YYYY-MM-DD` optionally followed by a time part, not every `fromisoformat` form.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use bliss_auth::authenticate::Principal;
use bliss_db::{Db, OrgId, Tenant, Tx};
use bliss_error::{ApiError, FieldError, Loc};
use chrono::{Datelike, Days, NaiveDate, Utc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::api::{ApiState, authenticate, parse_claim};
use crate::reconcile::{Totals, UtcZone, ZoneRules, day_window};
use crate::reconcile_store::{StoreSettings, online_ms, reconcile_user_day};
use crate::settings::require_admin;

pub const MAX_RANGE_DAYS: i64 = 400;
/// One call must never scan the whole history: 20k rollup rows is ~2 years for a 30-person org.
pub const MAX_EXPORT_ROWS: i64 = 20_000;

// ---------------------------------------------------------------------------------------------
// Response models (field order is the legacy models' field order)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayBucket {
    pub day: String,
    pub active_ms: i64,
    pub idle_ms: i64,
    pub online_ms: i64,
    pub sessions: i64,
    pub events: i64,
    pub away_ms: i64,
    pub meeting_ms: i64,
    pub task_active_ms: i64,
    pub unknown_ms: i64,
    pub measurement: String,
}

impl DayBucket {
    pub fn new(day: &str) -> Self {
        Self {
            day: day.to_owned(),
            active_ms: 0,
            idle_ms: 0,
            online_ms: 0,
            sessions: 0,
            events: 0,
            away_ms: 0,
            meeting_ms: 0,
            task_active_ms: 0,
            unknown_ms: 0,
            measurement: "legacy".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedCount {
    pub key: String,
    pub label: String,
    pub value_ms: i64,
    pub count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceShare {
    pub source: String,
    pub active_ms: i64,
    pub idle_ms: i64,
    pub away_ms: i64,
    pub meeting_rest_ms: i64,
    pub unknown_ms: i64,
}

impl SourceShare {
    fn new(source: &str) -> Self {
        Self {
            source: source.to_owned(),
            active_ms: 0,
            idle_ms: 0,
            away_ms: 0,
            meeting_rest_ms: 0,
            unknown_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnomalyIndicator {
    pub code: String,
    pub level: String,
    pub days: i64,
    pub value: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryDto {
    pub user_id: String,
    #[serde(rename = "from")]
    pub from: String,
    pub to: String,
    pub total_active_ms: i64,
    pub total_idle_ms: i64,
    pub total_online_ms: i64,
    pub sessions: i64,
    pub events: i64,
    pub total_away_ms: i64,
    pub total_meeting_ms: i64,
    pub total_task_active_ms: i64,
    pub total_unattributed_active_ms: i64,
    pub total_unknown_ms: i64,
    pub measurement: String,
    pub source_breakdown: Vec<SourceShare>,
    pub anomalies: Vec<AnomalyIndicator>,
    pub by_task: Vec<NamedCount>,
    pub days: Vec<DayBucket>,
    pub by_surface: Vec<NamedCount>,
    pub by_action: Vec<NamedCount>,
    pub top_apps: Vec<NamedCount>,
    /// UTC-hour-of-day by weekday of the stored day. NOT viewer-local; kept for existing consumers. A viewer
    /// that shows clock hours must use `daily_slots` and convert.
    pub hourly: Vec<Vec<i64>>,
    /// The timezone whose calendar days key `days` / `daily_slots` (`ROLLUP_TIMEZONE`; UTC in production).
    pub time_zone: String,
    /// Width of one `daily_slots` slot.
    pub bucket_size_minutes: i64,
    /// What a slot's instants are measured in: always "UTC" (slot `i` of a day covers
    /// `[starts_at + i*30min, starts_at + (i+1)*30min)` as real instants).
    pub bucket_basis: String,
    /// Real 30-minute ACTIVE-time slots per stored day. Empty for the org-wide summary.
    pub daily_slots: Vec<DaySlots>,
}

/// One stored day's active time in 30-minute slots.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DaySlots {
    /// The stored day (`YYYY-MM-DD`, in `SummaryDto::time_zone`).
    pub date: String,
    /// The UTC instant (ISO-8601, `Z`) at which slot 0 begins.
    pub starts_at: String,
    /// Active milliseconds per slot (48 on an ordinary UTC day); `null` when this day has no measured slots:
    /// a legacy day, or a reconciled day written before slot support. Never a copy of an hourly value.
    pub active_slots: Option<Vec<i64>>,
    /// "reconciled" or "legacy" — the quality of the day's other figures.
    pub measurement: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRow {
    pub user_id: String,
    pub day: String,
    pub active_ms: i64,
    pub idle_ms: i64,
    pub online_ms: i64,
    pub sessions: i64,
    pub events: i64,
    pub first_seen_at: Option<String>,
    pub last_seen_at: Option<String>,
    pub top_surface: Option<String>,
    pub away_ms: i64,
    pub meeting_ms: i64,
    pub task_active_ms: i64,
    pub measurement: String,
}

// ---------------------------------------------------------------------------------------------
// Stored rows (what `activity_daily` holds)
// ---------------------------------------------------------------------------------------------

/// The deduplicated cursor-primary figures of a reconciled day.
#[derive(Debug, Clone, Default)]
pub struct RecColumns {
    pub active_ms: i64,
    pub idle_ms: i64,
    pub away_ms: i64,
    pub meeting_ms: i64,
    pub task_active_ms: i64,
    pub unknown_ms: i64,
    pub online_ms: i64,
    pub by_source: Map<String, Value>,
    pub by_hour: Map<String, Value>,
    /// `rec_by_slot`; `None` when the column is NULL (reconciled before slot support) or was not selected.
    pub by_slot: Option<Map<String, Value>>,
    pub by_task: Map<String, Value>,
    pub anomalies: Vec<Value>,
}

#[derive(Debug, Clone)]
pub struct DailyRow {
    pub user_id: Option<Uuid>,
    pub day: NaiveDate,
    pub active_ms: i64,
    pub idle_ms: i64,
    pub online_ms: i64,
    pub sessions_count: i64,
    pub events_count: i64,
    pub by_surface: Map<String, Value>,
    pub by_action: Map<String, Value>,
    pub by_hour: Map<String, Value>,
    /// `Some` exactly when `reconciled_at IS NOT NULL`.
    pub rec: Option<RecColumns>,
}

fn int_of(value: &Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|float| float as i64))
        .unwrap_or(0)
}

fn day_string(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

fn bucket_from_row(row: &DailyRow) -> DayBucket {
    let day = day_string(row.day);
    match &row.rec {
        Some(rec) => DayBucket {
            day,
            active_ms: rec.active_ms,
            idle_ms: rec.idle_ms,
            online_ms: rec.online_ms,
            sessions: row.sessions_count,
            events: row.events_count,
            away_ms: rec.away_ms,
            meeting_ms: rec.meeting_ms,
            task_active_ms: rec.task_active_ms,
            unknown_ms: rec.unknown_ms,
            measurement: "reconciled".to_owned(),
        },
        None => DayBucket {
            active_ms: row.active_ms,
            idle_ms: row.idle_ms,
            online_ms: row.online_ms,
            sessions: row.sessions_count,
            events: row.events_count,
            ..DayBucket::new(&day)
        },
    }
}

/// An insertion-ordered `{key: ms}` accumulator (Python `dict`).
#[derive(Default)]
struct Counts(Vec<(String, i64)>);

impl Counts {
    fn add(&mut self, key: &str, value: i64) {
        match self.0.iter_mut().find(|(existing, _)| existing == key) {
            Some((_, total)) => *total += value,
            None => self.0.push((key.to_owned(), value)),
        }
    }
    fn accumulate(&mut self, source: &Map<String, Value>) {
        for (key, value) in source {
            self.add(key, int_of(value));
        }
    }
    /// Sorted by value descending (stable), at most `limit` entries.
    fn top(mut self, limit: usize) -> Vec<(String, i64)> {
        self.0.sort_by_key(|(_, value)| std::cmp::Reverse(*value));
        self.0.truncate(limit);
        self.0
    }
}

fn named(counts: Counts) -> Vec<NamedCount> {
    counts
        .top(12)
        .into_iter()
        .map(|(key, value)| NamedCount {
            label: key.clone(),
            key,
            value_ms: value,
            count: value,
        })
        .collect()
}

/// reconcile.py state -> `SourceShare` field.
fn share_add(share: &mut SourceShare, state: &str, ms: i64) {
    match state {
        "ACTIVE" => share.active_ms += ms,
        "IDLE" => share.idle_ms += ms,
        "AWAY" => share.away_ms += ms,
        "MEETING" => share.meeting_rest_ms += ms,
        "UNKNOWN" | "DISCONNECTED" => share.unknown_ms += ms,
        _ => {}
    }
}

/// A member's `SummaryDto` from already-fetched `activity_daily` rows plus an already-fetched `live`
/// (today's) bucket. Shared by the single-member and org summaries so the two can never compute a
/// member's totals differently.
pub fn summary_from_rollup(
    user_id: &str,
    start: NaiveDate,
    end: NaiveDate,
    rows: &[DailyRow],
    live: Option<DayBucket>,
    apps: Vec<NamedCount>,
) -> SummaryDto {
    summary_with_slots(user_id, start, end, rows, live, apps, false)
}

/// `summary_from_rollup`, optionally carrying each day's real 30-minute slots (`daily_slots`). Only the
/// single-member summary asks for them; the org-wide summary needs totals only.
pub fn summary_with_slots(
    user_id: &str,
    start: NaiveDate,
    end: NaiveDate,
    rows: &[DailyRow],
    live: Option<DayBucket>,
    apps: Vec<NamedCount>,
    with_slots: bool,
) -> SummaryDto {
    let mut days: Vec<DayBucket> = rows.iter().map(bucket_from_row).collect();
    let (mut by_surface, mut by_action, mut by_task) =
        (Counts::default(), Counts::default(), Counts::default());
    let mut shares: Vec<SourceShare> = Vec::new();
    // code -> (level, days, value), insertion ordered.
    let mut flags: Vec<(String, String, i64, i64)> = Vec::new();
    let mut hourly = vec![vec![0_i64; 24]; 7];
    for row in rows {
        by_surface.accumulate(&row.by_surface);
        by_action.accumulate(&row.by_action);
        let weekday = row.day.weekday().num_days_from_monday() as usize; // Monday = 0
        // A reconciled day's heatmap is ACTIVE time by hour; a legacy day's is the sum of every span's
        // duration (which mixes idle and overlapping spans).
        let by_hour = row.rec.as_ref().map_or(&row.by_hour, |rec| &rec.by_hour);
        for (hour, ms) in by_hour {
            // `str(hour).isdigit() and 0 <= int(hour) < 24`
            if !hour.is_empty()
                && hour.chars().all(|c| c.is_ascii_digit())
                && let Ok(index) = hour.parse::<usize>()
                && index < 24
            {
                hourly[weekday][index] += int_of(ms);
            }
        }
        if let Some(rec) = &row.rec {
            for anomaly in &rec.anomalies {
                let code = anomaly
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let value = anomaly.get("value").map_or(0, int_of);
                let review = anomaly.get("level").and_then(Value::as_str) == Some("review");
                match flags.iter_mut().find(|flag| flag.0 == code) {
                    Some(flag) => {
                        flag.2 += 1;
                        flag.3 = flag.3.max(value);
                        if review {
                            flag.1 = "review".to_owned();
                        }
                    }
                    None => flags.push((
                        code.to_owned(),
                        if review { "review" } else { "info" }.to_owned(),
                        1,
                        value,
                    )),
                }
            }
            by_task.accumulate(&rec.by_task);
            for (source, per_state) in &rec.by_source {
                let position = match shares.iter().position(|share| share.source == *source) {
                    Some(position) => position,
                    None => {
                        shares.push(SourceShare::new(source));
                        shares.len() - 1
                    }
                };
                if let Value::Object(states) = per_state {
                    for (state, ms) in states {
                        share_add(&mut shares[position], state, int_of(ms));
                    }
                }
            }
        } else {
            let position = match shares
                .iter()
                .position(|share| share.source == "legacy_unreconciled")
            {
                Some(position) => position,
                None => {
                    shares.push(SourceShare::new("legacy_unreconciled"));
                    shares.len() - 1
                }
            };
            shares[position].active_ms += row.active_ms;
            shares[position].idle_ms += row.idle_ms;
        }
    }

    if let Some(live) = live {
        let existing = days.iter().position(|day| day.day == live.day);
        match existing {
            Some(index)
                if days[index].measurement == "reconciled" && live.measurement != "reconciled" =>
            {
                // Today already has a reconciled row (the roller refreshes it every few minutes). The live
                // bucket is the LEGACY computation: it must not replace the better number, but its fresher
                // session/event counts may.
                days[index].sessions = live.sessions;
                days[index].events = live.events;
            }
            _ => {
                days.retain(|day| day.day != live.day);
                days.push(live);
                days.sort_by(|a, b| a.day.cmp(&b.day));
            }
        }
    }

    let reconciled: Vec<&DayBucket> = days
        .iter()
        .filter(|day| day.measurement == "reconciled")
        .collect();
    let measurement = if reconciled.is_empty() {
        "legacy"
    } else if reconciled.len() == days.len() {
        "reconciled"
    } else {
        "mixed"
    };
    let total_unattributed: i64 = reconciled
        .iter()
        .map(|day| (day.active_ms - day.task_active_ms).max(0))
        .sum();
    shares.sort_by_key(|share| std::cmp::Reverse(share.active_ms + share.idle_ms + share.away_ms));
    flags.sort_by_key(|(_, level, days, _)| (level != "review", std::cmp::Reverse(*days)));
    let by_task_top = by_task.top(12);
    SummaryDto {
        user_id: user_id.to_owned(),
        from: day_string(start),
        to: day_string(end),
        total_active_ms: days.iter().map(|d| d.active_ms).sum(),
        total_idle_ms: days.iter().map(|d| d.idle_ms).sum(),
        total_online_ms: days.iter().map(|d| d.online_ms).sum(),
        sessions: days.iter().map(|d| d.sessions).sum(),
        events: days.iter().map(|d| d.events).sum(),
        total_away_ms: days.iter().map(|d| d.away_ms).sum(),
        total_meeting_ms: days.iter().map(|d| d.meeting_ms).sum(),
        total_task_active_ms: days.iter().map(|d| d.task_active_ms).sum(),
        total_unattributed_active_ms: total_unattributed,
        total_unknown_ms: days.iter().map(|d| d.unknown_ms).sum(),
        measurement: measurement.to_owned(),
        source_breakdown: shares,
        anomalies: flags
            .into_iter()
            .map(|(code, level, days, value)| AnomalyIndicator {
                code,
                level,
                days,
                value,
            })
            .collect(),
        by_task: by_task_top
            .into_iter()
            .map(|(key, value)| NamedCount {
                key,
                label: String::new(),
                value_ms: value,
                count: value,
            })
            .collect(),
        days,
        by_surface: named(by_surface),
        by_action: named(by_action),
        top_apps: apps,
        hourly,
        time_zone: "UTC".to_owned(),
        bucket_size_minutes: SLOT_MINUTES,
        bucket_basis: "UTC".to_owned(),
        daily_slots: if with_slots {
            daily_slots(rows)
        } else {
            Vec::new()
        },
    }
}

const SLOT_MINUTES: i64 = 30;
/// The most slots a stored day can hold (a 25-hour local day in a non-UTC rollup zone).
const MAX_SLOTS: usize = 50;

/// The sparse `{"<slot>": ms}` map as a dense vector, at least a day long. Keys that are not slot numbers
/// and negative values are ignored; a slot past `MAX_SLOTS` is dropped.
fn dense_slots(sparse: &Map<String, Value>) -> Vec<i64> {
    let mut dense = vec![0_i64; crate::reconcile::SLOTS_PER_DAY];
    for (key, ms) in sparse {
        if !key.is_empty()
            && key.chars().all(|c| c.is_ascii_digit())
            && let Ok(index) = key.parse::<usize>()
            && index < MAX_SLOTS
        {
            if dense.len() <= index {
                dense.resize(index + 1, 0);
            }
            dense[index] += int_of(ms).max(0);
        }
    }
    dense
}

/// One entry per stored day, in day order. `active_slots` is `None` — never a guess — for a legacy day and
/// for a reconciled day whose `rec_by_slot` is NULL (written before slot support).
fn daily_slots(rows: &[DailyRow]) -> Vec<DaySlots> {
    let mut out: Vec<DaySlots> = rows
        .iter()
        .map(|row| {
            let (window_start, _) = day_window(row.day, &UtcZone);
            DaySlots {
                date: day_string(row.day),
                starts_at: chrono::DateTime::from_timestamp_millis(window_start)
                    .map(|instant| instant.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
                    .unwrap_or_default(),
                active_slots: row
                    .rec
                    .as_ref()
                    .and_then(|rec| rec.by_slot.as_ref())
                    .map(dense_slots),
                measurement: if row.rec.is_some() {
                    "reconciled"
                } else {
                    "legacy"
                }
                .to_owned(),
            }
        })
        .collect();
    out.sort_by(|a, b| a.date.cmp(&b.date));
    out
}

const SUMMED: usize = 9;

/// The org-wide per-day totals: each day summed across members. A day is only "reconciled" if every
/// member's was; one legacy member means the total mixes two bases.
pub fn merge_days(members: &[SummaryDto]) -> Vec<DayBucket> {
    let mut sums: std::collections::BTreeMap<String, ([i64; SUMMED], Vec<String>)> =
        Default::default();
    for member in members {
        for day in &member.days {
            let entry = sums
                .entry(day.day.clone())
                .or_insert(([0; SUMMED], Vec::new()));
            let values = [
                day.active_ms,
                day.idle_ms,
                day.online_ms,
                day.sessions,
                day.events,
                day.away_ms,
                day.meeting_ms,
                day.task_active_ms,
                day.unknown_ms,
            ];
            for (slot, value) in entry.0.iter_mut().zip(values) {
                *slot += value;
            }
            if !entry.1.contains(&day.measurement) {
                entry.1.push(day.measurement.clone());
            }
        }
    }
    sums.into_iter()
        .map(|(day, (v, kinds))| DayBucket {
            day,
            active_ms: v[0],
            idle_ms: v[1],
            online_ms: v[2],
            sessions: v[3],
            events: v[4],
            away_ms: v[5],
            meeting_ms: v[6],
            task_active_ms: v[7],
            unknown_ms: v[8],
            measurement: if kinds.len() == 1 {
                kinds[0].clone()
            } else {
                "mixed".to_owned()
            },
        })
        .collect()
}

/// The reduced member shape the org grid reads: totals and the org-wide `days`, never a member's own
/// per-day cursor-primary buckets, source breakdown or per-task split (serialising those for every
/// member-day roughly doubled the response). Exactly the legacy `response_model_exclude`.
pub fn slim_member(member: &SummaryDto) -> Value {
    let mut value = serde_json::to_value(member).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.remove("sourceBreakdown");
        map.remove("byTask");
        if let Some(Value::Array(days)) = map.get_mut("days") {
            for day in days {
                if let Value::Object(day) = day {
                    for field in [
                        "awayMs",
                        "meetingMs",
                        "taskActiveMs",
                        "unknownMs",
                        "measurement",
                    ] {
                        day.remove(field);
                    }
                }
            }
        }
    }
    value
}

/// `_top_key`: the key with the largest value (the first on a tie), or `None` for an empty object.
fn top_key(blob: &Map<String, Value>) -> Option<String> {
    let mut best: Option<(&String, i64)> = None;
    for (key, value) in blob {
        let value = int_of(value);
        if best.is_none_or(|(_, current)| value > current) {
            best = Some((key, value));
        }
    }
    best.map(|(key, _)| key.clone())
}

// ---------------------------------------------------------------------------------------------
// Date helpers
// ---------------------------------------------------------------------------------------------

/// Today in the rollup zone (UTC only until D-T1).
pub fn today() -> NaiveDate {
    Utc::now().date_naive()
}

/// `datetime.fromisoformat(value.replace("Z", "+00:00")).date()`: the calendar date written in the string,
/// whatever offset follows it. Only `YYYY-MM-DD` with an optional `T`/space time part is accepted.
fn parse_day(value: Option<&str>) -> Option<NaiveDate> {
    let text = value.filter(|text| !text.is_empty())?;
    let head = text.get(..10)?;
    let rest = &text[10..];
    if !(rest.is_empty() || rest.starts_with('T') || rest.starts_with(' ')) {
        return None;
    }
    NaiveDate::parse_from_str(head, "%Y-%m-%d").ok()
}

/// The range, defaulting to the last 30 days and bounding its width.
pub fn range(from: Option<&str>, to: Option<&str>, today: NaiveDate) -> (NaiveDate, NaiveDate) {
    let end = parse_day(to).unwrap_or(today);
    let mut start =
        parse_day(from).unwrap_or_else(|| end.checked_sub_days(Days::new(29)).unwrap_or(end));
    let mut end = end;
    if start > end {
        std::mem::swap(&mut start, &mut end);
    }
    if (end - start).num_days() > MAX_RANGE_DAYS {
        start = end
            .checked_sub_days(Days::new(MAX_RANGE_DAYS as u64))
            .unwrap_or(start);
    }
    (start, end)
}

/// Who is allowed to read whose activity: every member reads their own record, only an org_admin reads
/// someone else's. The ENTIRE enforcement point of the transparency model; the id is returned as given
/// (a non-UUID reaches PostgreSQL and fails there, HTTP 500, as in the legacy service).
pub fn resolve_subject(principal: &Principal, user_id: Option<&str>) -> Result<String, ApiError> {
    match user_id {
        None | Some("" | "me") => Ok(principal.user_id.clone()),
        Some(id) if id == principal.user_id => Ok(principal.user_id.clone()),
        Some(id) => {
            if principal.roles.iter().any(|role| role == "org_admin") {
                Ok(id.to_owned())
            } else {
                Err(ApiError::new(403, "you can only view your own activity"))
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Database helpers
// ---------------------------------------------------------------------------------------------

fn db_error(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(context, error = %error, "telemetry analytics database operation failed");
    ApiError::internal()
}

fn json_map(text: Option<String>) -> Map<String, Value> {
    text.and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| match value {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default()
}

const DAILY_COLUMNS: &str = "to_char(day, 'YYYY-MM-DD') AS day_text, active_ms::bigint AS active_ms, \
    idle_ms::bigint AS idle_ms, online_ms::bigint AS online_ms, sessions_count::bigint AS sessions_count, \
    events_count::bigint AS events_count, by_surface::text AS by_surface, by_action::text AS by_action, \
    by_hour::text AS by_hour, rec_active_ms::bigint AS rec_active_ms, rec_idle_ms::bigint AS rec_idle_ms, \
    rec_away_ms::bigint AS rec_away_ms, rec_meeting_ms::bigint AS rec_meeting_ms, \
    rec_task_active_ms::bigint AS rec_task_active_ms, rec_unknown_ms::bigint AS rec_unknown_ms, \
    rec_online_ms::bigint AS rec_online_ms, {REC_JSON} rec_by_hour::text AS rec_by_hour, {REC_SLOT} \
    rec_anomalies::text AS rec_anomalies, (reconciled_at IS NOT NULL) AS reconciled";

fn daily_columns(org_level: bool) -> String {
    // The org-wide read serves member TOTALS; per-member source and task breakdowns belong to the member
    // view, so they are not fetched (or parsed) for every person.
    let rec_json = if org_level {
        "NULL::text AS rec_by_source, NULL::text AS rec_by_task,"
    } else {
        "rec_by_source::text AS rec_by_source, rec_by_task::text AS rec_by_task,"
    };
    // Only the single-member view draws a heatmap; the org-wide read never fetches the slots.
    let rec_slot = if org_level {
        "NULL::text AS rec_by_slot,"
    } else {
        "rec_by_slot::text AS rec_by_slot,"
    };
    DAILY_COLUMNS
        .replace("{REC_JSON}", rec_json)
        .replace("{REC_SLOT}", rec_slot)
}

fn daily_from_row(row: &sqlx::postgres::PgRow, with_user: bool) -> Result<DailyRow, ApiError> {
    let read = |error: sqlx::Error| db_error("read activity_daily row", error);
    let day_text: String = row.try_get("day_text").map_err(read)?;
    let day = NaiveDate::parse_from_str(&day_text, "%Y-%m-%d")
        .map_err(|error| db_error("parse activity_daily day", error))?;
    let reconciled: bool = row.try_get("reconciled").map_err(read)?;
    let opt = |name: &str| -> Result<i64, ApiError> {
        Ok(row
            .try_get::<Option<i64>, _>(name)
            .map_err(read)?
            .unwrap_or(0))
    };
    let rec = if reconciled {
        let anomalies: Option<String> = row.try_get("rec_anomalies").map_err(read)?;
        Some(RecColumns {
            active_ms: opt("rec_active_ms")?,
            idle_ms: opt("rec_idle_ms")?,
            away_ms: opt("rec_away_ms")?,
            meeting_ms: opt("rec_meeting_ms")?,
            task_active_ms: opt("rec_task_active_ms")?,
            unknown_ms: opt("rec_unknown_ms")?,
            online_ms: opt("rec_online_ms")?,
            by_source: json_map(row.try_get("rec_by_source").map_err(read)?),
            by_hour: json_map(row.try_get("rec_by_hour").map_err(read)?),
            by_slot: row
                .try_get::<Option<String>, _>("rec_by_slot")
                .map_err(read)?
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .and_then(|value| match value {
                    Value::Object(map) => Some(map),
                    _ => None,
                }),
            by_task: json_map(row.try_get("rec_by_task").map_err(read)?),
            anomalies: anomalies
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .and_then(|value| match value {
                    Value::Array(items) => Some(items),
                    _ => None,
                })
                .unwrap_or_default(),
        })
    } else {
        None
    };
    Ok(DailyRow {
        user_id: if with_user {
            Some(row.try_get("user_id").map_err(read)?)
        } else {
            None
        },
        day,
        active_ms: opt("active_ms")?,
        idle_ms: opt("idle_ms")?,
        online_ms: opt("online_ms")?,
        sessions_count: opt("sessions_count")?,
        events_count: opt("events_count")?,
        by_surface: json_map(row.try_get("by_surface").map_err(read)?),
        by_action: json_map(row.try_get("by_action").map_err(read)?),
        by_hour: json_map(row.try_get("by_hour").map_err(read)?),
        rec,
    })
}

fn ms_ts(param: &str) -> String {
    format!("to_timestamp(CAST({param} AS double precision) / 1000.0)")
}

/// Today's live session totals per user: sessions overlapping the window, their counters prorated by how
/// much of each session fell inside it.
fn live_session_sql() -> String {
    format!(
        "WITH spans AS ( \
            SELECT user_id, active_ms, idle_ms, \
                   GREATEST(EXTRACT(EPOCH FROM (LEAST(COALESCE(ended_at, now()), {end}) \
                                                - GREATEST(started_at, {start}))) * 1000, 0) AS day_online_ms, \
                   GREATEST(EXTRACT(EPOCH FROM (COALESCE(ended_at, now()) - started_at)) * 1000, 1) AS total_online_ms \
              FROM user_sessions \
             WHERE org_id = $1 AND user_id = ANY($2) AND started_at < {end} \
               AND COALESCE(ended_at, now()) >= {start}) \
         SELECT user_id, COALESCE(SUM(active_ms * day_online_ms / total_online_ms), 0)::bigint AS a, \
                COALESCE(SUM(idle_ms * day_online_ms / total_online_ms), 0)::bigint AS i, \
                COUNT(*)::bigint AS n, COALESCE(SUM(day_online_ms), 0)::bigint AS o \
           FROM spans GROUP BY user_id",
        start = ms_ts("$3"),
        end = ms_ts("$4"),
    )
}

/// Batched live totals for today: a user only gets an entry when at least one session or event matched.
pub async fn today_live_batch(
    tx: &mut Tx,
    zone: &dyn ZoneRules,
    org: Uuid,
    users: &[Uuid],
    today: NaiveDate,
) -> Result<std::collections::HashMap<Uuid, DayBucket>, ApiError> {
    let mut live = std::collections::HashMap::new();
    if users.is_empty() {
        return Ok(live);
    }
    let (start, end) = day_window(today, zone);
    let read = |error: sqlx::Error| db_error("read live totals", error);
    let sessions = sqlx::query(&live_session_sql())
        .bind(org)
        .bind(users)
        .bind(start)
        .bind(end)
        .fetch_all(tx.conn())
        .await
        .map_err(read)?;
    let events = sqlx::query_as::<_, (Uuid, i64)>(&format!(
        "SELECT user_id, COUNT(*)::bigint FROM activity_events \
          WHERE org_id = $1 AND user_id = ANY($2) AND occurred_at >= {s} AND occurred_at < {e} \
          GROUP BY user_id",
        s = ms_ts("$3"),
        e = ms_ts("$4"),
    ))
    .bind(org)
    .bind(users)
    .bind(start)
    .bind(end)
    .fetch_all(tx.conn())
    .await
    .map_err(read)?;
    let events: std::collections::HashMap<Uuid, i64> = events.into_iter().collect();
    let day = day_string(today);
    for row in sessions {
        let user: Uuid = row.try_get("user_id").map_err(read)?;
        live.insert(
            user,
            DayBucket {
                active_ms: row.try_get("a").map_err(read)?,
                idle_ms: row.try_get("i").map_err(read)?,
                online_ms: row.try_get("o").map_err(read)?,
                sessions: row.try_get("n").map_err(read)?,
                events: events.get(&user).copied().unwrap_or(0),
                ..DayBucket::new(&day)
            },
        );
    }
    for (user, count) in events {
        live.entry(user).or_insert_with(|| DayBucket {
            events: count,
            ..DayBucket::new(&day)
        });
    }
    Ok(live)
}

/// The member's most-used desktop applications over `[start, end]`, straight from the `app.focus` spans the
/// desktop beacons write (the same rows the Outside Activity timeline lists), so the two views can never
/// disagree. Grouped case-insensitively (`EXCEL.EXE` and `excel.exe` are one application); BlissWork's own
/// window is in-app time and is left out.
async fn top_apps(
    tx: &mut Tx,
    zone: &dyn ZoneRules,
    org: Uuid,
    user: Uuid,
    start: NaiveDate,
    end: NaiveDate,
    in_app: &[String],
) -> Result<Vec<NamedCount>, ApiError> {
    let (day_start, _) = day_window(start, zone);
    let (_, day_end) = day_window(end, zone);
    let rows = sqlx::query(&format!(
        "SELECT lower(target_id) AS k, MAX(target_id) AS label, \
                COALESCE(SUM(duration_ms), 0)::bigint AS ms, COUNT(*)::bigint AS n \
           FROM activity_events \
          WHERE org_id = $1 AND user_id = $2 AND occurred_at >= {s} AND occurred_at < {e} \
            AND action = 'app.focus' AND target_kind = 'app' AND target_id IS NOT NULL \
            AND lower(target_id) <> ALL(CAST($5 AS text[])) \
          GROUP BY lower(target_id) ORDER BY ms DESC, k LIMIT 10",
        s = ms_ts("$3"),
        e = ms_ts("$4"),
    ))
    .bind(org)
    .bind(user)
    .bind(day_start)
    .bind(day_end)
    .bind(in_app)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| db_error("list top apps", error))?;
    let read = |error: sqlx::Error| db_error("read top apps", error);
    rows.iter()
        .map(|row| {
            Ok(NamedCount {
                key: row.try_get("k").map_err(read)?,
                label: row.try_get("label").map_err(read)?,
                value_ms: row.try_get("ms").map_err(read)?,
                count: row.try_get("n").map_err(read)?,
            })
        })
        .collect()
}

/// A member's summary: the rollup rows, today topped up live (and reconciled from stored intervals when
/// there are any), the top applications.
#[allow(
    clippy::too_many_arguments,
    reason = "mirrors the legacy Go signature; a parameter struct is a refactor for after parity validation"
)]
pub async fn member_summary_for(
    db: &Db,
    state_zone: &dyn ZoneRules,
    store: &StoreSettings,
    in_app: &[String],
    org: Uuid,
    user_text: &str,
    start: NaiveDate,
    end: NaiveDate,
    today: NaiveDate,
) -> Result<SummaryDto, ApiError> {
    // An unparsable id reaches PostgreSQL in the legacy service and fails there (HTTP 500).
    let user = Uuid::parse_str(user_text).map_err(|error| {
        tracing::error!(error = %error, "member summary for a non-UUID user id");
        ApiError::internal()
    })?;
    let mut tx = db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(|error| db_error("begin member summary", error))?;
    let sql = format!(
        "SELECT {} FROM activity_daily \
          WHERE org_id = $1 AND user_id = $2 AND day BETWEEN CAST($3 AS date) AND CAST($4 AS date) \
          ORDER BY day",
        daily_columns(false)
    );
    let fetched = sqlx::query(&sql)
        .bind(org)
        .bind(user)
        .bind(day_string(start))
        .bind(day_string(end))
        .fetch_all(tx.conn())
        .await
        .map_err(|error| db_error("read member daily rows", error))?;
    let mut rows = fetched
        .iter()
        .map(|row| daily_from_row(row, false))
        .collect::<Result<Vec<_>, _>>()?;

    let mut live = None;
    if start <= today && today <= end {
        live = today_live_batch(&mut tx, state_zone, org, &[user], today)
            .await?
            .remove(&user);
        // Today is not rolled up yet (the roller trails by up to its interval), so for ONE member it is
        // reconciled live from the stored intervals and substituted as a row. With no intervals today
        // nothing changes and today keeps reading its legacy numbers.
        if let Some(totals) =
            reconcile_user_day(&mut tx, state_zone, store, org, user, today).await?
        {
            let stored = rows.iter().find(|row| row.day == today).cloned();
            let base = stored.unwrap_or(DailyRow {
                user_id: None,
                day: today,
                active_ms: 0,
                idle_ms: 0,
                online_ms: 0,
                sessions_count: 0,
                events_count: 0,
                by_surface: Map::new(),
                by_action: Map::new(),
                by_hour: Map::new(),
                rec: None,
            });
            let row = DailyRow {
                sessions_count: live
                    .as_ref()
                    .map_or(base.sessions_count, |bucket| bucket.sessions),
                events_count: live
                    .as_ref()
                    .map_or(base.events_count, |bucket| bucket.events),
                rec: Some(rec_from_totals(&totals)),
                ..base
            };
            rows.retain(|existing| existing.day != today);
            rows.push(row);
            live = None;
        }
    }
    let apps = top_apps(&mut tx, state_zone, org, user, start, end, in_app).await?;
    tx.commit()
        .await
        .map_err(|error| db_error("commit member summary", error))?;
    Ok(summary_with_slots(
        user_text, start, end, &rows, live, apps, true,
    ))
}

fn rec_from_totals(totals: &Totals) -> RecColumns {
    let by_hour: Map<String, Value> = totals
        .by_hour
        .iter()
        .enumerate()
        .filter(|(_, ms)| **ms != 0)
        .map(|(hour, ms)| (hour.to_string(), json!(ms)))
        .collect();
    RecColumns {
        active_ms: totals.active_ms,
        idle_ms: totals.idle_ms,
        away_ms: totals.away_ms,
        meeting_ms: totals.meeting_ms,
        task_active_ms: totals.task_active_ms,
        unknown_ms: totals.unknown_ms,
        online_ms: online_ms(totals),
        by_source: json!(totals.by_source)
            .as_object()
            .cloned()
            .unwrap_or_default(),
        by_hour,
        by_slot: crate::reconcile_store::slots_json(totals)
            .as_object()
            .cloned(),
        by_task: totals
            .by_task
            .iter()
            .map(|(task, ms)| (task.clone(), json!(ms)))
            .collect(),
        anomalies: totals.anomalies.clone(),
    }
}

/// Every member's totals over the range. The member set is NOT just `activity_daily` (only the nightly
/// rollup writes it, so anyone whose activity is entirely from TODAY has no row yet and would be missing
/// from the grid): today's live sources are unioned in when the range reaches today.
pub async fn org_summary_for(
    db: &Db,
    zone: &dyn ZoneRules,
    org: Uuid,
    start: NaiveDate,
    end: NaiveDate,
    today: NaiveDate,
) -> Result<(Vec<SummaryDto>, Vec<DayBucket>), ApiError> {
    let mut tx = db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(|error| db_error("begin org summary", error))?;
    let reaches_today = start <= today && today <= end;
    let mut sql = String::from(
        "SELECT DISTINCT user_id FROM activity_daily \
          WHERE org_id = $1 AND day BETWEEN CAST($2 AS date) AND CAST($3 AS date)",
    );
    if reaches_today {
        sql.push_str(&format!(
            " UNION SELECT DISTINCT user_id FROM user_sessions \
              WHERE org_id = $1 AND started_at < {te} AND COALESCE(ended_at, now()) >= {ts} \
              UNION SELECT DISTINCT user_id FROM activity_events \
              WHERE org_id = $1 AND occurred_at >= {ts}",
            ts = ms_ts("$4"),
            te = ms_ts("$5"),
        ));
    }
    let (today_start, today_end) = day_window(today, zone);
    let mut query = sqlx::query_scalar::<_, Uuid>(&sql)
        .bind(org)
        .bind(day_string(start))
        .bind(day_string(end));
    if reaches_today {
        query = query.bind(today_start).bind(today_end);
    }
    let users = query
        .fetch_all(tx.conn())
        .await
        .map_err(|error| db_error("list org members", error))?;

    // Batched, not one summary per member: every member's rows in ONE query, today's live totals in two.
    let mut by_user: std::collections::HashMap<Uuid, Vec<DailyRow>> = Default::default();
    if !users.is_empty() {
        let sql = format!(
            "SELECT user_id, {} FROM activity_daily \
              WHERE org_id = $1 AND user_id = ANY($2) AND day BETWEEN CAST($3 AS date) AND CAST($4 AS date) \
              ORDER BY user_id, day",
            daily_columns(true)
        );
        let fetched = sqlx::query(&sql)
            .bind(org)
            .bind(&users[..])
            .bind(day_string(start))
            .bind(day_string(end))
            .fetch_all(tx.conn())
            .await
            .map_err(|error| db_error("read org daily rows", error))?;
        for row in &fetched {
            let parsed = daily_from_row(row, true)?;
            if let Some(user) = parsed.user_id {
                by_user.entry(user).or_default().push(parsed);
            }
        }
    }
    let mut live = if reaches_today {
        today_live_batch(&mut tx, zone, org, &users, today).await?
    } else {
        Default::default()
    };
    tx.commit()
        .await
        .map_err(|error| db_error("commit org summary", error))?;
    let members: Vec<SummaryDto> = users
        .iter()
        .map(|user| {
            let rows = by_user.remove(user).unwrap_or_default();
            summary_from_rollup(
                &user.to_string(),
                start,
                end,
                &rows,
                live.remove(user),
                Vec::new(),
            )
        })
        .collect();
    let days = merge_days(&members);
    Ok((members, days))
}

/// Flat per-member-per-day rollup rows (not raw events: a year of raw activity is millions of rows).
pub async fn export_rows(
    db: &Db,
    org: Uuid,
    subject: Option<Uuid>,
    start: NaiveDate,
    end: NaiveDate,
) -> Result<Vec<ExportRow>, ApiError> {
    let mut tx = db
        .begin(Tenant::new(OrgId::new(org)))
        .await
        .map_err(|error| db_error("begin export", error))?;
    let rows = sqlx::query(
        "SELECT d.user_id, to_char(d.day, 'YYYY-MM-DD') AS day_text, d.active_ms::bigint AS active_ms, \
                d.idle_ms::bigint AS idle_ms, d.online_ms::bigint AS online_ms, \
                d.sessions_count::bigint AS sessions_count, d.events_count::bigint AS events_count, \
                to_char(d.first_seen_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS first_seen, \
                to_char(d.last_seen_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS last_seen, \
                d.by_surface::text AS by_surface, d.rec_active_ms::bigint AS rec_active_ms, \
                d.rec_idle_ms::bigint AS rec_idle_ms, d.rec_away_ms::bigint AS rec_away_ms, \
                d.rec_meeting_ms::bigint AS rec_meeting_ms, \
                d.rec_task_active_ms::bigint AS rec_task_active_ms, \
                d.rec_online_ms::bigint AS rec_online_ms, (d.reconciled_at IS NOT NULL) AS reconciled \
           FROM activity_daily d \
          WHERE d.org_id = $1 AND d.day BETWEEN CAST($2 AS date) AND CAST($3 AS date) \
            AND (CAST($4 AS uuid) IS NULL OR d.user_id = CAST($4 AS uuid)) \
          ORDER BY d.day DESC, d.user_id LIMIT $5",
    )
    .bind(org)
    .bind(day_string(start))
    .bind(day_string(end))
    .bind(subject)
    .bind(MAX_EXPORT_ROWS)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| db_error("export daily rows", error))?;
    tx.commit()
        .await
        .map_err(|error| db_error("commit export", error))?;
    let read = |error: sqlx::Error| db_error("read export row", error);
    rows.iter()
        .map(|row| {
            let reconciled: bool = row.try_get("reconciled").map_err(read)?;
            let value = |name: &str| -> Result<i64, ApiError> {
                Ok(row
                    .try_get::<Option<i64>, _>(name)
                    .map_err(read)?
                    .unwrap_or(0))
            };
            // A reconciled day exports its deduplicated figures; any other day exports the legacy counters
            // exactly as recorded. `measurement` says which.
            let pick = |rec: &str, legacy: &str| -> Result<i64, ApiError> {
                if reconciled {
                    value(rec)
                } else {
                    value(legacy)
                }
            };
            Ok(ExportRow {
                user_id: row.try_get::<Uuid, _>("user_id").map_err(read)?.to_string(),
                day: row.try_get("day_text").map_err(read)?,
                active_ms: pick("rec_active_ms", "active_ms")?,
                idle_ms: pick("rec_idle_ms", "idle_ms")?,
                online_ms: pick("rec_online_ms", "online_ms")?,
                sessions: value("sessions_count")?,
                events: value("events_count")?,
                first_seen_at: row.try_get("first_seen").map_err(read)?,
                last_seen_at: row.try_get("last_seen").map_err(read)?,
                top_surface: top_key(&json_map(row.try_get("by_surface").map_err(read)?)),
                away_ms: if reconciled { value("rec_away_ms")? } else { 0 },
                meeting_ms: if reconciled {
                    value("rec_meeting_ms")?
                } else {
                    0
                },
                task_active_ms: if reconciled {
                    value("rec_task_active_ms")?
                } else {
                    0
                },
                measurement: if reconciled { "reconciled" } else { "legacy" }.to_owned(),
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------------------------

fn query_value<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

pub async fn member_summary_route(
    State(state): State<ApiState>,
    Path(user_id): Path<String>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<SummaryDto>, ApiError> {
    let principal = authenticate(&state, &headers, "GET").await?;
    let subject = resolve_subject(&principal, Some(&user_id))?;
    let today = today();
    let (start, end) = range(
        query_value(&params, "from"),
        query_value(&params, "to"),
        today,
    );
    let org = parse_claim(&principal.org_id)?;
    member_summary_for(
        &state.db,
        &UtcZone,
        &state.store,
        &state.in_app_executables,
        org,
        &subject,
        start,
        end,
        today,
    )
    .await
    .map(Json)
}

pub async fn org_summary_route(
    State(state): State<ApiState>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let principal = authenticate(&state, &headers, "GET").await?;
    require_admin(&principal)?;
    let today = today();
    let (start, end) = range(
        query_value(&params, "from"),
        query_value(&params, "to"),
        today,
    );
    let org = parse_claim(&principal.org_id)?;
    let (members, days) = org_summary_for(&state.db, &UtcZone, org, start, end, today).await?;
    Ok(Json(json!({
        "from": day_string(start),
        "to": day_string(end),
        "members": members.iter().map(slim_member).collect::<Vec<_>>(),
        "days": days,
    })))
}

pub async fn export_route(
    State(state): State<ApiState>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<Vec<ExportRow>>, ApiError> {
    let principal = authenticate(&state, &headers, "GET").await?;
    // `scope: str = Query(default="member", pattern="^(member|org)$")`
    let scope = query_value(&params, "scope").unwrap_or("member");
    if scope != "member" && scope != "org" {
        let mut ctx = Map::new();
        ctx.insert("pattern".to_owned(), json!("^(member|org)$"));
        return Err(ApiError::validation(&[FieldError::new(
            "string_pattern_mismatch",
            vec![Loc::from("query"), Loc::from("scope")],
            "String should match pattern '^(member|org)$'",
            json!(scope),
        )
        .with_ctx(ctx)]));
    }
    // slowapi `10/minute` (decorator: after authentication and query validation, before `_range` and the role check).
    state
        .enforce_route_limit(
            "GET",
            "/telemetry/export",
            &principal.user_id,
            crate::ratelimit::EXPORT_PER_MINUTE,
        )
        .await?;
    let today = today();
    let (start, end) = range(
        query_value(&params, "from"),
        query_value(&params, "to"),
        today,
    );
    let subject = if scope == "org" {
        require_admin(&principal)?;
        None
    } else {
        let id = resolve_subject(&principal, query_value(&params, "userId"))?;
        Some(Uuid::parse_str(&id).map_err(|error| {
            tracing::error!(error = %error, "export for a non-UUID user id");
            ApiError::internal()
        })?)
    };
    let org = parse_claim(&principal.org_id)?;
    export_rows(&state.db, org, subject, start, end)
        .await
        .map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    fn legacy(day: &str, active: i64) -> DailyRow {
        DailyRow {
            user_id: None,
            day: d(day),
            active_ms: active,
            idle_ms: 10,
            online_ms: active + 10,
            sessions_count: 2,
            events_count: 5,
            by_surface: json!({"chat": 7, "tasks": 9}).as_object().cloned().unwrap(),
            by_action: json!({"page.view": 3}).as_object().cloned().unwrap(),
            by_hour: json!({"9": 100, "25": 1, "x": 2})
                .as_object()
                .cloned()
                .unwrap(),
            rec: None,
        }
    }

    fn reconciled(day: &str, active: i64) -> DailyRow {
        DailyRow {
            rec: Some(RecColumns {
                active_ms: active,
                idle_ms: 20,
                away_ms: 30,
                meeting_ms: 40,
                task_active_ms: 50,
                unknown_ms: 60,
                online_ms: active + 110,
                by_source: json!({"cursor_primary": {"ACTIVE": active, "IDLE": 20, "AWAY": 30, "MEETING": 5, "DISCONNECTED": 7}})
                    .as_object().cloned().unwrap(),
                by_hour: json!({"14": active}).as_object().cloned().unwrap(),
                by_slot: None,
                by_task: json!({"task-a": 50, "task-b": 70}).as_object().cloned().unwrap(),
                anomalies: vec![json!({"code": "many_devices", "level": "info", "value": 6})],
            }),
            ..legacy(day, 999)
        }
    }

    #[test]
    fn a_legacy_range_reads_the_counters_and_labels_the_source() {
        // 2026-11-16 is a Monday.
        let summary = summary_from_rollup(
            "u1",
            d("2026-11-16"),
            d("2026-11-17"),
            &[legacy("2026-11-16", 1000), legacy("2026-11-17", 500)],
            None,
            vec![],
        );
        assert_eq!(
            (
                summary.total_active_ms,
                summary.total_idle_ms,
                summary.total_online_ms
            ),
            (1500, 20, 1520)
        );
        assert_eq!(
            (
                summary.measurement.as_str(),
                summary.sessions,
                summary.events
            ),
            ("legacy", 4, 10)
        );
        assert_eq!(summary.source_breakdown.len(), 1);
        assert_eq!(summary.source_breakdown[0].source, "legacy_unreconciled");
        assert_eq!(
            summary.hourly[0][9], 100,
            "Monday-first grid; out-of-range and non-numeric hours are ignored"
        );
        assert_eq!(summary.hourly[1][9], 100);
        assert_eq!(summary.hourly[0].iter().sum::<i64>(), 100);
        let surfaces: Vec<&str> = summary.by_surface.iter().map(|n| n.key.as_str()).collect();
        assert_eq!(surfaces, ["tasks", "chat"], "sorted by value descending");
        assert_eq!(summary.by_surface[0].label, "tasks");
        assert_eq!(summary.from, "2026-11-16");
    }

    #[test]
    fn a_reconciled_day_reads_rec_columns_and_feeds_breakdowns() {
        let summary = summary_from_rollup(
            "u1",
            d("2026-11-16"),
            d("2026-11-16"),
            &[reconciled("2026-11-16", 1000)],
            None,
            vec![],
        );
        assert_eq!(
            (
                summary.total_active_ms,
                summary.total_away_ms,
                summary.total_meeting_ms
            ),
            (1000, 30, 40)
        );
        assert_eq!(
            (
                summary.total_task_active_ms,
                summary.total_unattributed_active_ms,
                summary.total_unknown_ms
            ),
            (50, 950, 60)
        );
        assert_eq!(summary.measurement, "reconciled");
        assert_eq!(
            summary.hourly[0][14], 1000,
            "a reconciled day's heatmap is its rec_by_hour"
        );
        let share = &summary.source_breakdown[0];
        assert_eq!(
            (
                share.source.as_str(),
                share.active_ms,
                share.idle_ms,
                share.away_ms,
                share.meeting_rest_ms,
                share.unknown_ms
            ),
            ("cursor_primary", 1000, 20, 30, 5, 7)
        );
        assert_eq!(
            summary.by_task[0].key, "task-b",
            "largest first, with an empty label"
        );
        assert_eq!(summary.by_task[0].label, "");
        assert_eq!(
            (
                summary.anomalies[0].code.as_str(),
                summary.anomalies[0].days,
                summary.anomalies[0].value
            ),
            ("many_devices", 1, 6)
        );
    }

    #[test]
    fn today_live_numbers_never_replace_a_better_reconciled_row() {
        let live = DayBucket {
            active_ms: 5,
            sessions: 9,
            events: 11,
            ..DayBucket::new("2026-11-16")
        };
        let summary = summary_from_rollup(
            "u1",
            d("2026-11-16"),
            d("2026-11-16"),
            &[reconciled("2026-11-16", 1000)],
            Some(live.clone()),
            vec![],
        );
        assert_eq!(
            (
                summary.days[0].active_ms,
                summary.days[0].sessions,
                summary.days[0].events
            ),
            (1000, 9, 11),
            "only the fresher counts are taken"
        );
        // A legacy stored row IS replaced by the live bucket, and the days stay sorted.
        let summary = summary_from_rollup(
            "u1",
            d("2026-11-15"),
            d("2026-11-16"),
            &[legacy("2026-11-15", 1), legacy("2026-11-16", 2)],
            Some(live),
            vec![],
        );
        assert_eq!(summary.days.len(), 2);
        assert_eq!(
            (summary.days[1].day.as_str(), summary.days[1].active_ms),
            ("2026-11-16", 5)
        );
        // Mixed ranges are labelled as such.
        let mixed = summary_from_rollup(
            "u1",
            d("2026-11-15"),
            d("2026-11-16"),
            &[legacy("2026-11-15", 1), reconciled("2026-11-16", 2)],
            None,
            vec![],
        );
        assert_eq!(mixed.measurement, "mixed");
    }

    #[test]
    fn org_days_sum_members_and_mark_mixed_bases() {
        let a = summary_from_rollup(
            "a",
            d("2026-11-16"),
            d("2026-11-16"),
            &[legacy("2026-11-16", 100)],
            None,
            vec![],
        );
        let b = summary_from_rollup(
            "b",
            d("2026-11-16"),
            d("2026-11-16"),
            &[reconciled("2026-11-16", 200)],
            None,
            vec![],
        );
        let days = merge_days(&[a.clone(), b.clone()]);
        assert_eq!(days.len(), 1);
        assert_eq!(
            (
                days[0].active_ms,
                days[0].sessions,
                days[0].measurement.as_str()
            ),
            (300, 4, "mixed")
        );
        assert_eq!(merge_days(&[b.clone(), b]).len(), 1);
        assert_eq!(merge_days(&[]).len(), 0);
    }

    #[test]
    fn the_org_grid_member_is_slimmed_exactly_as_the_legacy_exclude() {
        let member = summary_from_rollup(
            "u",
            d("2026-11-16"),
            d("2026-11-16"),
            &[reconciled("2026-11-16", 10)],
            None,
            vec![],
        );
        let slim = slim_member(&member);
        let object = slim.as_object().unwrap();
        assert!(!object.contains_key("sourceBreakdown") && !object.contains_key("byTask"));
        assert!(
            object.contains_key("anomalies")
                && object.contains_key("hourly")
                && object.contains_key("topApps")
        );
        let day = object["days"][0].as_object().unwrap();
        let keys: Vec<&str> = day.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "day", "activeMs", "idleMs", "onlineMs", "sessions", "events"
            ]
        );
        assert!(object.contains_key("from") && !object.contains_key("from_"));
        // The unslimmed model keeps everything, with `from` in the second position.
        let full = serde_json::to_value(&member).unwrap();
        let keys: Vec<&str> = full
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(&keys[..3], ["userId", "from", "to"]);
    }

    #[test]
    fn ranges_default_swap_and_are_bounded() {
        let today = d("2026-11-20");
        assert_eq!(
            range(None, None, today),
            (d("2026-10-22"), today),
            "the last 30 days"
        );
        assert_eq!(
            range(Some("2026-11-10"), Some("2026-11-12"), today),
            (d("2026-11-10"), d("2026-11-12"))
        );
        assert_eq!(
            range(Some("2026-11-12"), Some("2026-11-10"), today),
            (d("2026-11-10"), d("2026-11-12")),
            "swapped"
        );
        assert_eq!(
            range(
                Some("2026-11-10T23:30:00+05:00"),
                Some("2026-11-12T01:00:00Z"),
                today
            ),
            (d("2026-11-10"), d("2026-11-12")),
            "the date as written"
        );
        assert_eq!(
            range(Some("garbage"), Some("2026-11-12"), today),
            (d("2026-10-14"), d("2026-11-12")),
            "an unparsable bound is ignored"
        );
        let (start, end) = range(Some("2020-01-01"), Some("2026-11-12"), today);
        assert_eq!((end - start).num_days(), 400, "never wider than 400 days");
    }

    #[test]
    fn the_transparency_rule_is_one_function() {
        let principal = |roles: &[&str]| Principal {
            user_id: "me-id".into(),
            org_id: "o".into(),
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
            username: "u".into(),
            session_id: None,
        };
        let member = principal(&["member"]);
        for own in [None, Some(""), Some("me"), Some("me-id")] {
            assert_eq!(resolve_subject(&member, own).unwrap(), "me-id");
        }
        let denied = resolve_subject(&member, Some("someone-else")).unwrap_err();
        assert_eq!(
            (
                denied.status(),
                denied.body("")["error"]["message"].as_str().unwrap()
            ),
            (403, "you can only view your own activity")
        );
        assert_eq!(
            resolve_subject(&principal(&["org_admin"]), Some("someone-else")).unwrap(),
            "someone-else"
        );
    }

    #[test]
    fn export_top_surface_is_the_largest_key_first_on_ties() {
        let blob = json!({"a": 5, "b": 9, "c": 9})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(top_key(&blob).as_deref(), Some("b"));
        assert_eq!(top_key(&Map::new()), None);
    }
    // ── real half-hour slots in the member summary ──────────────────────────────────────────────
    fn reconciled_with_slots(day: &str, slots: serde_json::Value) -> DailyRow {
        let mut row = reconciled(day, 3_600_000);
        if let Some(rec) = row.rec.as_mut() {
            rec.by_slot = slots.as_object().cloned();
        }
        row
    }

    #[test]
    fn member_summary_carries_dense_utc_slots_and_the_timezone_contract() {
        let rows = [reconciled_with_slots(
            "2026-12-01",
            json!({"18": 1_800_000, "19": 1_800_000, "x": 5, "99": 5, "-1": 5}),
        )];
        let summary = summary_with_slots(
            "u1",
            d("2026-12-01"),
            d("2026-12-01"),
            &rows,
            None,
            vec![],
            true,
        );
        assert_eq!(
            (
                summary.time_zone.as_str(),
                summary.bucket_size_minutes,
                summary.bucket_basis.as_str()
            ),
            ("UTC", 30, "UTC")
        );
        let day = &summary.daily_slots[0];
        assert_eq!(
            (
                day.date.as_str(),
                day.starts_at.as_str(),
                day.measurement.as_str()
            ),
            ("2026-12-01", "2026-12-01T00:00:00.000Z", "reconciled")
        );
        let slots = day.active_slots.as_ref().unwrap();
        assert_eq!(slots.len(), 48);
        assert_eq!(
            (slots[18], slots[19], slots.iter().sum::<i64>()),
            (1_800_000, 1_800_000, 3_600_000),
            "junk keys are ignored, nothing is invented"
        );
        assert_eq!(
            summary.hourly[1][14], 3_600_000,
            "the legacy hourly grid keeps its meaning"
        );
    }

    #[test]
    fn legacy_and_slotless_days_are_null_not_fabricated() {
        let rows = [
            legacy("2026-11-30", 5_000),
            reconciled("2026-12-01", 3_600_000),
        ];
        let summary = summary_with_slots(
            "u1",
            d("2026-11-30"),
            d("2026-12-01"),
            &rows,
            None,
            vec![],
            true,
        );
        let measured: Vec<(&str, bool, &str)> = summary
            .daily_slots
            .iter()
            .map(|day| {
                (
                    day.date.as_str(),
                    day.active_slots.is_some(),
                    day.measurement.as_str(),
                )
            })
            .collect();
        assert_eq!(
            measured,
            [
                ("2026-11-30", false, "legacy"),
                ("2026-12-01", false, "reconciled")
            ]
        );
    }

    #[test]
    fn the_org_wide_summary_does_not_carry_slots() {
        let rows = [reconciled_with_slots("2026-12-01", json!({"18": 1}))];
        let summary =
            summary_from_rollup("u1", d("2026-12-01"), d("2026-12-01"), &rows, None, vec![]);
        assert!(summary.daily_slots.is_empty());
    }
}
