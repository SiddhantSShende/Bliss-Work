//! `POST /api/v1/tasks/{task_id}/assignees/{assignee_id}/review`: the Rust port of
//! `services/task-svc/app/routes/reviews.py`.
//!
//! The task SENDER (allocator) reviews an assignee whose assignment is COMPLETED. Sender-only
//! (404 for an unknown task, 403 for anyone else), 409 until the assignment is COMPLETED, and a
//! re-post overwrites the review. The review text is encrypted at rest under the org DEK and is
//! NEVER put on the `task.reviewed` event.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::Request;
use bliss_auth::authenticate::Principal;
use bliss_db::{Db, Tenant};
use bliss_error::ApiError;
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app::{
    AppState, TaskCryptor, authenticated, database_timestamp, enqueue_task_event,
    internal_db_error, parse_org, parse_user,
};
use crate::comments::{RawBody, bearer, parse_uuid, python_iso, read_body, timestamp_text};
use crate::validate::{body_object, body_opt_int, body_string, validation_error};

const MAX_REVIEW_LENGTH: usize = 4_000;

#[derive(Debug, PartialEq)]
pub struct ReviewInput {
    pub text: String,
    pub rating: Option<i64>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReviewResponse {
    pub reviewed_at: String,
    pub review: String,
    pub review_rating: Option<i64>,
}

pub async fn review_assignment(
    State(state): State<AppState>,
    Path((task_id, assignee_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Result<Json<ReviewResponse>, ApiError> {
    let (headers, raw) = read_body(request).await?;
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    let input = validate_review(&raw)?;
    submit_review(
        &state.db,
        &state.cryptor,
        &principal,
        &task_id,
        &assignee_id,
        input,
    )
    .await
    .map(Json)
}

/// `ReviewRequest`: `text` 1..=4000 characters (blank text is allowed, as in the legacy model),
/// `rating` an optional integer 1..=5. Every failing field is reported.
pub(crate) fn validate_review(raw: &RawBody) -> Result<ReviewInput, ApiError> {
    let map = body_object(raw).map_err(|error| validation_error(vec![error]))?;
    let mut errors = Vec::new();
    let text = match body_string(map, "text", 1, MAX_REVIEW_LENGTH) {
        Ok(text) => Some(text),
        Err(error) => {
            errors.push(error);
            None
        }
    };
    let rating = match body_opt_int(map, "rating", 1, 5) {
        Ok(rating) => rating,
        Err(error) => {
            errors.push(error);
            None
        }
    };
    match text {
        Some(text) if errors.is_empty() => Ok(ReviewInput { text, rating }),
        _ => Err(validation_error(errors)),
    }
}

pub async fn submit_review(
    db: &Db,
    cryptor: &TaskCryptor,
    principal: &Principal,
    task_id: &str,
    assignee_id: &str,
    input: ReviewInput,
) -> Result<ReviewResponse, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let org_id = org.as_uuid();
    let me_id = me.as_uuid();
    let task_uuid = parse_uuid(task_id)?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin review", error))?;

    let sender_id =
        sqlx::query_scalar::<_, Uuid>("SELECT sender_id FROM tasks WHERE id = $1 AND org_id = $2")
            .bind(task_uuid)
            .bind(org_id)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| internal_db_error("resolve task sender", error))?
            .ok_or_else(|| ApiError::new(404, "task not found"))?;
    if sender_id != me_id {
        // Only the allocator may review.
        return Err(ApiError::new(403, "only the allocator can review"));
    }

    let review_enc = cryptor
        .encrypt(&mut tx, &org_id.to_string(), Some(&input.text))
        .await
        .map_err(|error| internal_db_error("encrypt review", error))?;
    // An unparsable assignee id only fails here in the legacy service (driver error, HTTP 500),
    // after the 404/403 checks above.
    let assignee_uuid = parse_uuid(assignee_id)?;
    let updated = sqlx::query_as::<_, (String, i32)>(&format!(
        "UPDATE task_assignees \
         SET review_enc = $1, review_rating = $2, reviewed_at = now() \
         WHERE org_id = $3 AND task_id = $4 AND assignee_id = $5 AND status = 'COMPLETED' \
         RETURNING {reviewed_at}, status_version",
        reviewed_at = timestamp_text("reviewed_at"),
    ))
    .bind(review_enc)
    .bind(input.rating.and_then(|rating| i16::try_from(rating).ok()))
    .bind(org_id)
    .bind(task_uuid)
    .bind(assignee_uuid)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("write review", error))?;
    let Some((reviewed_at, status_version)) = updated else {
        // No such assignment, or it is not COMPLETED yet.
        tx.rollback()
            .await
            .map_err(|error| internal_db_error("rollback rejected review", error))?;
        return Err(ApiError::new(
            409,
            "assignment must be completed before review",
        ));
    };

    let reviewer_username = sqlx::query_scalar::<_, String>(
        "SELECT username FROM user_projection WHERE user_id = $1 AND org_id = $2",
    )
    .bind(me_id)
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("resolve reviewer username", error))?
    .filter(|username| !username.is_empty())
    .unwrap_or_else(|| principal.username.clone());

    let occurred_at = database_timestamp(&mut tx).await?;
    let event = reviewed_event(ReviewedEvent {
        event_id: Uuid::now_v7(),
        org_id,
        occurred_at,
        task_id: task_uuid,
        assignee_id: assignee_uuid,
        sender_id: me_id,
        status_version,
        reviewer_username: &reviewer_username,
    });
    enqueue_task_event(&mut tx, task_uuid, event).await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit review", error))?;

    Ok(ReviewResponse {
        reviewed_at: python_iso(&reviewed_at),
        review: input.text,
        review_rating: input.rating,
    })
}

struct ReviewedEvent<'a> {
    event_id: Uuid,
    org_id: Uuid,
    occurred_at: String,
    task_id: Uuid,
    assignee_id: Uuid,
    sender_id: Uuid,
    status_version: i32,
    reviewer_username: &'a str,
}

/// `events.task_reviewed`: signal only; recipients refetch the task to read the review.
fn reviewed_event(event: ReviewedEvent<'_>) -> Value {
    json!({
        "eventId": event.event_id.to_string(),
        "orgId": event.org_id.to_string(),
        "occurredAt": event.occurred_at,
        "type": "task.reviewed",
        "taskId": event.task_id.to_string(),
        "assigneeId": event.assignee_id.to_string(),
        "senderId": event.sender_id.to_string(),
        "statusVersion": event.status_version,
        "reviewerUsername": event.reviewer_username,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_request_rules_match_the_pydantic_model() {
        let ok = validate_review(&RawBody::Json(json!({"text": "Great", "rating": 5}))).unwrap();
        assert_eq!(
            ok,
            ReviewInput {
                text: "Great".to_owned(),
                rating: Some(5)
            }
        );
        let no_rating = validate_review(&RawBody::Json(json!({"text": "  "}))).unwrap();
        assert_eq!(
            no_rating.rating, None,
            "blank text is allowed here, unlike comments"
        );

        let error = validate_review(&RawBody::Json(json!({"text": "", "rating": 9}))).unwrap_err();
        assert_eq!(error.status(), 422);
        let fields = error.body("")["error"]["details"]["fields"].clone();
        let kinds: Vec<&str> = fields
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds,
            ["string_too_short", "less_than_equal"],
            "pydantic reports every failing field, in declaration order"
        );
        assert_eq!(validate_review(&RawBody::Empty).unwrap_err().status(), 422);
    }

    #[test]
    fn event_is_signal_only_with_the_legacy_field_order() {
        let id = |n: u128| Uuid::from_u128(n);
        let event = reviewed_event(ReviewedEvent {
            event_id: Uuid::nil(),
            org_id: id(1),
            occurred_at: "2026-01-02T03:04:05.006Z".to_owned(),
            task_id: id(2),
            assignee_id: id(3),
            sender_id: id(4),
            status_version: 7,
            reviewer_username: "ada",
        });
        let keys: Vec<&str> = event
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "eventId",
                "orgId",
                "occurredAt",
                "type",
                "taskId",
                "assigneeId",
                "senderId",
                "statusVersion",
                "reviewerUsername"
            ]
        );
        assert_eq!(event["type"], "task.reviewed");
        assert_eq!(event["statusVersion"], 7);
    }
}
