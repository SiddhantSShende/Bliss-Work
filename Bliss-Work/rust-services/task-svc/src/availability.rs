//! Availability roster: the Rust port of `services/task-svc/app/routes/availability.py`.
//!
//! * `GET    /api/v1/tasks/availability`               per-user open-workload COUNTS (no member
//!   list) for the caller's org, the admin-hidden set, and whether the caller can manage it.
//! * `POST   /api/v1/tasks/availability/hidden`        org_admin only, idempotent (204).
//! * `DELETE /api/v1/tasks/availability/hidden/{id}`   org_admin only, idempotent (204).
//!
//! Counts prune to the two open statuses BEFORE aggregating (bounded by people with open work).
//! There is deliberately no pagination: a partial map would mark busy people as available.
//! The hidden target id is not checked against any member list (user_projection is partial).
//!
//! NOT YET PORTED: slowapi's `60/minute` per-user budget on the two hide/unhide routes (and the
//! service-wide `600/minute` default). task-svc has no rate limiter yet; see the migration report
//! (owner decision D-06 covers bucket compatibility).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode};
use bliss_auth::authenticate::Principal;
use bliss_db::{Db, Tenant};
use bliss_error::{ApiError, FieldError, Loc};
use serde::Serialize;
use serde_json::{Map, json};
use uuid::Uuid;

use crate::app::{AppState, authenticated, internal_db_error, parse_org, parse_user};
use crate::comments::{RawBody, bearer, read_body};
use crate::validate::{body_object, validation_error};

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AvailabilityCount {
    pub user_id: String,
    pub acknowledged: i64,
    pub pending: i64,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Availability {
    pub counts: Vec<AvailabilityCount>,
    pub hidden_user_ids: Vec<String>,
    pub can_manage: bool,
}

/// `require_org_admin`: roles come from the access-token claims, so a role change only takes
/// effect when the token refreshes (acceptable for roster curation).
pub(crate) fn require_org_admin(principal: &Principal) -> Result<(), ApiError> {
    if principal.roles.iter().any(|role| role == "org_admin") {
        Ok(())
    } else {
        Err(ApiError::new(403, "org_admin role required"))
    }
}

pub async fn get_availability(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Availability>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    availability_snapshot(&state.db, &principal).await.map(Json)
}

pub async fn hide_user_route(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Result<StatusCode, ApiError> {
    let (headers, raw) = read_body(request).await?;
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    require_org_admin(&principal)?;
    let user_id = validate_hide_request(&raw)?;
    hide_user(&state.db, &principal, user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unhide_user_route(
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "DELETE", None)
            .await,
    )?;
    require_org_admin(&principal)?;
    // `user_id: uuid.UUID` is typed so a junk path value is a clean 422, not a PostgreSQL cast error.
    let user_id = Uuid::parse_str(&user_id).map_err(|error| {
        let mut ctx = Map::new();
        ctx.insert("error".to_owned(), json!(error.to_string()));
        validation_error(vec![
            FieldError::new(
                "uuid_parsing",
                vec![Loc::from("path"), Loc::from("user_id")],
                format!("Input should be a valid UUID, {error}"),
                json!(user_id),
            )
            .with_ctx(ctx),
        ])
    })?;
    unhide_user(&state.db, &principal, user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `HideUserRequest`: `userId` is a required string that must parse as a UUID.
pub(crate) fn validate_hide_request(raw: &RawBody) -> Result<Uuid, ApiError> {
    let map = body_object(raw).map_err(|error| validation_error(vec![error]))?;
    let loc = || vec![Loc::from("body"), Loc::from("userId")];
    let Some(value) = map.get("userId") else {
        return Err(validation_error(vec![FieldError::new(
            "missing",
            loc(),
            "Field required",
            serde_json::Value::Object(map.clone()),
        )]));
    };
    let Some(text) = value.as_str() else {
        return Err(validation_error(vec![FieldError::new(
            "string_type",
            loc(),
            "Input should be a valid string",
            value.clone(),
        )]));
    };
    Uuid::parse_str(text).map_err(|_| {
        let mut ctx = Map::new();
        ctx.insert("error".to_owned(), json!("userId must be a valid UUID"));
        validation_error(vec![
            FieldError::new(
                "value_error",
                loc(),
                "Value error, userId must be a valid UUID",
                value.clone(),
            )
            .with_ctx(ctx),
        ])
    })
}

pub async fn availability_snapshot(
    db: &Db,
    principal: &Principal,
) -> Result<Availability, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let org_id = org.as_uuid();
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin availability", error))?;
    // Pruned to the open statuses before aggregating: bounded by "people with open work".
    let counts = sqlx::query_as::<_, (Uuid, i64, i64)>(
        "SELECT assignee_id, \
                COUNT(*) FILTER (WHERE status = 'ACKNOWLEDGED') AS acked, \
                COUNT(*) FILTER (WHERE status = 'SENT')         AS pending \
         FROM task_assignees \
         WHERE org_id = $1 AND status IN ('SENT', 'ACKNOWLEDGED') \
         GROUP BY assignee_id",
    )
    .bind(org_id)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("count open workload", error))?;
    let hidden =
        sqlx::query_scalar::<_, Uuid>("SELECT user_id FROM availability_hidden WHERE org_id = $1")
            .bind(org_id)
            .fetch_all(tx.conn())
            .await
            .map_err(|error| internal_db_error("list hidden users", error))?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit availability", error))?;
    Ok(Availability {
        counts: counts
            .into_iter()
            .map(|(user_id, acknowledged, pending)| AvailabilityCount {
                user_id: user_id.to_string(),
                acknowledged,
                pending,
            })
            .collect(),
        hidden_user_ids: hidden.iter().map(Uuid::to_string).collect(),
        can_manage: principal.roles.iter().any(|role| role == "org_admin"),
    })
}

/// Hide `user_id` from the roster org-wide. Idempotent. Admins may hide anyone, themselves
/// included: this is org curation, not a permission. The caller must already be an org_admin.
pub async fn hide_user(db: &Db, principal: &Principal, user_id: Uuid) -> Result<(), ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin hide user", error))?;
    sqlx::query(
        "INSERT INTO availability_hidden (org_id, user_id, hidden_by) \
         VALUES ($1, $2, $3) ON CONFLICT (org_id, user_id) DO NOTHING",
    )
    .bind(org.as_uuid())
    .bind(user_id)
    .bind(me.as_uuid())
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("hide user", error))?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit hide user", error))
}

/// Restore `user_id` to the roster. Idempotent: no 404 when the user was not hidden.
pub async fn unhide_user(db: &Db, principal: &Principal, user_id: Uuid) -> Result<(), ApiError> {
    let org = parse_org(&principal.org_id)?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin unhide user", error))?;
    sqlx::query("DELETE FROM availability_hidden WHERE org_id = $1 AND user_id = $2")
        .bind(org.as_uuid())
        .bind(user_id)
        .execute(tx.conn())
        .await
        .map_err(|error| internal_db_error("unhide user", error))?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit unhide user", error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn principal(roles: &[&str]) -> Principal {
        Principal {
            user_id: Uuid::nil().to_string(),
            org_id: Uuid::nil().to_string(),
            roles: roles.iter().map(|role| (*role).to_owned()).collect(),
            username: "u".to_owned(),
            session_id: None,
        }
    }

    #[test]
    fn only_org_admin_passes_the_role_gate() {
        assert!(require_org_admin(&principal(&["member", "org_admin"])).is_ok());
        let error = require_org_admin(&principal(&["member"])).unwrap_err();
        assert_eq!(error.status(), 403);
        assert_eq!(
            error.body("")["error"]["message"],
            "org_admin role required"
        );
        assert!(require_org_admin(&principal(&[])).is_err());
    }

    #[test]
    fn hide_request_requires_a_uuid_string() {
        let id = Uuid::from_u128(7);
        let ok = RawBody::Json(json!({"userId": id.to_string()}));
        assert_eq!(validate_hide_request(&ok).unwrap(), id);
        let cases = [
            (RawBody::Json(json!({})), "missing"),
            (RawBody::Json(json!({"userId": 5})), "string_type"),
            (RawBody::Json(json!({"userId": "nope"})), "value_error"),
            (RawBody::Empty, "missing"),
        ];
        for (raw, kind) in cases {
            let error = validate_hide_request(&raw).unwrap_err();
            assert_eq!(error.status(), 422);
            assert_eq!(
                error.body("")["error"]["details"]["fields"][0]["type"],
                kind
            );
        }
    }
}
