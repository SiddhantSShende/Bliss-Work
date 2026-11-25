//! The single write path into `activity_events`, ported from `services/telemetry-svc/app/ingest.py`
//! and `security_mirror.py`. Everything that records activity (the beacon here; the Kafka consumer
//! and samplers later) funnels through [`insert_events`], so the clock clamp, the encryption of the
//! sensitive `detail` and the missing-partition recovery are written once.
//!
//! * heartbeats are liveness signals, never stored;
//! * a `client_event_id` is CLAIMED first (`client_event_claims`) so a retried event is a no-op even if
//!   its timestamp changed between attempts; the claim table's unique key also serialises replays;
//! * file open/download events get a derived `security` mirror row whose id is a UUIDv5 of the base id;
//! * the insert runs inside a SAVEPOINT so a failed insert undoes only itself (not the caller's RLS
//!   GUC or earlier writes), and a missing day-partition is created and the insert retried ONCE.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::BTreeMap;

use bliss_db::Tx;
use bliss_error::ApiError;
use chrono::{DateTime, Duration, FixedOffset, Offset, SecondsFormat, TimeZone, Utc};
use uuid::Uuid;

use crate::api::{TelemetryCryptor, WriteLimits};

/// Actions that are liveness signals, not activity, and are never stored.
pub const NON_EVENT_ACTIONS: [&str; 1] = ["heartbeat"];

/// Stable across processes and releases: retries of a base event always derive the SAME mirror id.
const MIRROR_NAMESPACE: Uuid = Uuid::from_u128(0x6f1f5a0e_3b1c_4c52_9a55_5f1f0a7c1b01);

/// `file.*` actions derived from the client's `attachment.*` reports. A client may NOT submit these.
pub const FILE_SECURITY_ACTIONS: [(&str, &str); 2] = [
    ("attachment.opened", "file.opened"),
    ("attachment.downloaded", "file.downloaded"),
];

pub fn is_security_mirror_action(action: &str) -> bool {
    FILE_SECURITY_ACTIONS
        .iter()
        .any(|(_, mirrored)| *mirrored == action)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActivityRow {
    pub org_id: Uuid,
    pub user_id: Uuid,
    /// Kept with its own UTC offset: the audit event reports it exactly as `isoformat()` would.
    pub occurred_at: DateTime<FixedOffset>,
    pub source: String,
    pub category: String,
    pub action: String,
    pub session_id: Option<Uuid>,
    pub surface: Option<String>,
    pub target_kind: Option<String>,
    pub target_id: Option<String>,
    pub duration_ms: Option<i64>,
    /// Free-form and encrypted at rest under the org DEK (a filename, a context name, ...).
    pub detail: BTreeMap<String, String>,
    pub client_event_id: Option<String>,
}

/// One row as it landed: the server-generated id and the index of the offered row it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inserted {
    pub id: Uuid,
    pub index: usize,
}

/// Bound a client-supplied timestamp to a plausible window (a wrong device clock must not write into
/// a dropped or non-existent partition, nor bury today's activity in 1970). `received_at` is stored by
/// the table default so the discrepancy stays visible. Server events keep their event time; only
/// future skew is bounded.
pub fn clamp_occurred_at(
    raw: Option<DateTime<FixedOffset>>,
    now: DateTime<Utc>,
    server_source: bool,
    limits: &WriteLimits,
) -> DateTime<FixedOffset> {
    let now_fixed = now.with_timezone(&Utc.fix());
    let Some(raw) = raw else {
        return now_fixed;
    };
    let latest = now_fixed + Duration::seconds(limits.max_clock_skew_future_seconds);
    if server_source {
        return raw.min(latest);
    }
    let earliest = now_fixed - Duration::seconds(limits.max_clock_backdate_seconds);
    raw.max(earliest).min(latest)
}

/// `datetime.fromisoformat(value.replace("Z", "+00:00"))`, with a naive result read as UTC. Unlike
/// Python 3.13 only RFC 3339 and the common naive forms are accepted (documented approximation).
pub fn parse_client_timestamp(value: &str) -> Option<DateTime<FixedOffset>> {
    let text = value.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(parsed) = DateTime::parse_from_rfc3339(&text.replace(' ', "T")) {
        return Some(parsed);
    }
    for format in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(text, format) {
            return Some(Utc.from_utc_datetime(&naive).with_timezone(&Utc.fix()));
        }
    }
    None
}

/// Python `datetime.isoformat()` of an aware datetime: fraction only when non-zero (6 digits).
pub fn python_isoformat(at: &DateTime<FixedOffset>) -> String {
    let base = at.format("%Y-%m-%dT%H:%M:%S").to_string();
    let micros = at.timestamp_subsec_micros();
    let offset = at.offset().local_minus_utc();
    let sign = if offset < 0 { '-' } else { '+' };
    let abs = offset.abs();
    let fraction = if micros == 0 {
        String::new()
    } else {
        format!(".{micros:06}")
    };
    format!(
        "{base}{fraction}{sign}{:02}:{:02}",
        abs / 3600,
        (abs % 3600) / 60
    )
}

/// The security row for a file-activity row, or `None` for any other row.
pub fn security_mirror_of(row: &ActivityRow) -> Option<ActivityRow> {
    let (_, action) = FILE_SECURITY_ACTIONS
        .iter()
        .find(|(offered, _)| *offered == row.action)?;
    Some(ActivityRow {
        org_id: row.org_id,
        user_id: row.user_id,
        session_id: row.session_id,
        occurred_at: row.occurred_at,
        source: row.source.clone(),
        category: "security".to_owned(),
        action: (*action).to_owned(),
        surface: row.surface.clone(),
        target_kind: row.target_kind.clone(),
        target_id: row.target_id.clone(),
        detail: row.detail.clone(),
        duration_ms: None,
        client_event_id: row
            .client_event_id
            .as_ref()
            .map(|id| Uuid::new_v5(&MIRROR_NAMESPACE, id.as_bytes()).to_string()),
    })
}

/// `json.dumps(detail, separators=(",", ":"), sort_keys=True)` with Python's default
/// `ensure_ascii=True` (non-ASCII becomes `\uXXXX`, astral characters surrogate pairs).
pub fn python_json_sorted(detail: &BTreeMap<String, String>) -> String {
    fn escape(text: &str, out: &mut String) {
        out.push('"');
        for ch in text.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{8}' => out.push_str("\\b"),
                '\u{c}' => out.push_str("\\f"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c if (c as u32) < 0x7f => out.push(c), // CPython escapes DEL (0x7f) too: ESCAPE_ASCII = [^ -~]
                c => {
                    let mut units = [0u16; 2];
                    for unit in c.encode_utf16(&mut units) {
                        out.push_str(&format!("\\u{unit:04x}"));
                    }
                }
            }
        }
        out.push('"');
    }
    let mut out = String::from("{");
    for (index, (key, value)) in detail.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        escape(key, &mut out);
        out.push(':');
        escape(value, &mut out);
    }
    out.push('}');
    out
}

fn db_error(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(context, error = %error, "telemetry database operation failed");
    ApiError::internal()
}

/// Insert a batch. Returns one entry per row ACTUALLY written (not necessarily one per row offered:
/// heartbeats are dropped and a retried client event is a no-op), pairing the server-generated id with
/// the index of the offered row. The caller owns the transaction and has already bound the RLS
/// context.
pub async fn insert_events(
    tx: &mut Tx,
    cryptor: &TelemetryCryptor,
    limits: &WriteLimits,
    rows: &[ActivityRow],
) -> Result<Vec<Inserted>, ApiError> {
    insert_events_classified(tx, cryptor, limits, rows)
        .await
        .map_err(|error| db_error("insert activity events", error))
}

/// Why an insert failed, with the database error kept intact so a consumer can read its SQLSTATE and tell
/// a permanently-bad row from a transient failure.
#[derive(Debug)]
pub enum InsertError {
    Database(sqlx::Error),
    Crypto(String),
    /// Anything else that is not a statement failure (opening or committing the transaction): transient.
    Other(String),
}

impl std::fmt::Display for InsertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database: {error}"),
            Self::Crypto(message) => write!(f, "crypto: {message}"),
            Self::Other(message) => write!(f, "{message}"),
        }
    }
}

impl From<sqlx::Error> for InsertError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl InsertError {
    /// The PostgreSQL SQLSTATE when the failure came from the server.
    pub fn sqlstate(&self) -> Option<String> {
        match self {
            Self::Database(sqlx::Error::Database(error)) => {
                error.code().map(|code| code.to_string())
            }
            _ => None,
        }
    }

    /// True when PostgreSQL rejected the row's VALUES, so no retry can succeed: SQLSTATE class 22 (data
    /// exception) or 23 (integrity constraint violation). Everything else (08 connection, 40 deadlock, 53
    /// resources, 57 statement timeout) is transient. "no partition of relation" is a 23514 too, but it is
    /// a missing partition (infrastructure), not a bad event, so it stays transient.
    pub fn is_permanent(&self) -> bool {
        let Self::Database(error) = self else {
            return false;
        };
        if is_missing_partition(error) {
            return false;
        }
        self.sqlstate()
            .is_some_and(|state| state.starts_with("22") || state.starts_with("23"))
    }
}

pub async fn insert_events_classified(
    tx: &mut Tx,
    cryptor: &TelemetryCryptor,
    limits: &WriteLimits,
    rows: &[ActivityRow],
) -> Result<Vec<Inserted>, InsertError> {
    let kept: Vec<(usize, &ActivityRow)> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| !NON_EVENT_ACTIONS.contains(&row.action.as_str()))
        .collect();
    if kept.is_empty() {
        return Ok(Vec::new());
    }
    let claimed = claim_client_events(tx, kept).await?;
    if claimed.is_empty() {
        return Ok(Vec::new());
    }
    let mut prepared = Vec::with_capacity(claimed.len());
    for (index, row) in &claimed {
        let detail_enc = if row.detail.is_empty() {
            None
        } else {
            cryptor
                .encrypt(
                    &mut *tx,
                    &row.org_id.to_string(),
                    Some(&python_json_sorted(&row.detail)),
                )
                .await
                .map_err(|error| InsertError::Crypto(error.to_string()))?
        };
        prepared.push((*index, Uuid::now_v7(), *row, detail_enc));
    }

    sqlx_exec(tx, "SAVEPOINT activity_insert").await?;
    let written = match execute_inserts(tx, &prepared).await {
        Ok(written) => {
            sqlx_exec(tx, "RELEASE SAVEPOINT activity_insert").await?;
            written
        }
        Err(error) => {
            sqlx_exec(tx, "ROLLBACK TO SAVEPOINT activity_insert").await?;
            sqlx_exec(tx, "RELEASE SAVEPOINT activity_insert").await?;
            if !is_missing_partition(&error) {
                return Err(InsertError::Database(error));
            }
            // A batch straddling midnight, or a first write after a long downtime, can arrive before a
            // partition exists for that day: create them and retry ONCE (never a loop).
            tracing::warn!(rows = prepared.len(), "activity_partition_missing");
            sqlx::query("SELECT ensure_activity_partitions($1)")
                .bind(limits.partition_days_ahead)
                .execute(tx.conn())
                .await
                .map(|_| ())?;
            execute_inserts(tx, &prepared).await?
        }
    };
    Ok(prepared
        .iter()
        .filter(|(_, id, _, _)| written.contains(id))
        .map(|(index, id, _, _)| Inserted {
            id: *id,
            index: *index,
        })
        .collect())
}

async fn sqlx_exec(tx: &mut Tx, statement: &'static str) -> Result<(), sqlx::Error> {
    sqlx::query(statement).execute(tx.conn()).await.map(|_| ())
}

/// Atomically claim client event ids before writing the partitioned rows. A row without a client
/// event id has nothing to claim and is always written.
async fn claim_client_events<'a>(
    tx: &mut Tx,
    rows: Vec<(usize, &'a ActivityRow)>,
) -> Result<Vec<(usize, &'a ActivityRow)>, sqlx::Error> {
    let mut claimed = Vec::with_capacity(rows.len());
    for (index, row) in rows {
        let Some(event_id) = &row.client_event_id else {
            claimed.push((index, row));
            continue;
        };
        let won = sqlx::query_scalar::<_, String>(
            "INSERT INTO client_event_claims (org_id, user_id, client_event_id) \
             VALUES ($1, $2, $3) ON CONFLICT DO NOTHING RETURNING client_event_id",
        )
        .bind(row.org_id)
        .bind(row.user_id)
        .bind(event_id)
        .fetch_optional(tx.conn())
        .await?;
        if won.is_some() {
            claimed.push((index, row));
        }
    }
    Ok(claimed)
}

async fn execute_inserts(
    tx: &mut Tx,
    rows: &[(usize, Uuid, &ActivityRow, Option<Vec<u8>>)],
) -> Result<std::collections::HashSet<Uuid>, sqlx::Error> {
    let mut written = std::collections::HashSet::new();
    // One statement per row: a batch is capped at 100 events (+ mirrors), so a round trip per row is
    // not a scale concern, and `RETURNING` says exactly which ids landed.
    for (_, id, row, detail_enc) in rows {
        let landed = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO activity_events ( \
                 id, org_id, user_id, session_id, occurred_at, source, category, action, \
                 surface, target_kind, target_id, duration_ms, detail_enc, client_event_id) \
             VALUES ($1, $2, $3, $4, CAST($5 AS timestamptz), $6, $7, $8, $9, $10, $11, $12, $13, $14) \
             ON CONFLICT (org_id, user_id, occurred_at, client_event_id) \
                 WHERE client_event_id IS NOT NULL \
             DO NOTHING \
             RETURNING id",
        )
        .bind(id)
        .bind(row.org_id)
        .bind(row.user_id)
        .bind(row.session_id)
        .bind(row.occurred_at.to_rfc3339_opts(SecondsFormat::Micros, false))
        .bind(&row.source)
        .bind(&row.category)
        .bind(&row.action)
        .bind(&row.surface)
        .bind(&row.target_kind)
        .bind(&row.target_id)
        .bind(row.duration_ms)
        .bind(detail_enc)
        .bind(&row.client_event_id)
        .fetch_optional(tx.conn())
        .await?;
        if let Some(landed) = landed {
            written.insert(landed);
        }
    }
    Ok(written)
}

/// Postgres 23514 `no partition of relation ...`. Matched on the message because 23514 is also a
/// plain CHECK violation and blanket-retrying those would hide real bugs.
fn is_missing_partition(error: &sqlx::Error) -> bool {
    error
        .to_string()
        .to_ascii_lowercase()
        .contains("no partition of relation")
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

    fn at(text: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(text).unwrap()
    }

    #[test]
    fn the_clock_clamp_bounds_both_directions_and_keeps_in_range_values() {
        let now = at("2026-11-20T12:00:00Z").with_timezone(&Utc);
        let l = limits();
        assert_eq!(
            clamp_occurred_at(None, now, false, &l),
            at("2026-11-20T12:00:00Z")
        );
        let in_range = at("2026-11-20T10:00:00+05:00");
        assert_eq!(
            clamp_occurred_at(Some(in_range), now, false, &l),
            in_range,
            "kept, with its offset"
        );
        assert_eq!(
            clamp_occurred_at(Some(at("1970-01-01T00:00:00Z")), now, false, &l),
            at("2026-11-19T12:00:00Z"),
            "no further back than a day"
        );
        assert_eq!(
            clamp_occurred_at(Some(at("2030-01-01T00:00:00Z")), now, false, &l),
            at("2026-11-20T12:05:00Z"),
            "no further ahead than the skew allowance"
        );
        // Server events keep their (possibly old) event time; only the future is bounded.
        assert_eq!(
            clamp_occurred_at(Some(at("2020-01-01T00:00:00Z")), now, true, &l),
            at("2020-01-01T00:00:00Z")
        );
    }

    #[test]
    fn mirror_rows_are_derived_only_for_file_events_with_a_stable_id() {
        let row = ActivityRow {
            org_id: Uuid::from_u128(1),
            user_id: Uuid::from_u128(2),
            occurred_at: at("2026-11-20T12:00:00Z"),
            source: "web".into(),
            category: "engagement".into(),
            action: "attachment.opened".into(),
            session_id: Some(Uuid::from_u128(3)),
            surface: None,
            target_kind: Some("file".into()),
            target_id: Some("f1".into()),
            duration_ms: Some(5),
            detail: BTreeMap::from([("filename".to_owned(), "a.pdf".to_owned())]),
            client_event_id: Some("evt-1".into()),
        };
        let mirror = security_mirror_of(&row).expect("a file open has a mirror");
        assert_eq!(
            (mirror.category.as_str(), mirror.action.as_str()),
            ("security", "file.opened")
        );
        assert_eq!(mirror.duration_ms, None);
        assert_eq!(mirror.detail, row.detail);
        assert_eq!(
            mirror.client_event_id,
            security_mirror_of(&row).unwrap().client_event_id,
            "stable"
        );
        assert_ne!(mirror.client_event_id, row.client_event_id);
        let other = ActivityRow {
            action: "page.view".into(),
            ..row.clone()
        };
        assert!(security_mirror_of(&other).is_none());
        assert!(is_security_mirror_action("file.downloaded"));
        assert!(!is_security_mirror_action("attachment.opened"));
        let nameless = ActivityRow {
            client_event_id: None,
            ..row
        };
        assert_eq!(security_mirror_of(&nameless).unwrap().client_event_id, None);
    }

    #[test]
    fn detail_json_matches_python_sorted_ascii_dumps() {
        let detail = BTreeMap::from([
            ("b".to_owned(), "x\"y".to_owned()),
            ("a".to_owned(), "é\n😀".to_owned()),
        ]);
        // json.dumps default ensure_ascii=True: non-ASCII becomes \uXXXX (astral chars as a surrogate pair).
        assert_eq!(
            python_json_sorted(&detail),
            r#"{"a":"\u00e9\n\ud83d\ude00","b":"x\"y"}"#
        );
        assert_eq!(python_json_sorted(&BTreeMap::new()), "{}");
    }

    /// Differential against CPython: `expected` was produced by running
    /// `json.dumps(d, separators=(",", ":"), sort_keys=True)` (ensure_ascii default) on the same pairs.
    #[test]
    fn detail_json_matches_cpython_on_hard_characters() {
        let detail = BTreeMap::from([
            ("k1".to_owned(), "\u{e9}".to_owned()),
            ("k2".to_owned(), "\u{1f600}".to_owned()),
            ("k3".to_owned(), "\u{2028}\u{2029}".to_owned()),
            ("k4".to_owned(), "\u{7f}".to_owned()),
            ("k5".to_owned(), "\u{1}\u{1f}\u{8}\u{c}".to_owned()),
            ("k6".to_owned(), "a\"b\\c/d".to_owned()),
            ("k7".to_owned(), "<&>".to_owned()),
            ("k8".to_owned(), "\u{ffff}\u{d7ff}\u{10ffff}".to_owned()),
            ("k9".to_owned(), "tab\u{9}here\u{d}\u{a}".to_owned()),
            ("\u{e9}".to_owned(), "key-nonascii".to_owned()),
            ("B".to_owned(), "b".to_owned()),
            ("a".to_owned(), "a".to_owned()),
        ]);
        let expected = r#"{"B":"b","a":"a","k1":"\u00e9","k2":"\ud83d\ude00","k3":"\u2028\u2029","k4":"\u007f","k5":"\u0001\u001f\b\f","k6":"a\"b\\c/d","k7":"<&>","k8":"\uffff\ud7ff\udbff\udfff","k9":"tab\there\r\n","\u00e9":"key-nonascii"}"#;
        assert_eq!(python_json_sorted(&detail), expected);
    }

    #[test]
    fn isoformat_and_timestamp_parsing_follow_python() {
        assert_eq!(
            python_isoformat(&at("2026-11-20T12:00:00Z")),
            "2026-11-20T12:00:00+00:00"
        );
        assert_eq!(
            python_isoformat(&at("2026-11-20T12:00:00.250+05:30")),
            "2026-11-20T12:00:00.250000+05:30"
        );
        assert_eq!(
            parse_client_timestamp("2026-11-20T12:00:00Z"),
            Some(at("2026-11-20T12:00:00Z"))
        );
        assert_eq!(
            parse_client_timestamp("2026-11-20T12:00:00").map(|t| python_isoformat(&t)),
            Some("2026-11-20T12:00:00+00:00".to_owned()),
            "a naive time is read as UTC"
        );
        assert_eq!(parse_client_timestamp("garbage"), None);
        assert_eq!(parse_client_timestamp(""), None);
    }
}
