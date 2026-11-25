//! `routes/super_admin.py` and `routes/support.py`.
//!
//! * `POST /auth/super-admin/login` (CSRF-guarded): the single operator credential from `SUPER_ADMIN_EMAIL` / `SUPER_ADMIN_PASSWORD_HASH` (an Argon2id hash, never a
//!   password); NOT a row in `users`/`orgs`. Unset -> 503 with the legacy explanation; unknown email spends a dummy verification then 401 `invalid credentials`;
//!   a wrong password is the same 401. Success mints a token through `keys::MintRequest` with `allow_super_admin` (`sub` `super-admin`, org `0000...`, roles
//!   `["super_admin"]`, username `Super Admin`, TTL `SUPER_ADMIN_SESSION_TTL_SECONDS`, no `av`/`sid`/`memberships`) and answers `{accessToken, expiresIn, email}`.
//!   No identity lockout/CAPTCHA/MFA (the per-IP budget in `ratelimit` is 5/min).
//! * `GET /auth/super-admin/me` (super_admin only): `{accessToken: "", expiresIn: 0, email}`.
//! * `POST /auth/support` (CSRF-guarded, authenticated, body `{"message" 1..4000}`): queues `support.requested` on `auth.events` through the outbox (key `userId`;
//!   `replyTo` only for a verified email; the recipient is FIXED server-side, never from the request) -> `{"message": "Your support request has been submitted."}`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use serde_json::{Value, json};

use crate::dbx;
use crate::error::{ApiErr, ApiResult};
use crate::events::{TOPIC_AUTH, build_event, enqueue_event};
use crate::keys::MintRequest;
use crate::password;
use crate::security::{Authed, SuperAdmin, enforce_origin};
use crate::service;
use crate::state::AppState;
use crate::validate::Fields;

pub const SENTINEL_ORG_ID: &str = "00000000-0000-0000-0000-000000000000";
pub const SENTINEL_USER_ID: &str = "super-admin";
/// `SUPPORT_RECIPIENT` of the legacy module (a fixed destination).
pub const SUPPORT_RECIPIENT: &str = "siddhant.shende@consultrnr.com";

const NOT_CONFIGURED: &str = "Super Admin login is not configured on this server. Set SUPER_ADMIN_EMAIL and SUPER_ADMIN_PASSWORD_HASH (see .env.example) and restart auth-svc \u{2014} this surface never falls back to open registration.";

pub async fn super_admin_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let email = f.email_req("email");
    let pw = f.str_req("password", 1, 256);
    f.finish()?;
    let (Some(email), Some(pw)) = (email, pw) else {
        return Err(ApiErr::internal());
    };
    let s = &state.settings;
    if s.super_admin_email.is_empty() || s.super_admin_password_hash.is_empty() {
        return Err(ApiErr::new(503, NOT_CONFIGURED));
    }
    let generic = || ApiErr::unauthorized("invalid credentials");
    if email.trim().to_lowercase() != s.super_admin_email.trim().to_lowercase() {
        password::dummy_verify(state.hash_params).await;
        return Err(generic());
    }
    if !password::verify_password(&s.super_admin_password_hash, &pw).await {
        return Err(generic());
    }
    let roles = vec!["super_admin".to_owned()];
    let mut request = MintRequest::new(SENTINEL_USER_ID, SENTINEL_ORG_ID, &roles, "Super Admin");
    request.allow_super_admin = true;
    request.ttl_seconds = Some(s.super_admin_session_ttl_seconds);
    let (token, ttl) = state
        .keys
        .mint(&request)
        .map_err(|e| ApiErr::internal_logged("mint", e))?;
    Ok(Json(
        json!({"accessToken": token, "expiresIn": ttl, "email": s.super_admin_email}),
    ))
}

pub async fn super_admin_me(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
) -> Json<Value> {
    Json(json!({"accessToken": "", "expiresIn": 0, "email": state.settings.super_admin_email}))
}

pub async fn submit_support_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Authed(p): Authed,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let message = f.str_req("message", 1, 4000);
    f.finish()?;
    let message = message.ok_or_else(ApiErr::internal)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let dto = service::user_dto(&state, &mut tx, &p.user_id, false).await?;
    let reply_to = dto
        .filter(|d| d.email_verified && !d.email.is_empty())
        .map(|d| d.email);
    let event = build_event(
        "support.requested",
        &p.org_id,
        vec![
            ("userId", json!(p.user_id)),
            ("username", json!(p.username)),
            ("replyTo", json!(reply_to)),
            ("recipient", json!(SUPPORT_RECIPIENT)),
            ("message", json!(message)),
        ],
    );
    enqueue_event(&mut tx, TOPIC_AUTH, &p.user_id, &event).await?;
    tx.commit().await?;
    tracing::info!(user_id = %p.user_id, org_id = %p.org_id, "support_request_queued");
    Ok(Json(
        json!({"message": "Your support request has been submitted."}),
    ))
}
