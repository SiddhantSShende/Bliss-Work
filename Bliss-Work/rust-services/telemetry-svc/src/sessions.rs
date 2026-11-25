//! Session lifecycle, ported from `services/telemetry-svc/app/sessions.py`: open on the first
//! beat, advance on each one, close on the last (or, when nothing arrives, the sweeper closes it
//! where it was last seen).
//!
//! A session is ONE CLIENT INSTANCE (five tabs of one browser share an id). Heartbeats, not the
//! gateway's presence, are the source of truth for online/offline: if the goodbye is missed the error
//! is bounded to one timeout window, not infinity.
//!
//! What one beat is CREDITED is decided here, never taken from the client:
//! * on an existing session, claimed active time is capped at the real elapsed time since the last
//!   beat, and idle at what is left of that elapsed time;
//! * a NEW session has no earlier beat to measure against, so its claim is capped at one honest flush
//!   interval (`first_beat_max_credit_ms`) and a client minting sessions faster than a person could
//!   open them (`max_new_sessions_per_minute`) gets none;
//! * a client whose session the sweeper closed gets a NEW session (reviving the closed row would
//!   erase the gap the record exists to show), and the ack hands the new id back.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use bliss_error::ApiError;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use sqlx::Row;
use uuid::Uuid;

use crate::api::{TelemetryCryptor, WriteLimits};
use crate::session_device::{device_label, ip_prefix};

/// What one beat did to its session: the id and exactly how much time the server credited.
#[derive(Debug, Clone, PartialEq)]
pub struct Touched {
    pub session_id: Uuid,
    pub created: bool,
    /// `last_seen_at` before this beat; `None` for a session opened by it.
    pub prev_seen: Option<DateTime<Utc>>,
    pub credited_active_ms: i64,
    pub credited_idle_ms: i64,
}

/// Everything `open_or_touch_detail` needs about the beat.
pub struct Beat<'a> {
    pub session_id: Option<Uuid>,
    pub org_id: Uuid,
    pub user_id: Uuid,
    pub source: &'a str,
    pub at: DateTime<Utc>,
    pub active_ms: i64,
    pub idle_ms: i64,
    pub user_agent: Option<&'a str>,
    pub ip: Option<&'a str>,
    pub device_id: Option<Uuid>,
}

fn db_error(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(context, error = %error, "telemetry database operation failed");
    ApiError::internal()
}

fn pg_time(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// Advance an existing OPEN session, or open one. The caller owns the transaction and has already
/// bound the org RLS context.
pub async fn open_or_touch_detail(
    tx: &mut Tx,
    cryptor: &TelemetryCryptor,
    limits: &WriteLimits,
    beat: &Beat<'_>,
) -> Result<Touched, ApiError> {
    let mut sid = beat.session_id.unwrap_or_else(Uuid::now_v7);
    if let Some(touched) = touch_session(tx, sid, beat).await? {
        return Ok(touched);
    }
    // No OPEN row. Three situations that must not be conflated: the first beat of a new client (insert
    // with this id); a concurrent beat for the same not-yet-created id that won the insert race (the
    // retried touch lands on its open row); a client whose session the sweeper closed (the id is TAKEN
    // by a closed row, so the retried touch matches nothing: mint a new session).
    let org_text = beat.org_id.to_string();
    let ip_enc = cryptor
        .encrypt(&mut *tx, &org_text, beat.ip)
        .await
        .map_err(|error| db_error("encrypt session ip", error))?;
    let ua_enc = cryptor
        .encrypt(&mut *tx, &org_text, beat.user_agent)
        .await
        .map_err(|error| db_error("encrypt session user agent", error))?;
    let (credit_active, credit_idle) = first_beat_credit(tx, limits, beat).await?;
    let label = device_label(beat.user_agent, beat.source);
    let prefix = ip_prefix(beat.ip);
    let insert = |id: Uuid| {
        let (label, prefix, ip_enc, ua_enc) = (
            label.clone(),
            prefix.clone(),
            ip_enc.clone(),
            ua_enc.clone(),
        );

        sqlx::query(
            "INSERT INTO user_sessions ( \
                 id, org_id, user_id, source, device_label, started_at, last_seen_at, \
                 active_ms, idle_ms, ip_prefix, ip_enc, user_agent_enc, device_id) \
             VALUES ($1, $2, $3, $4, $5, CAST($6 AS timestamptz), CAST($6 AS timestamptz), \
                     $7, $8, $9, $10, $11, CAST($12 AS uuid)) \
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(id)
        .bind(beat.org_id)
        .bind(beat.user_id)
        .bind(beat.source.to_owned())
        .bind(label)
        .bind(pg_time(beat.at))
        .bind(credit_active)
        .bind(credit_idle)
        .bind(prefix)
        .bind(ip_enc)
        .bind(ua_enc)
        .bind(beat.device_id)
    };
    let inserted = insert(sid)
        .execute(tx.conn())
        .await
        .map_err(|error| db_error("open session", error))?;
    if inserted.rows_affected() > 0 {
        return Ok(Touched {
            session_id: sid,
            created: true,
            prev_seen: None,
            credited_active_ms: credit_active,
            credited_idle_ms: credit_idle,
        });
    }
    // Someone else's INSERT won the id we chose: retry the touch against whatever is there now.
    if let Some(touched) = touch_session(tx, sid, beat).await? {
        return Ok(touched);
    }
    sid = Uuid::now_v7();
    insert(sid)
        .execute(tx.conn())
        .await
        .map_err(|error| db_error("open replacement session", error))?;
    Ok(Touched {
        session_id: sid,
        created: true,
        prev_seen: None,
        credited_active_ms: credit_active,
        credited_idle_ms: credit_idle,
    })
}

/// The credited-time UPDATE for an OPEN session (locking it first). `None` when there is no open row.
async fn touch_session(
    tx: &mut Tx,
    sid: Uuid,
    beat: &Beat<'_>,
) -> Result<Option<Touched>, ApiError> {
    const ELAPSED: &str = "GREATEST(FLOOR(EXTRACT(EPOCH FROM (CAST($4 AS timestamptz) - s.last_seen_at)) * 1000), 0)::bigint";
    let sql = format!(
        "WITH prev AS ( \
             SELECT id, last_seen_at, active_ms, idle_ms FROM user_sessions \
              WHERE id = $1 AND org_id = $2 AND user_id = $3 AND ended_at IS NULL FOR UPDATE) \
         UPDATE user_sessions s \
            SET last_seen_at = GREATEST(s.last_seen_at, CAST($4 AS timestamptz)), \
                active_ms = s.active_ms + LEAST(GREATEST(CAST($5 AS bigint), 0), {ELAPSED}), \
                idle_ms = s.idle_ms + LEAST(GREATEST(CAST($6 AS bigint), 0), \
                    GREATEST({ELAPSED} - LEAST(GREATEST(CAST($5 AS bigint), 0), {ELAPSED}), 0)), \
                device_id = COALESCE(s.device_id, CAST($7 AS uuid)) \
           FROM prev WHERE s.id = prev.id \
         RETURNING to_char(prev.last_seen_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS prev_seen, \
                   (s.active_ms - prev.active_ms) AS d_active, (s.idle_ms - prev.idle_ms) AS d_idle"
    );
    let row = sqlx::query(&sql)
        .bind(sid)
        .bind(beat.org_id)
        .bind(beat.user_id)
        .bind(pg_time(beat.at))
        .bind(beat.active_ms)
        .bind(beat.idle_ms)
        .bind(beat.device_id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| db_error("touch session", error))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let read = |error: sqlx::Error| db_error("read touched session", error);
    let prev_text: String = row.try_get("prev_seen").map_err(read)?;
    let prev_seen = DateTime::parse_from_rfc3339(&prev_text)
        .map_err(|error| db_error("parse previous last_seen_at", error))?
        .with_timezone(&Utc);
    Ok(Some(Touched {
        session_id: sid,
        created: false,
        prev_seen: Some(prev_seen),
        credited_active_ms: row.try_get::<i64, _>("d_active").map_err(read)?,
        credited_idle_ms: row.try_get::<i64, _>("d_idle").map_err(read)?,
    }))
}

/// How much of a NEW session's claimed time to believe. Capped at one honest flush interval, and
/// nothing at all when this user is minting sessions faster than a person could open them.
async fn first_beat_credit(
    tx: &mut Tx,
    limits: &WriteLimits,
    beat: &Beat<'_>,
) -> Result<(i64, i64), ApiError> {
    let recent = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM user_sessions \
         WHERE org_id = $1 AND user_id = $2 AND started_at > CAST($3 AS timestamptz)",
    )
    .bind(beat.org_id)
    .bind(beat.user_id)
    .bind(pg_time(beat.at - Duration::minutes(1)))
    .fetch_one(tx.conn())
    .await
    .map_err(|error| db_error("count recent sessions", error))?;
    Ok(credit_for_new_session(
        limits,
        recent,
        beat.active_ms,
        beat.idle_ms,
    ))
}

/// The pure part of [`first_beat_credit`].
pub(crate) fn credit_for_new_session(
    limits: &WriteLimits,
    recent_sessions: i64,
    active_ms: i64,
    idle_ms: i64,
) -> (i64, i64) {
    if recent_sessions >= limits.max_new_sessions_per_minute {
        tracing::warn!(
            reason = "session_flood",
            recent = recent_sessions,
            "first_beat_credit_withheld"
        );
        return (0, 0);
    }
    let cap = limits.first_beat_max_credit_ms;
    let active = active_ms.max(0).min(cap);
    let idle = idle_ms.max(0).min(cap - active);
    if active != active_ms || idle != idle_ms {
        tracing::info!(
            claimed_active = active_ms,
            claimed_idle = idle_ms,
            cap,
            "first_beat_credit_capped"
        );
    }
    (active, idle)
}

/// Close an OPEN session of this user at `at` with `reason`.
pub async fn close(
    tx: &mut Tx,
    session_id: Uuid,
    org_id: Uuid,
    user_id: Uuid,
    reason: &str,
    at: DateTime<Utc>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE user_sessions \
            SET ended_at = COALESCE(CAST($1 AS timestamptz), last_seen_at), end_reason = $2 \
          WHERE id = $3 AND org_id = $4 AND user_id = $5 AND ended_at IS NULL",
    )
    .bind(pg_time(at))
    .bind(reason)
    .bind(session_id)
    .bind(org_id)
    .bind(user_id)
    .execute(tx.conn())
    .await
    .map(|_| ())
    .map_err(|error| db_error("close session", error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> WriteLimits {
        WriteLimits {
            first_beat_max_credit_ms: 120_000,
            max_new_sessions_per_minute: 10,
            max_clock_skew_future_seconds: 300,
            max_clock_backdate_seconds: 86_400,
            partition_days_ahead: 30,
        }
    }

    #[test]
    fn a_new_sessions_claim_is_capped_and_a_flood_gets_nothing() {
        let l = limits();
        assert_eq!(
            credit_for_new_session(&l, 0, 30_000, 10_000),
            (30_000, 10_000)
        );
        assert_eq!(
            credit_for_new_session(&l, 0, 86_400_000, 86_400_000),
            (120_000, 0),
            "one request cannot book 24 h"
        );
        assert_eq!(
            credit_for_new_session(&l, 0, 100_000, 100_000),
            (100_000, 20_000),
            "idle gets what the cap has left"
        );
        assert_eq!(
            credit_for_new_session(&l, 0, -5, -5),
            (0, 0),
            "negative claims are floored"
        );
        assert_eq!(
            credit_for_new_session(&l, 9, 1_000, 0),
            (1_000, 0),
            "below the flood threshold"
        );
        assert_eq!(
            credit_for_new_session(&l, 10, 1_000, 1_000),
            (0, 0),
            "at the threshold: a flood"
        );
    }
}
