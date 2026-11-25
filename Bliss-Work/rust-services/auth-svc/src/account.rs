//! Password reset, change password and email verification transaction bodies (`routes/account_service.py`).
//!
//! Single-use email tokens: the raw token is emailed once (by email-worker, pulled back over the internal outbox route), only its
//! SHA-256 is stored, consumption is atomic under `FOR UPDATE`. Reset and verify operate on the SHARED identity credential
//! (all memberships) and reset kills every session across orgs. `forgot` answers the same 202 whether or not the email matched.
//! `reset` checks the password POLICY before burning the token (a weak password can be retried on the same link).
//! `change` proves the current password only (no second factor), counts failures against the identity lockout and COMMITS the
//! counter before answering 401/429.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::json;
use sqlx::Row;

use crate::audit::{context_meta, write_audit};
use crate::dbx;
use crate::error::{ApiErr, ApiResult};
use crate::events::{TOPIC_AUTH, build_event, enqueue_event};
use crate::mfa::{PURPOSE_RESET, PURPOSE_VERIFY, consume_token, mint_token_expiring};
use crate::password::{self, PASSWORD_POLICY_MESSAGE, password_meets_policy};
use crate::security::RequestCtx;
use crate::service;
use crate::state::AppState;

fn meta(ctx: &RequestCtx) -> serde_json::Value {
    context_meta(
        None,
        ctx.ip.as_deref(),
        ctx.user_agent.as_deref(),
        ctx.request_id.as_deref(),
        vec![],
    )
}

/// `create_password_reset_tx`: mint + queue a reset link IF the email matches; returns nothing either way.
pub async fn create_password_reset_tx(
    state: &AppState,
    tx: &mut Tx,
    email: &str,
    ctx: &RequestCtx,
) -> ApiResult<()> {
    let blind = state.cryptor.blind_index(email);
    let ident: Option<String> =
        sqlx::query_scalar("SELECT id::text FROM identities WHERE email_bidx = $1")
            .bind(blind.to_vec())
            .fetch_optional(tx.conn())
            .await?;
    let Some(ident) = ident else { return Ok(()) };
    let row = sqlx::query("SELECT id::text AS id, org_id::text AS org_id FROM users WHERE identity_id = $1::uuid AND status = 'active' ORDER BY created_at ASC LIMIT 1")
        .bind(&ident)
        .fetch_optional(tx.conn())
        .await?;
    let Some(row) = row else { return Ok(()) };
    let (user_id, org_id): (String, String) = (row.try_get("id")?, row.try_get("org_id")?);
    let (raw, expires) = mint_token_expiring(
        tx,
        &org_id,
        &user_id,
        PURPOSE_RESET,
        (state.settings.reset_token_ttl_minutes * 60) as f64,
    )
    .await?;
    let reset_url = format!("{}?token={raw}", state.settings.reset_password_url);
    let event = build_event(
        "password.reset.requested",
        &org_id,
        vec![
            ("userId", json!(user_id)),
            ("email", json!(email)),
            ("resetUrl", json!(reset_url)),
            ("expiresAt", json!(expires)),
        ],
    );
    enqueue_event(tx, TOPIC_AUTH, &user_id, &event).await?;
    write_audit(
        tx,
        &org_id,
        Some(&user_id),
        "password.reset_requested",
        Some(&user_id),
        Some(&meta(ctx)),
    )
    .await
}

/// `reset_password_tx` (the caller holds the bypass scope).
pub async fn reset_password_tx(
    state: &AppState,
    tx: &mut Tx,
    token: &str,
    new_password: &str,
    ctx: &RequestCtx,
) -> ApiResult<()> {
    if !password_meets_policy(new_password) {
        return Err(ApiErr::new(422, PASSWORD_POLICY_MESSAGE));
    }
    let (user_id, org_id) = consume_token(tx, PURPOSE_RESET, token).await?;
    let new_hash = password::hash_password(state.hash_params, new_password).await?;
    match service::identity_id_for_user(tx, &user_id).await? {
        Some(iid) => {
            service::set_identity_password(tx, &iid, &new_hash).await?;
            service::reset_identity_lockout(tx, &iid).await?;
            service::revoke_all_identity_tokens(tx, &iid).await?;
        }
        None => {
            sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2::uuid")
                .bind(&new_hash)
                .bind(&user_id)
                .execute(tx.conn())
                .await?;
            service::revoke_all_user_tokens(tx, &user_id).await?;
        }
    }
    write_audit(
        tx,
        &org_id,
        Some(&user_id),
        "password.reset_completed",
        Some(&user_id),
        Some(&meta(ctx)),
    )
    .await
}

const CHANGE_LOCKED: &str = "account temporarily locked due to failed attempts; try again later";

/// `change_password_tx`: owns its transaction so the failed-attempt counter commits before the error is raised.
pub async fn change_password_tx(
    state: &AppState,
    user_id: &str,
    org_id: &str,
    current_password: &str,
    new_password: &str,
    ctx: &RequestCtx,
) -> ApiResult<()> {
    if !password_meets_policy(new_password) {
        return Err(ApiErr::new(422, PASSWORD_POLICY_MESSAGE));
    }
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let iid = service::identity_id_for_user(&mut tx, user_id).await?;
    let ident = match &iid {
        Some(iid) => {
            let row = sqlx::query(
                "SELECT password_hash, CASE WHEN locked_until > now() THEN extract(epoch FROM locked_until - now())::float8 END AS lock_remaining \
                   FROM identities WHERE id = $1::uuid",
            )
            .bind(iid)
            .fetch_optional(tx.conn())
            .await?;
            row.map(|r| -> Result<(String, Option<f64>), sqlx::Error> {
                Ok((r.try_get("password_hash")?, r.try_get("lock_remaining")?))
            })
            .transpose()?
        }
        None => None,
    };
    let (Some(iid), Some((hash, lock_remaining))) = (iid, ident) else {
        return Err(ApiErr::forbidden("cannot change password"));
    };
    if let Some(remaining) = lock_remaining {
        return Err(ApiErr::rate_limited(
            CHANGE_LOCKED,
            (remaining as i64).max(1),
        ));
    }
    if !password::verify_password(&hash, current_password).await {
        let locked = service::register_failed_login(state, &mut tx, &iid).await?;
        write_audit(
            &mut tx,
            org_id,
            Some(user_id),
            "password.change_failed",
            Some(user_id),
            Some(&meta(ctx)),
        )
        .await?;
        tx.commit().await?;
        return Err(if locked > 0 {
            ApiErr::rate_limited(CHANGE_LOCKED, locked)
        } else {
            ApiErr::unauthorized("current password is incorrect")
        });
    }
    let new_hash = password::hash_password(state.hash_params, new_password).await?;
    service::set_identity_password(&mut tx, &iid, &new_hash).await?;
    service::reset_identity_lockout(&mut tx, &iid).await?;
    service::revoke_all_identity_tokens(&mut tx, &iid).await?;
    write_audit(
        &mut tx,
        org_id,
        Some(user_id),
        "password.changed",
        Some(user_id),
        Some(&meta(ctx)),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// `create_email_verification_tx` (signup and resend); the caller scoped the transaction.
pub async fn create_email_verification_tx(
    state: &AppState,
    tx: &mut Tx,
    user_id: &str,
    org_id: &str,
    email: &str,
) -> ApiResult<()> {
    let (raw, expires) = mint_token_expiring(
        tx,
        org_id,
        user_id,
        PURPOSE_VERIFY,
        (state.settings.email_verify_ttl_hours * 3600) as f64,
    )
    .await?;
    let verify_url = format!("{}?token={raw}", state.settings.verify_email_url);
    let event = build_event(
        "email.verification.requested",
        org_id,
        vec![
            ("userId", json!(user_id)),
            ("email", json!(email)),
            ("verifyUrl", json!(verify_url)),
            ("expiresAt", json!(expires)),
        ],
    );
    enqueue_event(tx, TOPIC_AUTH, user_id, &event).await?;
    Ok(())
}

/// `verify_email_tx` (the caller holds the bypass scope).
pub async fn verify_email_tx(tx: &mut Tx, token: &str, ctx: &RequestCtx) -> ApiResult<()> {
    let (user_id, org_id) = consume_token(tx, PURPOSE_VERIFY, token).await?;
    match service::identity_id_for_user(tx, &user_id).await? {
        Some(iid) => service::set_identity_verified(tx, &iid).await?,
        None => {
            sqlx::query("UPDATE users SET email_verified = true WHERE id = $1::uuid")
                .bind(&user_id)
                .execute(tx.conn())
                .await?;
        }
    }
    write_audit(
        tx,
        &org_id,
        Some(&user_id),
        "email.verified",
        Some(&user_id),
        Some(&meta(ctx)),
    )
    .await
}
