//! Request validation of `POST /telemetry/intervals`, in pydantic-v2 / FastAPI shape: the Rust port of the models in
//! `app/activity_model.py` (`IntervalBatch`, `WireInterval`; `extra="forbid"`).
//!
//! Legacy behaviour reproduced:
//! * every failing field is reported, in the model's field order (`deviceId`, `batchId`, `clientNow`, `platform`,
//!   `intervals`; per interval `id`, `state`, `source`, `startedAt`, `endedAt`, `confidence`, `evidence`, `taskId`,
//!   `reason`), intervals in index order, with `["body", ...]` locations; unknown keys (`extra_forbidden`) come after
//!   the fields of the model they belong to;
//! * `Literal` errors (`literal_error`), canonical UUID parsing (`uuid_parsing`), lax `int` for `confidence` (0..=100),
//!   `list[...]` bounds (1..=200 intervals, at most 10 evidence values, checked after the items, as pydantic does);
//! * the `startedAt` / `endedAt` / `clientNow` after-validators: a datetime without a UTC offset fails with the custom
//!   error `timestamp_offset`; an aware one is converted to UTC;
//! * the `WireInterval` model validator (only when every field of that interval validated): `away_reason`,
//!   `focus_task`, `task_state`, each a `PydanticCustomError` (no `ctx`), located at the interval, input = the interval.
//!
//! Approximations, to be confirmed by a differential run: the free text after "Input should be a valid datetime," and
//! after "Input should be a valid UUID," (pydantic-core takes it from the `speedate` and `uuid` crates); numeric
//! timestamps use pydantic's seconds-or-milliseconds heuristic (above 2e10 is milliseconds).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_error::{ApiError, FieldError, Loc};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::intervals::{
    AwayReason, Evidence, IntervalBatch, IntervalSource, IntervalState, Platform, WireInterval,
};
use crate::validate::{Errors, index_loc, int_field, loc_of, object_at};

const MAX_BATCH: usize = 200;
const STATES: [&str; 5] = ["ACTIVE", "IDLE", "AWAY", "MEETING", "FOCUS"];
const SOURCES: [&str; 1] = ["cursor_primary"];
const EVIDENCE: [&str; 10] = [
    "pointer", "click", "scroll", "key", "os_idle", "meeting", "lock", "suspend", "break", "quit",
];
const REASONS: [&str; 4] = ["lock", "suspend", "break", "quit"];
const PLATFORMS: [&str; 4] = ["windows", "macos", "linux", "web"];
const BATCH_FIELDS: [&str; 5] = ["deviceId", "batchId", "clientNow", "platform", "intervals"];
const INTERVAL_FIELDS: [&str; 9] = [
    "id",
    "state",
    "source",
    "startedAt",
    "endedAt",
    "confidence",
    "evidence",
    "taskId",
    "reason",
];

fn ctx(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

fn missing(map: &Map<String, Value>, base: &[Loc], name: &str) -> FieldError {
    FieldError::new(
        "missing",
        loc_of(base, name),
        "Field required",
        Value::Object(map.clone()),
    )
}

fn expected_text(allowed: &[&str]) -> String {
    let quoted: Vec<String> = allowed.iter().map(|value| format!("'{value}'")).collect();
    match quoted.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

fn literal_error(loc: Vec<Loc>, allowed: &[&str], input: &Value) -> FieldError {
    let expected = expected_text(allowed);
    FieldError::new(
        "literal_error",
        loc,
        format!("Input should be {expected}"),
        input.clone(),
    )
    .with_ctx(ctx(&[("expected", json!(expected))]))
}

/// A `Literal[...]` value; `None` plus an error when it is not one of `allowed`.
fn literal_value<'a>(
    value: &'a Value,
    loc: Vec<Loc>,
    allowed: &[&str],
    errors: &mut Errors,
) -> Option<&'a str> {
    match value.as_str().filter(|text| allowed.contains(text)) {
        Some(text) => Some(text),
        None => {
            errors.push(literal_error(loc, allowed, value));
            None
        }
    }
}

fn uuid_value(value: &Value, loc: Vec<Loc>, errors: &mut Errors) -> Option<Uuid> {
    match value {
        Value::String(text) => match Uuid::parse_str(text) {
            Ok(id) => Some(id),
            Err(error) => {
                let reason = error.to_string();
                errors.push(
                    FieldError::new(
                        "uuid_parsing",
                        loc,
                        format!("Input should be a valid UUID, {reason}"),
                        value.clone(),
                    )
                    .with_ctx(ctx(&[("error", json!(reason))])),
                );
                None
            }
        },
        other => {
            errors.push(FieldError::new(
                "uuid_type",
                loc,
                "UUID input should be a string, bytes or UUID object",
                other.clone(),
            ));
            None
        }
    }
}

// ---------------------------------------------------------------------------------------------
// datetime
// ---------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum ParsedDatetime {
    Aware(DateTime<Utc>),
    Naive,
}

fn digits(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// ISO 8601 / RFC 3339 as pydantic's lax datetime accepts it: `YYYY-MM-DD`, optionally followed by a `T`, `t`, `_` or
/// space and `HH:MM[:SS[.f+]]`, optionally followed by `Z`/`z` or `+HH:MM` / `+HHMM` / `+HH` (or `-`). The error is the
/// reason text only.
fn parse_iso_datetime(text: &str) -> Result<ParsedDatetime, &'static str> {
    let bytes = text.as_bytes();
    if !text.is_ascii() {
        return Err("invalid character in year");
    }
    if bytes.len() < 10 {
        return Err("input is too short");
    }
    let year = digits(&text[0..4]).ok_or("invalid character in year")?;
    if bytes[4] != b'-' {
        return Err("invalid character in year");
    }
    let month = digits(&text[5..7]).ok_or("invalid character in month")?;
    if bytes[7] != b'-' {
        return Err("invalid character in month");
    }
    let day = digits(&text[8..10]).ok_or("invalid character in day")?;
    if !(1..=12).contains(&month) {
        return Err("month value is outside expected range of 1-12");
    }
    let date = NaiveDate::from_ymd_opt(year as i32, month as u32, day as u32)
        .ok_or("day value is outside expected range")?;
    if bytes.len() == 10 {
        return Ok(ParsedDatetime::Naive);
    }
    if !matches!(bytes[10], b'T' | b't' | b'_' | b' ') {
        return Err("invalid datetime separator, expected `T`, `t`, `_` or space");
    }
    let rest = &text[11..];
    if rest.len() < 5 {
        return Err("input is too short");
    }
    let hour = digits(&rest[0..2]).ok_or("invalid character in hour")?;
    if rest.as_bytes()[2] != b':' {
        return Err("invalid character in hour");
    }
    let minute = digits(&rest[3..5]).ok_or("invalid character in minute")?;
    if hour > 23 {
        return Err("hour value is outside expected range of 0-23");
    }
    if minute > 59 {
        return Err("minute value is outside expected range of 0-59");
    }
    let mut cursor = 5;
    let mut second = 0;
    let mut micros = 0u32;
    if rest.as_bytes().get(cursor) == Some(&b':') {
        second = digits(
            rest.get(cursor + 1..cursor + 3)
                .ok_or("input is too short")?,
        )
        .ok_or("invalid character in second")?;
        if second > 59 {
            return Err("second value is outside expected range of 0-59");
        }
        cursor += 3;
        if rest.as_bytes().get(cursor) == Some(&b'.') {
            let start = cursor + 1;
            let mut end = start;
            while rest.as_bytes().get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            if end == start {
                return Err("invalid character in second fraction");
            }
            // Beyond microseconds the fraction is truncated, not rejected.
            let mut fraction = rest[start..end].chars().take(6).collect::<String>();
            while fraction.len() < 6 {
                fraction.push('0');
            }
            micros = fraction.parse().unwrap_or(0);
            cursor = end;
        }
    }
    let naive = date
        .and_hms_micro_opt(hour as u32, minute as u32, second as u32, micros)
        .ok_or("invalid time")?;
    let zone = &rest[cursor..];
    if zone.is_empty() {
        return Ok(ParsedDatetime::Naive);
    }
    let offset_seconds: i64 = if zone == "Z" || zone == "z" {
        0
    } else {
        let sign = match zone.as_bytes()[0] {
            b'+' => 1,
            b'-' => -1,
            _ => return Err("extra characters found after parsing"),
        };
        let tail = &zone[1..];
        let (hours, minutes) = match tail.len() {
            2 => (digits(tail), Some(0)),
            4 => (digits(&tail[0..2]), digits(&tail[2..4])),
            5 if tail.as_bytes()[2] == b':' => (digits(&tail[0..2]), digits(&tail[3..5])),
            _ => return Err("invalid timezone offset"),
        };
        let (Some(hours), Some(minutes)) = (hours, minutes) else {
            return Err("invalid timezone offset");
        };
        if hours > 23 || minutes > 59 {
            return Err("invalid timezone offset");
        }
        sign * (hours * 3600 + minutes * 60)
    };
    let utc = Utc.from_utc_datetime(&naive) - chrono::Duration::seconds(offset_seconds);
    Ok(ParsedDatetime::Aware(utc))
}

/// pydantic lax `datetime` plus the model's `_aware` after-validator. `None` plus an error when it fails.
fn datetime_value(value: &Value, loc: Vec<Loc>, errors: &mut Errors) -> Option<DateTime<Utc>> {
    let parsed = match value {
        Value::String(text) => match parse_iso_datetime(text) {
            Ok(parsed) => parsed,
            Err(reason) => {
                errors.push(
                    FieldError::new(
                        "datetime_parsing",
                        loc,
                        format!("Input should be a valid datetime, {reason}"),
                        value.clone(),
                    )
                    .with_ctx(ctx(&[("error", json!(reason))])),
                );
                return None;
            }
        },
        Value::Number(number) => {
            let seconds = number.as_f64().unwrap_or(f64::NAN);
            let millis = if seconds.abs() > 20_000_000_000.0 {
                seconds
            } else {
                seconds * 1000.0
            };
            match (millis.is_finite())
                .then(|| Utc.timestamp_millis_opt(millis.floor() as i64).single())
                .flatten()
            {
                Some(at) => ParsedDatetime::Aware(at),
                None => {
                    errors.push(
                        FieldError::new(
                            "datetime_parsing",
                            loc,
                            "Input should be a valid datetime, dates before 1600 or after 9999 are not supported as unix timestamps",
                            value.clone(),
                        )
                        .with_ctx(ctx(&[("error", json!("dates before 1600 or after 9999 are not supported as unix timestamps"))])),
                    );
                    return None;
                }
            }
        }
        other => {
            errors.push(FieldError::new(
                "datetime_type",
                loc,
                "Input should be a valid datetime",
                other.clone(),
            ));
            return None;
        }
    };
    match parsed {
        ParsedDatetime::Aware(at) => Some(at),
        ParsedDatetime::Naive => {
            errors.push(FieldError::new(
                "timestamp_offset",
                loc,
                "timestamp must carry a UTC offset",
                value.clone(),
            ));
            None
        }
    }
}

// ---------------------------------------------------------------------------------------------
// models
// ---------------------------------------------------------------------------------------------

fn state_of(text: &str) -> IntervalState {
    match text {
        "ACTIVE" => IntervalState::Active,
        "IDLE" => IntervalState::Idle,
        "AWAY" => IntervalState::Away,
        "MEETING" => IntervalState::Meeting,
        _ => IntervalState::Focus,
    }
}

fn evidence_of(text: &str) -> Evidence {
    match text {
        "pointer" => Evidence::Pointer,
        "click" => Evidence::Click,
        "scroll" => Evidence::Scroll,
        "key" => Evidence::Key,
        "os_idle" => Evidence::OsIdle,
        "meeting" => Evidence::Meeting,
        "lock" => Evidence::Lock,
        "suspend" => Evidence::Suspend,
        "break" => Evidence::Break,
        _ => Evidence::Quit,
    }
}

fn reason_of(text: &str) -> AwayReason {
    match text {
        "lock" => AwayReason::Lock,
        "suspend" => AwayReason::Suspend,
        "break" => AwayReason::Break,
        _ => AwayReason::Quit,
    }
}

fn platform_of(text: &str) -> Platform {
    match text {
        "windows" => Platform::Windows,
        "macos" => Platform::Macos,
        "linux" => Platform::Linux,
        _ => Platform::Web,
    }
}

fn length_error(
    kind: &str,
    loc: Vec<Loc>,
    input: &Value,
    bound: usize,
    actual: usize,
) -> FieldError {
    let (message, key) = if kind == "too_short" {
        (
            format!(
                "List should have at least {bound} item{} after validation, not {actual}",
                if bound == 1 { "" } else { "s" }
            ),
            "min_length",
        )
    } else {
        (
            format!("List should have at most {bound} items after validation, not {actual}"),
            "max_length",
        )
    };
    FieldError::new(kind, loc, message, input.clone()).with_ctx(ctx(&[
        ("field_type", json!("List")),
        (key, json!(bound)),
        ("actual_length", json!(actual)),
    ]))
}

fn extras(map: &Map<String, Value>, base: &[Loc], known: &[&str], errors: &mut Errors) {
    for (key, value) in map {
        if !known.contains(&key.as_str()) {
            errors.push(FieldError::new(
                "extra_forbidden",
                loc_of(base, key),
                "Extra inputs are not permitted",
                value.clone(),
            ));
        }
    }
}

fn parse_interval(value: &Value, base: Vec<Loc>, errors: &mut Errors) -> Option<WireInterval> {
    let map = object_at(value, base.clone(), errors)?;
    let before = errors.len();

    let id = match map.get("id") {
        Some(raw) => uuid_value(raw, loc_of(&base, "id"), errors),
        None => {
            errors.push(missing(map, &base, "id"));
            None
        }
    };
    let state = match map.get("state") {
        Some(raw) => literal_value(raw, loc_of(&base, "state"), &STATES, errors).map(state_of),
        None => {
            errors.push(missing(map, &base, "state"));
            None
        }
    };
    let source = match map.get("source") {
        Some(raw) => literal_value(raw, loc_of(&base, "source"), &SOURCES, errors)
            .map(|_| IntervalSource::CursorPrimary),
        None => {
            errors.push(missing(map, &base, "source"));
            None
        }
    };
    let started_at = match map.get("startedAt") {
        Some(raw) => datetime_value(raw, loc_of(&base, "startedAt"), errors),
        None => {
            errors.push(missing(map, &base, "startedAt"));
            None
        }
    };
    let ended_at = match map.get("endedAt") {
        Some(raw) => datetime_value(raw, loc_of(&base, "endedAt"), errors),
        None => {
            errors.push(missing(map, &base, "endedAt"));
            None
        }
    };
    let confidence = if map.contains_key("confidence") {
        int_field(map, &base, "confidence", 0, 100, false, errors)
    } else {
        errors.push(missing(map, &base, "confidence"));
        None
    };
    let evidence = match map.get("evidence") {
        None => Some(Vec::new()),
        Some(Value::Array(items)) => {
            let loc = loc_of(&base, "evidence");
            let item_errors_before = errors.len();
            let mut parsed = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if let Some(text) = literal_value(item, index_loc(&loc, index), &EVIDENCE, errors) {
                    parsed.push(evidence_of(text));
                }
            }
            if errors.len() == item_errors_before && items.len() > EVIDENCE.len() {
                errors.push(length_error(
                    "too_long",
                    loc,
                    &map["evidence"],
                    EVIDENCE.len(),
                    items.len(),
                ));
                None
            } else if errors.len() > item_errors_before {
                None
            } else {
                Some(parsed)
            }
        }
        Some(other) => {
            errors.push(FieldError::new(
                "list_type",
                loc_of(&base, "evidence"),
                "Input should be a valid list",
                other.clone(),
            ));
            None
        }
    };
    let task_id = match map.get("taskId") {
        None | Some(Value::Null) => Some(None),
        Some(raw) => uuid_value(raw, loc_of(&base, "taskId"), errors).map(Some),
    };
    let reason = match map.get("reason") {
        None | Some(Value::Null) => Some(None),
        Some(raw) => literal_value(raw, loc_of(&base, "reason"), &REASONS, errors)
            .map(|text| Some(reason_of(text))),
    };
    extras(map, &base, &INTERVAL_FIELDS, errors);
    if errors.len() > before {
        return None;
    }
    let (
        Some(id),
        Some(state),
        Some(source),
        Some(started_at),
        Some(ended_at),
        Some(confidence),
        Some(evidence),
        Some(task_id),
        Some(reason),
    ) = (
        id, state, source, started_at, ended_at, confidence, evidence, task_id, reason,
    )
    else {
        return None;
    };

    // `_coherent` (model validator, mode="after"): the first rule that fails.
    let custom =
        |kind: &str, message: &str| FieldError::new(kind, base.clone(), message, value.clone());
    if (state == IntervalState::Away) != reason.is_some() {
        errors.push(custom(
            "away_reason",
            "reason is required for AWAY and forbidden otherwise",
        ));
        return None;
    }
    if state == IntervalState::Focus && task_id.is_none() {
        errors.push(custom("focus_task", "FOCUS requires a taskId"));
        return None;
    }
    if !matches!(state, IntervalState::Focus | IntervalState::Active) && task_id.is_some() {
        errors.push(custom(
            "task_state",
            "taskId is only meaningful on ACTIVE/FOCUS",
        ));
        return None;
    }
    Some(WireInterval {
        id,
        state,
        source,
        started_at,
        ended_at,
        confidence: u8::try_from(confidence).unwrap_or(100),
        evidence,
        task_id,
        reason,
    })
}

/// `IntervalBatch`. `raw` is the parsed JSON body (`None` for an empty body).
pub fn validate_interval_batch(raw: &Option<Value>) -> Result<IntervalBatch, ApiError> {
    let body = vec![Loc::from("body")];
    let mut errors: Errors = Vec::new();
    let Some(root) = raw else {
        return Err(ApiError::validation(&[FieldError::new(
            "missing",
            body,
            "Field required",
            Value::Null,
        )]));
    };
    let Some(map) = object_at(root, body.clone(), &mut errors) else {
        return Err(ApiError::validation(&errors));
    };

    let device_id = match map.get("deviceId") {
        Some(raw) => uuid_value(raw, loc_of(&body, "deviceId"), &mut errors),
        None => {
            errors.push(missing(map, &body, "deviceId"));
            None
        }
    };
    let batch_id = match map.get("batchId") {
        Some(raw) => uuid_value(raw, loc_of(&body, "batchId"), &mut errors),
        None => {
            errors.push(missing(map, &body, "batchId"));
            None
        }
    };
    let client_now = match map.get("clientNow") {
        Some(raw) => datetime_value(raw, loc_of(&body, "clientNow"), &mut errors),
        None => {
            errors.push(missing(map, &body, "clientNow"));
            None
        }
    };
    let platform = match map.get("platform") {
        Some(raw) => {
            literal_value(raw, loc_of(&body, "platform"), &PLATFORMS, &mut errors).map(platform_of)
        }
        None => {
            errors.push(missing(map, &body, "platform"));
            None
        }
    };
    let intervals = match map.get("intervals") {
        None => {
            errors.push(missing(map, &body, "intervals"));
            None
        }
        Some(Value::Array(items)) => {
            let loc = loc_of(&body, "intervals");
            let before = errors.len();
            let mut parsed = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                if let Some(interval) = parse_interval(item, index_loc(&loc, index), &mut errors) {
                    parsed.push(interval);
                }
            }
            if errors.len() == before {
                if items.is_empty() {
                    errors.push(length_error("too_short", loc, &map["intervals"], 1, 0));
                    None
                } else if items.len() > MAX_BATCH {
                    errors.push(length_error(
                        "too_long",
                        loc,
                        &map["intervals"],
                        MAX_BATCH,
                        items.len(),
                    ));
                    None
                } else {
                    Some(parsed)
                }
            } else {
                None
            }
        }
        Some(other) => {
            errors.push(FieldError::new(
                "list_type",
                loc_of(&body, "intervals"),
                "Input should be a valid list",
                other.clone(),
            ));
            None
        }
    };
    extras(map, &body, &BATCH_FIELDS, &mut errors);
    if !errors.is_empty() {
        return Err(ApiError::validation(&errors));
    }
    match (device_id, batch_id, client_now, platform, intervals) {
        (Some(device_id), Some(batch_id), Some(client_now), Some(platform), Some(intervals)) => {
            Ok(IntervalBatch {
                device_id,
                batch_id,
                client_now,
                platform,
                intervals,
            })
        }
        _ => Err(ApiError::internal()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn good_interval() -> Value {
        json!({
            "id": Uuid::from_u128(1).to_string(), "state": "ACTIVE", "source": "cursor_primary",
            "startedAt": "2026-11-20T12:00:00Z", "endedAt": "2026-11-20T12:05:00+00:00",
            "confidence": 90, "evidence": ["key", "pointer"]
        })
    }

    fn good_batch() -> Value {
        json!({
            "deviceId": Uuid::from_u128(2).to_string(), "batchId": Uuid::from_u128(3).to_string(),
            "clientNow": "2026-11-20T12:06:00.123456789Z", "platform": "windows", "intervals": [good_interval()]
        })
    }

    fn fields(error: &ApiError) -> Vec<Value> {
        error.body("")["error"]["details"]["fields"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn kinds(error: &ApiError) -> Vec<String> {
        fields(error)
            .iter()
            .map(|field| field["type"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_good_batch_validates() {
        let batch = validate_interval_batch(&Some(good_batch())).unwrap();
        assert_eq!(batch.intervals.len(), 1);
        assert_eq!(batch.intervals[0].confidence, 90);
        assert_eq!(
            batch.client_now.timestamp_subsec_micros(),
            123_456,
            "the fraction is truncated to microseconds"
        );
    }

    #[test]
    fn an_empty_body_is_a_missing_body() {
        let error = validate_interval_batch(&None).unwrap_err();
        assert_eq!(kinds(&error), ["missing"]);
        assert_eq!(fields(&error)[0]["loc"], json!(["body"]));
    }

    #[test]
    fn errors_follow_field_order_with_extras_last() {
        let mut batch = good_batch();
        batch["deviceId"] = json!("nope");
        batch["platform"] = json!("ios");
        batch["zzz"] = json!(1);
        batch.as_object_mut().unwrap().remove("batchId");
        let error = validate_interval_batch(&Some(batch)).unwrap_err();
        assert_eq!(
            kinds(&error),
            [
                "uuid_parsing",
                "missing",
                "literal_error",
                "extra_forbidden"
            ]
        );
        assert_eq!(
            fields(&error)[2]["msg"],
            "Input should be 'windows', 'macos', 'linux' or 'web'"
        );
        assert_eq!(fields(&error)[3]["loc"], json!(["body", "zzz"]));
    }

    #[test]
    fn interval_errors_are_located_by_index() {
        let mut bad = good_interval();
        bad["state"] = json!("SLEEP");
        bad["confidence"] = json!(101);
        bad["evidence"] = json!(["key", "voice"]);
        let mut batch = good_batch();
        batch["intervals"] = json!([good_interval(), bad]);
        let error = validate_interval_batch(&Some(batch)).unwrap_err();
        assert_eq!(
            kinds(&error),
            ["literal_error", "less_than_equal", "literal_error"]
        );
        let locations: Vec<Value> = fields(&error)
            .iter()
            .map(|field| field["loc"].clone())
            .collect();
        assert_eq!(locations[0], json!(["body", "intervals", 1, "state"]));
        assert_eq!(locations[1], json!(["body", "intervals", 1, "confidence"]));
        assert_eq!(locations[2], json!(["body", "intervals", 1, "evidence", 1]));
    }

    #[test]
    fn a_naive_timestamp_is_the_custom_offset_error() {
        let mut batch = good_batch();
        batch["clientNow"] = json!("2026-11-20T12:06:00");
        batch["intervals"][0]["startedAt"] = json!("2026-11-20");
        let error = validate_interval_batch(&Some(batch)).unwrap_err();
        assert_eq!(kinds(&error), ["timestamp_offset", "timestamp_offset"]);
        assert_eq!(
            fields(&error)[0]["msg"],
            "timestamp must carry a UTC offset"
        );
        assert!(fields(&error)[0].get("ctx").is_none());
    }

    #[test]
    fn unparseable_and_mistyped_datetimes_are_reported() {
        let mut batch = good_batch();
        batch["clientNow"] = json!("garbage-in-here");
        batch["intervals"][0]["endedAt"] = json!(true);
        let error = validate_interval_batch(&Some(batch)).unwrap_err();
        assert_eq!(kinds(&error), ["datetime_parsing", "datetime_type"]);
    }

    #[test]
    fn offsets_are_converted_to_utc() {
        let parsed = parse_iso_datetime("2026-11-20T14:00:00+02:00").unwrap();
        assert_eq!(
            parsed,
            ParsedDatetime::Aware(Utc.with_ymd_and_hms(2026, 11, 20, 12, 0, 0).unwrap())
        );
        assert_eq!(
            parse_iso_datetime("2026-11-20 12:00:00.5-0100").unwrap(),
            ParsedDatetime::Aware(
                Utc.with_ymd_and_hms(2026, 11, 20, 13, 0, 0).unwrap()
                    + chrono::Duration::milliseconds(500)
            )
        );
        assert!(parse_iso_datetime("2026-13-01T00:00:00Z").is_err());
        assert!(parse_iso_datetime("2026-11-20T25:00:00Z").is_err());
        assert!(parse_iso_datetime("2026-11-20T12:00:00Zjunk").is_err());
    }

    #[test]
    fn the_model_validator_runs_only_for_a_valid_interval_and_reports_the_first_failure() {
        let mut away = good_interval();
        away["state"] = json!("AWAY");
        let mut focus = good_interval();
        focus["state"] = json!("FOCUS");
        let mut idle = good_interval();
        idle["state"] = json!("IDLE");
        idle["taskId"] = json!(Uuid::from_u128(9).to_string());
        let mut broken = good_interval();
        broken["state"] = json!("AWAY");
        broken["confidence"] = json!(500);
        let mut batch = good_batch();
        batch["intervals"] = json!([away, focus, idle, broken]);
        let error = validate_interval_batch(&Some(batch)).unwrap_err();
        assert_eq!(
            kinds(&error),
            ["away_reason", "focus_task", "task_state", "less_than_equal"]
        );
        assert_eq!(fields(&error)[0]["loc"], json!(["body", "intervals", 0]));
        assert_eq!(
            fields(&error)[0]["msg"],
            "reason is required for AWAY and forbidden otherwise"
        );
    }

    #[test]
    fn list_bounds_are_checked_after_the_items() {
        let mut batch = good_batch();
        batch["intervals"] = json!([]);
        let error = validate_interval_batch(&Some(batch)).unwrap_err();
        assert_eq!(kinds(&error), ["too_short"]);
        assert_eq!(
            fields(&error)[0]["msg"],
            "List should have at least 1 item after validation, not 0"
        );

        let mut batch = good_batch();
        batch["intervals"] = Value::Array((0..201).map(|_| good_interval()).collect());
        let error = validate_interval_batch(&Some(batch)).unwrap_err();
        assert_eq!(kinds(&error), ["too_long"]);

        let mut many = good_interval();
        many["evidence"] = Value::Array((0..11).map(|_| json!("key")).collect());
        let mut batch = good_batch();
        batch["intervals"] = json!([many]);
        assert_eq!(
            kinds(&validate_interval_batch(&Some(batch)).unwrap_err()),
            ["too_long"]
        );
    }

    #[test]
    fn extra_keys_inside_an_interval_are_forbidden() {
        let mut interval = good_interval();
        interval["windowTitle"] = json!("secret");
        let mut batch = good_batch();
        batch["intervals"] = json!([interval]);
        let error = validate_interval_batch(&Some(batch)).unwrap_err();
        assert_eq!(kinds(&error), ["extra_forbidden"]);
        assert_eq!(
            fields(&error)[0]["loc"],
            json!(["body", "intervals", 0, "windowTitle"])
        );
    }
}
