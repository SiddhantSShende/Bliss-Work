//! `routes/ownership.py` + `routes/ownership_service.py`: `POST /auth/org/ownership/transfer`.
//!
//! The Owner hands the organization to another active, email-verified, MFA-enrolled member. Guarantees ported:
//! * idempotent by `operationId` (client-generated per intent): a re-send after a timeout replays the original outcome
//!   (`alreadyApplied: true`) when actor, successor and former-owner role match, else 409 `OWNERSHIP_TRANSFER_FAILED`;
//! * the caller is re-verified against the database (live member; live Owner under the org-admins lock and a `FOR UPDATE` on the org row);
//! * refusals are domain errors with machine codes (`INVALID_OWNERSHIP_SUCCESSOR`, `SUCCESSOR_MFA_REQUIRED`, `OWNER_MFA_REQUIRED`,
//!   `STEP_UP_REQUIRED`, `ORG_DELETION_PENDING`, `OWNERSHIP_TRANSFER_FAILED`, `INSUFFICIENT_ROLE_PERMISSIONS`);
//! * the Owner must prove password + a live second factor IN this request (identity lockout counted by the failed-attempt wrapper);
//! * the successor is promoted to `org_admin` first (sessions of both are revoked), `orgs.owner_user_id` is updated (a database guard failure
//!   is a 409 and rolls the whole transfer back), the former Owner takes `formerOwnerRole`;
//! * every REFUSED attempt is audited (`org.ownership_transfer_failed`: ids and machine code only) in its OWN transaction, never masking the
//!   refusal; a successful one is audited as `org.ownership_transferred` with the operation id (which is what makes replay possible).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use bliss_db::Tx;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::Row;

use crate::audit::{context_meta, write_audit};
use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::members::{
    emit, lock_org_admins, require_live_admin, require_live_member, require_live_owner,
};
use crate::mfa::{self, StepErr};
use crate::rbac::{
    INVALID_OWNERSHIP_SUCCESSOR, ORG_DELETION_PENDING, OWNER_MFA_REQUIRED,
    OWNERSHIP_TRANSFER_FAILED, STEP_UP_REQUIRED, SUCCESSOR_MFA_REQUIRED, insufficient_role,
    rbac_error,
};
use crate::security::{Authed, Principal, RequestCtx, enforce_origin};
use crate::service;
use crate::state::AppState;
use crate::validate::Fields;

pub const ACTION: &str = "org.ownership_transferred";
pub const FAILED_ACTION: &str = "org.ownership_transfer_failed";

#[derive(Clone, Debug)]
pub struct TransferRequest {
    pub successor_user_id: Option<String>,
    pub former_owner_role: String,
    pub confirm: bool,
    pub operation_id: String,
    pub step_up: Option<mfa::StepUpRequest>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct TransferResponse {
    #[serde(rename = "operationId")]
    pub operation_id: String,
    #[serde(rename = "organizationId")]
    pub organization_id: String,
    #[serde(rename = "previousOwnerId")]
    pub previous_owner_id: String,
    #[serde(rename = "newOwnerId")]
    pub new_owner_id: String,
    #[serde(rename = "formerOwnerRole")]
    pub former_owner_role: String,
    #[serde(rename = "alreadyApplied")]
    pub already_applied: bool,
}

fn invalid_successor(message: &str) -> ApiErr {
    rbac_error(422, INVALID_OWNERSHIP_SUCCESSOR, message, None)
}

fn as_uuid(value: Option<&str>) -> Option<String> {
    value
        .filter(|v| !v.is_empty())
        .and_then(|v| uuid::Uuid::parse_str(v).ok())
        .map(|u| u.hyphenated().to_string())
}

/// `replay_of`: the original outcome of this operation id, `None` if unused, 409 when reused for a different request.
async fn replay_of(
    tx: &mut Tx,
    principal: &Principal,
    body: &TransferRequest,
) -> ApiResult<Option<TransferResponse>> {
    let row = sqlx::query("SELECT actor_id::text AS actor_id, meta::text AS meta FROM audit_log WHERE org_id = $1::uuid AND action = $2 AND meta ->> 'operationId' = $3 LIMIT 1")
        .bind(&principal.org_id)
        .bind(ACTION)
        .bind(&body.operation_id)
        .fetch_optional(tx.conn())
        .await?;
    let Some(row) = row else { return Ok(None) };
    let meta: Value = row
        .try_get::<Option<String>, _>("meta")?
        .and_then(|m| serde_json::from_str(&m).ok())
        .unwrap_or(Value::Null);
    let actor: Option<String> = row.try_get("actor_id")?;
    let get = |k: &str| meta.get(k).and_then(Value::as_str).map(str::to_owned);
    if actor.as_deref() != Some(principal.user_id.as_str())
        || as_uuid(body.successor_user_id.as_deref()) != get("newOwnerId")
        || Some(body.former_owner_role.clone()) != get("formerOwnerRole")
    {
        return Err(rbac_error(
            409,
            OWNERSHIP_TRANSFER_FAILED,
            "this operation id was already used for a different request",
            None,
        ));
    }
    Ok(Some(TransferResponse {
        operation_id: body.operation_id.clone(),
        organization_id: principal.org_id.clone(),
        previous_owner_id: get("previousOwnerId").unwrap_or_default(),
        new_owner_id: get("newOwnerId").unwrap_or_default(),
        former_owner_role: get("formerOwnerRole").unwrap_or_default(),
        already_applied: true,
    }))
}

async fn has_verified_mfa(tx: &mut Tx, user_id: &str) -> ApiResult<bool> {
    Ok(
        sqlx::query_scalar::<_, Option<bool>>("SELECT user_has_verified_mfa($1::uuid)")
            .bind(user_id)
            .fetch_one(tx.conn())
            .await?
            .unwrap_or(false),
    )
}

async fn validated_successor(
    tx: &mut Tx,
    org_id: &str,
    actor_id: &str,
    raw: Option<&str>,
) -> ApiResult<(String, Vec<String>)> {
    let Some(successor) = as_uuid(raw) else {
        return Err(invalid_successor(
            "select the member who will become the new owner",
        ));
    };
    if successor == actor_id {
        return Err(invalid_successor(
            "you already own this organization \u{2014} choose someone else",
        ));
    }
    let row = sqlx::query(
        "SELECT status, email_verified FROM users WHERE id = $1::uuid AND org_id = $2::uuid",
    )
    .bind(&successor)
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else {
        return Err(invalid_successor(
            "that person is not a member of this organization",
        ));
    };
    if row.try_get::<String, _>("status")? != "active" {
        return Err(invalid_successor(
            "only an active member can become the owner",
        ));
    }
    if !row
        .try_get::<Option<bool>, _>("email_verified")?
        .unwrap_or(false)
    {
        return Err(invalid_successor(
            "that member has not verified their email address yet",
        ));
    }
    if !has_verified_mfa(tx, &successor).await? {
        return Err(rbac_error(
            422,
            SUCCESSOR_MFA_REQUIRED,
            "the new owner must first turn on two-factor authentication on their own account",
            None,
        ));
    }
    let roles = service::roles_for_user(tx, &successor).await?;
    Ok((successor, roles))
}

async fn require_owner_step_up(
    state: &AppState,
    tx: &mut Tx,
    principal: &Principal,
    body: &TransferRequest,
) -> Result<(), StepErr> {
    if !has_verified_mfa(tx, &principal.user_id).await? {
        return Err(rbac_error(
            403,
            OWNER_MFA_REQUIRED,
            "turn on two-factor authentication on your account before transferring ownership",
            None,
        )
        .into());
    }
    let Some(step_up) = &body.step_up else {
        return Err(rbac_error(
            403,
            STEP_UP_REQUIRED,
            "confirm your password and a current verification code to transfer ownership",
            None,
        )
        .into());
    };
    let ok = mfa::verify_step_up(
        state,
        tx,
        &principal.org_id,
        &principal.user_id,
        &step_up.password,
        step_up.totp_code.as_deref(),
        step_up.backup_code.as_deref(),
    )
    .await?;
    if !ok {
        return Err(ApiErr::unauthorized("re-authentication failed").into());
    }
    Ok(())
}

async fn set_single_role(tx: &mut Tx, org_id: &str, user_id: &str, role: &str) -> ApiResult<()> {
    let rid = service::role_id(tx, role).await?;
    sqlx::query("DELETE FROM user_roles WHERE user_id = $1::uuid")
        .bind(user_id)
        .execute(tx.conn())
        .await?;
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id, org_id) VALUES ($1::uuid, $2, $3::uuid)",
    )
    .bind(user_id)
    .bind(rid)
    .bind(org_id)
    .execute(tx.conn())
    .await?;
    service::revoke_all_user_tokens(tx, user_id).await
}

async fn transfer_ownership_tx(
    state: &AppState,
    tx: &mut Tx,
    principal: &Principal,
    body: &TransferRequest,
    ctx: &RequestCtx,
) -> Result<TransferResponse, StepErr> {
    let (org_id, actor_id) = (principal.org_id.as_str(), principal.user_id.as_str());
    lock_org_admins(tx, org_id).await?;
    require_live_member(tx, principal).await?;
    let owner_row = sqlx::query("SELECT owner_user_id::text AS owner_user_id, (delete_requested_at IS NOT NULL OR purge_after IS NOT NULL) AS deleting FROM orgs WHERE id = $1::uuid FOR UPDATE")
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await?;
    if let Some(replay) = replay_of(tx, principal, body).await? {
        return Ok(replay);
    }
    require_live_admin(tx, principal).await?;
    let (owner, deleting) = match &owner_row {
        Some(r) => (
            r.try_get::<Option<String>, _>("owner_user_id")?,
            r.try_get::<bool, _>("deleting")?,
        ),
        None => (None, false),
    };
    if owner.as_deref() != Some(actor_id) {
        return Err(insufficient_role("only the organization owner can transfer ownership").into());
    }
    if deleting {
        return Err(rbac_error(
            409,
            ORG_DELETION_PENDING,
            "cancel the pending organization deletion before transferring ownership",
            None,
        )
        .into());
    }
    if !body.confirm {
        return Err(rbac_error(
            400,
            OWNERSHIP_TRANSFER_FAILED,
            "ownership transfer must be explicitly confirmed",
            None,
        )
        .into());
    }
    let (successor, successor_roles) =
        validated_successor(tx, org_id, actor_id, body.successor_user_id.as_deref()).await?;
    require_owner_step_up(state, tx, principal, body).await?;

    if !successor_roles.iter().any(|r| r == "org_admin") {
        set_single_role(tx, org_id, &successor, "org_admin").await?;
        emit(
            tx,
            org_id,
            actor_id,
            "user.role_changed",
            &successor,
            vec![("roles", json!(["org_admin"]))],
        )
        .await?;
    }
    dbx::savepoint(tx, "owner_update").await?;
    let updated = sqlx::query("UPDATE orgs SET owner_user_id = $1::uuid WHERE id = $2::uuid")
        .bind(&successor)
        .bind(org_id)
        .execute(tx.conn())
        .await;
    match updated {
        Ok(_) => dbx::release_savepoint(tx, "owner_update").await?,
        Err(e) => {
            dbx::rollback_to_savepoint(tx, "owner_update").await?;
            // `orgs_owner_guard` refused: the whole transfer rolls back.
            tracing::warn!(error = %e, "ownership_guard_refused");
            return Err(rbac_error(
                409,
                OWNERSHIP_TRANSFER_FAILED,
                "ownership could not be transferred to that member",
                None,
            )
            .into());
        }
    }
    if body.former_owner_role != "org_admin" {
        set_single_role(tx, org_id, actor_id, &body.former_owner_role).await?;
        emit(
            tx,
            org_id,
            actor_id,
            "user.role_changed",
            actor_id,
            vec![("roles", json!([body.former_owner_role]))],
        )
        .await?;
    }
    let mut sorted = successor_roles.clone();
    sorted.sort();
    let meta = context_meta(
        None,
        ctx.ip.as_deref(),
        ctx.user_agent.as_deref(),
        ctx.request_id.as_deref(),
        vec![
            ("operationId", json!(body.operation_id)),
            ("status", json!("success")),
            ("previousOwnerId", json!(actor_id)),
            ("newOwnerId", json!(successor)),
            ("formerOwnerRole", json!(body.former_owner_role)),
            ("successorPreviousRoles", json!(sorted)),
            ("stepUp", json!("verified")),
            ("successorMfa", json!("verified")),
        ],
    );
    write_audit(
        tx,
        org_id,
        Some(actor_id),
        ACTION,
        Some(org_id),
        Some(&meta),
    )
    .await?;
    Ok(TransferResponse {
        operation_id: body.operation_id.clone(),
        organization_id: org_id.to_owned(),
        previous_owner_id: actor_id.to_owned(),
        new_owner_id: successor,
        former_owner_role: body.former_owner_role.clone(),
        already_applied: false,
    })
}

/// `_authorize`: a read-only pre-check outside the transfer transaction (a replay must succeed even for a former Owner).
async fn authorize(
    state: &AppState,
    principal: &Principal,
    body: &TransferRequest,
) -> ApiResult<()> {
    let mut tx = dbx::begin_org_str(&state.db, &principal.org_id).await?;
    require_live_member(&mut tx, principal).await?;
    if replay_of(&mut tx, principal, body).await?.is_some() {
        return Ok(());
    }
    if let Err(e) = require_live_owner(&mut tx, principal, false).await {
        if replay_of(&mut tx, principal, body).await?.is_some() {
            return Ok(());
        }
        return Err(e);
    }
    Ok(())
}

async fn audit_failure(
    state: &AppState,
    principal: &Principal,
    body: &TransferRequest,
    code: &str,
    ctx: &RequestCtx,
) {
    let result: ApiResult<()> = async {
        let mut tx = dbx::begin_org_str(&state.db, &principal.org_id).await?;
        let meta = context_meta(
            None,
            ctx.ip.as_deref(),
            ctx.user_agent.as_deref(),
            ctx.request_id.as_deref(),
            vec![
                ("operationId", json!(body.operation_id)),
                ("status", json!("failed")),
                ("code", json!(code)),
                (
                    "requestedSuccessorId",
                    json!(as_uuid(body.successor_user_id.as_deref())),
                ),
                ("formerOwnerRole", json!(body.former_owner_role)),
            ],
        );
        write_audit(
            &mut tx,
            &principal.org_id,
            Some(&principal.user_id),
            FAILED_ACTION,
            Some(&principal.org_id),
            Some(&meta),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        tracing::error!(org_id = %principal.org_id, actor_id = %principal.user_id, code = code, "ownership_failure_audit_failed");
    }
}

fn parse_request(body: &Bytes) -> ApiResult<TransferRequest> {
    let mut f = Fields::parse(body)?;
    let object = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    for key in object.keys() {
        if ![
            "successorUserId",
            "formerOwnerRole",
            "confirm",
            "operationId",
            "stepUp",
        ]
        .contains(&key.as_str())
        {
            f.push(FieldIssue::new(
                "extra_forbidden",
                &["body", key.as_str()],
                "Extra inputs are not permitted",
            ));
        }
    }
    let successor = f.str_opt("successorUserId", 0, usize::MAX);
    let role = match f.raw("formerOwnerRole").cloned() {
        None => {
            f.push(FieldIssue::body_missing("formerOwnerRole"));
            None
        }
        Some(Value::String(r)) if r == "org_admin" || r == "member" => Some(r),
        Some(_) => {
            f.push(FieldIssue::new(
                "literal_error",
                &["body", "formerOwnerRole"],
                "Input should be 'org_admin' or 'member'",
            ));
            None
        }
    };
    let confirm = match f.raw("confirm").cloned() {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => b,
        Some(_) => {
            f.push(FieldIssue::new(
                "bool_type",
                &["body", "confirm"],
                "Input should be a valid boolean",
            ));
            false
        }
    };
    let operation = match f.raw("operationId").cloned() {
        None => {
            f.push(FieldIssue::body_missing("operationId"));
            None
        }
        Some(Value::String(s)) => match uuid::Uuid::parse_str(&s) {
            Ok(u) => Some(u.hyphenated().to_string()),
            Err(_) => {
                f.push(FieldIssue::new(
                    "uuid_parsing",
                    &["body", "operationId"],
                    "Input should be a valid UUID, unable to parse string as a UUID",
                ));
                None
            }
        },
        Some(_) => {
            f.push(FieldIssue::new(
                "uuid_type",
                &["body", "operationId"],
                "UUID input should be a string, bytes or UUID object",
            ));
            None
        }
    };
    let mut step_errors = Vec::new();
    let step_up = match f.raw("stepUp").cloned() {
        None | Some(Value::Null) => None,
        Some(Value::Object(o)) => {
            let mut s = Fields::nested(o, &["body", "stepUp"]);
            let password = s.str_req("password", 1, 256);
            let totp = s.str_opt("totpCode", 6, 10);
            let backup = s.str_opt("backupCode", 1, 32);
            step_errors.extend(s.take_errors());
            password.map(|password| mfa::StepUpRequest {
                password,
                totp_code: totp,
                backup_code: backup,
            })
        }
        Some(_) => {
            step_errors.push(FieldIssue::new(
                "model_type",
                &["body", "stepUp"],
                "Input should be a valid dictionary or object to extract fields from",
            ));
            None
        }
    };
    for e in step_errors {
        f.push(e);
    }
    f.finish()?;
    match (role, operation) {
        (Some(former_owner_role), Some(operation_id)) => Ok(TransferRequest {
            successor_user_id: successor,
            former_owner_role,
            confirm,
            operation_id,
            step_up,
        }),
        _ => Err(ApiErr::internal()),
    }
}

pub async fn transfer_ownership(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    Authed(p): Authed,
    body: Bytes,
) -> ApiResult<Json<TransferResponse>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let request = parse_request(&body)?;
    let attempt: Result<TransferResponse, ApiErr> = async {
        authorize(&state, &p, &request).await?;
        let outcome: Result<TransferResponse, StepErr> = async {
            let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
            let result = transfer_ownership_tx(&state, &mut tx, &p, &request, &ctx).await?;
            tx.commit().await.map_err(ApiErr::from)?;
            Ok(result)
        }
        .await;
        match outcome {
            Ok(r) => Ok(r),
            Err(e) => Err(e.resolve(&state).await),
        }
    }
    .await;
    match attempt {
        Ok(result) => {
            tracing::info!(org_id = %p.org_id, actor_id = %p.user_id, new_owner_id = %result.new_owner_id, operation_id = %result.operation_id, replay = result.already_applied, "org_ownership_transferred");
            Ok(Json(result))
        }
        Err(e) => {
            let code = e
                .code
                .clone()
                .unwrap_or_else(|| format!("HTTP_{}", e.status));
            audit_failure(&state, &p, &request, &code, &ctx).await;
            Err(e)
        }
    }
}
