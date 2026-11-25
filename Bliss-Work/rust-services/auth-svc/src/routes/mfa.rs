//! `routes/mfa_totp.py` and `routes/mfa_challenge.py`: TOTP enrollment, backup codes, the login-time second-factor check, MFA disable.
//!
//! * `POST /auth/mfa/totp/enroll/start` / `enroll/confirm`: reachable by a Bearer caller OR (while `mfa_enrolled` is still false) by the
//!   restricted "MFA pending" credential (`pendingToken`). An invalid Bearer header 401s; it never falls back to the pending token.
//!   Confirm verifies `code` against the CLIENT-held `secret` (counted against the identity lockout), and only then persists it
//!   (encrypted), flips `mfa_enrolled`, rotates backup codes, audits `mfa.totp_enrolled`; via the pending token it also consumes it and
//!   mints the real session. Overwriting an already-enrolled factor needs step-up.
//! * `POST /auth/mfa/totp/backup-codes/regenerate`, `POST /auth/mfa/disable`: step-up (password + current second factor). Disable refuses
//!   the Owner (409 `OWNER_MFA_REQUIRED`), clears the secret and backup codes, audits `mfa.disabled`.
//! * `POST /auth/mfa/challenge/verify`: CSRF-guarded; a wrong TOTP/backup code counts against the SAME identity lockout as a wrong
//!   password and commits before the 401/429; success consumes the pending token and builds the session.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use bliss_db::Tx;
use serde_json::{Value, json};

use crate::audit::{context_meta, write_audit};
use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::members::{get_owner_id, lock_org_admins};
use crate::mfa::{self, StepErr, StepUpRequest};
use crate::rbac::{OWNER_MFA_REQUIRED, rbac_error};
use crate::routes::auth::{refresh_cookie_value, set_cookie};
use crate::security::{Authed, RequestCtx, enforce_origin, verify_bearer};
use crate::service;
use crate::session_events;
use crate::state::AppState;
use crate::totp;
use crate::validate::Fields;

fn meta(ctx: &RequestCtx) -> Value {
    context_meta(
        None,
        ctx.ip.as_deref(),
        ctx.user_agent.as_deref(),
        ctx.request_id.as_deref(),
        vec![],
    )
}

/// `MfaStepUpRequest`: password (1..256), totpCode (6..10), backupCode (1..32); `loc_prefix` is `["body"]` or `["body","stepUp"]`.
fn parse_step_up(
    object: serde_json::Map<String, Value>,
    prefix: &[&'static str],
    errors: &mut Vec<FieldIssue>,
) -> Option<StepUpRequest> {
    let mut f = Fields::nested(object, prefix);
    let password = f.str_req("password", 1, 256);
    let totp_code = f.str_opt("totpCode", 6, 10);
    let backup_code = f.str_opt("backupCode", 1, 32);
    let local = f.take_errors();
    let clean = local.is_empty();
    errors.extend(local);
    if clean {
        password.map(|password| StepUpRequest {
            password,
            totp_code,
            backup_code,
        })
    } else {
        None
    }
}

/// A required `MfaStepUpRequest` body.
fn parse_step_up_body(body: &Bytes) -> ApiResult<StepUpRequest> {
    let Value::Object(object) = (match Fields::parse(body) {
        Ok(_) => serde_json::from_slice::<Value>(body).unwrap_or(Value::Null),
        Err(e) => return Err(e),
    }) else {
        return Err(ApiErr::internal());
    };
    let mut errors = Vec::new();
    let step_up = parse_step_up(object, &["body"], &mut errors);
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    step_up.ok_or_else(ApiErr::internal)
}

/// The enrollment actor: `(open transaction, user_id, org_id)`. Bearer first (an invalid one 401s), else the pending token.
async fn resolve_enrollment_actor(
    state: &AppState,
    headers: &HeaderMap,
    pending_token: Option<&str>,
) -> ApiResult<(Tx, String, String)> {
    let authorization = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .filter(|a| !a.is_empty());
    if let Some(auth) = authorization {
        let rid = bliss_error::request_id::current();
        let (principal, _) = verify_bearer(
            state,
            Some(auth),
            "POST",
            Some(rid.as_str()).filter(|r| !r.is_empty()),
        )
        .await?;
        let tx = dbx::begin_org_str(&state.db, &principal.org_id).await?;
        return Ok((tx, principal.user_id, principal.org_id));
    }
    if let Some(token) = pending_token.filter(|t| !t.is_empty()) {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let Some((user_id, org_id)) = mfa::peek_mfa_pending(&mut tx, token).await? else {
            return Err(ApiErr::unauthorized("invalid or expired session"));
        };
        dbx::set_org_guc(&mut tx, dbx::parse_uuid(&org_id)?).await?;
        if mfa::is_already_enrolled(&mut tx, &user_id).await? {
            return Err(ApiErr::forbidden(
                "already enrolled \u{2014} sign in normally",
            ));
        }
        return Ok((tx, user_id, org_id));
    }
    Err(ApiErr::unauthorized("authentication required"))
}

pub async fn enroll_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let mut f = Fields::parse(&body)?;
    let pending = f.str_opt("pendingToken", 0, 512);
    f.finish()?;
    let (mut tx, user_id, _org) =
        resolve_enrollment_actor(&state, &headers, pending.as_deref()).await?;
    let dto = service::user_dto(&state, &mut tx, &user_id, false).await?;
    tx.commit().await?;
    let dto = dto.ok_or_else(|| ApiErr::not_found("user not found"))?;
    let secret = totp::random_secret()?;
    let account = if dto.email.is_empty() {
        dto.username.clone()
    } else {
        dto.email.clone()
    };
    Ok(Json(
        json!({"secret": secret, "otpauthUrl": totp::otpauth_url(&secret, &account)}),
    ))
}

pub async fn enroll_confirm(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    body: Bytes,
) -> ApiResult<Response> {
    let mut f = Fields::parse(&body)?;
    let secret = f.str_req("secret", 1, 128);
    let code = f.str_req("code", 6, 10);
    let pending = f.str_opt("pendingToken", 0, 512);
    let mut errors = Vec::new();
    let step_up = match f.raw("stepUp").cloned() {
        None | Some(Value::Null) => None,
        Some(Value::Object(o)) => parse_step_up(o, &["body", "stepUp"], &mut errors),
        Some(_) => {
            errors.push(FieldIssue::new(
                "model_type",
                &["body", "stepUp"],
                "Input should be a valid dictionary or object to extract fields from",
            ));
            None
        }
    };
    for e in errors {
        f.push(e);
    }
    f.finish()?;
    let (Some(secret), Some(code)) = (secret, code) else {
        return Err(ApiErr::internal());
    };

    #[allow(clippy::type_complexity, reason = "one-off nested type; a named alias would not clarify it")]
    let outcome: Result<(Vec<String>, Option<(service::SessionDto, String)>), StepErr> = async {
        let (mut tx, user_id, org_id) = resolve_enrollment_actor(&state, &headers, pending.as_deref()).await?;
        if mfa::is_already_enrolled(&mut tx, &user_id).await? {
            let ok = match &step_up {
                Some(s) => mfa::verify_step_up(&state, &mut tx, &org_id, &user_id, &s.password, s.totp_code.as_deref(), s.backup_code.as_deref()).await?,
                None => false,
            };
            if !ok {
                return Err(ApiErr::unauthorized("re-authentication failed").into());
            }
        }
        mfa::verify_totp_or_fail(&mut tx, &user_id, &secret, &code).await?;
        let secret_enc = state.cryptor.encrypt(&mut tx, &org_id, Some(&secret)).await?;
        sqlx::query("UPDATE users SET mfa_totp_secret_enc = $1, mfa_enrolled = true, mfa_enrolled_at = now() WHERE id = $2::uuid")
            .bind(secret_enc)
            .bind(&user_id)
            .execute(tx.conn())
            .await?;
        mfa::invalidate_backup_codes(&mut tx, &user_id).await?;
        let codes = mfa::generate_backup_codes().map_err(ApiErr::from)?;
        mfa::store_backup_codes(&mut tx, &org_id, &user_id, &codes).await?;
        write_audit(&mut tx, &org_id, Some(&user_id), "mfa.totp_enrolled", Some(&user_id), Some(&meta(&ctx))).await?;
        let mut session = None;
        if let Some(token) = pending.as_deref().filter(|t| !t.is_empty()) {
            mfa::consume_mfa_pending(&mut tx, token).await?;
            let (dto, raw, family) = service::build_session(&state, &mut tx, &user_id).await?;
            session_events::session_started(&mut tx, &dto.user.org_id, &user_id, &family, &ctx).await?;
            session = Some((dto, raw));
        }
        tx.commit().await.map_err(ApiErr::from)?;
        tracing::info!(user_id = %user_id, via_pending_token = pending.is_some(), "mfa_totp_enrolled");
        Ok((codes, session))
    }
    .await;
    let (codes, session) = match outcome {
        Ok(v) => v,
        Err(e) => return Err(e.resolve(&state).await),
    };
    let cookie = session
        .as_ref()
        .map(|(_, raw)| refresh_cookie_value(&state, raw));
    let body = json!({"backupCodes": codes, "session": session.as_ref().map(|(s, _)| service::to_json(s))});
    let mut response = (StatusCode::OK, Json(body)).into_response();
    if let Some(c) = cookie {
        set_cookie(&mut response, &c);
    }
    Ok(response)
}

pub async fn regenerate_backup_codes(
    State(state): State<AppState>,
    ctx: RequestCtx,
    Authed(p): Authed,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let step_up = parse_step_up_body(&body)?;
    let outcome: Result<Vec<String>, StepErr> = async {
        let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
        let ok = mfa::verify_step_up(
            &state,
            &mut tx,
            &p.org_id,
            &p.user_id,
            &step_up.password,
            step_up.totp_code.as_deref(),
            step_up.backup_code.as_deref(),
        )
        .await?;
        if !ok {
            return Err(ApiErr::unauthorized("re-authentication failed").into());
        }
        mfa::invalidate_backup_codes(&mut tx, &p.user_id).await?;
        let codes = mfa::generate_backup_codes().map_err(ApiErr::from)?;
        mfa::store_backup_codes(&mut tx, &p.org_id, &p.user_id, &codes).await?;
        write_audit(
            &mut tx,
            &p.org_id,
            Some(&p.user_id),
            "mfa.backup_codes_regenerated",
            Some(&p.user_id),
            Some(&meta(&ctx)),
        )
        .await?;
        tx.commit().await.map_err(ApiErr::from)?;
        Ok(codes)
    }
    .await;
    match outcome {
        Ok(codes) => {
            tracing::info!(user_id = %p.user_id, "mfa_backup_codes_regenerated");
            Ok(Json(json!({"backupCodes": codes})))
        }
        Err(e) => Err(e.resolve(&state).await),
    }
}

pub async fn disable_mfa(
    State(state): State<AppState>,
    ctx: RequestCtx,
    Authed(p): Authed,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let step_up = parse_step_up_body(&body)?;
    let outcome: Result<(), StepErr> = async {
        let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
        let ok = mfa::verify_step_up(&state, &mut tx, &p.org_id, &p.user_id, &step_up.password, step_up.totp_code.as_deref(), step_up.backup_code.as_deref()).await?;
        if !ok {
            return Err(ApiErr::unauthorized("re-authentication failed").into());
        }
        lock_org_admins(&mut tx, &p.org_id).await?;
        if get_owner_id(&mut tx, &p.org_id).await?.as_deref() == Some(p.user_id.as_str()) {
            return Err(rbac_error(
                409,
                OWNER_MFA_REQUIRED,
                "the organization owner cannot turn off two-factor authentication; transfer ownership first",
                None,
            )
            .into());
        }
        sqlx::query("UPDATE users SET mfa_totp_secret_enc = NULL, mfa_totp_last_counter = NULL, mfa_enrolled = false, mfa_enrolled_at = NULL WHERE id = $1::uuid")
            .bind(&p.user_id)
            .execute(tx.conn())
            .await?;
        sqlx::query("DELETE FROM mfa_backup_codes WHERE user_id = $1::uuid").bind(&p.user_id).execute(tx.conn()).await?;
        write_audit(&mut tx, &p.org_id, Some(&p.user_id), "mfa.disabled", Some(&p.user_id), Some(&meta(&ctx))).await?;
        tx.commit().await.map_err(ApiErr::from)?;
        Ok(())
    }
    .await;
    match outcome {
        Ok(()) => {
            tracing::warn!(user_id = %p.user_id, "mfa_disabled");
            Ok(StatusCode::NO_CONTENT)
        }
        Err(e) => Err(e.resolve(&state).await),
    }
}

enum Challenge {
    Session(Box<service::SessionDto>, String),
    Failed { locked_secs: i64 },
}

pub async fn challenge_verify(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    body: Bytes,
) -> ApiResult<Response> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let pending = f.str_req("pendingToken", 1, 512);
    let totp_code = f.str_opt("totpCode", 6, 10);
    let backup_code = f.str_opt("backupCode", 1, 32);
    f.finish()?;
    let pending = pending.ok_or_else(ApiErr::internal)?;
    let generic = || ApiErr::unauthorized("incorrect code");

    let outcome = {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let Some((user_id, org_id)) = mfa::peek_mfa_pending(&mut tx, &pending).await? else {
            return Err(ApiErr::unauthorized("invalid or expired session"));
        };
        dbx::set_org_guc(&mut tx, dbx::parse_uuid(&org_id)?).await?;
        let Some(ident) = mfa::identity_for_user(&mut tx, &user_id).await? else {
            return Err(generic());
        };
        if let Some(remaining) = ident.lock_remaining_seconds {
            return Err(ApiErr::rate_limited(
                mfa::STEP_UP_LOCKED,
                (remaining as i64).max(1),
            ));
        }
        let mut ok = false;
        if let Some(code) = totp_code.as_deref().filter(|c| !c.is_empty()) {
            let enc: Option<Option<Vec<u8>>> =
                sqlx::query_scalar("SELECT mfa_totp_secret_enc FROM users WHERE id = $1::uuid")
                    .bind(&user_id)
                    .fetch_optional(tx.conn())
                    .await?;
            if let Some(enc) = enc.flatten()
                && let Some(secret) = state.cryptor.decrypt(&mut tx, &org_id, Some(&enc)).await?
            {
                ok = mfa::verify_totp_replay_safe(&mut tx, &user_id, &secret, code).await?;
            }
        } else if let Some(code) = backup_code.as_deref().filter(|c| !c.is_empty()) {
            ok = mfa::verify_and_consume_backup_code(&mut tx, &user_id, code).await?;
        }
        let outcome = if !ok {
            let locked_secs = {
                let secs = service::register_failed_login(&state, &mut tx, &ident.id).await?;
                session_events::login_failed(&mut tx, &ident.id, &ctx).await?;
                secs
            };
            Challenge::Failed { locked_secs }
        } else {
            if ident.failed_login_count != 0 || ident.has_lock_row {
                service::reset_identity_lockout(&mut tx, &ident.id).await?;
            }
            mfa::consume_mfa_pending(&mut tx, &pending).await?;
            let (session, raw, family) = service::build_session(&state, &mut tx, &user_id).await?;
            session_events::session_started(&mut tx, &session.user.org_id, &user_id, &family, &ctx)
                .await?;
            Challenge::Session(Box::new(session), raw)
        };
        tx.commit().await?;
        outcome
    };
    match outcome {
        Challenge::Failed { locked_secs } if locked_secs > 0 => {
            Err(ApiErr::rate_limited(mfa::STEP_UP_LOCKED, locked_secs))
        }
        Challenge::Failed { .. } => Err(generic()),
        Challenge::Session(session, raw) => {
            tracing::info!(user_id = %session.user.id, "mfa_challenge_ok");
            let mut response = (StatusCode::OK, Json(&*session)).into_response();
            set_cookie(&mut response, &refresh_cookie_value(&state, &raw));
            Ok(response)
        }
    }
}
