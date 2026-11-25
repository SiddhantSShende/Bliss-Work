//! Calls, slice (a): the call model and the READ paths of `store/calls.go` (`getCallTx`, `appendCallsTx`, `GetCall`,
//! `ListChannelCalls`, `ListMyCalls`, `ListMyRingingCalls`, `rostersTx`, `activeSharesTx`, `seriesSummariesTx`) and the SQL fragments
//! of `calls_lifecycle.go` / `calls_adhoc.go` (`lapsedSQL`, `effectiveStatusSQL`, `effectiveEndedAtSQL`, `adhocDirectSQL`,
//! `adhocConferenceSQL`).
//!
//! The call tables use the CALLER variant of RLS (`app.org_id` + `app.user_id`, `Store::begin_caller`).
//!
//! DIFFERENCE (see REQUESTS.md, shared-crate request 7): Go widens the transaction to `app.bypass_rls` for the roster read
//! (`beginBypassGUC`/`restoreBypassGUC`), because a roster can contain participants of OTHER organizations (federated
//! meetings). `bliss_db::Tx` has no mid-transaction widening, so the roster is read in a SECOND, system-scope transaction, and
//! only for call ids the caller-scoped transaction already returned (authorization is unchanged). The price is that the two reads
//! are not one snapshot.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;

use bliss_db::Tx;
use serde::Serialize;
use sqlx::Row;
use sqlx::postgres::PgRow;
use uuid::Uuid;

use super::Store;
use super::channels::require_channel_member;
use crate::apierror::StoreError;

pub const CALL_DIRECT: &str = "DIRECT";
pub const CALL_CHANNEL: &str = "CHANNEL";
pub const CALL_MEETING: &str = "MEETING";
pub const CALL_SCHEDULED: &str = "SCHEDULED";
pub const CALL_LIVE: &str = "LIVE";
pub const CALL_ENDED: &str = "ENDED";
pub const CALL_CANCELLED: &str = "CANCELLED";
pub const ROLE_HOST: &str = "HOST";
pub const ROLE_PARTICIPANT: &str = "PARTICIPANT";

/// `metrics.CallTypeFor`.
pub fn call_type_for(kind: &str) -> &'static str {
    if kind == CALL_DIRECT {
        "direct"
    } else {
        "group"
    }
}

/// `MyCallsHistoryDays`.
pub const MY_CALLS_HISTORY_DAYS: i32 = 30;
/// `SeriesUpcomingInList`.
pub const SERIES_UPCOMING_IN_LIST: i64 = 3;

/// `to_char` of a timestamptz expression as Go's `tsPtr` formats it (`2006-01-02T15:04:05.000Z`, UTC); NULL stays NULL.
pub fn ts_sql(expr: &str) -> String {
    format!("to_char(({expr}) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')")
}

fn prefix(alias: &str) -> String {
    if alias.is_empty() {
        String::new()
    } else {
        format!("{alias}.")
    }
}

/// `lapsedSQL`: a SCHEDULED/LIVE call whose end time has passed (or that already has an `ended_at`) is over even if no sweeper
/// has said so yet.
pub fn lapsed_sql(alias: &str) -> String {
    let p = prefix(alias);
    format!(
        "({p}status IN ('SCHEDULED', 'LIVE') AND ({p}ended_at IS NOT NULL OR ({p}ends_at IS NOT NULL AND {p}ends_at <= now())))"
    )
}

/// `effectiveStatusSQL`.
pub fn effective_status_sql(alias: &str) -> String {
    format!(
        "(CASE WHEN {} THEN 'ENDED' ELSE {}status END)",
        lapsed_sql(alias),
        prefix(alias)
    )
}

/// `effectiveEndedAtSQL`.
pub fn effective_ended_at_sql(alias: &str) -> String {
    let p = prefix(alias);
    format!(
        "(CASE WHEN {} THEN COALESCE({p}ended_at, {p}ends_at) ELSE {p}ended_at END)",
        lapsed_sql(alias)
    )
}

/// `adhocDirectSQL`: an ad-hoc call (a DIRECT call nobody scheduled).
pub fn adhoc_direct_sql(alias: &str) -> String {
    let p = prefix(alias);
    format!("({p}kind = 'DIRECT' AND {p}scheduled_at IS NULL)")
}

/// `adhocConferenceSQL`: ad-hoc and past two seats.
pub fn adhoc_conference_sql(alias: &str) -> String {
    let p = prefix(alias);
    format!(
        "({} AND (SELECT count(*) FROM call_participants r WHERE r.call_id = {p}id) > 2)",
        adhoc_direct_sql(alias)
    )
}

/// `channelIDsVisible`: a meeting's channel ids only for a caller of the hosting org.
const CHANNEL_IDS_VISIBLE: &str = "(CASE WHEN org_id = NULLIF(current_setting('app.org_id', true), '')::uuid THEN channel_ids ELSE '{}'::uuid[] END)::text[]";

/// `CallParticipantDTO`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CallParticipantDto {
    #[serde(rename = "userId")]
    pub user_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    pub role: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(rename = "joinedAt", skip_serializing_if = "Option::is_none")]
    pub joined_at: Option<String>,
    #[serde(rename = "leftAt", skip_serializing_if = "Option::is_none")]
    pub left_at: Option<String>,
    #[serde(rename = "waitingSince", skip_serializing_if = "Option::is_none")]
    pub waiting_since: Option<String>,
    pub external: bool,
}

/// `CallShareDTO`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CallShareDto {
    pub id: String,
    #[serde(rename = "callId")]
    pub call_id: String,
    #[serde(rename = "userId")]
    pub user_id: String,
    pub source: String,
    #[serde(rename = "startedAt")]
    pub started_at: String,
}

/// `RecurrenceDTO`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RecurrenceDto {
    pub frequency: String,
    pub interval: i32,
    pub weekdays: Vec<i32>,
    #[serde(rename = "endCondition")]
    pub end_condition: String,
    #[serde(rename = "endDate", skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(rename = "occurrenceCount", skip_serializing_if = "Option::is_none")]
    pub occurrence_count: Option<i32>,
    #[serde(rename = "timeZone")]
    pub time_zone: String,
}

/// `SeriesSummaryDTO`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SeriesSummaryDto {
    pub id: String,
    pub status: String,
    pub recurrence: RecurrenceDto,
}

/// `CallDTO` (Go field order; `participants` is `omitempty`, so an empty roster is omitted; `activeShares` and `channelIds`
/// are always present).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CallDto {
    pub id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    pub kind: String,
    #[serde(rename = "channelId", skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    pub title: String,
    pub media: String,
    #[serde(rename = "createdBy")]
    pub created_by: String,
    #[serde(rename = "scheduledAt", skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<String>,
    #[serde(rename = "endsAt", skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<String>,
    #[serde(rename = "startedAt", skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(rename = "startedBy", skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    #[serde(rename = "endedAt", skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    pub status: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub participants: Vec<CallParticipantDto>,
    #[serde(rename = "activeShares")]
    pub active_shares: Vec<CallShareDto>,
    #[serde(rename = "recordingStatus", skip_serializing_if = "Option::is_none")]
    pub recording_status: Option<String>,
    #[serde(rename = "channelIds")]
    pub channel_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<SeriesSummaryDto>,
}

impl CallDto {
    /// `IsAdhocDirect`.
    pub fn is_adhoc_direct(&self) -> bool {
        self.kind == CALL_DIRECT && self.scheduled_at.is_none()
    }
}

fn opt_text(row: &PgRow, column: &str) -> Result<Option<String>, StoreError> {
    Ok(row.try_get::<Option<String>, _>(column)?)
}

/// `callIDsTx`.
pub(super) async fn call_ids(
    tx: &mut Tx,
    query: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
) -> Result<Vec<Uuid>, StoreError> {
    let rows = query.fetch_all(tx.conn()).await?;
    rows.iter()
        .map(|row| Ok(row.try_get::<Uuid, _>(0)?))
        .collect()
}

/// `seriesSummariesTx`.
async fn series_summaries(
    tx: &mut Tx,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, SeriesSummaryDto>, StoreError> {
    let mut out = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let rows = sqlx::query(
        "SELECT id, status, time_zone, frequency, frequency_interval, weekdays, end_condition, \
                to_char(end_date, 'YYYY-MM-DD') AS end_date, occurrence_limit \
           FROM call_series WHERE id = ANY($1::uuid[])",
    )
    .bind(ids)
    .fetch_all(tx.conn())
    .await?;
    for row in rows {
        let id: Uuid = row.try_get("id")?;
        let weekdays: Vec<i16> = row.try_get("weekdays")?;
        let end_condition: String = row.try_get("end_condition")?;
        // recurrence.EndAfterCount = "AFTER_OCCURRENCES": only then is the count part of the summary.
        let limit: Option<i32> = row.try_get("occurrence_limit")?;
        let occurrence_count = if end_condition == "AFTER_OCCURRENCES" {
            Some(limit.unwrap_or(0))
        } else {
            None
        };
        out.insert(
            id,
            SeriesSummaryDto {
                id: id.to_string(),
                status: row.try_get("status")?,
                recurrence: RecurrenceDto {
                    frequency: row.try_get("frequency")?,
                    interval: row.try_get("frequency_interval")?,
                    weekdays: weekdays.into_iter().map(i32::from).collect(),
                    end_condition,
                    end_date: opt_text(&row, "end_date")?,
                    occurrence_count,
                    time_zone: row.try_get("time_zone")?,
                },
            },
        );
    }
    Ok(out)
}

impl Store {
    /// `rostersTx` on a transaction that already runs under the system scope (sweepers, `end_call_system`), so it reads the same
    /// snapshot (including this transaction's uncommitted changes).
    pub(super) async fn rosters_in(
        tx: &mut Tx,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<(Uuid, CallParticipantDto)>>, StoreError> {
        let mut out: HashMap<Uuid, Vec<(Uuid, CallParticipantDto)>> = HashMap::new();
        if ids.is_empty() {
            return Ok(out);
        }
        let rows = sqlx::query(&format!(
            "SELECT p.call_id, p.user_id, p.org_id, p.role, COALESCE(up.username, '') AS username, \
                    {} AS joined, {} AS left_text, {} AS waiting \
               FROM call_participants p LEFT JOIN user_projection up ON up.user_id = p.user_id \
              WHERE p.call_id = ANY($1) ORDER BY p.call_id, p.created_at ASC",
            ts_sql("p.joined_at"),
            ts_sql("p.left_at"),
            ts_sql("p.waiting_since")
        ))
        .bind(ids)
        .fetch_all(tx.conn())
        .await?;
        for row in rows {
            let call: Uuid = row.try_get("call_id")?;
            let org: Uuid = row.try_get("org_id")?;
            out.entry(call).or_default().push((
                org,
                CallParticipantDto {
                    user_id: row.try_get::<Uuid, _>("user_id")?.to_string(),
                    org_id: org.to_string(),
                    role: row.try_get("role")?,
                    username: row.try_get("username")?,
                    joined_at: opt_text(&row, "joined")?,
                    left_at: opt_text(&row, "left_text")?,
                    waiting_since: opt_text(&row, "waiting")?,
                    external: false,
                },
            ));
        }
        Ok(out)
    }

    /// `rostersTx` for a caller-scoped read: a second, system-scope transaction (see the module doc).
    async fn rosters(
        &self,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<(Uuid, CallParticipantDto)>>, StoreError> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut tx = self.begin_bypass().await?;
        let out = Self::rosters_in(&mut tx, ids).await?;
        tx.commit().await?;
        Ok(out)
    }

    /// `appendCallsTx`: the DTOs for `ids`, in `ids` order (a call the caller's RLS hides is simply absent).
    pub(super) async fn calls_by_ids(
        &self,
        tx: &mut Tx,
        ids: &[Uuid],
    ) -> Result<Vec<CallDto>, StoreError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(&format!(
            "SELECT id, org_id, kind, channel_id, title, media, created_by, {} AS scheduled, {} AS ends, {} AS started, \
                    started_by, {} AS ended, {} AS status, {} AS created, series_id, {CHANNEL_IDS_VISIBLE} AS channel_ids \
               FROM calls WHERE id = ANY($1)",
            ts_sql("scheduled_at"),
            ts_sql("ends_at"),
            ts_sql("started_at"),
            ts_sql(&effective_ended_at_sql("")),
            effective_status_sql(""),
            ts_sql("created_at"),
        ))
        .bind(ids)
        .fetch_all(tx.conn())
        .await?;
        let mut by_id: HashMap<Uuid, CallDto> = HashMap::with_capacity(rows.len());
        let mut org_of: HashMap<Uuid, Uuid> = HashMap::new();
        let mut series_of: HashMap<Uuid, Uuid> = HashMap::new();
        for row in &rows {
            let id: Uuid = row.try_get("id")?;
            let org: Uuid = row.try_get("org_id")?;
            org_of.insert(id, org);
            if let Some(series) = row.try_get::<Option<Uuid>, _>("series_id")? {
                series_of.insert(id, series);
            }
            by_id.insert(
                id,
                CallDto {
                    id: id.to_string(),
                    org_id: org.to_string(),
                    kind: row.try_get("kind")?,
                    channel_id: row
                        .try_get::<Option<Uuid>, _>("channel_id")?
                        .map(|c| c.to_string()),
                    title: row.try_get("title")?,
                    media: row.try_get("media")?,
                    created_by: row.try_get::<Uuid, _>("created_by")?.to_string(),
                    scheduled_at: opt_text(row, "scheduled")?,
                    ends_at: opt_text(row, "ends")?,
                    started_at: opt_text(row, "started")?,
                    started_by: row
                        .try_get::<Option<Uuid>, _>("started_by")?
                        .map(|u| u.to_string()),
                    ended_at: opt_text(row, "ended")?,
                    status: row.try_get("status")?,
                    created_at: row.try_get("created")?,
                    participants: Vec::new(),
                    active_shares: Vec::new(),
                    recording_status: None,
                    channel_ids: row
                        .try_get::<Option<Vec<String>>, _>("channel_ids")?
                        .unwrap_or_default(),
                    series: None,
                },
            );
        }
        if !series_of.is_empty() {
            let mut distinct: Vec<Uuid> = series_of.values().copied().collect();
            distinct.sort();
            distinct.dedup();
            let summaries = series_summaries(tx, &distinct).await?;
            for (call, series) in &series_of {
                if let (Some(dto), Some(summary)) = (by_id.get_mut(call), summaries.get(series)) {
                    dto.series = Some(summary.clone());
                }
            }
        }
        let visible: Vec<Uuid> = by_id.keys().copied().collect();
        let share_rows = sqlx::query(&format!(
            "SELECT call_id, id, user_id, source, {} AS started FROM call_screenshares \
              WHERE call_id = ANY($1) AND stopped_at IS NULL ORDER BY call_id, started_at ASC",
            ts_sql("started_at")
        ))
        .bind(&visible)
        .fetch_all(tx.conn())
        .await?;
        for row in share_rows {
            let call: Uuid = row.try_get("call_id")?;
            if let Some(dto) = by_id.get_mut(&call) {
                dto.active_shares.push(CallShareDto {
                    id: row.try_get::<Uuid, _>("id")?.to_string(),
                    call_id: call.to_string(),
                    user_id: row.try_get::<Uuid, _>("user_id")?.to_string(),
                    source: row.try_get("source")?,
                    started_at: row.try_get("started")?,
                });
            }
        }
        let recordings = sqlx::query(
            "SELECT DISTINCT ON (call_id) call_id, status FROM call_recordings \
              WHERE call_id = ANY($1) AND status IN ('RECORDING', 'READY') ORDER BY call_id, started_at DESC",
        )
        .bind(&visible)
        .fetch_all(tx.conn())
        .await?;
        for row in recordings {
            if let Some(dto) = by_id.get_mut(&row.try_get::<Uuid, _>("call_id")?) {
                dto.recording_status = Some(row.try_get("status")?);
            }
        }
        // Rosters last, in their own system-scope transaction; a call the caller cannot see never reaches it.
        let rosters = if matches!(tx.scope(), bliss_db::Scope::System(_)) {
            Self::rosters_in(tx, &visible).await?
        } else {
            self.rosters(&visible).await?
        };
        for (call, roster) in rosters {
            let (Some(dto), Some(call_org)) = (by_id.get_mut(&call), org_of.get(&call)) else {
                continue;
            };
            dto.participants = roster
                .into_iter()
                .map(|(org, mut participant)| {
                    participant.external = org != *call_org; // `markExternal`
                    participant
                })
                .collect();
        }
        Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
    }

    /// `getCallTx` on its own caller-scoped transaction (`GetCall`): `Forbidden` when the call is absent or hidden by RLS.
    pub async fn get_call(
        &self,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
    ) -> Result<CallDto, StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let found = self
            .calls_by_ids(&mut tx, &[call])
            .await?
            .into_iter()
            .next();
        tx.commit().await?;
        found.ok_or(StoreError::Forbidden)
    }

    /// `ListChannelCalls`: open (not lapsed) calls of a channel the caller is a member of.
    pub async fn list_channel_calls(
        &self,
        org: Uuid,
        caller: Uuid,
        channel: Uuid,
        limit: i64,
    ) -> Result<Vec<CallDto>, StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        require_channel_member(&mut tx, org, channel, caller).await?;
        let ids = call_ids(
            &mut tx,
            sqlx::query(&format!(
                "SELECT id FROM calls WHERE channel_id = $1 AND status IN ('SCHEDULED', 'LIVE') AND NOT {} \
                  ORDER BY scheduled_at DESC NULLS FIRST LIMIT $2",
                lapsed_sql("")
            ))
            .bind(channel)
            .bind(limit),
        )
        .await?;
        let out = self.calls_by_ids(&mut tx, &ids).await?;
        tx.commit().await?;
        Ok(out)
    }

    /// `ListMyCalls`: live and scheduled calls plus the last 30 days of finished ones the caller sat in (ad-hoc 1:1 calls and
    /// channel calls of channels the caller left are excluded; a series shows at most 3 upcoming occurrences).
    pub async fn list_my_calls(
        &self,
        org: Uuid,
        caller: Uuid,
        limit: i64,
    ) -> Result<Vec<CallDto>, StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let eff_c = effective_status_sql("c");
        let ended_c = effective_ended_at_sql("c");
        let adhoc_c = adhoc_direct_sql("c");
        let sql = format!(
            "WITH eligible AS ( \
                SELECT c.id, COALESCE(c.scheduled_at, c.created_at) AS at, {eff_c} AS st, \
                       (c.series_id IS NOT NULL AND {eff_c} = 'SCHEDULED') AS upcoming_of_series, \
                       row_number() OVER (PARTITION BY c.series_id, {eff_c} ORDER BY c.scheduled_at) AS nth, \
                       COALESCE({ended_c}, c.scheduled_at, c.created_at) AS finished_at \
                  FROM calls c JOIN call_participants p ON p.call_id = c.id AND p.user_id = $1 \
                 WHERE NOT {adhoc_c} \
                   AND NOT (c.kind = 'CHANNEL' AND c.channel_id IS NOT NULL AND c.status IN ('SCHEDULED', 'LIVE') \
                            AND NOT EXISTS (SELECT 1 FROM channel_members m WHERE m.channel_id = c.channel_id AND m.user_id = $1)) \
             ), open_or_recent AS ( \
                SELECT * FROM eligible WHERE st IN ('SCHEDULED', 'LIVE') \
                   OR (st IN ('ENDED', 'CANCELLED') AND finished_at > now() - make_interval(days => $3)) \
             ), page AS ( \
                SELECT id, at FROM open_or_recent WHERE NOT upcoming_of_series OR nth <= $4 \
                 ORDER BY CASE st WHEN 'LIVE' THEN 0 WHEN 'SCHEDULED' THEN 1 ELSE 2 END, \
                          CASE WHEN st IN ('LIVE', 'SCHEDULED') THEN at END ASC, \
                          CASE WHEN st NOT IN ('LIVE', 'SCHEDULED') THEN at END DESC, id LIMIT $2 \
             ) SELECT id FROM page ORDER BY at DESC, id"
        );
        let ids = call_ids(
            &mut tx,
            sqlx::query(&sql)
                .bind(caller)
                .bind(limit)
                .bind(MY_CALLS_HISTORY_DAYS)
                .bind(SERIES_UPCOMING_IN_LIST),
        )
        .await?;
        let out = self.calls_by_ids(&mut tx, &ids).await?;
        tx.commit().await?;
        Ok(out)
    }

    /// `ListMyRingingCalls`: LIVE calls with an unexpired, unanswered ring for the caller.
    pub async fn list_my_ringing_calls(
        &self,
        org: Uuid,
        caller: Uuid,
    ) -> Result<Vec<CallDto>, StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let ids = call_ids(
            &mut tx,
            sqlx::query(
                "SELECT cp.call_id FROM call_participants cp JOIN calls c ON c.id = cp.call_id \
                  WHERE cp.user_id = $1 AND c.status = 'LIVE' AND cp.ring_expires_at IS NOT NULL AND cp.ring_expires_at > now() \
                    AND cp.joined_at IS NULL AND cp.left_at IS NULL AND cp.declined_at IS NULL AND cp.missed_at IS NULL",
            )
            .bind(caller),
        )
        .await?;
        let out = self.calls_by_ids(&mut tx, &ids).await?;
        tx.commit().await?;
        Ok(out)
    }
}

pub const DEFAULT_CALL_HISTORY_PAGE: i64 = 25;
pub const MAX_CALL_HISTORY_PAGE: i64 = 100;
pub const MAX_CALL_RANGE_DAYS: i64 = 92;
pub const MAX_CALL_RANGE_PAGE: i64 = 500;

const OCCURRENCE_START: &str = "COALESCE(c.scheduled_at, c.started_at, c.ended_at, c.created_at)";
const OCCURRENCE_END: &str =
    "COALESCE(c.ended_at, c.ends_at, c.scheduled_at, c.started_at, c.created_at)";

/// `CallPageDTO`.
#[derive(Debug, Clone, Serialize)]
pub struct CallPageDto {
    pub items: Vec<CallDto>,
    #[serde(rename = "nextCursor")]
    pub next_cursor: Option<String>,
}

/// `encodeTranscriptCursor`: `base64url-nopad({"at":..,"id":..})` (shared by the call history and the transcript pages).
pub fn encode_transcript_cursor(at: &str, id: &str) -> String {
    super::star_history::base64url_encode(
        serde_json::json!({ "at": at, "id": id })
            .to_string()
            .as_bytes(),
    )
}

/// `decodeTranscriptCursor` for a non-empty cursor: `(at text, id)`. `None` is any decode failure (the callers answer
/// `Forbidden`, like Go).
pub fn decode_transcript_cursor(cursor: &str) -> Option<(String, Uuid)> {
    let raw = super::star_history::base64url_decode(cursor)?;
    let value: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let at = super::inbox::rfc3339_or_none(value.get("at")?.as_str()?)?;
    let id = Uuid::parse_str(value.get("id")?.as_str()?).ok()?;
    Some((at, id))
}

/// `historySortKey`.
fn history_sort_key(call: &CallDto) -> String {
    [&call.scheduled_at, &call.started_at, &call.ended_at]
        .into_iter()
        .flatten()
        .find(|text| !text.is_empty())
        .cloned()
        .unwrap_or_else(|| call.created_at.clone())
}

impl Store {
    /// `OnCallUserIDs`: everyone of the org currently inside a LIVE call.
    pub async fn on_call_user_ids(&self, org: Uuid) -> Result<Vec<Uuid>, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let ids = call_ids(
            &mut tx,
            sqlx::query(
                "SELECT DISTINCT cp.user_id FROM call_participants cp JOIN calls c ON c.id = cp.call_id \
                  WHERE c.org_id = $1 AND c.status = 'LIVE' AND cp.joined_at IS NOT NULL AND cp.left_at IS NULL",
            )
            .bind(org),
        )
        .await?;
        tx.commit().await?;
        Ok(ids)
    }

    /// The two range checks the handler makes with Go's `time`: is `to` after `from`, and is the span wider than 92 days.
    pub async fn call_range_shape(&self, from: &str, to: &str) -> Result<(bool, bool), StoreError> {
        let mut tx = self.begin_bypass().await?;
        let row = sqlx::query(
            "SELECT ($2::text::timestamptz) > ($1::text::timestamptz) AS ordered, \
                    (($2::text::timestamptz) - ($1::text::timestamptz)) > make_interval(days => 92) AS wide",
        )
        .bind(from)
        .bind(to)
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok((row.try_get("ordered")?, row.try_get("wide")?))
    }

    /// `ListMyCallsInRange`: calls overlapping `(from, to)` the caller sat in (ad-hoc 1:1 calls excluded), at most 500.
    pub async fn list_my_calls_in_range(
        &self,
        org: Uuid,
        caller: Uuid,
        from: &str,
        to: &str,
    ) -> Result<Vec<CallDto>, StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let adhoc = adhoc_direct_sql("c");
        let sql = format!(
            "SELECT c.id FROM calls c JOIN call_participants p ON p.call_id = c.id AND p.user_id = $1 \
              WHERE {OCCURRENCE_START} < $3::text::timestamptz AND {OCCURRENCE_END} > $2::text::timestamptz AND NOT {adhoc} \
              ORDER BY {OCCURRENCE_START} ASC, c.id ASC LIMIT $4"
        );
        let ids = call_ids(
            &mut tx,
            sqlx::query(&sql)
                .bind(caller)
                .bind(from)
                .bind(to)
                .bind(MAX_CALL_RANGE_PAGE),
        )
        .await?;
        let out = self.calls_by_ids(&mut tx, &ids).await?;
        tx.commit().await?;
        Ok(out)
    }

    /// `ListMyCallHistory`: finished (ENDED/CANCELLED) calls the caller sat in, newest first, keyset-paged by
    /// `(occurrence time, id)`. A malformed cursor is `Forbidden` (Go).
    pub async fn list_my_call_history(
        &self,
        org: Uuid,
        caller: Uuid,
        cursor: &str,
        limit: i64,
    ) -> Result<CallPageDto, StoreError> {
        let limit = if limit <= 0 {
            DEFAULT_CALL_HISTORY_PAGE
        } else {
            limit.min(MAX_CALL_HISTORY_PAGE)
        };
        let (cursor_at, cursor_id) = if cursor.is_empty() {
            // Ignored by the `$2 = ''` arm of the query; must still be a valid timestamp / uuid.
            ("1970-01-01T00:00:00Z".to_owned(), Uuid::max())
        } else {
            decode_transcript_cursor(cursor).ok_or(StoreError::Forbidden)?
        };
        let mut tx = self.begin_caller(org, caller).await?;
        let adhoc = adhoc_direct_sql("c");
        let sql = format!(
            "SELECT c.id FROM calls c JOIN call_participants p ON p.call_id = c.id AND p.user_id = $1 \
              WHERE c.status IN ('ENDED', 'CANCELLED') AND NOT {adhoc} \
                AND ($2 = '' OR {OCCURRENCE_START} < $3::text::timestamptz \
                     OR ({OCCURRENCE_START} = $3::text::timestamptz AND c.id < $4)) \
              ORDER BY {OCCURRENCE_START} DESC, c.id DESC LIMIT $5"
        );
        let mut ids = call_ids(
            &mut tx,
            sqlx::query(&sql)
                .bind(caller)
                .bind(cursor)
                .bind(&cursor_at)
                .bind(cursor_id)
                .bind(limit + 1),
        )
        .await?;
        let more = ids.len() as i64 > limit;
        if more {
            ids.truncate(limit as usize);
        }
        let items = self.calls_by_ids(&mut tx, &ids).await?;
        tx.commit().await?;
        let next_cursor = match (more, items.last()) {
            (true, Some(last)) => Some(encode_transcript_cursor(&history_sort_key(last), &last.id)),
            _ => None,
        };
        Ok(CallPageDto { items, next_cursor })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_fragments_match_go() {
        assert_eq!(
            lapsed_sql("c"),
            "(c.status IN ('SCHEDULED', 'LIVE') AND (c.ended_at IS NOT NULL OR (c.ends_at IS NOT NULL AND c.ends_at <= now())))"
        );
        assert!(
            effective_status_sql("").starts_with("(CASE WHEN (status IN ('SCHEDULED', 'LIVE')")
        );
        assert!(effective_status_sql("").ends_with("THEN 'ENDED' ELSE status END)"));
        assert_eq!(
            adhoc_direct_sql("c"),
            "(c.kind = 'DIRECT' AND c.scheduled_at IS NULL)"
        );
        assert!(
            adhoc_conference_sql("c")
                .contains("count(*) FROM call_participants r WHERE r.call_id = c.id) > 2")
        );
        assert!(effective_ended_at_sql("c").contains("COALESCE(c.ended_at, c.ends_at)"));
    }

    #[test]
    fn dto_omits_empty_participants_but_keeps_shares_and_channel_ids() {
        let dto = CallDto {
            id: "i".into(),
            org_id: "o".into(),
            kind: "DIRECT".into(),
            channel_id: None,
            title: String::new(),
            media: "audio".into(),
            created_by: "u".into(),
            scheduled_at: None,
            ends_at: None,
            started_at: None,
            started_by: None,
            ended_at: None,
            status: "LIVE".into(),
            created_at: "t".into(),
            participants: vec![],
            active_shares: vec![],
            recording_status: None,
            channel_ids: vec![],
            series: None,
        };
        assert_eq!(
            serde_json::to_string(&dto).unwrap(),
            r#"{"id":"i","orgId":"o","kind":"DIRECT","title":"","media":"audio","createdBy":"u","status":"LIVE","createdAt":"t","activeShares":[],"channelIds":[]}"#
        );
        assert!(dto.is_adhoc_direct());
    }

    #[test]
    fn participant_dto_shape() {
        let p = CallParticipantDto {
            user_id: "u".into(),
            org_id: "o".into(),
            role: "HOST".into(),
            username: String::new(),
            joined_at: Some("j".into()),
            left_at: None,
            waiting_since: None,
            external: true,
        };
        assert_eq!(
            serde_json::to_string(&p).unwrap(),
            r#"{"userId":"u","orgId":"o","role":"HOST","joinedAt":"j","external":true}"#
        );
    }
}
