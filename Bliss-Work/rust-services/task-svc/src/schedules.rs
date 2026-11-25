//! Schedules: list, cancel and reschedule, ported from `services/task-svc/app/routes/schedules.py`.
//!
//! * `GET    /api/v1/tasks/schedules`               the caller's ACTIVE schedules, soonest first
//! * `DELETE /api/v1/tasks/schedules/{schedule_id}` cancel (404 unless it is the caller's ACTIVE one)
//! * `PATCH  /api/v1/tasks/schedules/{schedule_id}` move `nextRunAt` (409 past the task's deadline)
//!
//! Creation of schedules lives in task creation and the occurrence logic in the schedule worker, which
//! both need time-zone arithmetic (decision packet D-T1) and are not ported yet. Reading a stored
//! deadline RULE back needs none: the rule columns are returned as stored.
//!
//! `UpdateScheduleRequest.nextRunAt` is a pydantic `datetime`. Fixed-offset ISO-8601 is parsed by
//! hand here (no library needed): it must carry an offset ("must include a timezone") and lie in
//! the future. Known approximations: numeric (unix) input is rejected, pydantic's exact
//! `datetime_parsing` messages are not reproduced, and "now" is the replica clock as in the legacy
//! validator.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request};
use bliss_auth::authenticate::Principal;
use bliss_db::{Db, Tenant};
use bliss_error::{ApiError, FieldError, Loc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::app::{
    AppState, TaskCryptor, authenticated, internal_db_error, parse_org, parse_user,
};
use crate::comments::{RawBody, bearer, parse_uuid, python_iso, read_body, timestamp_text};
use crate::validate::{body_object, validation_error};

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeadlineRuleSpec {
    pub kind: String,
    pub amount: Option<i32>,
    pub unit: Option<String>,
    pub time: Option<String>,
    pub time_zone: String,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTask {
    pub schedule_id: String,
    pub title: String,
    pub description: String,
    pub project_id: Option<String>,
    pub channel_id: Option<String>,
    pub channel_ids: Vec<String>,
    pub kind: String,
    pub scheduled_for: Option<String>,
    pub start_at: String,
    pub next_run_at: String,
    pub frequency: Option<String>,
    pub interval: Option<i32>,
    pub weekdays: Vec<i32>,
    pub monthly_rule: Option<String>,
    pub monthly_day: Option<i32>,
    pub monthly_ordinal: Option<i32>,
    pub monthly_weekday: Option<i32>,
    pub end_condition: String,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<i32>,
    pub occurrence_count: i32,
    pub assignees: Vec<Value>,
    pub deadline_at: Option<String>,
    pub deadline_rule: Option<DeadlineRuleSpec>,
}

// ---------------------------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------------------------

pub async fn list_schedules_route(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ScheduledTask>>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    list_schedules(&state.db, &state.cryptor, &principal)
        .await
        .map(Json)
}

pub async fn cancel_schedule_route(
    State(state): State<AppState>,
    Path(schedule_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "DELETE", None)
            .await,
    )?;
    cancel_schedule(&state.db, &principal, &schedule_id)
        .await
        .map(Json)
}

pub async fn update_schedule_route(
    State(state): State<AppState>,
    Path(schedule_id): Path<String>,
    request: Request<Body>,
) -> Result<Json<Value>, ApiError> {
    let (headers, raw) = read_body(request).await?;
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "PATCH", None)
            .await,
    )?;
    let next_run = validate_update_schedule(&raw, now_micros())?;
    update_schedule(&state.db, &principal, &schedule_id, &next_run)
        .await
        .map(Json)
}

// ---------------------------------------------------------------------------------------------
// Operations
// ---------------------------------------------------------------------------------------------

pub async fn list_schedules(
    db: &Db,
    cryptor: &TaskCryptor,
    principal: &Principal,
) -> Result<Vec<ScheduledTask>, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let org_id = org.as_uuid();
    let org_text = org_id.to_string();
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin list schedules", error))?;
    let sql = format!(
        "SELECT s.id, s.title_enc, s.description_enc, s.project_id, s.channel_id, \
                s.channel_ids, s.kind::text AS kind, \
                {scheduled_for} AS scheduled_for, {start_at} AS start_at, \
                {next_run_at} AS next_run_at, s.frequency::text AS frequency, \
                s.frequency_interval::int4 AS frequency_interval, s.weekdays::int4[] AS weekdays, \
                s.monthly_rule::text AS monthly_rule, s.monthly_day::int4 AS monthly_day, \
                s.monthly_ordinal::int4 AS monthly_ordinal, \
                s.monthly_weekday::int4 AS monthly_weekday, \
                s.end_condition::text AS end_condition, {end_at} AS end_at, \
                s.occurrence_limit::int4 AS occurrence_limit, \
                s.occurrence_count::int4 AS occurrence_count, {deadline_at} AS deadline_at, \
                s.deadline_kind::text AS deadline_kind, s.deadline_amount::int4 AS deadline_amount, \
                s.deadline_unit::text AS deadline_unit, \
                to_char(s.deadline_time, 'HH24:MI') AS deadline_time, \
                s.deadline_tz::text AS deadline_tz, \
                COALESCE((SELECT json_agg(json_build_object(\
                    'userId', u.user_id, 'username', u.username, \
                    'displayName', COALESCE(u.display_name, '')) ORDER BY u.username) \
                  FROM user_projection u WHERE u.org_id = s.org_id \
                   AND u.user_id = ANY(s.assignee_ids)), '[]'::json)::text AS assignees \
         FROM task_schedules s \
         WHERE s.org_id = $1 AND s.sender_id = $2 AND s.status = 'ACTIVE' \
         ORDER BY s.next_run_at, s.id",
        scheduled_for = timestamp_text("s.scheduled_for"),
        start_at = timestamp_text("s.start_at"),
        next_run_at = timestamp_text("s.next_run_at"),
        end_at = timestamp_text("s.end_at"),
        deadline_at = timestamp_text("s.deadline_at"),
    );
    let rows = sqlx::query(&sql)
        .bind(org_id)
        .bind(me.as_uuid())
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("list schedules", error))?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let read = |error: sqlx::Error| internal_db_error("read schedule row", error);
        let id: Uuid = row.try_get("id").map_err(read)?;
        let title_enc: Option<Vec<u8>> = row.try_get("title_enc").map_err(read)?;
        let description_enc: Option<Vec<u8>> = row.try_get("description_enc").map_err(read)?;
        let project_id: Option<Uuid> = row.try_get("project_id").map_err(read)?;
        let channel_id: Option<Uuid> = row.try_get("channel_id").map_err(read)?;
        let channel_array: Option<Vec<Uuid>> = row.try_get("channel_ids").map_err(read)?;
        let timestamp = |name: &str| -> Result<Option<String>, ApiError> {
            let value: Option<String> = row.try_get(name).map_err(read)?;
            Ok(value.map(|text| python_iso(&text)))
        };
        // A schedule written before migration 012 has only the legacy single `channel_id`.
        let mut channel_ids: Vec<String> = channel_array
            .unwrap_or_default()
            .iter()
            .map(Uuid::to_string)
            .collect();
        if channel_ids.is_empty() {
            channel_ids.extend(channel_id.map(|value| value.to_string()));
        }
        let assignees: Value = serde_json::from_str(&row.try_get::<String, _>("assignees").map_err(read)?)
            .map_err(|error| internal_db_error("decode schedule assignees", error))?;
        let deadline_kind: Option<String> = row.try_get("deadline_kind").map_err(read)?;
        let deadline_rule = match deadline_kind {
            None => None,
            Some(kind) => Some(DeadlineRuleSpec {
                kind,
                amount: row.try_get("deadline_amount").map_err(read)?,
                unit: row.try_get("deadline_unit").map_err(read)?,
                time: row.try_get("deadline_time").map_err(read)?,
                time_zone: row.try_get("deadline_tz").map_err(read)?,
            }),
        };
        out.push(ScheduledTask {
            schedule_id: id.to_string(),
            title: cryptor
                .decrypt(&mut tx, &org_text, title_enc.as_deref())
                .await
                .map_err(|error| internal_db_error("decrypt schedule title", error))?
                .unwrap_or_default(),
            description: cryptor
                .decrypt(&mut tx, &org_text, description_enc.as_deref())
                .await
                .map_err(|error| internal_db_error("decrypt schedule description", error))?
                .unwrap_or_default(),
            project_id: project_id.map(|value| value.to_string()),
            // `channelId` is the first channel, kept for existing readers.
            channel_id: channel_ids.first().cloned(),
            channel_ids,
            kind: row.try_get("kind").map_err(read)?,
            scheduled_for: timestamp("scheduled_for")?,
            start_at: timestamp("start_at")?.unwrap_or_default(),
            next_run_at: timestamp("next_run_at")?.unwrap_or_default(),
            frequency: row.try_get("frequency").map_err(read)?,
            interval: row.try_get("frequency_interval").map_err(read)?,
            weekdays: row
                .try_get::<Option<Vec<i32>>, _>("weekdays")
                .map_err(read)?
                .unwrap_or_default(),
            monthly_rule: row.try_get("monthly_rule").map_err(read)?,
            monthly_day: row.try_get("monthly_day").map_err(read)?,
            monthly_ordinal: row.try_get("monthly_ordinal").map_err(read)?,
            monthly_weekday: row.try_get("monthly_weekday").map_err(read)?,
            end_condition: row.try_get("end_condition").map_err(read)?,
            end_at: timestamp("end_at")?,
            occurrence_limit: row.try_get("occurrence_limit").map_err(read)?,
            occurrence_count: row.try_get("occurrence_count").map_err(read)?,
            assignees: assignees.as_array().cloned().unwrap_or_default(),
            deadline_at: timestamp("deadline_at")?,
            deadline_rule,
        });
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit list schedules", error))?;
    Ok(out)
}

/// Cancel the caller's own ACTIVE schedule. 404 for anything else (another sender's, another org's,
/// already cancelled or completed): existence is not disclosed.
pub async fn cancel_schedule(
    db: &Db,
    principal: &Principal,
    schedule_id: &str,
) -> Result<Value, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let schedule_uuid = parse_uuid(schedule_id)?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin cancel schedule", error))?;
    let result = sqlx::query(
        "UPDATE task_schedules SET status = 'CANCELLED', updated_at = now() \
         WHERE id = $1 AND org_id = $2 AND sender_id = $3 AND status = 'ACTIVE'",
    )
    .bind(schedule_uuid)
    .bind(org.as_uuid())
    .bind(me.as_uuid())
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("cancel schedule", error))?;
    if result.rows_affected() != 1 {
        return Err(ApiError::new(404, "schedule not found"));
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit cancel schedule", error))?;
    Ok(json!({"scheduleId": schedule_id, "status": "CANCELLED"}))
}

/// Move the next run to `next_run` (a normalised, offset-carrying timestamp from
/// [`validate_update_schedule`]). A one-off task's absolute deadline must stay after the moment it
/// lands, compared in SQL against the row being updated so the check and the write see the same row.
pub async fn update_schedule(
    db: &Db,
    principal: &Principal,
    schedule_id: &str,
    next_run: &str,
) -> Result<Value, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let schedule_uuid = parse_uuid(schedule_id)?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin update schedule", error))?;
    let result = sqlx::query(
        "UPDATE task_schedules SET next_run_at = CAST($1 AS timestamptz), \
             scheduled_for = CASE WHEN kind = 'SCHEDULED' THEN CAST($1 AS timestamptz) \
                                  ELSE scheduled_for END, \
             updated_at = now() \
         WHERE id = $2 AND org_id = $3 AND sender_id = $4 AND status = 'ACTIVE' \
           AND (deadline_at IS NULL OR deadline_at > CAST($1 AS timestamptz))",
    )
    .bind(next_run)
    .bind(schedule_uuid)
    .bind(org.as_uuid())
    .bind(me.as_uuid())
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("update schedule", error))?;
    if result.rows_affected() != 1 {
        let exists = sqlx::query(
            "SELECT 1 FROM task_schedules \
             WHERE id = $1 AND org_id = $2 AND sender_id = $3 AND status = 'ACTIVE'",
        )
        .bind(schedule_uuid)
        .bind(org.as_uuid())
        .bind(me.as_uuid())
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("check schedule exists", error))?;
        return Err(if exists.is_some() {
            ApiError::new(409, "the new time must be before the task's deadline")
        } else {
            ApiError::new(404, "schedule not found")
        });
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit update schedule", error))?;
    Ok(json!({"scheduleId": schedule_id, "status": "UPDATED"}))
}

// ---------------------------------------------------------------------------------------------
// `UpdateScheduleRequest` validation and ISO-8601 parsing
// ---------------------------------------------------------------------------------------------

pub(crate) fn now_micros() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_micros() as i128)
}

/// Validate `{"nextRunAt": <ISO-8601 with an offset, in the future>}` and return the normalised
/// `YYYY-MM-DDTHH:MM:SS.ffffff+HH:MM` text PostgreSQL will parse identically.
pub(crate) fn validate_update_schedule(raw: &RawBody, now_micros: i128) -> Result<String, ApiError> {
    let map = body_object(raw).map_err(|error| validation_error(vec![error]))?;
    let loc = || vec![Loc::from("body"), Loc::from("nextRunAt")];
    let Some(value) = map.get("nextRunAt") else {
        return Err(validation_error(vec![FieldError::new(
            "missing",
            loc(),
            "Field required",
            Value::Object(map.clone()),
        )]));
    };
    let value_error = |message: &str| {
        let mut ctx = Map::new();
        ctx.insert("error".to_owned(), json!(message));
        validation_error(vec![
            FieldError::new(
                "value_error",
                loc(),
                format!("Value error, {message}"),
                value.clone(),
            )
            .with_ctx(ctx),
        ])
    };
    let Some(text) = value.as_str() else {
        return Err(validation_error(vec![FieldError::new(
            "datetime_type",
            loc(),
            "Input should be a valid datetime",
            value.clone(),
        )]));
    };
    let parsed = parse_iso_datetime(text).ok_or_else(|| {
        let mut ctx = Map::new();
        ctx.insert("error".to_owned(), json!("invalid datetime format"));
        validation_error(vec![
            FieldError::new(
                "datetime_parsing",
                loc(),
                "Input should be a valid datetime, invalid datetime format",
                value.clone(),
            )
            .with_ctx(ctx),
        ])
    })?;
    let Some(offset_minutes) = parsed.offset_minutes else {
        return Err(value_error("nextRunAt must include a timezone"));
    };
    let instant = parsed.local_micros - i128::from(offset_minutes) * 60_000_000;
    if instant <= now_micros {
        return Err(value_error("nextRunAt must be in the future"));
    }
    let sign = if offset_minutes < 0 { '-' } else { '+' };
    let abs = offset_minutes.abs();
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}{sign}{:02}:{:02}",
        parsed.year,
        parsed.month,
        parsed.day,
        parsed.hour,
        parsed.minute,
        parsed.second,
        parsed.micros,
        abs / 60,
        abs % 60
    ))
}

struct ParsedDateTime {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    micros: i64,
    /// `None` when the text carries no offset (a naive datetime).
    offset_minutes: Option<i32>,
    /// Microseconds since the unix epoch of the wall-clock fields read as if they were UTC.
    local_micros: i128,
}

fn all_digits(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.iter().all(u8::is_ascii_digit)
}

fn number(bytes: &[u8]) -> Option<i64> {
    if !all_digits(bytes) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `YYYY-MM-DD[T| |t|_]HH:MM[:SS[.f{1,9}]][Z|z|±HH[:]MM|±HH]`, the forms pydantic accepts for a
/// datetime string. Returns `None` for anything else (including out-of-range fields).
fn parse_iso_datetime(text: &str) -> Option<ParsedDateTime> {
    let bytes = text.trim().as_bytes();
    if bytes.len() < 16 || !text.is_ascii() {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b'T' | b't' | b' ' | b'_') {
        return None;
    }
    let year = number(&bytes[0..4])?;
    let month = number(&bytes[5..7])?;
    let day = number(&bytes[8..10])?;
    if bytes[13] != b':' {
        return None;
    }
    let hour = number(&bytes[11..13])?;
    let minute = number(&bytes[14..16])?;
    let mut index = 16;
    let (mut second, mut micros) = (0, 0);
    if bytes.get(index) == Some(&b':') {
        second = number(bytes.get(index + 1..index + 3)?)?;
        index += 3;
        if bytes.get(index) == Some(&b'.') {
            let start = index + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if !(1..=9).contains(&(end - start)) {
                return None;
            }
            // Fractions beyond microseconds are truncated.
            let mut digits = bytes[start..end.min(start + 6)].to_vec();
            while digits.len() < 6 {
                digits.push(b'0');
            }
            micros = number(&digits)?;
            index = end;
        }
    }
    let offset_minutes = match &bytes[index..] {
        [] => None,
        [b'Z' | b'z'] => Some(0),
        [sign @ (b'+' | b'-'), rest @ ..] => {
            let digits: Vec<u8> = rest.iter().copied().filter(|byte| *byte != b':').collect();
            let (hours, minutes) = match digits.len() {
                2 => (number(&digits)?, 0),
                4 => (number(&digits[0..2])?, number(&digits[2..4])?),
                _ => return None,
            };
            if rest.contains(&b':') && rest.len() != 5 {
                return None;
            }
            if hours > 23 || minutes > 59 {
                return None;
            }
            let total = i32::try_from(hours * 60 + minutes).ok()?;
            Some(if *sign == b'-' { -total } else { total })
        }
        _ => return None,
    };
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let seconds = i128::from(days_from_civil(year, month, day)) * 86_400
        + i128::from(hour * 3600 + minute * 60 + second);
    Some(ParsedDateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
        micros,
        offset_minutes,
        local_micros: seconds * 1_000_000 + i128::from(micros),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i128 = 1_800_000_000_000_000; // 2027-01-15T08:00:00Z, in microseconds

    fn body(value: Value) -> RawBody {
        RawBody::Json(value)
    }

    fn kinds(error: &ApiError) -> Vec<String> {
        error.body("")["error"]["details"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["type"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn epoch_arithmetic_is_correct() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        let parsed = parse_iso_datetime("2027-01-15T08:00:00Z").unwrap();
        assert_eq!(parsed.local_micros, NOW);
    }

    #[test]
    fn accepted_forms_normalise_to_one_postgres_safe_text() {
        let later = "2027-06-01T10:30:00";
        for (input, expected) in [
            (format!("{later}Z"), "2027-06-01T10:30:00.000000+00:00"),
            (format!("{later}+05:30"), "2027-06-01T10:30:00.000000+05:30"),
            (format!("{later}-0800"), "2027-06-01T10:30:00.000000-08:00"),
            (format!("{later}+02"), "2027-06-01T10:30:00.000000+02:00"),
            ("2027-06-01 10:30:00.1234567Z".to_owned(), "2027-06-01T10:30:00.123456+00:00"),
            ("2027-06-01t10:30z".to_owned(), "2027-06-01T10:30:00.000000+00:00"),
        ] {
            assert_eq!(
                validate_update_schedule(&body(json!({"nextRunAt": input})), NOW).unwrap(),
                expected,
                "{input}"
            );
        }
    }

    #[test]
    fn offsets_move_the_instant_that_is_compared_with_now() {
        // 08:30+01:00 is 07:30Z: before NOW (08:00Z), so not in the future.
        let error = validate_update_schedule(
            &body(json!({"nextRunAt": "2027-01-15T08:30:00+01:00"})),
            NOW,
        )
        .unwrap_err();
        assert_eq!(kinds(&error), ["value_error"]);
        // The same wall clock at -01:00 is 09:30Z: in the future.
        assert!(
            validate_update_schedule(&body(json!({"nextRunAt": "2027-01-15T08:30:00-01:00"})), NOW)
                .is_ok()
        );
        // Exactly now is not "in the future".
        assert!(
            validate_update_schedule(&body(json!({"nextRunAt": "2027-01-15T08:00:00Z"})), NOW)
                .is_err()
        );
    }

    #[test]
    fn refusals_match_the_legacy_validator_shapes() {
        let cases = [
            (body(json!({"nextRunAt": "2027-06-01T10:30:00"})), "value_error"),
            (body(json!({"nextRunAt": "not a date"})), "datetime_parsing"),
            (body(json!({"nextRunAt": "2027-02-30T10:30:00Z"})), "datetime_parsing"),
            (body(json!({"nextRunAt": "2027-06-01T25:30:00Z"})), "datetime_parsing"),
            (body(json!({"nextRunAt": 12345})), "datetime_type"),
            (body(json!({})), "missing"),
            (RawBody::Empty, "missing"),
        ];
        for (raw, kind) in cases {
            let error = validate_update_schedule(&raw, NOW).unwrap_err();
            assert_eq!(error.status(), 422);
            assert_eq!(kinds(&error), [kind]);
        }
        let naive = validate_update_schedule(&body(json!({"nextRunAt": "2027-06-01T10:30:00"})), NOW)
            .unwrap_err();
        assert_eq!(
            naive.body("")["error"]["details"]["fields"][0]["msg"],
            "Value error, nextRunAt must include a timezone"
        );
    }

    #[test]
    fn leap_days_are_validated() {
        assert!(parse_iso_datetime("2028-02-29T00:00:00Z").is_some());
        assert!(parse_iso_datetime("2027-02-29T00:00:00Z").is_none());
        assert!(parse_iso_datetime("2100-02-29T00:00:00Z").is_none());
    }
}
