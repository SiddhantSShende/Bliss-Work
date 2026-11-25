//! Task participants: the Rust port of `services/task-svc/app/routes/participants.py`.
//!
//! * `POST   /api/v1/tasks/{task_id}/assignees`               add people and/or channels to a task
//! * `DELETE /api/v1/tasks/{task_id}/assignees/{assignee_id}` the allocator withdraws a participant
//!
//! Add: channel members are resolved server-side through messaging-svc BEFORE the transaction (a
//! network call; messaging-svc verifies the org and that the caller is in the channel), named people
//! must be active members of the caller's org, each person is added once (canonical UUID spelling),
//! at most 500 per call, never to a completed task or after the deadline, the channels are attached to
//! the task so later joiners are added too, and one `task.assigned` per new assignee is enqueued in
//! the same transaction. Project-channel membership is synced after commit and only flags
//! `projectChannelSyncFailed` on failure. The caller must be the sender or an ACTIVE participant.
//!
//! Withdraw: allocator only; deletes the SENT/ACKNOWLEDGED row and enqueues `task.withdrawn` whose
//! status version is the deleted row's plus one.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request};
use bliss_auth::authenticate::Principal;
use bliss_db::{Db, Tenant, Tx};
use bliss_error::{ApiError, FieldError, Loc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::app::{
    AppState, TaskCryptor, authenticated, database_timestamp, enqueue_task_event,
    internal_db_error, parse_org, parse_user,
};
use crate::comments::{RawBody, bearer, parse_uuid, read_body};
use crate::events::{TaskAssigned, TaskWithdrawn, dedupe_in_order, task_assigned, task_withdrawn};
use crate::messaging::MessagingClient;
use crate::task_context::task_context;
use crate::validate::{body_object, body_string_list, validation_error};

pub const MAX_ASSIGNEES: usize = 500;
pub const MAX_CHANNELS_PER_TASK: usize = 20;

/// `AddTaskAssigneesRequest` after validation: `user_ids` as given (deduplicated, original spelling),
/// `channel_ids` canonical lowercase and deduplicated.
#[derive(Debug, PartialEq)]
pub struct AddParticipants {
    pub user_ids: Vec<String>,
    pub channel_ids: Vec<Uuid>,
}

pub async fn add_participants_route(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    request: Request<Body>,
) -> Result<Json<Value>, ApiError> {
    let (headers, raw) = read_body(request).await?;
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    // The `Idempotency-Key` header is ignored: the unique assignment key makes retries idempotent.
    let body = validate_add(&raw)?;
    add_participants(
        &state.db,
        &state.cryptor,
        &state.messaging,
        &principal,
        &task_id,
        body,
    )
    .await
    .map(Json)
}

pub async fn withdraw_participant_route(
    State(state): State<AppState>,
    Path((task_id, assignee_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "DELETE", None)
            .await,
    )?;
    withdraw_participant(&state.db, &principal, &task_id, &assignee_id)
        .await
        .map(Json)
}

/// `AddTaskAssigneesRequest`: `userIds` (max 500) and `channelIds` (max 20), both default empty, every
/// entry a valid UUID. User ids keep their spelling; channel ids become canonical.
pub(crate) fn validate_add(raw: &RawBody) -> Result<AddParticipants, ApiError> {
    let map = body_object(raw).map_err(|error| validation_error(vec![error]))?;
    let value_error = |field: &str, message: &str| {
        let mut ctx = Map::new();
        ctx.insert("error".to_owned(), json!(message));
        FieldError::new(
            "value_error",
            vec![Loc::from("body"), Loc::from(field)],
            format!("Value error, {message}"),
            map.get(field).cloned().unwrap_or(Value::Null),
        )
        .with_ctx(ctx)
    };
    let mut errors = Vec::new();
    let mut user_ids = Vec::new();
    match body_string_list(map, "userIds", MAX_ASSIGNEES) {
        Ok(ids) => {
            if ids.iter().any(|id| Uuid::parse_str(id).is_err()) {
                errors.push(value_error("userIds", "userIds must all be valid UUIDs"));
            } else {
                user_ids = dedupe_in_order(ids);
            }
        }
        Err(found) => errors.extend(found),
    }
    let mut channel_ids = Vec::new();
    match body_string_list(map, "channelIds", MAX_CHANNELS_PER_TASK) {
        Ok(ids) => {
            let parsed: Result<Vec<Uuid>, _> = ids.iter().map(|id| Uuid::parse_str(id)).collect();
            match parsed {
                Ok(parsed) => {
                    let mut seen = HashSet::new();
                    channel_ids = parsed.into_iter().filter(|id| seen.insert(*id)).collect();
                }
                Err(_) => errors.push(value_error(
                    "channelIds",
                    "channelIds must all be valid UUIDs",
                )),
            }
        }
        Err(found) => errors.extend(found),
    }
    if errors.is_empty() {
        Ok(AddParticipants {
            user_ids,
            channel_ids,
        })
    } else {
        Err(validation_error(errors))
    }
}

/// `_insert_task_channels`: one row per channel, repeats ignored (the schedule worker calls this too,
/// and a raise there would be retried forever).
pub(crate) async fn insert_task_channels(
    tx: &mut Tx,
    org_id: Uuid,
    task_id: Uuid,
    channel_ids: &[Uuid],
) -> Result<(), ApiError> {
    if channel_ids.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO task_channels (task_id, org_id, channel_id) \
         SELECT $1, $2, UNNEST($3::uuid[]) ON CONFLICT (task_id, channel_id) DO NOTHING",
    )
    .bind(task_id)
    .bind(org_id)
    .bind(channel_ids)
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("attach task channels", error))?;
    Ok(())
}

pub async fn add_participants(
    db: &Db,
    cryptor: &TaskCryptor,
    messaging: &MessagingClient,
    principal: &Principal,
    task_id: &str,
    body: AddParticipants,
) -> Result<Value, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let (org_id, me_id) = (org.as_uuid(), me.as_uuid());
    if body.user_ids.is_empty() && body.channel_ids.is_empty() {
        return Err(ApiError::new(
            400,
            "at least one person or channel required",
        ));
    }

    // Everyone each channel currently holds, resolved before the transaction opens (network call).
    let named: HashSet<Uuid> = body
        .user_ids
        .iter()
        .filter_map(|id| Uuid::parse_str(id).ok())
        .collect();
    let mut channel_member_ids: Vec<String> = Vec::new();
    let mut channel_origin: HashMap<Uuid, (String, String)> = HashMap::new();
    for channel_id in &body.channel_ids {
        let (members, channel_name) = messaging
            .resolve_channel_members(*channel_id, org_id, me_id)
            .await?;
        for member in &members {
            // The legacy `uuid.UUID(member_id)` raises on a malformed id (HTTP 500).
            let canonical = parse_uuid(member)?;
            if !named.contains(&canonical) && !channel_origin.contains_key(&canonical) {
                channel_origin.insert(canonical, (channel_id.to_string(), channel_name.clone()));
            }
        }
        channel_member_ids.extend(members);
    }

    let task_uuid = parse_uuid(task_id)?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin add participants", error))?;
    let task = task_context(&mut tx, org_id, task_uuid).await?;
    require_membership_permission(&mut tx, org_id, task_uuid, me_id, task.sender_id).await?;

    // Named people must be ACTIVE members of the caller's org: an id from another org, an unknown id
    // and a deactivated member all get the same 400.
    let named_uuids: Vec<Uuid> = body
        .user_ids
        .iter()
        .map(|id| parse_uuid(id))
        .collect::<Result<_, _>>()?;
    let active = sqlx::query_scalar::<_, Uuid>(
        "SELECT user_id FROM user_projection \
         WHERE org_id = $1 AND active AND user_id = ANY($2)",
    )
    .bind(org_id)
    .bind(&named_uuids[..])
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("verify participants", error))?;
    let distinct_named: HashSet<&String> = body.user_ids.iter().collect();
    if active.len() != distinct_named.len() {
        return Err(ApiError::new(
            400,
            "every participant must be an active member of your organisation",
        ));
    }

    // Named people then channel members, each person once, as canonical UUID text.
    let mut valid_ids: Vec<String> = Vec::new();
    for raw in body.user_ids.iter().chain(channel_member_ids.iter()) {
        valid_ids.push(parse_uuid(raw)?.to_string());
    }
    let valid_ids = dedupe_in_order(valid_ids);
    if valid_ids.len() > MAX_ASSIGNEES {
        return Err(ApiError::new(
            400,
            format!(
                "too many participants ({}); maximum is {MAX_ASSIGNEES} per add",
                valid_ids.len()
            ),
        ));
    }
    let valid_uuids: Vec<Uuid> = valid_ids
        .iter()
        .map(|id| parse_uuid(id))
        .collect::<Result<_, _>>()?;

    let existing: HashSet<Uuid> = sqlx::query_scalar::<_, Uuid>(
        "SELECT assignee_id FROM task_assignees \
         WHERE org_id = $1 AND task_id = $2 AND assignee_id = ANY($3)",
    )
    .bind(org_id)
    .bind(task_uuid)
    .bind(&valid_uuids[..])
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("find existing participants", error))?
    .into_iter()
    .collect();
    let current_members = sqlx::query_scalar::<_, Uuid>(
        "SELECT assignee_id FROM task_assignees \
         WHERE org_id = $1 AND task_id = $2 AND status IN ('SENT', 'ACKNOWLEDGED')",
    )
    .bind(org_id)
    .bind(task_uuid)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("list current participants", error))?;
    let member_ids: Vec<String> = current_members.iter().map(Uuid::to_string).collect();
    let add_ids: Vec<String> = valid_ids
        .iter()
        .zip(valid_uuids.iter())
        .filter(|(_, uuid)| !existing.contains(*uuid))
        .map(|(text, _)| text.clone())
        .collect();
    if add_ids.is_empty() && body.channel_ids.is_empty() {
        tx.rollback()
            .await
            .map_err(|error| internal_db_error("end empty add", error))?;
        return Ok(json!({"addedUserIds": [], "addedChannelIds": []}));
    }

    // A completed task has no active assignment to extend; one active participant keeps it open.
    let open_task = sqlx::query(
        "SELECT 1 FROM task_assignees WHERE org_id = $1 AND task_id = $2 \
         AND status IN ('SENT', 'ACKNOWLEDGED') LIMIT 1",
    )
    .bind(org_id)
    .bind(task_uuid)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("check task is open", error))?;
    if open_task.is_none() {
        return Err(ApiError::new(
            409,
            "cannot add participants to a completed task",
        ));
    }
    // Someone added now would receive a task that is already missed.
    if task.past_deadline {
        return Err(ApiError::new(
            409,
            "cannot add participants after the task's deadline",
        ));
    }

    // Attach the channels so a member who joins one later is added as well; re-attaching is a no-op.
    insert_task_channels(&mut tx, org_id, task_uuid, &body.channel_ids).await?;

    let org_text = org_id.to_string();
    let sender_username = sqlx::query_scalar::<_, String>(
        "SELECT username FROM user_projection WHERE user_id = $1 AND org_id = $2",
    )
    .bind(task.sender_id)
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("resolve sender username", error))?
    .filter(|username| !username.is_empty())
    .unwrap_or_else(|| principal.username.clone());
    let title = cryptor
        .decrypt(&mut tx, &org_text, task.title_enc.as_deref())
        .await
        .map_err(|error| internal_db_error("decrypt task title", error))?
        .unwrap_or_default();
    let description = cryptor
        .decrypt(&mut tx, &org_text, task.description_enc.as_deref())
        .await
        .map_err(|error| internal_db_error("decrypt task description", error))?
        .unwrap_or_default();
    let members = dedupe_in_order(
        std::iter::once(task.sender_id.to_string())
            .chain(member_ids.iter().cloned())
            .chain(add_ids.iter().cloned()),
    );

    let mut added: Vec<Uuid> = Vec::new();
    for text in &add_ids {
        let assignee = parse_uuid(text)?;
        let inserted = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO task_assignees (task_id, org_id, assignee_id, status, status_version) \
             VALUES ($1, $2, $3, 'SENT', 0) \
             ON CONFLICT (task_id, assignee_id) DO NOTHING \
             RETURNING assignee_id",
        )
        .bind(task_uuid)
        .bind(org_id)
        .bind(assignee)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("add participant", error))?;
        if inserted.is_none() {
            continue;
        }
        added.push(assignee);
        let origin = channel_origin.get(&assignee);
        let occurred_at = database_timestamp(&mut tx).await?;
        let event = task_assigned(TaskAssigned {
            event_id: Uuid::now_v7(),
            org_id,
            occurred_at,
            task_id: task_uuid,
            assignee_id: assignee,
            sender_id: task.sender_id,
            status_version: 0,
            sender_username: &sender_username,
            title: &title,
            description: &description,
            members: &members,
            channel: origin.map(|(channel_id, name)| (channel_id.as_str(), Some(name.as_str()))),
        });
        enqueue_task_event(&mut tx, task_uuid, event).await?;
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit add participants", error))?;

    let sync_failed = match task.project_channel_id {
        Some(channel_id) if !added.is_empty() => messaging
            .sync_channel_members(org_id, channel_id, me_id, &added)
            .await
            .map_err(|error| {
                tracing::warn!(
                    task_id = %task_uuid, channel_id = %channel_id, status = error.status(),
                    "task_participant_project_channel_sync_failed"
                );
            })
            .is_err(),
        _ => false,
    };
    let mut response = Map::new();
    response.insert(
        "addedUserIds".into(),
        json!(added.iter().map(Uuid::to_string).collect::<Vec<_>>()),
    );
    response.insert(
        "addedChannelIds".into(),
        json!(
            body.channel_ids
                .iter()
                .map(Uuid::to_string)
                .collect::<Vec<_>>()
        ),
    );
    if sync_failed {
        response.insert("projectChannelSyncFailed".into(), json!(true));
    }
    Ok(Value::Object(response))
}

/// The sender may always modify membership; anyone else must be an ACTIVE participant (403).
async fn require_membership_permission(
    tx: &mut Tx,
    org_id: Uuid,
    task_id: Uuid,
    user_id: Uuid,
    sender_id: Uuid,
) -> Result<(), ApiError> {
    if user_id == sender_id {
        return Ok(());
    }
    let active = sqlx::query(
        "SELECT 1 FROM task_assignees \
         WHERE org_id = $1 AND task_id = $2 AND assignee_id = $3 \
         AND status IN ('SENT', 'ACKNOWLEDGED')",
    )
    .bind(org_id)
    .bind(task_id)
    .bind(user_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("check membership permission", error))?;
    if active.is_none() {
        return Err(ApiError::new(
            403,
            "only a task participant can modify membership",
        ));
    }
    Ok(())
}

/// The allocator withdraws a SENT/ACKNOWLEDGED participant. `assignee_id` is the raw path segment:
/// the legacy handler compares it as text with the caller's id and echoes it unchanged.
pub async fn withdraw_participant(
    db: &Db,
    principal: &Principal,
    task_id: &str,
    assignee_id: &str,
) -> Result<Value, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let (org_id, me_id) = (org.as_uuid(), me.as_uuid());
    if principal.user_id == assignee_id {
        return Err(ApiError::new(
            400,
            "use Leave to remove your own assignment",
        ));
    }
    let task_uuid = parse_uuid(task_id)?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin withdraw participant", error))?;
    let task = task_context(&mut tx, org_id, task_uuid).await?;
    if task.sender_id != me_id {
        return Err(ApiError::new(
            403,
            "only the allocator can withdraw a participant",
        ));
    }
    let assignee_uuid =
        Uuid::parse_str(assignee_id).map_err(|_| ApiError::new(422, "invalid assignee id"))?;
    let status_version = sqlx::query_scalar::<_, i32>(
        "DELETE FROM task_assignees \
         WHERE org_id = $1 AND task_id = $2 AND assignee_id = $3 \
         AND status IN ('SENT', 'ACKNOWLEDGED') \
         RETURNING status_version",
    )
    .bind(org_id)
    .bind(task_uuid)
    .bind(assignee_uuid)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("withdraw participant", error))?
    .ok_or_else(|| ApiError::new(409, "participant is no longer active on this task"))?;
    let current = sqlx::query_scalar::<_, Uuid>(
        "SELECT assignee_id FROM task_assignees \
         WHERE org_id = $1 AND task_id = $2 AND status IN ('SENT', 'ACKNOWLEDGED')",
    )
    .bind(org_id)
    .bind(task_uuid)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("list remaining participants", error))?;
    let username = sqlx::query_scalar::<_, String>(
        "SELECT username FROM user_projection WHERE user_id = $1 AND org_id = $2",
    )
    .bind(assignee_uuid)
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("resolve withdrawn username", error))?
    .unwrap_or_default();
    let new_version = status_version + 1;
    let members = dedupe_in_order(
        [principal.user_id.clone(), assignee_id.to_owned()]
            .into_iter()
            .chain(current.iter().map(Uuid::to_string)),
    );
    let occurred_at = database_timestamp(&mut tx).await?;
    let event = task_withdrawn(TaskWithdrawn {
        event_id: Uuid::now_v7(),
        org_id,
        occurred_at,
        task_id: task_uuid,
        assignee_id,
        sender_id: &principal.user_id,
        status_version: new_version,
        assignee_username: &username,
        members: &members,
    });
    enqueue_task_event(&mut tx, task_uuid, event).await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit withdraw participant", error))?;
    Ok(json!({"withdrawnUserId": assignee_id, "statusVersion": new_version}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(error: &ApiError) -> Vec<String> {
        error.body("")["error"]["details"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["type"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn request_defaults_dedupes_and_canonicalises_channels() {
        let a = "AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA";
        let channel = "BBBBBBBB-BBBB-4BBB-8BBB-BBBBBBBBBBBB";
        let parsed = validate_add(&RawBody::Json(json!({
            "userIds": [a, a, "00000000-0000-4000-8000-000000000001"],
            "channelIds": [channel, channel.to_lowercase()],
        })))
        .unwrap();
        assert_eq!(
            parsed.user_ids,
            [a, "00000000-0000-4000-8000-000000000001"],
            "user ids keep their spelling, only exact repeats collapse"
        );
        assert_eq!(parsed.channel_ids, vec![Uuid::parse_str(channel).unwrap()]);
        let empty = validate_add(&RawBody::Json(json!({}))).unwrap();
        assert_eq!((empty.user_ids.len(), empty.channel_ids.len()), (0, 0));
    }

    #[test]
    fn request_refusals_follow_the_pydantic_model() {
        let cases = [
            (json!({"userIds": ["nope"]}), vec!["value_error"]),
            (json!({"channelIds": ["nope"]}), vec!["value_error"]),
            (json!({"userIds": "x"}), vec!["list_type"]),
            (
                json!({"userIds": [1, 2]}),
                vec!["string_type", "string_type"],
            ),
            (
                json!({"channelIds": (0..21).map(|n| Uuid::from_u128(n).to_string()).collect::<Vec<_>>()}),
                vec!["too_long"],
            ),
            (
                json!({"userIds": ["nope"], "channelIds": ["nope"]}),
                vec!["value_error", "value_error"],
            ),
        ];
        for (body, expected) in cases {
            let error = validate_add(&RawBody::Json(body.clone())).unwrap_err();
            assert_eq!(error.status(), 422, "{body}");
            assert_eq!(kinds(&error), expected, "{body}");
        }
        assert_eq!(
            validate_add(&RawBody::Empty).unwrap_err().status(),
            422,
            "a missing body is a validation error"
        );
    }
}
