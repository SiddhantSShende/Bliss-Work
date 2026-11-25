//! `routes/password_reset.py` and `routes/email_verify.py`.
//!
//! * `POST /auth/password/forgot` 202 (same generic message either way), `GET /auth/password/reset/verify?token=` (peek),
//!   `POST /auth/password/reset` 204, `POST /auth/password/change` 204 (authenticated, current password only).
//! * `GET /auth/email/verify/peek?token=`, `POST /auth/email/verify` 204, `POST /auth/email/resend` 202 (authenticated).
//!
//! Per-IP budgets for these live in `ratelimit::sensitive_rule`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use serde_json::{Value, json};

use crate::account;
use crate::audit::{context_meta, write_audit};
use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::mfa::{PURPOSE_RESET, PURPOSE_VERIFY, peek_token_valid};
use crate::routes::auth::query_pairs;
use crate::security::{Authed, RequestCtx, enforce_origin};
use crate::service;
use crate::state::AppState;
use crate::validate::Fields;

const GENERIC_FORGOT: &str =
    "If an account exists for that email, a password reset link has been sent.";

/// `token: str = Query(..., max_length=512)`.
fn token_query(uri: &Uri) -> ApiResult<String> {
    let pairs = query_pairs(uri);
    match pairs.iter().find(|(k, _)| k == "token") {
        None => Err(ApiErr::validation(vec![FieldIssue::new(
            "missing",
            &["query", "token"],
            "Field required",
        )])),
        Some((_, v)) if v.chars().count() > 512 => Err(ApiErr::validation(vec![FieldIssue::new(
            "string_too_long",
            &["query", "token"],
            "String should have at most 512 characters",
        )])),
        Some((_, v)) => Ok(v.clone()),
    }
}

pub async fn forgot_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let email = f.email_req("email");
    f.finish()?;
    let email = email.ok_or_else(ApiErr::internal)?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    account::create_password_reset_tx(&state, &mut tx, &email, &ctx).await?;
    tx.commit().await?;
    tracing::info!("password_reset_requested");
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"message": GENERIC_FORGOT})),
    ))
}

pub async fn verify_reset_token(State(state): State<AppState>, uri: Uri) -> ApiResult<Json<Value>> {
    let token = token_query(&uri)?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let valid = peek_token_valid(&mut tx, PURPOSE_RESET, &token).await?;
    tx.commit().await?;
    Ok(Json(json!({"valid": valid})))
}

pub async fn reset_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    body: Bytes,
) -> ApiResult<StatusCode> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let token = f.str_req("token", 1, 512);
    let password = f.str_req("password", 8, 256);
    f.finish()?;
    let (Some(token), Some(password)) = (token, password) else {
        return Err(ApiErr::internal());
    };
    let mut tx = dbx::begin_bypass(&state.db).await?;
    account::reset_password_tx(&state, &mut tx, &token, &password, &ctx).await?;
    tx.commit().await?;
    tracing::info!("password_reset_completed");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    Authed(p): Authed,
    body: Bytes,
) -> ApiResult<StatusCode> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let current = f.str_req("currentPassword", 1, 256);
    let new = f.str_req("newPassword", 8, 256);
    f.finish()?;
    let (Some(current), Some(new)) = (current, new) else {
        return Err(ApiErr::internal());
    };
    account::change_password_tx(&state, &p.user_id, &p.org_id, &current, &new, &ctx).await?;
    tracing::info!(user_id = %p.user_id, "password_changed");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn peek_email_verification(
    State(state): State<AppState>,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let token = token_query(&uri)?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let valid = peek_token_valid(&mut tx, PURPOSE_VERIFY, &token).await?;
    tx.commit().await?;
    Ok(Json(json!({"valid": valid})))
}

pub async fn verify_email(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    body: Bytes,
) -> ApiResult<StatusCode> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let token = f.str_req("token", 1, 512);
    f.finish()?;
    let token = token.ok_or_else(ApiErr::internal)?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    account::verify_email_tx(&mut tx, &token, &ctx).await?;
    tx.commit().await?;
    tracing::info!("email_verified");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn resend_verification(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    Authed(p): Authed,
) -> ApiResult<(StatusCode, Json<Value>)> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let dto = service::user_dto(&state, &mut tx, &p.user_id, false).await?;
    if let Some(dto) = dto.filter(|d| !d.email_verified) {
        account::create_email_verification_tx(&state, &mut tx, &p.user_id, &p.org_id, &dto.email)
            .await?;
        let meta = context_meta(
            None,
            ctx.ip.as_deref(),
            ctx.user_agent.as_deref(),
            ctx.request_id.as_deref(),
            vec![],
        );
        write_audit(
            &mut tx,
            &p.org_id,
            Some(&p.user_id),
            "email.verification_resent",
            Some(&p.user_id),
            Some(&meta),
        )
        .await?;
    }
    tx.commit().await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(
            json!({"message": "If your email is unverified, a new verification link has been sent."}),
        ),
    ))
}
