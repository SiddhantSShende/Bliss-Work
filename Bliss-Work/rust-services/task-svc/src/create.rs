//! `POST /tasks`: task creation, ported from `services/task-svc/app/routes/tasks_write.py::create_task`
//! and `app/allocation.py`, for IMMEDIATE allocation (`allocation: "NOW"`).
//!
//! Preserved: legacy mode (`taskTitle` + `title`, where `title` names the project and its auto-created
//! channel is attached to the task but is NOT an assignment target) and Smart Task Allocation (title and
//! project derived from `projectId` / `newProjectName` / channels / people, Rules A-H); each named channel's
//! current members resolved server-side by messaging-svc (the caller must belong to it); everyone reached
//! once (canonical UUIDs, named intent wins over channel origin, first channel wins); at most 500 recipients;
//! every named assignee an ACTIVE member of the caller's org (one 400 for foreign, unknown and deactivated
//! ids alike); idempotency (`Idempotency-Key`: claimed first inside the same transaction, replay returns the
//! winner's task, a different fingerprint is 409, a key without sender metadata from a pre-migration row is a
//! 409 "compatibility window"); title and description encrypted at rest while the `task.assigned` events keep
//! plaintext; one outbox event per assignee in the same transaction; project-channel membership sync for a
//! project task; answer 201 `{taskId, scheduleId: null}`.
//!
//! DEFERRED ALLOCATION (`allocation: "SCHEDULED"` / `"RECURRING"`) is implemented in `deferred.rs` (request
//! validation, `task_schedules` insert, answer 201 `{taskId, scheduleId}` both equal to the schedule id) and
//! materialized by `schedule_worker.rs`. The only part blocked by owner decision D-T1 (time-zone library) is
//! a `recurrence.deadline` rule: its `timeZone` name check and the FIXED_TIME start-time comparison need
//! IANA data, so such a request answers 501 (after every other validation rule) until a
//! `TimeZoneResolver` is configured; no UTC or fixed-offset substitute is used.
//!
//! KNOWN FIDELITY GAPS (owner decision D-C1, no date-time crate): `deadlineAt` is accepted only as an ISO-8601
//! string with an explicit zone (`Z`, `+HH:MM`, `+HHMM` or `+HH`), parsed here and range-checked by PostgreSQL;
//! pydantic's other lax inputs (numeric epochs, other separators) answer 422 `datetime_type` / `datetime_parsing`
//! with approximate messages. The request fingerprint serializes `deadlineAt` as pydantic does (`Z` for a zero
//! offset, `+HH:MM` otherwise, six fractional digits only when non-zero); the fractional form is UNVERIFIED
//! against a captured legacy fingerprint and needs the differential test before cutover, because a mismatch
//! would turn a retry that spans the switch into a 409.
//!
//! One timestamp is read per request for every `task.assigned` event (legacy stamped each call), which only
//! changes sub-millisecond `occurredAt` differences between a task's own events.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use bliss_db::Tenant;
use bliss_error::{ApiError, FieldError, Loc};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use crate::app::{
    AppState, authenticated, database_timestamp, internal_db_error, parse_org, parse_user,
};
use crate::comments::{RawBody, bearer, parse_uuid, read_body};
use crate::deadline_rules::{TimeZoneResolver, UnconfiguredResolver};
use crate::deferred::{self, DeferredSpec};
use crate::events::{TaskAssigned, task_assigned};
use crate::projects::{
    ProjectResolution, hex, link_channels_to_project, resolve_or_create_project,
};
use crate::schedules::now_micros;
use crate::validate::{
    body_object, body_opt_string, body_string, body_string_list, validation_error,
};

pub const MAX_ASSIGNEES: usize = 500;
pub const MAX_CHANNELS_PER_TASK: usize = 20;

// ---------------------------------------------------------------------------------------------
// Request model
// ---------------------------------------------------------------------------------------------

/// A parsed `deadlineAt`: the pieces pydantic would keep, in the form it serializes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deadline {
    /// `YYYY-MM-DDTHH:MM:SS[.ffffff](Z|+HH:MM)`: the pydantic JSON form, also valid input to PostgreSQL.
    pub canonical: String,
    /// The UTC instant in microseconds since the epoch (a nonexistent calendar date is a parse error).
    pub micros: i64,
}

#[derive(Debug)]
pub struct CreateRequest {
    pub task_title: Option<String>,
    pub title: Option<String>,
    pub project_id: Option<String>,
    pub new_project_name: Option<String>,
    pub description: String,
    pub assignee_ids: Vec<String>,
    pub channel_id: Option<String>,
    pub channel_ids: Vec<String>,
    pub allocation: String,
    pub deadline: Option<Deadline>,
    /// `scheduledFor` / `recurrence`, validated, for SCHEDULED and RECURRING allocation.
    pub deferred: DeferredSpec,
    body: Map<String, Value>,
}

fn loc(field: &str) -> Vec<Loc> {
    vec![Loc::from("body"), Loc::from(field)]
}

pub(crate) fn value_error(field: Vec<Loc>, message: &str, input: Value) -> FieldError {
    let mut ctx = Map::new();
    ctx.insert("error".to_owned(), json!(message));
    FieldError::new(
        "value_error",
        field,
        format!("Value error, {message}"),
        input,
    )
    .with_ctx(ctx)
}

/// `str | None = Field(min_length=1, max_length=200)`; `trimmed` adds the "not blank" after-validator, which
/// also strips.
fn optional_title(
    map: &Map<String, Value>,
    field: &str,
    trimmed: bool,
    errors: &mut Vec<FieldError>,
) -> Option<String> {
    match map.get(field) {
        None | Some(Value::Null) => None,
        Some(_) => match body_string(map, field, 1, 200) {
            Ok(text) if trimmed => {
                let stripped = text.trim().to_owned();
                if stripped.is_empty() {
                    errors.push(value_error(
                        loc(field),
                        "must not be empty or whitespace-only",
                        map[field].clone(),
                    ));
                    None
                } else {
                    Some(stripped)
                }
            }
            Ok(text) => Some(text),
            Err(error) => {
                errors.push(error);
                None
            }
        },
    }
}

fn uuid_list(
    map: &Map<String, Value>,
    field: &str,
    max: usize,
    message: &str,
    errors: &mut Vec<FieldError>,
) -> Vec<String> {
    match body_string_list(map, field, max) {
        Ok(list) => {
            if list.iter().any(|item| Uuid::parse_str(item).is_err()) {
                errors.push(value_error(loc(field), message, map[field].clone()));
            }
            list
        }
        Err(found) => {
            errors.extend(found);
            Vec::new()
        }
    }
}

/// Parse `deadlineAt` (see the module docs for what is and is not accepted).
pub fn parse_deadline(value: &Value) -> Result<Deadline, FieldError> {
    parse_aware(
        value,
        loc("deadlineAt"),
        "datetimes must include a timezone",
    )
}

/// A pydantic `datetime` field whose validator demands an offset (`naive_message` is its error text):
/// used for `deadlineAt`, `scheduledFor`, `recurrence.startAt` and `recurrence.endAt`.
pub fn parse_aware(
    value: &Value,
    field: Vec<Loc>,
    naive_message: &str,
) -> Result<Deadline, FieldError> {
    let Value::String(text) = value else {
        return Err(FieldError::new(
            "datetime_type",
            field,
            "Input should be a valid datetime",
            value.clone(),
        ));
    };
    let parse_error = || {
        FieldError::new(
            "datetime_parsing",
            field.clone(),
            "Input should be a valid datetime, invalid datetime format",
            value.clone(),
        )
    };
    let bytes = text.trim().as_bytes();
    let digits = |from: usize, to: usize| -> Option<u32> {
        let part = bytes.get(from..to)?;
        if part.iter().all(u8::is_ascii_digit) {
            std::str::from_utf8(part).ok()?.parse().ok()
        } else {
            None
        }
    };
    let (year, month, day) = (digits(0, 4), digits(5, 7), digits(8, 10));
    let (Some(year), Some(month), Some(day)) = (year, month, day) else {
        return Err(parse_error());
    };
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
    {
        return Err(parse_error());
    }
    if bytes.len() == 10 {
        // A bare date is a naive datetime.
        return Err(value_error(field.clone(), naive_message, value.clone()));
    }
    if !matches!(bytes.get(10), Some(b'T' | b't' | b' ')) || bytes.get(13) != Some(&b':') {
        return Err(parse_error());
    }
    let (Some(hour), Some(minute)) = (digits(11, 13), digits(14, 16)) else {
        return Err(parse_error());
    };
    let mut position = 16;
    let mut second = 0;
    if bytes.get(position) == Some(&b':') {
        let Some(parsed) = digits(position + 1, position + 3) else {
            return Err(parse_error());
        };
        second = parsed;
        position += 3;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return Err(parse_error());
    }
    let mut micros = 0u32;
    if bytes.get(position) == Some(&b'.') {
        let start = position + 1;
        let mut end = start;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
        if end == start {
            return Err(parse_error());
        }
        let mut fraction = std::str::from_utf8(&bytes[start..end])
            .unwrap_or("0")
            .to_owned();
        fraction.truncate(6);
        while fraction.len() < 6 {
            fraction.push('0');
        }
        micros = fraction.parse().unwrap_or(0);
        position = end;
    }
    let offset = match &bytes[position..] {
        [] => return Err(value_error(field.clone(), naive_message, value.clone())),
        [b'Z' | b'z'] => "Z".to_owned(),
        [sign @ (b'+' | b'-'), rest @ ..] => {
            let clean: Vec<u8> = rest.iter().copied().filter(|byte| *byte != b':').collect();
            if !matches!(clean.len(), 2 | 4) || !clean.iter().all(u8::is_ascii_digit) {
                return Err(parse_error());
            }
            let text = std::str::from_utf8(&clean).unwrap_or("00");
            let (hours, minutes) = (&text[..2], if text.len() == 4 { &text[2..] } else { "00" });
            if hours.parse::<u32>().unwrap_or(99) > 23 || minutes.parse::<u32>().unwrap_or(99) > 59
            {
                return Err(parse_error());
            }
            if hours == "00" && minutes == "00" {
                "Z".to_owned()
            } else {
                format!("{}{hours}:{minutes}", *sign as char)
            }
        }
        _ => return Err(parse_error()),
    };
    let fraction = if micros == 0 {
        String::new()
    } else {
        format!(".{micros:06}")
    };
    let canonical = format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{fraction}{offset}"
    );
    // The instant, via the shared hand-written parser (also rejects 30 February and other impossible days).
    let instant = crate::schedules::parse_iso_datetime(&canonical)
        .and_then(|parsed| {
            let offset_minutes = i128::from(parsed.offset_minutes?);
            i64::try_from(parsed.local_micros - offset_minutes * 60_000_000).ok()
        })
        .ok_or_else(parse_error)?;
    Ok(Deadline {
        canonical,
        micros: instant,
    })
}

/// `CreateTaskRequest` as far as this port implements it. Field errors are all reported together; the model
/// validators run only when every field passed (pydantic), and stop at the first failure.
#[allow(
    dead_code,
    reason = "convenience wrapper used by the unit tests; production calls validate_request_with with the configured D-T1 resolver"
)]
pub(crate) fn validate_request(raw: &RawBody) -> Result<CreateRequest, ApiError> {
    validate_request_with(raw, now_micros() as i64, &UnconfiguredResolver)
}

/// [`validate_request`] with an explicit clock and time-zone resolver (owner decision D-T1).
pub(crate) fn validate_request_with(
    raw: &RawBody,
    now: i64,
    resolver: &dyn TimeZoneResolver,
) -> Result<CreateRequest, ApiError> {
    let map = body_object(raw).map_err(|error| validation_error(vec![error]))?;
    let mut errors = Vec::new();
    let task_title = optional_title(map, "taskTitle", true, &mut errors);
    let title = optional_title(map, "title", false, &mut errors);
    let project_id = match body_opt_string(map, "projectId") {
        Ok(value) => value,
        Err(error) => {
            errors.push(error);
            None
        }
    };
    let new_project_name = optional_title(map, "newProjectName", true, &mut errors);
    let description = match map.get("description") {
        None => String::new(),
        Some(_) => match body_string(map, "description", 0, 10_000) {
            Ok(text) => text,
            Err(error) => {
                errors.push(error);
                String::new()
            }
        },
    };
    let assignee_ids = uuid_list(
        map,
        "assigneeIds",
        MAX_ASSIGNEES,
        "assigneeIds must all be valid UUIDs",
        &mut errors,
    );
    let channel_id = match body_opt_string(map, "channelId") {
        Ok(Some(value)) => {
            if Uuid::parse_str(&value).is_err() {
                errors.push(value_error(
                    loc("channelId"),
                    "channelId must be a valid UUID",
                    json!(value),
                ));
            }
            Some(value)
        }
        Ok(None) => None,
        Err(error) => {
            errors.push(error);
            None
        }
    };
    let channel_ids = uuid_list(
        map,
        "channelIds",
        MAX_CHANNELS_PER_TASK,
        "channelIds must all be valid UUIDs",
        &mut errors,
    );
    let allocation = match map.get("allocation") {
        None => "NOW".to_owned(),
        Some(Value::String(text)) if matches!(text.as_str(), "NOW" | "SCHEDULED" | "RECURRING") => {
            text.clone()
        }
        Some(other) => {
            let mut ctx = Map::new();
            ctx.insert(
                "expected".to_owned(),
                json!("'NOW', 'SCHEDULED' or 'RECURRING'"),
            );
            errors.push(
                FieldError::new(
                    "literal_error",
                    loc("allocation"),
                    "Input should be 'NOW', 'SCHEDULED' or 'RECURRING'",
                    other.clone(),
                )
                .with_ctx(ctx),
            );
            "NOW".to_owned()
        }
    };
    let scheduled_for = match map.get("scheduledFor") {
        None | Some(Value::Null) => None,
        Some(value) => match parse_aware(
            value,
            loc("scheduledFor"),
            "datetimes must include a timezone",
        ) {
            Ok(parsed) => Some(parsed),
            Err(error) => {
                errors.push(error);
                None
            }
        },
    };
    let mut zone_unavailable = false;
    let recurrence = deferred::parse_recurrence(
        map.get("recurrence"),
        now,
        resolver,
        &mut zone_unavailable,
        &mut errors,
    );
    let deadline = match map.get("deadlineAt") {
        None | Some(Value::Null) => None,
        Some(value) => match parse_deadline(value) {
            Ok(parsed) => Some(parsed),
            Err(error) => {
                errors.push(error);
                None
            }
        },
    };
    if !errors.is_empty() {
        return Err(validation_error(errors));
    }

    let model = |message: &str| {
        validation_error(vec![value_error(
            vec![Loc::from("body")],
            message,
            Value::Object(map.clone()),
        )])
    };
    // `_validate_title_mode`.
    if task_title.is_some() {
        if title.is_none() {
            return Err(model("title is required alongside taskTitle"));
        }
        if project_id.is_some() || new_project_name.is_some() {
            return Err(model(
                "projectId/newProjectName are not used alongside taskTitle",
            ));
        }
    } else {
        if title.is_some() {
            return Err(model(
                "title requires taskTitle; omit both to use Smart Task Allocation",
            ));
        }
        if project_id.is_some() && new_project_name.is_some() {
            return Err(model("projectId and newProjectName are mutually exclusive"));
        }
    }
    // `_validate_allocation`.
    deferred::validate_allocation(
        &allocation,
        scheduled_for.as_ref(),
        recurrence.as_ref(),
        deadline.as_ref(),
        now,
    )
    .map_err(model)?;
    // Zone checks that D-T1 blocks are answered only after every rule that does not need a zone passed.
    if zone_unavailable {
        return Err(deferred::zone_unavailable_error());
    }
    Ok(CreateRequest {
        task_title,
        title,
        project_id,
        new_project_name,
        description,
        assignee_ids,
        channel_id,
        channel_ids,
        allocation,
        deadline,
        deferred: DeferredSpec {
            scheduled_for,
            recurrence,
        },
        body: map.clone(),
    })
}

impl CreateRequest {
    /// `target_channel_ids`: every channel named once, in order (`channelId` first), as canonical UUIDs.
    pub fn target_channel_ids(&self) -> Vec<Uuid> {
        let mut out: Vec<Uuid> = Vec::new();
        for text in self.channel_id.iter().chain(self.channel_ids.iter()) {
            if let Ok(id) = Uuid::parse_str(text)
                && !out.contains(&id)
            {
                out.push(id);
            }
        }
        out
    }

    pub fn named_ids(&self) -> Vec<Uuid> {
        let mut out: Vec<Uuid> = Vec::new();
        for text in &self.assignee_ids {
            if let Ok(id) = Uuid::parse_str(text)
                && !out.contains(&id)
            {
                out.push(id);
            }
        }
        out
    }

    /// `_request_fingerprint`: sha256 over `json.dumps(model_dump(mode="json"), sort_keys=True,
    /// separators=(",", ":"), ensure_ascii=False)`.
    pub fn fingerprint(&self) -> String {
        let opt = |value: &Option<String>| value.as_ref().map_or(Value::Null, |text| json!(text));
        let mut dump = Map::new();
        dump.insert("allocation".into(), json!(self.allocation));
        dump.insert("assigneeIds".into(), json!(self.assignee_ids));
        dump.insert("channelId".into(), opt(&self.channel_id));
        dump.insert("channelIds".into(), json!(self.channel_ids));
        dump.insert(
            "deadlineAt".into(),
            self.deadline
                .as_ref()
                .map_or(Value::Null, |deadline| json!(deadline.canonical)),
        );
        dump.insert("description".into(), json!(self.description));
        dump.insert("newProjectName".into(), opt(&self.new_project_name));
        dump.insert("projectId".into(), opt(&self.project_id));
        dump.insert(
            "recurrence".into(),
            self.deferred
                .recurrence
                .as_ref()
                .map_or(Value::Null, deferred::RecurrenceSpec::dump),
        );
        dump.insert(
            "scheduledFor".into(),
            self.deferred
                .scheduled_for
                .as_ref()
                .map_or(Value::Null, |at| json!(at.canonical)),
        );
        dump.insert("taskTitle".into(), opt(&self.task_title));
        dump.insert("title".into(), opt(&self.title));
        let canonical = serde_json::to_string(&Value::Object(dump)).unwrap_or_default();
        hex(&Sha256::digest(canonical.as_bytes()))
    }
}

// ---------------------------------------------------------------------------------------------
// Smart Task Allocation (`app/allocation.py`), pure
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct AllocationSelection {
    pub channel_names: Vec<String>,
    pub person_names: Vec<String>,
    pub existing_project_name: Option<String>,
    pub existing_project_id: Option<Uuid>,
    pub new_project_name: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DerivedAllocation {
    pub title: String,
    pub existing_project_id: Option<Uuid>,
    pub new_project_name: Option<String>,
}

/// `derive_title_and_project`; the error is the message of the legacy `AllocationError` (a 400).
pub fn derive_title_and_project(
    selection: &AllocationSelection,
) -> Result<DerivedAllocation, String> {
    let channels = selection.channel_names.len();
    let people = selection.person_names.len();
    // Rule F/G: an explicit existing project wins and drives the title.
    if let Some(id) = selection.existing_project_id {
        let name = selection.existing_project_name.clone().unwrap_or_default();
        if name.is_empty() {
            return Err("selected project has no name".to_owned());
        }
        return Ok(DerivedAllocation {
            title: name,
            existing_project_id: Some(id),
            new_project_name: None,
        });
    }
    // Rules B, E, H: several channels, several people, or a mix need a (new) project.
    if channels > 1 || people > 1 || (channels >= 1 && people >= 1) {
        let name = selection
            .new_project_name
            .clone()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if name.is_empty() {
            return Err("a project name is required for this selection".to_owned());
        }
        return Ok(DerivedAllocation {
            title: name.clone(),
            existing_project_id: None,
            new_project_name: Some(name),
        });
    }
    // Rule A: exactly one channel. Rules C/D: exactly one person.
    if channels == 1 {
        return Ok(DerivedAllocation {
            title: selection.channel_names[0].clone(),
            existing_project_id: None,
            new_project_name: None,
        });
    }
    if people == 1 {
        return Ok(DerivedAllocation {
            title: selection.person_names[0].clone(),
            existing_project_id: None,
            new_project_name: None,
        });
    }
    Err("select at least one project, channel, or person".to_owned())
}

// ---------------------------------------------------------------------------------------------
// Handler
// ---------------------------------------------------------------------------------------------

/// channel-origin map: assignee id -> (channel id, channel name), for assignees reached ONLY via a channel.
type ChannelOrigin = HashMap<Uuid, (Uuid, String)>;

async fn resolve_recipients(
    state: &AppState,
    named: &[Uuid],
    channels: &[Uuid],
    org: Uuid,
    caller: Uuid,
) -> Result<(Vec<Uuid>, ChannelOrigin), ApiError> {
    let named_set: HashSet<Uuid> = named.iter().copied().collect();
    let mut recipients: Vec<Uuid> = named.to_vec();
    let mut origin: ChannelOrigin = HashMap::new();
    for channel in channels {
        let (members, name) = state
            .messaging
            .resolve_channel_members(*channel, org, caller)
            .await?;
        for member in members {
            // An unparsable member id is an unhandled `ValueError` in legacy (500).
            let id = parse_uuid(&member)?;
            if !named_set.contains(&id) && !origin.contains_key(&id) {
                origin.insert(id, (*channel, name.clone()));
            }
            recipients.push(id);
        }
    }
    let mut seen = HashSet::new();
    recipients.retain(|id| seen.insert(*id));
    Ok((recipients, origin))
}

pub async fn create_task(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (headers, raw) = read_body(request).await?;
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    let body = validate_request_with(&raw, now_micros() as i64, state.zones.as_ref())?;
    let org = parse_org(&principal.org_id)?.as_uuid();
    let sender = parse_user(&principal.user_id)?.as_uuid();
    let idempotency_key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let fingerprint = body.fingerprint();

    // A deadline must lie after the moment the task lands (now), checked by PostgreSQL, which also rejects
    // impossible calendar dates.
    if let Some(deadline) = body.deadline.as_ref().filter(|_| body.allocation == "NOW") {
        let mut tx = state
            .db
            .begin(Tenant::new(bliss_db::OrgId::new(org)))
            .await
            .map_err(|error| internal_db_error("begin deadline check", error))?;
        let past = sqlx::query_scalar::<_, bool>("SELECT CAST($1 AS timestamptz) <= now()")
            .bind(&deadline.canonical)
            .fetch_one(tx.conn())
            .await;
        let _ = tx.commit().await;
        match past {
            Err(_) => {
                return Err(validation_error(vec![FieldError::new(
                    "datetime_parsing",
                    loc("deadlineAt"),
                    "Input should be a valid datetime, invalid datetime format",
                    json!(deadline.canonical),
                )]));
            }
            Ok(true) => {
                return Err(validation_error(vec![value_error(
                    vec![Loc::from("body")],
                    "deadlineAt must be in the future and after the task is allocated",
                    Value::Object(body.body.clone()),
                )]));
            }
            Ok(false) => {}
        }
    }

    let named = body.named_ids();
    let channels = body.target_channel_ids();
    if named.is_empty() && channels.is_empty() && body.project_id.is_none() {
        return Err(ApiError::new(400, "at least one assignee required"));
    }

    // Legacy mode: the project named by `title` is resolved up front; its channel is attached to the task
    // but is never itself a recipient (its members may belong to other project tasks).
    let mut project: Option<ProjectResolution> = None;
    let recipient_channels: Vec<Uuid> = if body.task_title.is_some() {
        let resolved = resolve_or_create_project(
            &state,
            org,
            sender,
            body.title.as_deref().unwrap_or_default(),
        )
        .await?;
        let filtered = channels
            .iter()
            .copied()
            .filter(|id| *id != resolved.channel_id)
            .collect();
        project = Some(resolved);
        filtered
    } else {
        channels.clone()
    };

    let (assignees, origin) =
        resolve_recipients(&state, &named, &recipient_channels, org, sender).await?;
    if assignees.is_empty() {
        return Err(ApiError::new(400, "at least one assignee required"));
    }
    if assignees.len() > MAX_ASSIGNEES {
        return Err(ApiError::new(
            400,
            format!(
                "too many assignees ({}); maximum is {MAX_ASSIGNEES} per task",
                assignees.len()
            ),
        ));
    }

    let mut tx = state
        .db
        .begin(Tenant::new(bliss_db::OrgId::new(org)))
        .await
        .map_err(|error| internal_db_error("begin task create", error))?;
    let task = Uuid::now_v7();

    // Claim the idempotency key FIRST, inside this transaction, to close the check-then-insert race: a
    // concurrent or replayed request loses here and answers with the WINNING task.
    if let Some(key) = &idempotency_key {
        let claimed: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO idempotency_keys (org_id, sender_id, key, request_fingerprint, task_id) \
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING RETURNING task_id",
        )
        .bind(org)
        .bind(sender)
        .bind(key)
        .bind(&fingerprint)
        .bind(task)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("claim idempotency key", error))?;
        if claimed.is_none() {
            let existing = sqlx::query(
                "SELECT task_id, request_fingerprint FROM idempotency_keys \
                  WHERE org_id = $1 AND sender_id = $2 AND key = $3",
            )
            .bind(org)
            .bind(sender)
            .bind(key)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| internal_db_error("read idempotency key", error))?;
            if let Some(row) = existing {
                let stored: Option<String> = row
                    .try_get("request_fingerprint")
                    .map_err(|error| internal_db_error("read fingerprint", error))?;
                if stored.as_deref() == Some(fingerprint.as_str()) {
                    let winner: Uuid = row
                        .try_get("task_id")
                        .map_err(|error| internal_db_error("read idempotent task", error))?;
                    return Ok((
                        StatusCode::CREATED,
                        Json(json!({"taskId": winner.to_string(), "scheduleId": null})),
                    ));
                }
                return Err(ApiError::new(
                    409,
                    "idempotency key was already used for a different request",
                ));
            }
            let collision =
                sqlx::query("SELECT 1 FROM idempotency_keys WHERE org_id = $1 AND key = $2")
                    .bind(org)
                    .bind(key)
                    .fetch_optional(tx.conn())
                    .await
                    .map_err(|error| internal_db_error("read idempotency collision", error))?;
            if collision.is_some() {
                return Err(ApiError::new(
                    409,
                    "idempotency key is unavailable during the compatibility window; retry with a new key",
                ));
            }
            return Err(ApiError::internal());
        }
    }

    let sender_username: String = sqlx::query_scalar(
        "SELECT username FROM user_projection WHERE user_id = $1 AND org_id = $2",
    )
    .bind(sender)
    .bind(org)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("resolve sender username", error))?
    .filter(|name: &String| !name.is_empty())
    .unwrap_or_else(|| principal.username.clone());

    // Only the people the CLIENT named are checked; channel members were resolved within the org.
    if !named.is_empty() {
        let members: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM user_projection WHERE org_id = $1 AND active AND user_id = ANY($2)",
        )
        .bind(org)
        .bind(&named[..])
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("check assignee membership", error))?;
        let members: HashSet<Uuid> = members.into_iter().collect();
        if named.iter().any(|id| !members.contains(id)) {
            return Err(ApiError::new(
                400,
                "every assignee must be an active member of your organisation",
            ));
        }
    }

    let final_title = if let Some(title) = &body.task_title {
        title.clone()
    } else {
        let (title, resolved) =
            derive_for_request(&state, &mut tx, &body, org, sender, &channels, &named).await?;
        project = resolved;
        title
    };

    let title_enc = state
        .cryptor
        .encrypt(&mut tx, &org.to_string(), Some(&final_title))
        .await
        .map_err(|error| internal_db_error("encrypt task title", error))?;
    let description_enc = state
        .cryptor
        .encrypt(&mut tx, &org.to_string(), Some(&body.description))
        .await
        .map_err(|error| internal_db_error("encrypt task description", error))?;

    if body.allocation != "NOW" {
        // A deferred task stores the same assignment target but creates no task_assignees row and emits no
        // task.assigned until the schedule worker sees `next_run_at`. Named people are stored as given;
        // channel membership is resolved again at that point.
        deferred::insert_schedule(
            &mut tx,
            &deferred::NewSchedule {
                schedule_id: task,
                org,
                sender,
                title_enc,
                description_enc,
                channel_ids: &recipient_channels,
                assignee_ids: &named,
                project_id: project.as_ref().map(|resolved| resolved.project_id),
                allocation: &body.allocation,
                spec: &body.deferred,
                deadline_at: body
                    .deadline
                    .as_ref()
                    .map(|deadline| deadline.canonical.as_str()),
            },
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| internal_db_error("commit task schedule", error))?;
        tracing::info!(schedule_id = %task, kind = %body.allocation, "task_schedule_created");
        return Ok((
            StatusCode::CREATED,
            Json(json!({"taskId": task.to_string(), "scheduleId": task.to_string()})),
        ));
    }

    sqlx::query(
        "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc, channel_id, deadline_at, project_id) \
         VALUES ($1, $2, $3, $4, $5, $6, CAST($7 AS timestamptz), $8)",
    )
    .bind(task)
    .bind(org)
    .bind(sender)
    .bind(title_enc)
    .bind(description_enc)
    // The legacy single-channel column mirrors only an actual assignment channel.
    .bind(recipient_channels.first().copied())
    .bind(body.deadline.as_ref().map(|deadline| deadline.canonical.clone()))
    .bind(project.as_ref().map(|resolved| resolved.project_id))
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("insert task", error))?;

    // task_channels holds assignment targets only (its member-joined consumer fans new members into every
    // active task), so the project channel is never recorded here.
    if !recipient_channels.is_empty() {
        sqlx::query(
            "INSERT INTO task_channels (task_id, org_id, channel_id) \
             SELECT $1, $2, c FROM unnest($3::uuid[]) AS c ON CONFLICT (task_id, channel_id) DO NOTHING",
        )
        .bind(task)
        .bind(org)
        .bind(&recipient_channels[..])
        .execute(tx.conn())
        .await
        .map_err(|error| internal_db_error("insert task channels", error))?;
    }

    // Fan out to every assignee in one round trip per table.
    sqlx::query(
        "INSERT INTO task_assignees (task_id, org_id, assignee_id, status, status_version) \
         SELECT $1, $2, a, 'SENT', 0 FROM unnest($3::uuid[]) AS a",
    )
    .bind(task)
    .bind(org)
    .bind(&assignees[..])
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("insert task assignees", error))?;
    let occurred_at = database_timestamp(&mut tx).await?;
    let mut event_ids = Vec::with_capacity(assignees.len());
    let mut payloads = Vec::with_capacity(assignees.len());
    for assignee in &assignees {
        let channel = origin
            .get(assignee)
            .map(|(id, name)| (id.to_string(), name.clone()));
        let payload = task_assigned(TaskAssigned {
            event_id: Uuid::now_v7(),
            org_id: org,
            occurred_at: occurred_at.clone(),
            task_id: task,
            assignee_id: *assignee,
            sender_id: sender,
            status_version: 0,
            sender_username: &sender_username,
            title: &final_title,
            description: &body.description,
            members: &[],
            channel: channel
                .as_ref()
                .map(|(id, name)| (id.as_str(), Some(name.as_str()))),
        });
        event_ids.push(Uuid::now_v7());
        payloads.push(
            serde_json::to_string(&payload)
                .map_err(|error| internal_db_error("encode event", error))?,
        );
    }
    sqlx::query(
        "INSERT INTO outbox (id, topic, kafka_key, payload) \
         SELECT i, 'task.events.v1', $1, CAST(p AS jsonb) FROM unnest($2::uuid[], $3::text[]) AS t(i, p)",
    )
    .bind(task.to_string())
    .bind(&event_ids[..])
    .bind(&payloads[..])
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("enqueue task events", error))?;

    if let Some(resolved) = &project {
        state
            .messaging
            .sync_channel_members(org, resolved.channel_id, sender, &assignees)
            .await?;
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit task create", error))?;
    tracing::info!(task_id = %task, assignees = assignees.len(), channel_ids = ?recipient_channels, "task_created");
    Ok((
        StatusCode::CREATED,
        Json(json!({"taskId": task.to_string(), "scheduleId": null})),
    ))
}

/// `_resolve_derived_title_and_project`: the task's title and project for Smart Task Allocation.
async fn derive_for_request(
    state: &AppState,
    tx: &mut bliss_db::Tx,
    body: &CreateRequest,
    org: Uuid,
    sender: Uuid,
    channels: &[Uuid],
    named: &[Uuid],
) -> Result<(String, Option<ProjectResolution>), ApiError> {
    let mut existing: Option<(Uuid, Uuid, String)> = None;
    if let Some(raw) = &body.project_id {
        let id = Uuid::parse_str(raw).map_err(|_| ApiError::new(404, "project not found"))?;
        let row = sqlx::query(
            "SELECT id, name_enc, channel_id FROM projects WHERE id = $1 AND org_id = $2 AND channel_id IS NOT NULL",
        )
        .bind(id)
        .bind(org)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("read selected project", error))?
        .ok_or_else(|| ApiError::new(404, "project not found"))?;
        let read = |error: sqlx::Error| internal_db_error("read project row", error);
        let name_enc: Option<Vec<u8>> = row.try_get("name_enc").map_err(read)?;
        let channel: Uuid = row.try_get("channel_id").map_err(read)?;
        let name = state
            .cryptor
            .decrypt(tx, &org.to_string(), name_enc.as_deref())
            .await
            .map_err(|error| internal_db_error("decrypt project name", error))?
            .unwrap_or_default();
        existing = Some((id, channel, name));
    }

    let mut channel_names = vec![String::new(); channels.len()];
    if channels.len() == 1 && named.is_empty() && existing.is_none() {
        let (_, name) = state
            .messaging
            .resolve_channel_members(channels[0], org, sender)
            .await?;
        if name.is_empty() {
            return Err(ApiError::new(404, "channel not found"));
        }
        channel_names = vec![name];
    }
    let mut person_names = vec![String::new(); named.len()];
    if named.len() == 1 && channels.is_empty() && existing.is_none() {
        let name: Option<String> = sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(display_name, ''), username, '') FROM user_projection \
              WHERE user_id = $1 AND org_id = $2",
        )
        .bind(named[0])
        .bind(org)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("resolve display name", error))?;
        let name = name.unwrap_or_default();
        if name.is_empty() {
            return Err(ApiError::new(400, "assignee not found"));
        }
        person_names = vec![name];
    }

    let derived = derive_title_and_project(&AllocationSelection {
        channel_names,
        person_names,
        existing_project_id: existing.as_ref().map(|(id, _, _)| *id),
        existing_project_name: existing.as_ref().map(|(_, _, name)| name.clone()),
        new_project_name: body.new_project_name.clone(),
    })
    .map_err(|message| ApiError::new(400, message))?;

    if let (Some(id), Some((_, channel, _))) = (derived.existing_project_id, &existing) {
        return Ok((
            derived.title.clone(),
            Some(ProjectResolution {
                project_id: id,
                name: derived.title,
                channel_id: *channel,
            }),
        ));
    }
    if let Some(name) = derived.new_project_name {
        let project = resolve_or_create_project(state, org, sender, &name).await?;
        // Rules B/E/G/H: every channel in the selection is linked into the new project, not only its own
        // auto-created one. Uses this request's transaction (org context already bound).
        link_channels_to_project(state, tx, org, project.project_id, channels, sender).await?;
        let title = project.name.clone();
        return Ok((title, Some(project)));
    }
    Ok((derived.title, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::normalize_project_name;

    fn fields(error: &ApiError) -> Vec<Value> {
        match &error.body("")["error"]["details"]["fields"] {
            Value::Array(items) => items.clone(),
            _ => Vec::new(),
        }
    }

    fn field_json(error: FieldError) -> Value {
        ApiError::validation(&[error]).body("")["error"]["details"]["fields"][0].clone()
    }

    fn request(body: Value) -> Result<CreateRequest, ApiError> {
        validate_request(&RawBody::Json(body))
    }

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn legacy_and_derived_modes_are_mutually_exclusive() {
        assert!(
            request(json!({"taskTitle": " Do it ", "title": "Proj", "assigneeIds": [A]})).is_ok()
        );
        let missing_title = request(json!({"taskTitle": "x"})).unwrap_err();
        assert!(
            fields(&missing_title)[0]["msg"]
                .as_str()
                .unwrap()
                .contains("title is required alongside taskTitle")
        );
        assert_eq!(fields(&missing_title)[0]["loc"], json!(["body"]));
        assert!(request(json!({"taskTitle": "x", "title": "p", "projectId": A})).is_err());
        assert!(request(json!({"title": "p"})).is_err());
        assert!(request(json!({"projectId": A, "newProjectName": "n"})).is_err());
        assert_eq!(
            request(json!({"taskTitle": "  trimmed  ", "title": "p"}))
                .unwrap()
                .task_title
                .as_deref(),
            Some("trimmed")
        );
    }

    #[test]
    fn field_errors_are_all_reported_before_any_model_rule() {
        let error = request(json!({
            "taskTitle": "   ", "assigneeIds": ["nope"], "channelId": "bad", "allocation": "LATER", "description": 5
        }))
        .unwrap_err();
        let found = fields(&error);
        let locs: Vec<Value> = found.iter().map(|f| f["loc"].clone()).collect();
        assert_eq!(
            locs,
            [
                json!(["body", "taskTitle"]),
                json!(["body", "description"]),
                json!(["body", "assigneeIds"]),
                json!(["body", "channelId"]),
                json!(["body", "allocation"])
            ]
        );
        assert_eq!(found[4]["type"], "literal_error");
    }

    #[test]
    fn list_bounds_follow_the_schema() {
        let many: Vec<String> = (0..501).map(|_| A.to_owned()).collect();
        assert_eq!(
            fields(&request(json!({"assigneeIds": many})).unwrap_err())[0]["type"],
            "too_long"
        );
        let channels: Vec<String> = (0..21).map(|_| A.to_owned()).collect();
        assert_eq!(
            fields(&request(json!({"channelIds": channels})).unwrap_err())[0]["type"],
            "too_long"
        );
    }

    #[test]
    fn immediate_allocation_rejects_schedule_fields_and_deferred_modes_are_validated() {
        let error = request(json!({"scheduledFor": "2099-01-01T00:00:00Z"})).unwrap_err();
        assert!(
            fields(&error)[0]["msg"]
                .as_str()
                .unwrap()
                .contains("require deferred allocation")
        );
        let error = request(json!({"allocation": "RECURRING"})).unwrap_err();
        assert!(
            fields(&error)[0]["msg"]
                .as_str()
                .unwrap()
                .contains("recurrence is required")
        );
        let scheduled =
            request(json!({"allocation": "SCHEDULED", "scheduledFor": "2099-01-01T00:00:00Z"}))
                .unwrap();
        assert_eq!(
            scheduled.deferred.scheduled_for.as_ref().unwrap().canonical,
            "2099-01-01T00:00:00Z"
        );
        // A recurrence without a deadline rule needs no zone at all.
        let recurring = request(json!({
            "allocation": "RECURRING",
            "recurrence": {"startAt": "2099-01-01T00:00:00Z", "frequency": "DAILY"}
        }))
        .unwrap();
        assert!(recurring.deferred.recurrence.is_some());
        // With a deadline rule and no resolver (D-T1): 501, not a silent accept.
        let blocked = request(json!({
            "allocation": "RECURRING",
            "recurrence": {"startAt": "2099-01-01T00:00:00Z", "frequency": "DAILY",
                           "deadline": {"kind": "RELATIVE", "amount": 1, "unit": "DAYS", "timeZone": "UTC"}}
        }))
        .unwrap_err();
        assert_eq!(blocked.status(), 501);
    }

    #[test]
    fn deadlines_need_an_explicit_zone_and_serialize_like_pydantic() {
        let parse = |text: &str| parse_deadline(&json!(text));
        assert_eq!(
            parse("2099-01-02T03:04:05Z").unwrap().canonical,
            "2099-01-02T03:04:05Z"
        );
        assert_eq!(
            parse("2099-01-02 03:04+05:30").unwrap().canonical,
            "2099-01-02T03:04:00+05:30"
        );
        assert_eq!(
            parse("2099-01-02T03:04:05+0000").unwrap().canonical,
            "2099-01-02T03:04:05Z"
        );
        assert_eq!(
            parse("2099-01-02T03:04:05.5-08").unwrap().canonical,
            "2099-01-02T03:04:05.500000-08:00"
        );
        for naive in ["2099-01-02T03:04:05", "2099-01-02"] {
            assert_eq!(
                field_json(parse(naive).unwrap_err())["type"],
                "value_error",
                "{naive}"
            );
        }
        for bad in [
            "tomorrow",
            "2099-13-02T03:04:05Z",
            "2099-01-02T25:04:05Z",
            "2099-01-02T03:04:05+25:00",
        ] {
            assert_eq!(
                field_json(parse(bad).unwrap_err())["type"],
                "datetime_parsing",
                "{bad}"
            );
        }
        assert_eq!(
            field_json(parse_deadline(&json!(1_700_000_000)).unwrap_err())["type"],
            "datetime_type"
        );
    }

    #[test]
    fn fingerprint_is_stable_across_spelling_of_the_same_request_only() {
        let one = request(json!({"taskTitle": "t", "title": "p", "assigneeIds": [A]})).unwrap();
        let same = request(json!({"title": "p", "assigneeIds": [A], "taskTitle": " t "})).unwrap();
        let other = request(json!({"taskTitle": "t", "title": "p", "assigneeIds": [B]})).unwrap();
        assert_eq!(
            one.fingerprint(),
            same.fingerprint(),
            "key order and trimming do not matter"
        );
        assert_ne!(one.fingerprint(), other.fingerprint());
        assert_eq!(one.fingerprint().len(), 64);
    }

    #[test]
    fn recipients_are_deduplicated_canonically_with_channel_id_first() {
        let upper = A.to_uppercase();
        let req =
            request(json!({"assigneeIds": [A, upper, B], "channelId": B, "channelIds": [A, B]}))
                .unwrap();
        assert_eq!(req.named_ids().len(), 2);
        let channels = req.target_channel_ids();
        assert_eq!(
            channels,
            vec![Uuid::parse_str(B).unwrap(), Uuid::parse_str(A).unwrap()]
        );
    }

    fn selection(channels: &[&str], people: &[&str]) -> AllocationSelection {
        AllocationSelection {
            channel_names: channels.iter().map(|s| (*s).to_owned()).collect(),
            person_names: people.iter().map(|s| (*s).to_owned()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn title_rules_a_to_h() {
        let one_channel = derive_title_and_project(&selection(&["#eng"], &[])).unwrap();
        assert_eq!(
            (one_channel.title.as_str(), one_channel.new_project_name),
            ("#eng", None)
        );
        assert_eq!(
            derive_title_and_project(&selection(&[], &["Ada"]))
                .unwrap()
                .title,
            "Ada"
        );
        for mixed in [
            selection(&["a", "b"], &[]),
            selection(&[], &["x", "y"]),
            selection(&["a"], &["x"]),
        ] {
            assert_eq!(
                derive_title_and_project(&mixed).unwrap_err(),
                "a project name is required for this selection"
            );
        }
        let mut named = selection(&["a"], &["x"]);
        named.new_project_name = Some("  Launch ".to_owned());
        let derived = derive_title_and_project(&named).unwrap();
        assert_eq!(
            (derived.title.as_str(), derived.new_project_name.as_deref()),
            ("Launch", Some("Launch"))
        );
        assert_eq!(
            derive_title_and_project(&selection(&[], &[])).unwrap_err(),
            "select at least one project, channel, or person"
        );

        let id = Uuid::now_v7();
        let mut explicit = selection(&["a", "b"], &["x", "y"]);
        explicit.existing_project_id = Some(id);
        assert_eq!(
            derive_title_and_project(&explicit).unwrap_err(),
            "selected project has no name"
        );
        explicit.existing_project_name = Some("Existing".to_owned());
        let derived = derive_title_and_project(&explicit).unwrap();
        assert_eq!(
            (derived.title.as_str(), derived.existing_project_id),
            ("Existing", Some(id))
        );
    }

    #[test]
    fn project_names_normalize_the_same_way_here_as_in_the_project_routes() {
        assert_eq!(normalize_project_name("  A   B "), "A B");
    }
}
