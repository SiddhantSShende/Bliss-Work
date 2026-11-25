//! Deferred allocation (`allocation: "SCHEDULED"` / `"RECURRING"`) of `POST /tasks`: request validation of
//! `scheduledFor` / `recurrence` (pydantic `RecurrenceSpec`, `DeadlineRuleSpec` and the
//! `_validate_allocation` model rules of `services/task-svc/app/schemas.py`) and the `task_schedules`
//! insert of `routes/tasks_write.py::_insert_schedule`.
//!
//! OWNER DECISION D-T1 (time-zone library) IS OPEN. Everything here is implemented to legacy behaviour
//! EXCEPT the three checks that need IANA data, which go through [`TimeZoneResolver`]:
//! `recurrence.deadline.timeZone` "must be a valid IANA time zone", and (FIXED_TIME rules only) the
//! comparison of the rule's time of day with the series start in that zone. With the shipped
//! [`crate::deadline_rules::UnconfiguredResolver`] a request that carries `recurrence.deadline` and passes
//! every other rule answers 501 (never silently accepted, never a UTC stand-in); a request without a
//! deadline rule (and every SCHEDULED request) needs no zone and is handled completely.
//!
//! Error shapes follow pydantic: nested model field errors are reported together with the other field
//! errors of the request (`loc` = `["body","recurrence",<field>]`), the nested model rules only when
//! every nested field is valid (`loc` = `["body","recurrence"]`, input the nested object), then the
//! request-level model rules (`loc` = `["body"]`).
//!
//! Approximations: pydantic's exact messages for JSON types it coerces are those of `validate.rs`;
//! `scheduledFor`/`startAt`/`endAt` use the same hand-written ISO-8601 reader as `deadlineAt`
//! (`create::parse_aware`); "now" is the replica clock, as in the legacy validators.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use bliss_error::{ApiError, FieldError, Loc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::app::internal_db_error;
use crate::calendar::{Frequency, MonthlyRule};
use crate::create::{Deadline, parse_aware, value_error};
use crate::deadline_rules::{
    DeadlineRule, MAX_RELATIVE_DEADLINE_MINUTES, RelativeUnit, TimeZoneResolver, ZoneError,
};
use crate::validate::{body_opt_int, body_opt_string, body_string};

/// A parsed pydantic datetime: `canonical` is the pydantic JSON form (for the request fingerprint and
/// PostgreSQL), `micros` the UTC instant.
pub type Instant = Deadline;

#[derive(Clone, Debug, PartialEq)]
pub struct DeadlineSpec {
    pub rule: DeadlineRule,
    pub kind: &'static str,
    pub amount: Option<i64>,
    pub unit: Option<RelativeUnit>,
    /// The `time` string exactly as sent (it is part of the fingerprint).
    pub time_raw: Option<String>,
    pub zone: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecurrenceSpec {
    pub start_at: Instant,
    pub frequency: Frequency,
    pub frequency_text: String,
    pub interval: i64,
    pub weekdays: Vec<i64>,
    pub monthly_rule: Option<MonthlyRule>,
    pub monthly_rule_text: Option<String>,
    pub monthly_day: Option<i64>,
    pub monthly_ordinal: Option<i64>,
    pub monthly_weekday: Option<i64>,
    pub end_condition: String,
    pub end_at: Option<Instant>,
    pub occurrence_count: Option<i64>,
    pub deadline: Option<DeadlineSpec>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeferredSpec {
    pub scheduled_for: Option<Instant>,
    pub recurrence: Option<RecurrenceSpec>,
}

impl RecurrenceSpec {
    /// `model_dump(mode="json")` of the nested model, keys in `sort_keys` order (the workspace keeps
    /// insertion order, so they are inserted alphabetically).
    pub fn dump(&self) -> Value {
        let opt_i = |v: Option<i64>| v.map_or(Value::Null, |n| json!(n));
        let mut map = Map::new();
        map.insert(
            "deadline".into(),
            self.deadline.as_ref().map_or(Value::Null, |d| {
                let mut m = Map::new();
                m.insert("amount".into(), opt_i(d.amount));
                m.insert("kind".into(), json!(d.kind));
                m.insert(
                    "time".into(),
                    d.time_raw.as_ref().map_or(Value::Null, |t| json!(t)),
                );
                m.insert("timeZone".into(), json!(d.zone));
                m.insert(
                    "unit".into(),
                    d.unit.map_or(Value::Null, |u| json!(u.as_str())),
                );
                Value::Object(m)
            }),
        );
        map.insert(
            "endAt".into(),
            self.end_at
                .as_ref()
                .map_or(Value::Null, |i| json!(i.canonical)),
        );
        map.insert("endCondition".into(), json!(self.end_condition));
        map.insert("frequency".into(), json!(self.frequency_text));
        map.insert("interval".into(), json!(self.interval));
        map.insert("monthlyDay".into(), opt_i(self.monthly_day));
        map.insert("monthlyOrdinal".into(), opt_i(self.monthly_ordinal));
        map.insert(
            "monthlyRule".into(),
            self.monthly_rule_text
                .as_ref()
                .map_or(Value::Null, |t| json!(t)),
        );
        map.insert("monthlyWeekday".into(), opt_i(self.monthly_weekday));
        map.insert("occurrenceCount".into(), opt_i(self.occurrence_count));
        map.insert("startAt".into(), json!(self.start_at.canonical));
        map.insert("weekdays".into(), json!(self.weekdays));
        Value::Object(map)
    }
}

// ---------------------------------------------------------------------------------------------
// Field helpers
// ---------------------------------------------------------------------------------------------

fn nested(error: FieldError, path: &[&str]) -> FieldError {
    let mut error = error;
    for (offset, segment) in path.iter().enumerate() {
        error.loc.insert(1 + offset, Loc::from(*segment));
    }
    error
}

fn loc_of(path: &[&str], field: &str) -> Vec<Loc> {
    let mut loc = vec![Loc::from("body")];
    loc.extend(path.iter().map(|s| Loc::from(*s)));
    loc.push(Loc::from(field));
    loc
}

/// `Literal[...]` field: `Ok(None)` when absent (or null for an optional one) and no default applies.
fn literal(
    map: &Map<String, Value>,
    path: &[&str],
    field: &str,
    choices: &[&str],
    required: bool,
    nullable: bool,
) -> Result<Option<String>, FieldError> {
    match map.get(field) {
        None if required => Err(FieldError::new(
            "missing",
            loc_of(path, field),
            "Field required",
            Value::Object(map.clone()),
        )),
        None => Ok(None),
        Some(Value::Null) if nullable => Ok(None),
        Some(Value::String(text)) if choices.contains(&text.as_str()) => Ok(Some(text.clone())),
        Some(other) => {
            let quoted: Vec<String> = choices.iter().map(|c| format!("'{c}'")).collect();
            let expected = match quoted.split_last() {
                Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
                Some((last, _)) => last.clone(),
                None => String::new(),
            };
            let mut ctx = Map::new();
            ctx.insert("expected".into(), json!(expected));
            Err(FieldError::new(
                "literal_error",
                loc_of(path, field),
                format!("Input should be {expected}"),
                other.clone(),
            )
            .with_ctx(ctx))
        }
    }
}

fn model_error(path: &[&str], message: &str, input: &Map<String, Value>) -> FieldError {
    let mut loc = vec![Loc::from("body")];
    loc.extend(path.iter().map(|s| Loc::from(*s)));
    value_error(loc, message, Value::Object(input.clone()))
}

/// One pydantic lax `int` list item.
fn lax_int(value: &Value) -> Result<i64, (&'static str, &'static str)> {
    match value {
        Value::Number(n) => n.as_i64().ok_or((
            "int_from_float",
            "Input should be a valid integer, got a number with a fractional part",
        )),
        Value::Bool(b) => Ok(i64::from(*b)),
        Value::String(s) => s.trim().parse::<i64>().map_err(|_| {
            (
                "int_parsing",
                "Input should be a valid integer, unable to parse string as an integer",
            )
        }),
        _ => Err(("int_type", "Input should be a valid integer")),
    }
}

// ---------------------------------------------------------------------------------------------
// DeadlineRuleSpec
// ---------------------------------------------------------------------------------------------

fn time_of_day(text: &str) -> Option<(i64, i64)> {
    // `^([01]\d|2[0-3]):([0-5]\d)$`; `$` also matches before one trailing newline.
    let body = text.strip_suffix('\n').unwrap_or(text);
    let bytes = body.as_bytes();
    if bytes.len() != 5
        || bytes[2] != b':'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 2 || b.is_ascii_digit())
    {
        return None;
    }
    let hour = i64::from(bytes[0] - b'0') * 10 + i64::from(bytes[1] - b'0');
    let minute = i64::from(bytes[3] - b'0') * 10 + i64::from(bytes[4] - b'0');
    (hour <= 23 && minute <= 59).then_some((hour, minute))
}

fn parse_deadline_spec(
    value: &Value,
    resolver: &dyn TimeZoneResolver,
    zone_unavailable: &mut bool,
    errors: &mut Vec<FieldError>,
) -> Option<DeadlineSpec> {
    const PATH: [&str; 2] = ["recurrence", "deadline"];
    let Value::Object(map) = value else {
        errors.push(FieldError::new(
            "model_attributes_type",
            loc_of(&["recurrence"], "deadline"),
            "Input should be a valid dictionary or object to extract fields from",
            value.clone(),
        ));
        return None;
    };
    let before = errors.len();
    let kind = literal(map, &PATH, "kind", &["RELATIVE", "FIXED_TIME"], true, false)
        .map_err(|e| errors.push(e))
        .ok()
        .flatten();
    let amount = body_opt_int(map, "amount", 1, MAX_RELATIVE_DEADLINE_MINUTES)
        .map_err(|e| errors.push(nested(e, &PATH)))
        .ok()
        .flatten();
    let unit = literal(
        map,
        &PATH,
        "unit",
        &["MINUTES", "HOURS", "DAYS"],
        false,
        true,
    )
    .map_err(|e| errors.push(e))
    .ok()
    .flatten();
    let time = body_opt_string(map, "time")
        .map_err(|e| errors.push(nested(e, &PATH)))
        .ok()
        .flatten();
    let zone = body_string(map, "timeZone", 1, 64)
        .map_err(|e| errors.push(nested(e, &PATH)))
        .ok();
    if let Some(name) = &zone {
        match resolver.is_known_zone(name) {
            Ok(true) => {}
            Ok(false) => errors.push(value_error(
                loc_of(&PATH, "timeZone"),
                "timeZone must be a valid IANA time zone",
                map["timeZone"].clone(),
            )),
            Err(ZoneError::Unavailable) => *zone_unavailable = true,
            Err(ZoneError::Unknown) => errors.push(value_error(
                loc_of(&PATH, "timeZone"),
                "timeZone must be a valid IANA time zone",
                map["timeZone"].clone(),
            )),
        }
    }
    if errors.len() != before {
        return None;
    }
    let (kind, zone) = (kind?, zone?);
    let unit_parsed = unit.as_deref().and_then(RelativeUnit::parse);
    let fail = |message: &str, errors: &mut Vec<FieldError>| {
        errors.push(model_error(&PATH, message, map));
        None
    };
    // `_validate_rule`
    if kind == "RELATIVE" {
        let (Some(amount), Some(unit)) = (amount, unit_parsed) else {
            return fail("a relative deadline requires amount and unit", errors);
        };
        if time.is_some() {
            return fail("time is only valid for a fixed-time deadline", errors);
        }
        if amount * unit.minutes() > MAX_RELATIVE_DEADLINE_MINUTES {
            return fail("a relative deadline may be at most 366 days", errors);
        }
        Some(DeadlineSpec {
            rule: DeadlineRule::Relative {
                zone: zone.clone(),
                amount,
                unit,
            },
            kind: "RELATIVE",
            amount: Some(amount),
            unit: Some(unit),
            time_raw: None,
            zone,
        })
    } else {
        let Some((hour, minute)) = time.as_deref().and_then(time_of_day) else {
            return fail("a fixed-time deadline requires time as HH:MM", errors);
        };
        if amount.is_some() || unit_parsed.is_some() {
            return fail(
                "amount and unit are only valid for a relative deadline",
                errors,
            );
        }
        Some(DeadlineSpec {
            rule: DeadlineRule::FixedTime {
                zone: zone.clone(),
                hour,
                minute,
            },
            kind: "FIXED_TIME",
            amount: None,
            unit: None,
            time_raw: time,
            zone,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// RecurrenceSpec
// ---------------------------------------------------------------------------------------------

/// Validate `recurrence` (absent or null = `None`). Field errors are appended to `errors`; `None` is
/// returned when any occurred. `zone_unavailable` is set when a zone check could not be made (D-T1).
pub fn parse_recurrence(
    value: Option<&Value>,
    now_micros: i64,
    resolver: &dyn TimeZoneResolver,
    zone_unavailable: &mut bool,
    errors: &mut Vec<FieldError>,
) -> Option<RecurrenceSpec> {
    const PATH: [&str; 1] = ["recurrence"];
    let value = match value {
        None | Some(Value::Null) => return None,
        Some(value) => value,
    };
    let Value::Object(map) = value else {
        errors.push(FieldError::new(
            "model_attributes_type",
            vec![Loc::from("body"), Loc::from("recurrence")],
            "Input should be a valid dictionary or object to extract fields from",
            value.clone(),
        ));
        return None;
    };
    let before = errors.len();
    let aware = |field: &str, errors: &mut Vec<FieldError>| -> Option<Instant> {
        match map.get(field) {
            None if field == "startAt" => {
                errors.push(FieldError::new(
                    "missing",
                    loc_of(&PATH, field),
                    "Field required",
                    value.clone(),
                ));
                None
            }
            None | Some(Value::Null) if field == "endAt" => None,
            None => None,
            Some(v) => parse_aware(
                v,
                loc_of(&PATH, field),
                "schedule datetimes must include a timezone",
            )
            .map_err(|e| errors.push(e))
            .ok(),
        }
    };
    let start_at = aware("startAt", errors);
    let frequency_text = literal(
        map,
        &PATH,
        "frequency",
        &["DAILY", "WEEKLY", "MONTHLY"],
        true,
        false,
    )
    .map_err(|e| errors.push(e))
    .ok()
    .flatten();
    let interval = match map.get("interval") {
        None => Some(1),
        Some(Value::Null) => {
            errors.push(FieldError::new(
                "int_type",
                loc_of(&PATH, "interval"),
                "Input should be a valid integer",
                Value::Null,
            ));
            None
        }
        Some(_) => body_opt_int(map, "interval", 1, 365)
            .map_err(|e| errors.push(nested(e, &PATH)))
            .ok()
            .flatten(),
    };
    // weekdays: list[int], max 7, then unique values 0..=6.
    let mut weekdays: Vec<i64> = Vec::new();
    match map.get("weekdays") {
        None => {}
        Some(Value::Array(items)) => {
            let mut item_errors = Vec::new();
            for (index, item) in items.iter().enumerate() {
                match lax_int(item) {
                    Ok(n) => weekdays.push(n),
                    Err((kind, msg)) => {
                        let mut loc = loc_of(&PATH, "weekdays");
                        loc.push(Loc::from(index as u64));
                        item_errors.push(FieldError::new(kind, loc, msg, item.clone()));
                    }
                }
            }
            if !item_errors.is_empty() {
                errors.extend(item_errors);
            } else if weekdays.len() > 7 {
                let mut ctx = Map::new();
                ctx.insert("field_type".into(), json!("List"));
                ctx.insert("max_length".into(), json!(7));
                ctx.insert("actual_length".into(), json!(weekdays.len()));
                errors.push(
                    FieldError::new(
                        "too_long",
                        loc_of(&PATH, "weekdays"),
                        format!(
                            "List should have at most 7 items after validation, not {}",
                            weekdays.len()
                        ),
                        map["weekdays"].clone(),
                    )
                    .with_ctx(ctx),
                );
            } else {
                let mut seen = weekdays.clone();
                seen.sort_unstable();
                seen.dedup();
                if seen.len() != weekdays.len() || weekdays.iter().any(|d| !(0..=6).contains(d)) {
                    errors.push(value_error(
                        loc_of(&PATH, "weekdays"),
                        "weekdays must contain unique values from 0 through 6",
                        map["weekdays"].clone(),
                    ));
                }
            }
        }
        Some(other) => errors.push(FieldError::new(
            "list_type",
            loc_of(&PATH, "weekdays"),
            "Input should be a valid list",
            other.clone(),
        )),
    }
    let monthly_rule_text = literal(
        map,
        &PATH,
        "monthlyRule",
        &["DAY_OF_MONTH", "WEEKDAY_PATTERN"],
        false,
        true,
    )
    .map_err(|e| errors.push(e))
    .ok()
    .flatten();
    let monthly_day = body_opt_int(map, "monthlyDay", 1, 31)
        .map_err(|e| errors.push(nested(e, &PATH)))
        .ok()
        .flatten();
    let monthly_ordinal = body_opt_int(map, "monthlyOrdinal", 1, 5)
        .map_err(|e| errors.push(nested(e, &PATH)))
        .ok()
        .flatten();
    let monthly_weekday = body_opt_int(map, "monthlyWeekday", 0, 6)
        .map_err(|e| errors.push(nested(e, &PATH)))
        .ok()
        .flatten();
    let end_condition = match map.get("endCondition") {
        None => Some("NO_END".to_owned()),
        Some(_) => literal(
            map,
            &PATH,
            "endCondition",
            &["NO_END", "AFTER_OCCURRENCES", "ON_DATE"],
            false,
            false,
        )
        .map_err(|e| errors.push(e))
        .ok()
        .flatten(),
    };
    let end_at = aware("endAt", errors);
    let occurrence_count = body_opt_int(map, "occurrenceCount", 1, 100_000)
        .map_err(|e| errors.push(nested(e, &PATH)))
        .ok()
        .flatten();
    let deadline = match map.get("deadline") {
        None | Some(Value::Null) => None,
        Some(v) => parse_deadline_spec(v, resolver, zone_unavailable, errors),
    };
    if errors.len() != before {
        return None;
    }
    let (start_at, frequency_text, interval, end_condition) =
        (start_at?, frequency_text?, interval?, end_condition?);
    let frequency = Frequency::parse(&frequency_text)?;
    let monthly_rule = monthly_rule_text.as_deref().and_then(MonthlyRule::parse);
    let fail = |message: &str, errors: &mut Vec<FieldError>| {
        errors.push(model_error(&PATH, message, map));
        None
    };
    // `_validate_recurrence`, in the legacy order.
    if start_at.micros <= now_micros {
        return fail("recurring task startAt must be in the future", errors);
    }
    if frequency == Frequency::Weekly && weekdays.is_empty() {
        return fail("weekly recurrence requires at least one weekday", errors);
    }
    if frequency != Frequency::Weekly && !weekdays.is_empty() {
        return fail("weekdays are only valid for weekly recurrence", errors);
    }
    if frequency == Frequency::Monthly {
        if monthly_rule == Some(MonthlyRule::DayOfMonth) && monthly_day.is_none() {
            return fail("monthly day-of-month rule requires monthlyDay", errors);
        }
        if monthly_rule == Some(MonthlyRule::WeekdayPattern)
            && (monthly_ordinal.is_none() || monthly_weekday.is_none())
        {
            return fail("monthly weekday rule requires ordinal and weekday", errors);
        }
        if monthly_rule.is_none() {
            return fail("monthly recurrence requires a recurrence rule", errors);
        }
    } else if monthly_rule.is_some()
        || monthly_day.is_some()
        || monthly_ordinal.is_some()
        || monthly_weekday.is_some()
    {
        return fail(
            "monthly recurrence fields are only valid for monthly recurrence",
            errors,
        );
    }
    if end_condition == "AFTER_OCCURRENCES" && occurrence_count.is_none() {
        return fail("occurrenceCount is required", errors);
    }
    if end_condition == "ON_DATE" {
        let Some(end) = &end_at else {
            return fail("endAt is required", errors);
        };
        if end.micros <= start_at.micros {
            return fail("endAt must be after startAt", errors);
        }
    } else if end_at.is_some() || occurrence_count.is_some() {
        return fail("endAt and occurrenceCount must match endCondition", errors);
    }
    if let Some(DeadlineSpec {
        rule: DeadlineRule::FixedTime { zone, hour, minute },
        ..
    }) = &deadline
    {
        match resolver.to_local(zone, start_at.micros) {
            Ok(local) => {
                if (*hour, *minute) <= (local.hour, local.minute) {
                    return fail(
                        "a fixed deadline time must be later than the recurrence's start time",
                        errors,
                    );
                }
            }
            Err(_) => *zone_unavailable = true,
        }
    }
    Some(RecurrenceSpec {
        start_at,
        frequency,
        frequency_text,
        interval,
        weekdays,
        monthly_rule,
        monthly_rule_text,
        monthly_day,
        monthly_ordinal,
        monthly_weekday,
        end_condition,
        end_at,
        occurrence_count,
        deadline,
    })
}

/// `CreateTaskRequest._validate_allocation`. `Err` is the legacy ValueError text. For `NOW` the
/// "deadline after now" check is PostgreSQL's (`create.rs`), so only the structural rules run here.
pub fn validate_allocation(
    allocation: &str,
    scheduled_for: Option<&Instant>,
    recurrence: Option<&RecurrenceSpec>,
    deadline: Option<&Deadline>,
    now_micros: i64,
) -> Result<(), &'static str> {
    match allocation {
        "NOW" => {
            if scheduled_for.is_some() || recurrence.is_some() {
                return Err("scheduledFor and recurrence require deferred allocation");
            }
        }
        "SCHEDULED" => {
            let Some(at) = scheduled_for else {
                return Err("scheduledFor is required");
            };
            if at.micros <= now_micros {
                return Err("scheduledFor must be in the future");
            }
            if recurrence.is_some() {
                return Err("recurrence is only valid for recurring allocation");
            }
        }
        _ => {
            if recurrence.is_none() {
                return Err("recurrence is required");
            }
        }
    }
    if allocation == "RECURRING" && scheduled_for.is_some() {
        return Err("scheduledFor is only valid for scheduled allocation");
    }
    if let Some(deadline) = deadline {
        if allocation == "RECURRING" {
            return Err(
                "a recurring task takes a deadline rule (recurrence.deadline), not deadlineAt",
            );
        }
        if allocation == "SCHEDULED" {
            let starts_at = scheduled_for.map_or(now_micros, |at| at.micros);
            if deadline.micros <= starts_at {
                return Err("deadlineAt must be in the future and after the task is allocated");
            }
        }
    }
    Ok(())
}

/// The 501 answered while D-T1 blocks a zone check.
pub fn zone_unavailable_error() -> ApiError {
    ApiError::new(
        501,
        "recurring deadline rules are not available in this service yet (owner decision D-T1: time-zone library)",
    )
}

// ---------------------------------------------------------------------------------------------
// task_schedules insert
// ---------------------------------------------------------------------------------------------

pub struct NewSchedule<'a> {
    pub schedule_id: Uuid,
    pub org: Uuid,
    pub sender: Uuid,
    pub title_enc: Option<Vec<u8>>,
    pub description_enc: Option<Vec<u8>>,
    /// Assignment channels (the project channel is not one), first = the legacy single-channel column.
    pub channel_ids: &'a [Uuid],
    /// The people the CLIENT named; channel membership is resolved again at every occurrence.
    pub assignee_ids: &'a [Uuid],
    pub project_id: Option<Uuid>,
    pub allocation: &'a str,
    pub spec: &'a DeferredSpec,
    /// `deadlineAt` in pydantic JSON form (SCHEDULED only).
    pub deadline_at: Option<&'a str>,
}

/// `_insert_schedule`. Timestamps are bound as text and cast by PostgreSQL.
pub async fn insert_schedule(tx: &mut Tx, new: &NewSchedule<'_>) -> Result<(), ApiError> {
    let recurrence = new.spec.recurrence.as_ref();
    let start = match (new.allocation, &new.spec.scheduled_for, recurrence) {
        ("SCHEDULED", Some(at), _) => at.canonical.clone(),
        (_, _, Some(rec)) => rec.start_at.canonical.clone(),
        _ => return Err(ApiError::internal()),
    };
    let weekdays: Vec<i16> = recurrence
        .map(|r| {
            r.weekdays
                .iter()
                .filter_map(|d| i16::try_from(*d).ok())
                .collect()
        })
        .unwrap_or_default();
    let rule = recurrence.and_then(|r| r.deadline.as_ref());
    let fixed_time = rule.and_then(|r| match &r.rule {
        DeadlineRule::FixedTime { hour, minute, .. } => Some(format!("{hour:02}:{minute:02}")),
        DeadlineRule::Relative { .. } => None,
    });
    sqlx::query(
        "INSERT INTO task_schedules (\
            id, org_id, sender_id, title_enc, description_enc, channel_id, channel_ids, assignee_ids, \
            project_id, kind, scheduled_for, start_at, frequency, frequency_interval, weekdays, \
            monthly_rule, monthly_day, monthly_ordinal, monthly_weekday, end_condition, \
            end_at, occurrence_limit, next_run_at, \
            deadline_at, deadline_kind, deadline_amount, deadline_unit, deadline_time, deadline_tz\
         ) VALUES ($1, $2, $3, $4, $5, $6, $7::uuid[], $8::uuid[], $9, $10, \
                   CAST($11 AS timestamptz), CAST($12 AS timestamptz), $13, $14, $15::smallint[], \
                   $16, $17::smallint, $18::smallint, $19::smallint, $20, \
                   CAST($21 AS timestamptz), $22, CAST($12 AS timestamptz), \
                   CAST($23 AS timestamptz), $24, $25, $26, CAST($27 AS time), $28)",
    )
    .bind(new.schedule_id)
    .bind(new.org)
    .bind(new.sender)
    .bind(&new.title_enc)
    .bind(&new.description_enc)
    // channel_id is the legacy single-channel column (migration 012): the first one.
    .bind(new.channel_ids.first().copied())
    .bind(new.channel_ids)
    .bind(new.assignee_ids)
    .bind(new.project_id)
    .bind(new.allocation)
    .bind(new.spec.scheduled_for.as_ref().map(|at| at.canonical.clone()))
    .bind(start)
    .bind(recurrence.map(|r| r.frequency_text.clone()))
    .bind(recurrence.map(|r| i32::try_from(r.interval).unwrap_or(1)))
    .bind(&weekdays[..])
    .bind(recurrence.and_then(|r| r.monthly_rule_text.clone()))
    .bind(recurrence.and_then(|r| r.monthly_day.and_then(|d| i16::try_from(d).ok())))
    .bind(recurrence.and_then(|r| r.monthly_ordinal.and_then(|d| i16::try_from(d).ok())))
    .bind(recurrence.and_then(|r| r.monthly_weekday.and_then(|d| i16::try_from(d).ok())))
    .bind(recurrence.map_or_else(|| "NO_END".to_owned(), |r| r.end_condition.clone()))
    .bind(recurrence.and_then(|r| r.end_at.as_ref().map(|at| at.canonical.clone())))
    .bind(recurrence.and_then(|r| r.occurrence_count.and_then(|n| i32::try_from(n).ok())))
    .bind(new.deadline_at)
    .bind(rule.map(|r| r.kind))
    .bind(rule.and_then(|r| r.amount.and_then(|n| i32::try_from(n).ok())))
    .bind(rule.and_then(|r| r.unit.map(|u| u.as_str())))
    .bind(fixed_time)
    .bind(rule.map(|r| r.zone.clone()))
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("insert task schedule", error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{LocalDateTime, MICROS_PER_SECOND};
    use crate::deadline_rules::UnconfiguredResolver;

    const NOW: i64 = 1_800_000_000 * MICROS_PER_SECOND; // 2027-01-15T08:00:00Z

    /// A resolver that knows only `UTC`, with no offsets: enough to exercise the validators.
    struct UtcOnly;
    impl TimeZoneResolver for UtcOnly {
        fn is_known_zone(&self, zone: &str) -> Result<bool, ZoneError> {
            Ok(zone == "UTC")
        }
        fn to_local(&self, _: &str, instant: i64) -> Result<LocalDateTime, ZoneError> {
            Ok(LocalDateTime::from_naive_micros(instant))
        }
        fn to_utc(&self, _: &str, local: &LocalDateTime) -> Result<i64, ZoneError> {
            Ok(local.as_naive_micros())
        }
    }

    fn run(
        value: Value,
        resolver: &dyn TimeZoneResolver,
    ) -> (Option<RecurrenceSpec>, Vec<FieldError>, bool) {
        let mut errors = Vec::new();
        let mut unavailable = false;
        let spec = parse_recurrence(Some(&value), NOW, resolver, &mut unavailable, &mut errors);
        (spec, errors, unavailable)
    }

    fn base() -> Value {
        json!({"startAt": "2027-02-01T09:30:00Z", "frequency": "DAILY"})
    }

    #[test]
    fn a_plain_daily_series_needs_no_zone_and_applies_defaults() {
        let (spec, errors, unavailable) = run(base(), &UnconfiguredResolver);
        assert!(errors.is_empty() && !unavailable);
        let spec = spec.unwrap();
        assert_eq!((spec.interval, spec.end_condition.as_str()), (1, "NO_END"));
        assert_eq!(
            serde_json::to_string(&spec.dump()).unwrap(),
            r#"{"deadline":null,"endAt":null,"endCondition":"NO_END","frequency":"DAILY","interval":1,"monthlyDay":null,"monthlyOrdinal":null,"monthlyRule":null,"monthlyWeekday":null,"occurrenceCount":null,"startAt":"2027-02-01T09:30:00Z","weekdays":[]}"#
        );
    }

    #[test]
    fn field_errors_use_nested_locations_and_are_all_reported() {
        let (spec, errors, _) = run(
            json!({"startAt": "2027-02-01T09:30:00", "frequency": "HOURLY", "interval": 0, "weekdays": [1, "x"]}),
            &UnconfiguredResolver,
        );
        assert!(spec.is_none());
        let kinds: Vec<&str> = errors.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "value_error",
                "literal_error",
                "greater_than_equal",
                "int_parsing"
            ]
        );
        assert_eq!(
            errors[0].msg,
            "Value error, schedule datetimes must include a timezone"
        );
        assert_eq!(
            errors[1].msg,
            "Input should be 'DAILY', 'WEEKLY' or 'MONTHLY'"
        );
        assert_eq!(
            errors[2].loc,
            vec![
                Loc::from("body"),
                Loc::from("recurrence"),
                Loc::from("interval")
            ]
        );
        assert_eq!(errors[3].loc.len(), 4);
    }

    #[test]
    fn model_rules_run_in_the_legacy_order_after_the_fields() {
        let cases = [
            (
                json!({"startAt": "2027-01-01T00:00:00Z", "frequency": "DAILY"}),
                "recurring task startAt must be in the future",
            ),
            (
                json!({"startAt": "2027-02-01T09:30:00Z", "frequency": "WEEKLY"}),
                "weekly recurrence requires at least one weekday",
            ),
            (
                json!({"startAt": "2027-02-01T09:30:00Z", "frequency": "DAILY", "weekdays": [1]}),
                "weekdays are only valid for weekly recurrence",
            ),
            (
                json!({"startAt": "2027-02-01T09:30:00Z", "frequency": "MONTHLY"}),
                "monthly recurrence requires a recurrence rule",
            ),
            (
                json!({"startAt": "2027-02-01T09:30:00Z", "frequency": "MONTHLY", "monthlyRule": "DAY_OF_MONTH"}),
                "monthly day-of-month rule requires monthlyDay",
            ),
            (
                json!({"startAt": "2027-02-01T09:30:00Z", "frequency": "DAILY", "monthlyDay": 3}),
                "monthly recurrence fields are only valid for monthly recurrence",
            ),
            (
                json!({"startAt": "2027-02-01T09:30:00Z", "frequency": "DAILY", "endCondition": "AFTER_OCCURRENCES"}),
                "occurrenceCount is required",
            ),
            (
                json!({"startAt": "2027-02-01T09:30:00Z", "frequency": "DAILY", "endCondition": "ON_DATE"}),
                "endAt is required",
            ),
            (
                json!({"startAt": "2027-02-01T09:30:00Z", "frequency": "DAILY", "endCondition": "ON_DATE", "endAt": "2027-02-01T09:30:00Z"}),
                "endAt must be after startAt",
            ),
            (
                json!({"startAt": "2027-02-01T09:30:00Z", "frequency": "DAILY", "occurrenceCount": 3}),
                "endAt and occurrenceCount must match endCondition",
            ),
        ];
        for (value, message) in cases {
            let (spec, errors, _) = run(value, &UnconfiguredResolver);
            assert!(spec.is_none());
            assert_eq!(errors.len(), 1, "{message}");
            assert_eq!(errors[0].msg, format!("Value error, {message}"));
            assert_eq!(
                errors[0].loc,
                vec![Loc::from("body"), Loc::from("recurrence")]
            );
        }
    }

    #[test]
    fn deadline_rules_need_the_resolver_and_are_validated_when_it_exists() {
        let with_rule = |rule: Value| {
            let mut v = base();
            v["deadline"] = rule;
            v
        };
        // D-T1 unresolved: no field error, the zone check is reported as unavailable.
        let (spec, errors, unavailable) = run(
            with_rule(json!({"kind": "RELATIVE", "amount": 2, "unit": "HOURS", "timeZone": "UTC"})),
            &UnconfiguredResolver,
        );
        assert!(spec.is_some() && errors.is_empty() && unavailable);
        // With a resolver the same request is accepted, and the rule is parsed.
        let (spec, errors, unavailable) = run(
            with_rule(json!({"kind": "RELATIVE", "amount": 2, "unit": "HOURS", "timeZone": "UTC"})),
            &UtcOnly,
        );
        assert!(errors.is_empty() && !unavailable);
        assert_eq!(spec.unwrap().deadline.unwrap().amount, Some(2));
        // Unknown zone.
        let (_, errors, _) = run(
            with_rule(
                json!({"kind": "RELATIVE", "amount": 2, "unit": "HOURS", "timeZone": "Mars/Base"}),
            ),
            &UtcOnly,
        );
        assert_eq!(
            errors[0].msg,
            "Value error, timeZone must be a valid IANA time zone"
        );
        // Rule model errors.
        for (rule, message) in [
            (
                json!({"kind": "RELATIVE", "timeZone": "UTC"}),
                "a relative deadline requires amount and unit",
            ),
            (
                json!({"kind": "RELATIVE", "amount": 1, "unit": "HOURS", "time": "10:00", "timeZone": "UTC"}),
                "time is only valid for a fixed-time deadline",
            ),
            (
                json!({"kind": "RELATIVE", "amount": 400, "unit": "DAYS", "timeZone": "UTC"}),
                "a relative deadline may be at most 366 days",
            ),
            (
                json!({"kind": "FIXED_TIME", "time": "25:00", "timeZone": "UTC"}),
                "a fixed-time deadline requires time as HH:MM",
            ),
            (
                json!({"kind": "FIXED_TIME", "time": "10:00", "amount": 1, "timeZone": "UTC"}),
                "amount and unit are only valid for a relative deadline",
            ),
            // start 09:30, rule 09:30: not later than the start time.
            (
                json!({"kind": "FIXED_TIME", "time": "09:30", "timeZone": "UTC"}),
                "a fixed deadline time must be later than the recurrence's start time",
            ),
        ] {
            let (spec, errors, _) = run(with_rule(rule), &UtcOnly);
            assert!(spec.is_none());
            assert_eq!(
                errors[0].msg,
                format!("Value error, {message}"),
                "{message}"
            );
        }
        let (spec, errors, _) = run(
            with_rule(json!({"kind": "FIXED_TIME", "time": "17:00", "timeZone": "UTC"})),
            &UtcOnly,
        );
        assert!(errors.is_empty());
        assert_eq!(
            spec.unwrap().deadline.unwrap().time_raw.as_deref(),
            Some("17:00")
        );
    }

    #[test]
    fn allocation_rules_match_validate_allocation() {
        let at = |micros: i64| Deadline {
            canonical: String::new(),
            micros,
        };
        let future = at(NOW + 1);
        assert_eq!(
            validate_allocation("NOW", Some(&future), None, None, NOW),
            Err("scheduledFor and recurrence require deferred allocation")
        );
        assert_eq!(
            validate_allocation("SCHEDULED", None, None, None, NOW),
            Err("scheduledFor is required")
        );
        assert_eq!(
            validate_allocation("SCHEDULED", Some(&at(NOW)), None, None, NOW),
            Err("scheduledFor must be in the future")
        );
        assert_eq!(
            validate_allocation("SCHEDULED", Some(&future), None, None, NOW),
            Ok(())
        );
        assert_eq!(
            validate_allocation("RECURRING", None, None, None, NOW),
            Err("recurrence is required")
        );
        assert_eq!(
            validate_allocation("SCHEDULED", Some(&future), None, Some(&at(NOW + 1)), NOW),
            Err("deadlineAt must be in the future and after the task is allocated")
        );
        assert_eq!(
            validate_allocation("SCHEDULED", Some(&future), None, Some(&at(NOW + 2)), NOW),
            Ok(())
        );
    }

    #[test]
    fn time_of_day_follows_the_legacy_regex() {
        assert_eq!(time_of_day("00:00"), Some((0, 0)));
        assert_eq!(time_of_day("23:59"), Some((23, 59)));
        assert_eq!(time_of_day("17:05\n"), Some((17, 5)));
        for bad in ["24:00", "9:00", "10:60", "10-00", "1000", ""] {
            assert_eq!(time_of_day(bad), None, "{bad:?}");
        }
    }
}
