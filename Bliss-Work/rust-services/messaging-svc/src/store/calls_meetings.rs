//! Calls, slice (e) part 2: meetings, the roster resolver and meeting series (`store/calls.go` `ScheduleMeeting[WithOptions]`,
//! `meeting_roster.go`, `meeting_series.go`, `meeting_series_ops.go`).
//!
//! Implemented: non-recurring and recurring meetings, `resolveRosterTx`, `GetSeries`, `CancelSeries`, `TopUpDueSeries`. Recurrence arithmetic
//! is behind `crate::recurrence::TimeZoneResolver` (open owner decision D-T1): with the unconfigured resolver every recurring request
//! answers `501 not_implemented` and the sweep skips the top-up.
//! `UpdateSeries` (`PATCH /meeting-series/{id}`) is implemented too; it ALWAYS needs the resolver (`recurrence.New` runs on every edit).
//!
//! DIFFERENCES: `CancelSeries` and the top-up run under the SYSTEM scope with explicit `org_id` / `created_by` checks in place of RLS (Go
//! widens one caller-scoped transaction to delete other organizations' participant rows; `bliss_db::Tx` cannot, REQUESTS.md item 7);
//! timestamps cross the boundary as microseconds and are rebuilt by PostgreSQL (`to_timestamp` + whole microseconds).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};

use bliss_db::Tx;
use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::calls::{
    CALL_CANCELLED, CALL_MEETING, CallDto, RecurrenceDto, SeriesSummaryDto, call_ids, ts_sql,
};
use super::channels::require_channel_member;
use super::{Store, ordered_pair};
use crate::apierror::{CallFailure, StoreError};
use crate::recurrence::{
    END_AFTER_COUNT, OccurrencePlan, RecurrenceError, Rule, Schedule, ZoneError, plan_occurrences,
};

pub const MAX_MEETING_ROSTER: usize = 200;
pub const MAX_MEETING_CHANNELS: usize = 20;
const ROSTER_PROBE: i64 = MAX_MEETING_ROSTER as i64 + 2;
/// `SeriesHorizon`: 42 days of occurrences are kept written ahead.
pub const SERIES_HORIZON_MICROS: i64 = 42 * 86_400 * 1_000_000;
pub const SERIES_BATCH_LIMIT: usize = 60;
pub const SERIES_SWEEP_LIMIT: i64 = 20;
pub const MAX_ACTIVE_SERIES_PER_ORGANISER: i64 = 50;
pub const SERIES_ACTIVE: &str = "ACTIVE";
pub const SERIES_CANCELLED: &str = "CANCELLED";
pub const SERIES_COMPLETED: &str = "COMPLETED";

/// `RecurrenceInput`.
#[derive(Debug, Clone)]
pub struct RecurrenceInput {
    pub rule: Rule,
    pub time_zone: String,
}

/// `MeetingSeriesDTO` (the summary is embedded, as Go's struct embedding flattens it).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MeetingSeriesDto {
    #[serde(flatten)]
    pub summary: SeriesSummaryDto,
    #[serde(rename = "createdBy")]
    pub created_by: String,
    pub title: String,
    pub media: String,
    #[serde(rename = "startAt")]
    pub start_at: String,
    #[serde(rename = "durationMinutes")]
    pub duration_minutes: i32,
    #[serde(rename = "nextStartAt", skip_serializing_if = "Option::is_none")]
    pub next_start_at: Option<String>,
    #[serde(rename = "inviteeIds")]
    pub invitee_ids: Vec<String>,
    #[serde(rename = "channelIds")]
    pub channel_ids: Vec<String>,
    #[serde(rename = "occurrenceCount")]
    pub occurrence_count: i32,
}

/// `SeriesPatch`: only the fields that were sent.
#[derive(Debug, Clone, Default)]
pub struct SeriesPatch {
    pub title: Option<String>,
    pub invitees: Option<Vec<Uuid>>,
    pub channels: Option<Vec<Uuid>>,
    pub recurrence: Option<RecurrenceInput>,
}

/// `SeriesChange` (the call is only the few fields a lifecycle event needs).
pub struct SeriesChange {
    pub series: MeetingSeriesDto,
    pub call: Option<CallDto>,
    pub recipients: Option<Vec<Uuid>>,
}

/// Map the recurrence engine's failures onto store errors: validation = 400 `validation_error`, an unavailable resolver = 501.
pub fn recurrence_failure(error: RecurrenceError) -> StoreError {
    match error {
        RecurrenceError::Invalid(_) => StoreError::Validation(error.to_string()),
        RecurrenceError::Zone(_) => unavailable(),
    }
}

fn unavailable() -> StoreError {
    StoreError::NotImplemented("recurring meetings (time-zone resolver, owner decision D-T1)")
}

fn zone_failure(_: ZoneError) -> StoreError {
    unavailable()
}

/// SQL for a `timestamptz` built from microseconds since the epoch in parameter `$n` (exact: whole seconds + remainder).
fn from_micros(n: usize) -> String {
    format!("(to_timestamp(($ {n}::bigint / 1000000)::float8) + (($ {n}::bigint % 1000000) * interval '1 microsecond'))").replace("$ ", "$")
}

async fn now_micros(tx: &mut Tx) -> Result<i64, StoreError> {
    Ok(
        sqlx::query_scalar("SELECT (extract(epoch FROM clock_timestamp()) * 1000000)::bigint")
            .fetch_one(tx.conn())
            .await?,
    )
}

// ───────────────────────────── roster ─────────────────────────────

/// `occurrenceSpec`.
struct OccurrenceSpec<'a> {
    org: Uuid,
    host: Uuid,
    title: &'a str,
    media: &'a str,
    at_micros: Option<i64>,
    ends_micros: Option<i64>,
    ends_in_minutes: i32,
    channels: &'a [Uuid],
    series: Option<Uuid>,
    roster: &'a [Uuid],
}

/// `insertOccurrenceTx`: the MEETING row plus its seats (the host, then the roster).
async fn insert_occurrence(tx: &mut Tx, spec: &OccurrenceSpec<'_>) -> Result<Uuid, StoreError> {
    let id = Uuid::now_v7();
    let status = if spec.at_micros.is_none() {
        "LIVE"
    } else {
        "SCHEDULED"
    };
    let at = from_micros(6);
    let ends = from_micros(7);
    sqlx::query(&format!(
        "INSERT INTO calls (id, org_id, kind, title, media, created_by, scheduled_at, ends_at, started_at, status, series_id, channel_ids) \
         VALUES ($1, $2, 'MEETING', $3, $4, $5, CASE WHEN $6::bigint IS NULL THEN NULL ELSE {at} END, \
                 CASE WHEN $7::bigint IS NOT NULL THEN {ends} WHEN $8::int > 0 THEN COALESCE(CASE WHEN $6::bigint IS NULL THEN NULL ELSE {at} END, now()) + make_interval(mins => $8::int) END, \
                 CASE WHEN $6::bigint IS NULL THEN now() END, $9, $10, $11::uuid[])"
    ))
    .bind(id)
    .bind(spec.org)
    .bind(spec.title)
    .bind(spec.media)
    .bind(spec.host)
    .bind(spec.at_micros)
    .bind(spec.ends_micros)
    .bind(spec.ends_in_minutes)
    .bind(status)
    .bind(spec.series)
    .bind(spec.channels)
    .execute(tx.conn())
    .await?;
    let mut everyone = vec![spec.host];
    everyone.extend_from_slice(spec.roster);
    sqlx::query(
        "INSERT INTO call_participants (call_id, user_id, org_id, role, invited_by, series_seated) \
         SELECT $1, u, $2, CASE WHEN u = $3::uuid THEN 'HOST' ELSE 'PARTICIPANT' END, $3, ($5::boolean AND u <> $3::uuid) \
           FROM unnest($4::uuid[]) AS u",
    )
    .bind(id)
    .bind(spec.org)
    .bind(spec.host)
    .bind(&everyone)
    .bind(spec.series.is_some())
    .execute(tx.conn())
    .await?;
    Ok(id)
}

fn unique_except(ids: &[Uuid], drop: Uuid) -> Vec<Uuid> {
    let mut seen = HashSet::from([drop]);
    ids.iter().filter(|id| seen.insert(**id)).copied().collect()
}

/// `resolveRosterTx`: who gets a seat. Explicit invitees must be active members of the org; channel members are added in join order;
/// anyone blocked against the host or an already seated person is skipped (`strict` turns that, and an oversize roster, into an error).
pub(super) async fn resolve_roster(
    tx: &mut Tx,
    org: Uuid,
    host: Uuid,
    invitees: &[Uuid],
    channels: &[Uuid],
    strict: bool,
) -> Result<Vec<Uuid>, StoreError> {
    let explicit = unique_except(invitees, host);
    let active: HashSet<Uuid> = if explicit.is_empty() {
        HashSet::new()
    } else {
        sqlx::query_scalar::<_, Uuid>("SELECT user_id FROM user_projection WHERE org_id = $1 AND active AND user_id = ANY($2::uuid[])")
            .bind(org)
            .bind(&explicit)
            .fetch_all(tx.conn())
            .await?
            .into_iter()
            .collect()
    };
    if strict && active.len() != explicit.len() {
        return Err(StoreError::Forbidden);
    }
    let derived: Vec<Uuid> = if channels.is_empty() {
        Vec::new()
    } else {
        sqlx::query_scalar(
            "SELECT cm.user_id FROM channel_members cm JOIN channels ch ON ch.id = cm.channel_id AND ch.org_id = $1 \
               JOIN user_projection up ON up.user_id = cm.user_id AND up.org_id = $1 AND up.active \
              WHERE cm.channel_id = ANY($2::uuid[]) GROUP BY cm.user_id ORDER BY min(cm.joined_at), cm.user_id LIMIT $3",
        )
        .bind(org)
        .bind(channels)
        .bind(ROSTER_PROBE)
        .fetch_all(tx.conn())
        .await?
    };
    let kept: Vec<Uuid> = explicit
        .iter()
        .filter(|id| active.contains(id))
        .copied()
        .chain(derived)
        .collect();
    let candidates = unique_except(&kept, host);
    let mut everyone = vec![host];
    everyone.extend_from_slice(&candidates);
    let blocked: HashSet<(Uuid, Uuid)> = if everyone.len() < 2 {
        HashSet::new()
    } else {
        sqlx::query(
            "SELECT DISTINCT c.user_low, c.user_high FROM conversations c JOIN conversation_members cm ON cm.conversation_id = c.id \
              WHERE c.org_id = $1 AND cm.blocked AND c.user_low = ANY($2::uuid[]) AND c.user_high = ANY($2::uuid[])",
        )
        .bind(org)
        .bind(&everyone)
        .fetch_all(tx.conn())
        .await?
        .into_iter()
        .map(|row| Ok::<_, sqlx::Error>((row.try_get("user_low")?, row.try_get("user_high")?)))
        .collect::<Result<_, _>>()?
    };
    let explicit_set: HashSet<Uuid> = explicit.iter().copied().collect();
    let mut seated = vec![host];
    for id in candidates {
        let conflict = seated
            .iter()
            .any(|other| blocked.contains(&ordered_pair(id, *other)));
        if conflict {
            if strict && explicit_set.contains(&id) {
                return Err(StoreError::Forbidden);
            }
            continue;
        }
        if seated.len() > MAX_MEETING_ROSTER {
            if strict {
                return Err(StoreError::Validation(
                    "too many people on this meeting".to_owned(),
                ));
            }
            break;
        }
        seated.push(id);
    }
    Ok(seated[1..].to_vec())
}

// ───────────────────────────── series rows ─────────────────────────────

struct SeriesRow {
    id: Uuid,
    org: Uuid,
    created_by: Uuid,
    title: String,
    media: String,
    time_zone: String,
    first_start: i64,
    duration_minutes: i32,
    rule: Rule,
    occurrence_count: i32,
    next_start: Option<i64>,
    invitees: Vec<Uuid>,
    channels: Vec<Uuid>,
    status: String,
}

fn series_columns() -> String {
    format!(
        "id, org_id, created_by, title, media, time_zone, (extract(epoch FROM first_start_at) * 1000000)::bigint AS first_us, duration_minutes, \
         frequency, frequency_interval, weekdays, end_condition, to_char(end_date, 'YYYY-MM-DD') AS end_date, occurrence_limit, occurrence_count, \
         (extract(epoch FROM next_start_at) * 1000000)::bigint AS next_us, invitee_ids, channel_ids, status, {} AS first_text, {} AS next_text",
        ts_sql("first_start_at"),
        ts_sql("next_start_at")
    )
}

fn scan_series(
    row: &sqlx::postgres::PgRow,
) -> Result<(SeriesRow, String, Option<String>), StoreError> {
    let weekdays: Vec<i16> = row.try_get("weekdays")?;
    let end_condition: String = row.try_get("end_condition")?;
    let limit: Option<i32> = row.try_get("occurrence_limit")?;
    let rule = Rule {
        frequency: row.try_get("frequency")?,
        interval: i64::from(row.try_get::<i32, _>("frequency_interval")?),
        weekdays: weekdays.into_iter().map(i64::from).collect(),
        end_date: row
            .try_get::<Option<String>, _>("end_date")?
            .unwrap_or_default(),
        occurrence_count: limit.map_or(0, i64::from),
        end_condition,
    };
    let series = SeriesRow {
        id: row.try_get("id")?,
        org: row.try_get("org_id")?,
        created_by: row.try_get("created_by")?,
        title: row.try_get("title")?,
        media: row.try_get("media")?,
        time_zone: row.try_get("time_zone")?,
        first_start: row.try_get("first_us")?,
        duration_minutes: row.try_get("duration_minutes")?,
        rule,
        occurrence_count: row.try_get("occurrence_count")?,
        next_start: row.try_get("next_us")?,
        invitees: row.try_get("invitee_ids")?,
        channels: row.try_get("channel_ids")?,
        status: row.try_get("status")?,
    };
    Ok((
        series,
        row.try_get("first_text")?,
        row.try_get("next_text")?,
    ))
}

impl SeriesRow {
    fn summary(&self) -> SeriesSummaryDto {
        SeriesSummaryDto {
            id: self.id.to_string(),
            status: self.status.clone(),
            recurrence: RecurrenceDto {
                frequency: self.rule.frequency.clone(),
                interval: self.rule.interval as i32,
                weekdays: self.rule.weekdays.iter().map(|d| *d as i32).collect(),
                end_condition: self.rule.end_condition.clone(),
                end_date: (!self.rule.end_date.is_empty()).then(|| self.rule.end_date.clone()),
                occurrence_count: (self.rule.end_condition == END_AFTER_COUNT)
                    .then_some(self.rule.occurrence_count as i32),
                time_zone: self.time_zone.clone(),
            },
        }
    }

    fn dto(&self, first_text: String, next_text: Option<String>) -> MeetingSeriesDto {
        MeetingSeriesDto {
            summary: self.summary(),
            created_by: self.created_by.to_string(),
            title: self.title.clone(),
            media: self.media.clone(),
            start_at: first_text,
            duration_minutes: self.duration_minutes,
            next_start_at: next_text,
            invitee_ids: self.invitees.iter().map(Uuid::to_string).collect(),
            channel_ids: self.channels.iter().map(Uuid::to_string).collect(),
            occurrence_count: self.occurrence_count,
        }
    }

    /// `save`: one statement for every change to a series.
    async fn save(&self, tx: &mut Tx) -> Result<(), StoreError> {
        let first = from_micros(7);
        let next = from_micros(17);
        let weekdays: Vec<i16> = self.rule.weekdays.iter().map(|d| *d as i16).collect();
        let limit = (self.rule.end_condition == END_AFTER_COUNT)
            .then_some(self.rule.occurrence_count as i32);
        sqlx::query(&format!(
            "INSERT INTO call_series (id, org_id, created_by, title, media, time_zone, first_start_at, duration_minutes, frequency, frequency_interval, \
                weekdays, end_condition, end_date, occurrence_limit, occurrence_count, next_start_at, invitee_ids, channel_ids, status) \
             VALUES ($1, $2, $3, $4, $5, $6, {first}, $8, $9, $10, $11::smallint[], $12, $13::text::date, $14, $15, \
                     CASE WHEN $17::bigint IS NULL THEN NULL ELSE {next} END, $16::uuid[], $18::uuid[], $19) \
             ON CONFLICT (id) DO UPDATE SET title = EXCLUDED.title, time_zone = EXCLUDED.time_zone, duration_minutes = EXCLUDED.duration_minutes, \
                frequency = EXCLUDED.frequency, frequency_interval = EXCLUDED.frequency_interval, weekdays = EXCLUDED.weekdays, \
                end_condition = EXCLUDED.end_condition, end_date = EXCLUDED.end_date, occurrence_limit = EXCLUDED.occurrence_limit, \
                occurrence_count = EXCLUDED.occurrence_count, next_start_at = EXCLUDED.next_start_at, invitee_ids = EXCLUDED.invitee_ids, \
                channel_ids = EXCLUDED.channel_ids, status = EXCLUDED.status, updated_at = now()"
        ))
        .bind(self.id)
        .bind(self.org)
        .bind(self.created_by)
        .bind(&self.title)
        .bind(&self.media)
        .bind(&self.time_zone)
        .bind(self.first_start)
        .bind(self.duration_minutes)
        .bind(&self.rule.frequency)
        .bind(self.rule.interval as i32)
        .bind(&weekdays)
        .bind(&self.rule.end_condition)
        .bind((!self.rule.end_date.is_empty()).then_some(self.rule.end_date.as_str()))
        .bind(limit)
        .bind(self.occurrence_count)
        .bind(&self.invitees)
        .bind(self.next_start)
        .bind(&self.channels)
        .bind(&self.status)
        .execute(tx.conn())
        .await?;
        Ok(())
    }

    /// `materializeTx`: write the planned occurrences, advance the cursor and complete the series when nothing follows.
    #[allow(clippy::too_many_arguments)]
    async fn materialize(
        &mut self,
        tx: &mut Tx,
        schedule: &Schedule<'_>,
        roster: &[Uuid],
        horizon: i64,
        not_before: i64,
        exists: &HashSet<i64>,
        at_least_one: bool,
    ) -> Result<Vec<Uuid>, StoreError> {
        let (planned, next) = plan_occurrences(&OccurrencePlan {
            schedule,
            start: self.next_start,
            produced: i64::from(self.occurrence_count),
            horizon,
            at_least_one,
            limit: SERIES_BATCH_LIMIT,
            exists,
            not_before,
        })
        .map_err(zone_failure)?;
        let mut created = Vec::with_capacity(planned.len());
        for at in &planned {
            created.push(self.insert_at(tx, *at, roster).await?);
        }
        self.occurrence_count += planned.len() as i32;
        self.next_start = next;
        if next.is_none() {
            self.status = SERIES_COMPLETED.to_owned();
        }
        self.save(tx).await?;
        Ok(created)
    }
}

/// `removeOccurrencesTx` under the system scope: the occurrences' recipients, then participants, invites and the calls themselves.
async fn remove_occurrences(tx: &mut Tx, ids: &[Uuid]) -> Result<Vec<Uuid>, StoreError> {
    let recipients = call_ids(
        tx,
        sqlx::query(
            "SELECT DISTINCT user_id FROM call_participants WHERE call_id = ANY($1::uuid[])",
        )
        .bind(ids),
    )
    .await?;
    sqlx::query("DELETE FROM call_participants WHERE call_id = ANY($1::uuid[])")
        .bind(ids)
        .execute(tx.conn())
        .await?;
    sqlx::query("DELETE FROM call_invites WHERE call_id = ANY($1::uuid[])")
        .bind(ids)
        .execute(tx.conn())
        .await?;
    sqlx::query("DELETE FROM calls WHERE id = ANY($1::uuid[])")
        .bind(ids)
        .execute(tx.conn())
        .await?;
    Ok(recipients)
}

impl SeriesRow {
    /// `seriesRow.insertAt`.
    async fn insert_at(&self, tx: &mut Tx, at: i64, roster: &[Uuid]) -> Result<Uuid, StoreError> {
        let ends =
            (self.duration_minutes > 0).then(|| at + i64::from(self.duration_minutes) * 60_000_000);
        insert_occurrence(
            tx,
            &OccurrenceSpec {
                org: self.org,
                host: self.created_by,
                title: &self.title,
                media: &self.media,
                at_micros: Some(at),
                ends_micros: ends,
                ends_in_minutes: 0,
                channels: &self.channels,
                series: Some(self.id),
                roster,
            },
        )
        .await
    }

    /// `seriesRow.apply`.
    fn apply(&mut self, patch: &SeriesPatch) {
        if let Some(title) = &patch.title {
            self.title.clone_from(title);
        }
        if let Some(invitees) = &patch.invitees {
            self.invitees = unique_except(invitees, self.created_by);
        }
        if let Some(channels) = &patch.channels {
            self.channels = unique_except(channels, Uuid::nil());
        }
        if let Some(recurrence) = &patch.recurrence {
            self.rule = recurrence.rule.clone();
            if !recurrence.time_zone.is_empty() {
                self.time_zone.clone_from(&recurrence.time_zone);
            }
        }
    }
}

fn same_rule(a: &Rule, b: &Rule) -> bool {
    a.frequency == b.frequency
        && a.interval == b.interval
        && a.end_condition == b.end_condition
        && a.end_date == b.end_date
        && a.occurrence_count == b.occurrence_count
        && a.weekdays == b.weekdays
}

struct Seat {
    org: Uuid,
    role: String,
    seated: bool,
}

/// `seatable`: the roster members missing from a call, minus those blocked against someone already seated from the hosting org.
async fn seatable(
    tx: &mut Tx,
    org: Uuid,
    have: &HashMap<Uuid, Seat>,
    roster: &[Uuid],
) -> Result<Vec<Uuid>, StoreError> {
    let adds: Vec<Uuid> = roster
        .iter()
        .filter(|user| !have.contains_key(user))
        .copied()
        .collect();
    if adds.is_empty() {
        return Ok(adds);
    }
    let same_org: Vec<Uuid> = have
        .iter()
        .filter(|(_, seat)| seat.org == org)
        .map(|(user, _)| *user)
        .collect();
    if same_org.is_empty() {
        return Ok(adds);
    }
    let mut everyone = same_org.clone();
    everyone.extend_from_slice(&adds);
    let blocked: HashSet<(Uuid, Uuid)> = sqlx::query(
        "SELECT DISTINCT c.user_low, c.user_high FROM conversations c JOIN conversation_members cm ON cm.conversation_id = c.id \
          WHERE c.org_id = $1 AND cm.blocked AND c.user_low = ANY($2::uuid[]) AND c.user_high = ANY($2::uuid[])",
    )
    .bind(org)
    .bind(&everyone)
    .fetch_all(tx.conn())
    .await?
    .into_iter()
    .map(|row| Ok::<_, sqlx::Error>((row.try_get("user_low")?, row.try_get("user_high")?)))
    .collect::<Result<_, _>>()?;
    Ok(adds
        .into_iter()
        .filter(|user| {
            !same_org
                .iter()
                .any(|other| blocked.contains(&ordered_pair(*user, *other)))
        })
        .collect())
}

/// `reconcileRostersTx`: add the missing roster members and remove series-seated people no longer wanted; returns the newly seated.
async fn reconcile_rosters(
    tx: &mut Tx,
    series: &SeriesRow,
    calls: &[Uuid],
    roster: &[Uuid],
) -> Result<Vec<Uuid>, StoreError> {
    let rows = sqlx::query("SELECT call_id, user_id, org_id, role, series_seated FROM call_participants WHERE call_id = ANY($1::uuid[])")
        .bind(calls)
        .fetch_all(tx.conn())
        .await?;
    let mut current: HashMap<Uuid, HashMap<Uuid, Seat>> = HashMap::new();
    for row in rows {
        current.entry(row.try_get("call_id")?).or_default().insert(
            row.try_get("user_id")?,
            Seat {
                org: row.try_get("org_id")?,
                role: row.try_get("role")?,
                seated: row.try_get("series_seated")?,
            },
        );
    }
    let want: HashSet<Uuid> = roster.iter().copied().collect();
    let (mut add_call, mut add_user, mut del_call, mut del_user) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut seen_added, mut added) = (HashSet::new(), Vec::new());
    let empty = HashMap::new();
    for call in calls {
        let have = current.get(call).unwrap_or(&empty);
        for user in seatable(tx, series.org, have, roster).await? {
            add_call.push(*call);
            add_user.push(user);
            if seen_added.insert(user) {
                added.push(user);
            }
        }
        for (user, seat) in have {
            if seat.seated && seat.role != "HOST" && !want.contains(user) {
                del_call.push(*call);
                del_user.push(*user);
            }
        }
    }
    if !del_call.is_empty() {
        sqlx::query("DELETE FROM call_participants WHERE (call_id, user_id) IN (SELECT c, u FROM unnest($1::uuid[], $2::uuid[]) AS t(c, u))")
            .bind(&del_call)
            .bind(&del_user)
            .execute(tx.conn())
            .await?;
    }
    if !add_call.is_empty() {
        sqlx::query(
            "INSERT INTO call_participants (call_id, user_id, org_id, role, invited_by, series_seated) \
             SELECT c, u, $3, 'PARTICIPANT', $4, true FROM unnest($1::uuid[], $2::uuid[]) AS t(c, u) ON CONFLICT (call_id, user_id) DO NOTHING",
        )
        .bind(&add_call)
        .bind(&add_user)
        .bind(series.org)
        .bind(series.created_by)
        .execute(tx.conn())
        .await?;
    }
    Ok(added)
}

impl Store {
    /// `PATCH /meeting-series/{id}` (`UpdateSeries` / `updateSeriesTx`): apply the patch, re-plan the upcoming occurrences, keep those that
    /// still fit (refreshing title/channels and reconciling seats), drop the rest, add the new ones.
    ///
    /// ZONE-DEPENDENT BRANCH: `recurrence.New` runs on EVERY edit (the series stores a zone and the re-plan needs `After(now)`), so with the
    /// unconfigured resolver every edit that reaches the store answers `501`; the request validation before it (nothing to change, ids,
    /// counts) does not need a zone and answers normally.
    pub async fn update_series(
        &self,
        org: Uuid,
        caller: Uuid,
        series_id: Uuid,
        patch: &SeriesPatch,
    ) -> Result<SeriesChange, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let (mut series, _, _) = Self::load_series(&mut tx, series_id, caller, true).await?;
        if series.org != org {
            return Err(StoreError::Forbidden);
        }
        if series.status == SERIES_CANCELLED {
            return Err(StoreError::Call(CallFailure::SeriesCancelled));
        }
        let (before_title, before_zone, before_rule) = (
            series.title.clone(),
            series.time_zone.clone(),
            series.rule.clone(),
        );
        let people = patch.invitees.is_some() || patch.channels.is_some();
        series.apply(patch);
        if patch.channels.is_some() {
            for channel in &series.channels {
                require_channel_member(&mut tx, org, *channel, caller).await?;
            }
        }
        let schedule = Schedule::new(
            self.zones.as_ref(),
            series.rule.clone(),
            series.first_start,
            &series.time_zone,
        )
        .map_err(recurrence_failure)?;
        series.rule = schedule.rule.clone(); // the normalised form, exactly as a create stores it
        let roster = resolve_roster(
            &mut tx,
            org,
            caller,
            &series.invitees,
            &series.channels,
            people,
        )
        .await?;

        // `reconcileTx`
        let now = now_micros(&mut tx).await?;
        let horizon = now + SERIES_HORIZON_MICROS;
        let now_sql = from_micros(2);
        let existing = sqlx::query(&format!(
            "SELECT id, (extract(epoch FROM scheduled_at) * 1000000)::bigint AS at FROM calls \
              WHERE series_id = $1 AND status = 'SCHEDULED' AND scheduled_at > {now_sql} ORDER BY scheduled_at FOR UPDATE"
        ))
        .bind(series.id)
        .bind(now)
        .fetch_all(tx.conn())
        .await?;
        let settled_rows: Vec<i64> = sqlx::query_scalar(&format!(
            "SELECT extract(epoch FROM scheduled_at)::bigint FROM calls WHERE series_id = $1 AND NOT (status = 'SCHEDULED' AND scheduled_at > {now_sql})"
        ))
        .bind(series.id)
        .bind(now)
        .fetch_all(tx.conn())
        .await?;
        let settled = settled_rows.len() as i64;
        let settled_at: HashSet<i64> = settled_rows.into_iter().collect();
        let start = schedule.after(now).map_err(zone_failure)?;
        let (wanted, next) = plan_occurrences(&OccurrencePlan {
            schedule: &schedule,
            start,
            produced: settled,
            horizon,
            at_least_one: true,
            limit: SERIES_BATCH_LIMIT,
            exists: &settled_at,
            not_before: 0,
        })
        .map_err(zone_failure)?;
        if wanted.is_empty() {
            return Err(StoreError::Validation("invalid recurrence: the new schedule has no upcoming meetings; cancel the series instead".to_owned()));
        }
        let mut by_instant: HashMap<i64, Uuid> = HashMap::new();
        for row in &existing {
            by_instant.insert(
                row.try_get::<i64, _>("at")?.div_euclid(1_000_000),
                row.try_get("id")?,
            );
        }
        let (mut keep, mut add) = (Vec::new(), Vec::new());
        let mut id_at: HashMap<i64, Uuid> = HashMap::new();
        for at in &wanted {
            let key = at.div_euclid(1_000_000);
            match by_instant.remove(&key) {
                Some(id) => {
                    keep.push(id);
                    id_at.insert(key, id);
                }
                None => add.push(*at),
            }
        }
        let drop: Vec<Uuid> = by_instant.into_values().collect();
        if !drop.is_empty() {
            remove_occurrences(&mut tx, &drop).await?;
        }
        let mut added: Vec<Uuid> = Vec::new();
        if !keep.is_empty() {
            sqlx::query(
                "UPDATE calls SET title = $2, channel_ids = $3::uuid[] WHERE id = ANY($1::uuid[]) \
                   AND (title IS DISTINCT FROM $2 OR channel_ids IS DISTINCT FROM $3::uuid[])",
            )
            .bind(&keep)
            .bind(&series.title)
            .bind(&series.channels)
            .execute(tx.conn())
            .await?;
            added = reconcile_rosters(&mut tx, &series, &keep, &roster).await?;
        }
        for at in &add {
            let id = series.insert_at(&mut tx, *at, &roster).await?;
            id_at.insert(at.div_euclid(1_000_000), id);
        }
        series.occurrence_count = (settled + wanted.len() as i64) as i32;
        series.next_start = next;
        series.status = if next.is_none() {
            SERIES_COMPLETED
        } else {
            SERIES_ACTIVE
        }
        .to_owned();
        let first_id = id_at.get(&wanted[0].div_euclid(1_000_000)).copied();
        series.save(&mut tx).await?;

        let reloaded = sqlx::query(&format!(
            "SELECT {} FROM call_series WHERE id = $1",
            series_columns()
        ))
        .bind(series.id)
        .fetch_one(tx.conn())
        .await?;
        let (saved, first_text, next_text) = scan_series(&reloaded)?;
        let dto = saved.dto(first_text, next_text);
        let schedule_changed = before_title != series.title
            || before_zone != series.time_zone
            || !same_rule(&before_rule, &series.rule);
        if !schedule_changed && added.is_empty() {
            tx.commit().await?;
            return Ok(SeriesChange {
                series: dto,
                call: None,
                recipients: None,
            }); // nothing anybody needs telling
        }
        let call = match first_id {
            Some(id) => self.calls_by_ids(&mut tx, &[id]).await?.into_iter().next(),
            None => None,
        };
        tx.commit().await?;
        let recipients = (!schedule_changed).then_some(added);
        Ok(SeriesChange {
            series: dto,
            call,
            recipients,
        })
    }
}

impl Store {
    /// The instant of an RFC 3339 text, in microseconds.
    pub async fn instant_micros(&self, at: &str) -> Result<i64, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let micros: i64 = sqlx::query_scalar(
            "SELECT (extract(epoch FROM ($1::text::timestamptz)) * 1000000)::bigint",
        )
        .bind(at)
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(micros)
    }

    /// `ScheduleMeetingWithOptions`. `scheduled_at` is validated RFC 3339 text; `minutes` 0 means no end time. A recurring meeting needs a
    /// start time and a configured time-zone resolver (otherwise `501`).
    #[allow(clippy::too_many_arguments)]
    pub async fn schedule_meeting(
        &self,
        org: Uuid,
        caller: Uuid,
        title: &str,
        media: &str,
        scheduled_at: Option<&str>,
        minutes: i32,
        invitees: &[Uuid],
        channels: &[Uuid],
        recurrence: Option<&RecurrenceInput>,
    ) -> Result<CallDto, StoreError> {
        if recurrence.is_some() && scheduled_at.is_none() {
            return Err(StoreError::Validation(
                "invalid recurrence: a repeating meeting needs a start time".to_owned(),
            ));
        }
        let start_micros = match scheduled_at {
            Some(text) => Some(self.instant_micros(text).await?),
            None => None,
        };
        let mut tx = self.begin_caller(org, caller).await?;
        for channel in channels {
            require_channel_member(&mut tx, org, *channel, caller).await?;
        }
        let roster = resolve_roster(&mut tx, org, caller, invitees, channels, true).await?;
        let id = match (recurrence, start_micros) {
            (None, at) => {
                insert_occurrence(
                    &mut tx,
                    &OccurrenceSpec {
                        org,
                        host: caller,
                        title,
                        media,
                        at_micros: at,
                        ends_micros: at
                            .filter(|_| minutes > 0)
                            .map(|start| start + i64::from(minutes) * 60_000_000),
                        ends_in_minutes: if at.is_none() { minutes } else { 0 },
                        channels,
                        series: None,
                        roster: &roster,
                    },
                )
                .await?
            }
            (Some(input), Some(start)) => {
                let count: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM call_series WHERE created_by = $1 AND status = 'ACTIVE'",
                )
                .bind(caller)
                .fetch_one(tx.conn())
                .await?;
                if count >= MAX_ACTIVE_SERIES_PER_ORGANISER {
                    return Err(StoreError::Call(CallFailure::TooManySeries));
                }
                let schedule = Schedule::new(
                    self.zones.as_ref(),
                    input.rule.clone(),
                    start,
                    &input.time_zone,
                )
                .map_err(recurrence_failure)?;
                let first = schedule.after(schedule.anchor - 1).map_err(zone_failure)?;
                let mut series = SeriesRow {
                    id: Uuid::now_v7(),
                    org,
                    created_by: caller,
                    title: title.to_owned(),
                    media: media.to_owned(),
                    time_zone: input.time_zone.clone(),
                    first_start: schedule.anchor,
                    duration_minutes: minutes,
                    rule: schedule.rule.clone(),
                    occurrence_count: 0,
                    next_start: first,
                    invitees: unique_except(invitees, caller),
                    channels: unique_except(channels, Uuid::nil()),
                    status: SERIES_ACTIVE.to_owned(),
                };
                let horizon = now_micros(&mut tx).await? + SERIES_HORIZON_MICROS;
                let created = series
                    .materialize(
                        &mut tx,
                        &schedule,
                        &roster,
                        horizon,
                        0,
                        &HashSet::new(),
                        true,
                    )
                    .await?;
                match created.first() {
                    Some(id) => *id,
                    None => {
                        return Err(StoreError::Validation(
                            "a valid meeting series produced no occurrences".to_owned(),
                        ));
                    }
                }
            }
            (Some(_), None) => return Err(unavailable()),
        };
        tx.commit().await?;
        self.get_call(org, caller, id).await
    }

    async fn load_series(
        tx: &mut Tx,
        series: Uuid,
        caller: Uuid,
        for_update: bool,
    ) -> Result<(SeriesRow, String, Option<String>), StoreError> {
        let sql = format!(
            "SELECT {} FROM call_series WHERE id = $1{}",
            series_columns(),
            if for_update { " FOR UPDATE" } else { "" }
        );
        let row = sqlx::query(&sql)
            .bind(series)
            .fetch_optional(tx.conn())
            .await?;
        let Some(row) = row else {
            return Err(StoreError::Forbidden);
        };
        let (found, first, next) = scan_series(&row)?;
        if found.created_by != caller {
            return Err(StoreError::Forbidden);
        }
        Ok((found, first, next))
    }

    /// `GetSeries`: only the organiser may read it.
    pub async fn get_series(
        &self,
        org: Uuid,
        caller: Uuid,
        series: Uuid,
    ) -> Result<MeetingSeriesDto, StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let (found, first, next) = Self::load_series(&mut tx, series, caller, false).await?;
        tx.commit().await?;
        Ok(found.dto(first, next))
    }

    /// `CancelSeries`: drop every not-yet-started occurrence (participants and invites included) and cancel the series.
    pub async fn cancel_series(
        &self,
        org: Uuid,
        caller: Uuid,
        series: Uuid,
    ) -> Result<SeriesChange, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let (mut found, first, next) = Self::load_series(&mut tx, series, caller, true).await?;
        if found.org != org {
            return Err(StoreError::Forbidden);
        }
        if found.status == SERIES_CANCELLED {
            return Ok(SeriesChange {
                series: found.dto(first, next),
                call: None,
                recipients: None,
            });
        }
        let upcoming = sqlx::query(&format!(
            "SELECT id, {} AS at FROM calls WHERE series_id = $1 AND status = 'SCHEDULED' AND scheduled_at > now() ORDER BY scheduled_at FOR UPDATE",
            ts_sql("scheduled_at")
        ))
        .bind(series)
        .fetch_all(tx.conn())
        .await?;
        let ids: Vec<Uuid> = upcoming
            .iter()
            .map(|row| row.try_get("id"))
            .collect::<Result<_, _>>()?;
        let first_at: Option<String> = match upcoming.first() {
            Some(row) => Some(row.try_get("at")?),
            None => None,
        };
        let mut recipients = Vec::new();
        if !ids.is_empty() {
            recipients = remove_occurrences(&mut tx, &ids).await?;
        }
        found.status = SERIES_CANCELLED.to_owned();
        found.next_start = None;
        found.occurrence_count -= ids.len() as i32;
        found.save(&mut tx).await?;
        let reloaded = sqlx::query(&format!(
            "SELECT {} FROM call_series WHERE id = $1",
            series_columns()
        ))
        .bind(series)
        .fetch_one(tx.conn())
        .await?;
        let (saved, first_text, next_text) = scan_series(&reloaded)?;
        let call = ids.first().map(|id| CallDto {
            id: id.to_string(),
            org_id: found.org.to_string(),
            kind: CALL_MEETING.to_owned(),
            channel_id: None,
            title: found.title.clone(),
            media: found.media.clone(),
            created_by: String::new(),
            scheduled_at: first_at.clone(),
            ends_at: None,
            started_at: None,
            started_by: None,
            ended_at: None,
            status: CALL_CANCELLED.to_owned(),
            created_at: String::new(),
            participants: Vec::new(),
            active_shares: Vec::new(),
            recording_status: None,
            channel_ids: Vec::new(),
            series: None,
        });
        tx.commit().await?;
        Ok(SeriesChange {
            series: saved.dto(first_text, next_text),
            call,
            recipients: Some(recipients),
        })
    }

    /// `TopUpDueSeries`: keep every ACTIVE series written 42 days ahead (its organiser must still be an active member). Returns how many
    /// series advanced; failures of single series are collected and returned together after the rest were tried.
    pub async fn top_up_due_series(&self, limit: i64) -> Result<usize, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let horizon = now_micros(&mut tx).await? + SERIES_HORIZON_MICROS;
        let hz = from_micros(1);
        let ids = call_ids(
            &mut tx,
            sqlx::query(&format!(
                "SELECT id FROM call_series cs WHERE cs.status = 'ACTIVE' AND cs.next_start_at IS NOT NULL AND cs.next_start_at <= {hz} \
                   AND EXISTS (SELECT 1 FROM user_projection up WHERE up.user_id = cs.created_by AND up.org_id = cs.org_id AND up.active) \
                 ORDER BY cs.next_start_at LIMIT $2"
            ))
            .bind(horizon)
            .bind(if limit <= 0 { SERIES_SWEEP_LIMIT } else { limit }),
        )
        .await?;
        tx.commit().await?;
        let (mut advanced, mut failures) = (0usize, Vec::new());
        for id in ids {
            match self.top_up_series(id, horizon).await {
                Ok(true) => advanced += 1,
                Ok(false) => {}
                Err(error) => failures.push(format!("series {id}: {error}")),
            }
        }
        if failures.is_empty() {
            Ok(advanced)
        } else {
            Err(StoreError::Internal(failures.join("; ")))
        }
    }

    async fn top_up_series(&self, id: Uuid, horizon: i64) -> Result<bool, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let hz = from_micros(2);
        let row = sqlx::query(&format!(
            "SELECT {} FROM call_series cs WHERE cs.id = $1 AND cs.status = 'ACTIVE' AND cs.next_start_at <= {hz} \
               AND EXISTS (SELECT 1 FROM user_projection up WHERE up.user_id = cs.created_by AND up.org_id = cs.org_id AND up.active) \
             FOR UPDATE SKIP LOCKED",
            series_columns().replace("id, org_id", "cs.id, cs.org_id")
        ))
        .bind(id)
        .bind(horizon)
        .fetch_optional(tx.conn())
        .await?;
        let Some(row) = row else { return Ok(false) }; // another replica has it, it was cancelled, or its organiser left
        let (mut series, _, _) = scan_series(&row)?;
        let schedule = Schedule::new(
            self.zones.as_ref(),
            series.rule.clone(),
            series.first_start,
            &series.time_zone,
        )
        .map_err(recurrence_failure)?;
        let roster = resolve_roster(
            &mut tx,
            series.org,
            series.created_by,
            &series.invitees,
            &series.channels,
            false,
        )
        .await?;
        let next = series.next_start.unwrap_or(horizon);
        let existing: Vec<i64> = sqlx::query_scalar(&format!(
            "SELECT extract(epoch FROM scheduled_at)::bigint FROM calls WHERE series_id = $1 AND scheduled_at >= {}",
            from_micros(2)
        ))
        .bind(series.id)
        .bind(next)
        .fetch_all(tx.conn())
        .await?;
        let exists: HashSet<i64> = existing.into_iter().collect();
        let not_before = now_micros(&mut tx).await? - 60_000_000;
        let created = series
            .materialize(
                &mut tx, &schedule, &roster, horizon, not_before, &exists, false,
            )
            .await?;
        tx.commit().await?;
        Ok(!created.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn micros_sql_helper_is_exact() {
        assert_eq!(
            from_micros(6),
            "(to_timestamp(($6::bigint / 1000000)::float8) + (($6::bigint % 1000000) * interval '1 microsecond'))"
        );
    }

    #[test]
    fn unique_except_keeps_first_seen_order_and_drops_the_host() {
        let (a, b, host) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        assert_eq!(unique_except(&[a, host, b, a], host), vec![a, b]);
    }

    #[test]
    fn recurrence_errors_map_to_400_or_501() {
        assert!(
            matches!(recurrence_failure(RecurrenceError::Invalid("x".into())), StoreError::Validation(m) if m == "invalid recurrence: x")
        );
        assert!(matches!(
            recurrence_failure(RecurrenceError::Zone(ZoneError::Unavailable)),
            StoreError::NotImplemented(_)
        ));
    }

    #[test]
    fn series_dto_flattens_the_summary() {
        let dto = MeetingSeriesDto {
            summary: SeriesSummaryDto {
                id: "s".into(),
                status: "ACTIVE".into(),
                recurrence: RecurrenceDto {
                    frequency: "DAILY".into(),
                    interval: 1,
                    weekdays: vec![],
                    end_condition: "NO_END".into(),
                    end_date: None,
                    occurrence_count: None,
                    time_zone: "UTC".into(),
                },
            },
            created_by: "u".into(),
            title: "t".into(),
            media: "video".into(),
            start_at: "a".into(),
            duration_minutes: 30,
            next_start_at: None,
            invitee_ids: vec![],
            channel_ids: vec![],
            occurrence_count: 1,
        };
        assert_eq!(
            serde_json::to_string(&dto).unwrap(),
            r#"{"id":"s","status":"ACTIVE","recurrence":{"frequency":"DAILY","interval":1,"weekdays":[],"endCondition":"NO_END","timeZone":"UTC"},"createdBy":"u","title":"t","media":"video","startAt":"a","durationMinutes":30,"inviteeIds":[],"channelIds":[],"occurrenceCount":1}"#
        );
    }
}
