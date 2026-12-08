//! `routes/auth.py` (+ `routes/cookies.py`): login, refresh, logout, org switch / listing, profile, directory.
//!
//! Implemented here: `POST /auth/login`, `POST /auth/refresh`, `POST /auth/logout`, `GET /auth/orgs/mine`,
//! `POST /auth/orgs/{org_id}/switch`, `GET|PATCH /auth/me`, `GET /auth/directory`, `GET /auth/users`, `GET /auth/users/{user_id}`.
//! NOT here (remaining): `POST /auth/orgs` (create org: needs routing placement + email-verification issue) and
//! `POST /auth/orgs/{org_id}/leave` (needs `members_service.leave_org_tx` and the MFA step-up).
//!
//! Ordering rules preserved from the legacy handlers:
//! * `login`: CAPTCHA first (before any identity lookup or Argon2 work); unknown email spends a dummy verification; the failed-login
//!   counter and its audit row are COMMITTED before the 401/429 is returned; a correct password with an unverified email only
//!   blocks when `REQUIRE_EMAIL_VERIFICATION`; MFA gate evaluated for exactly the membership being entered; the lockout counter is
//!   cleared only when the sign-in COMPLETES (not while a second factor is still owed).
//! * `refresh`: rejections are RETURNED after the transaction commits (so a family revocation persists) with
//!   `{"detail":"invalid refresh token","code":<code>}` (NOT the error envelope) and the cookie cleared except for `missing`.
//! * `logout` always clears the cookie and answers 204.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::audit::write_audit;
use crate::captcha;
use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::events::{TOPIC_AUTH, build_event, enqueue_event};
use crate::mfa;
use crate::password;
use crate::security::{Authed, RequestCtx, enforce_origin};
use crate::service::{self, LOCKED_DETAIL};
use crate::session_events;
use crate::state::AppState;
use crate::validate::{Fields, parse_optional};

pub const REFRESH_COOKIE: &str = "refresh_token";

// ── cookies ──────────────────────────────────────────────────────────────────

/// Starlette `set_cookie` rendering (attributes in `http.cookies` sorted order).
pub fn refresh_cookie_value(state: &AppState, raw: &str) -> String {
    let mut out = format!(
        "{REFRESH_COOKIE}={raw}; HttpOnly; Max-Age={}; Path=/; SameSite={}",
        state.settings.jwt_refresh_ttl_seconds, state.settings.cookie_samesite
    );
    if state.settings.cookie_secure {
        out.push_str("; Secure");
    }
    out
}

/// Starlette `delete_cookie`.
pub fn cleared_cookie_value() -> String {
    format!(
        "{REFRESH_COOKIE}=\"\"; expires=Thu, 01 Jan 1970 00:00:00 GMT; Max-Age=0; Path=/; SameSite=lax"
    )
}

pub fn set_cookie(response: &mut Response, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        response.headers_mut().append("set-cookie", v);
    }
}

/// The value of the refresh cookie in the `Cookie` header (quotes stripped), if any.
pub fn read_refresh_cookie(headers: &HeaderMap) -> Option<String> {
    for header in headers.get_all("cookie") {
        let Ok(text) = header.to_str() else { continue };
        for part in text.split(';') {
            if let Some((name, value)) = part.trim().split_once('=')
                && name.trim() == REFRESH_COOKIE
            {
                let value = value.trim();
                let value = value
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .unwrap_or(value);
                return Some(value.to_owned());
            }
        }
    }
    None
}

fn json_with_cookie<T: serde::Serialize>(
    status: StatusCode,
    body: &T,
    cookie: Option<&str>,
) -> Response {
    let mut response = (status, Json(body)).into_response();
    if let Some(c) = cookie {
        set_cookie(&mut response, c);
    }
    response
}

// ── login ────────────────────────────────────────────────────────────────────

enum LoginOutcome {
    Session(Box<service::SessionDto>, String),
    Mfa(mfa::MfaPending),
    Failed { locked_secs: i64 },
    Deactivated,
}

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    body: Bytes,
) -> ApiResult<Response> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let email = f.email_req("email");
    let password_value = f.str_req("password", 1, 256);
    let captcha_id = f.str_opt("captchaId", 0, 64);
    let captcha_value = f.str_opt("captchaValue", 0, 64);
    let client_platform = f.str_opt("clientPlatform", 0, 32);
    f.finish()?;
    let (Some(email), Some(password_value)) = (email, password_value) else {
        return Err(ApiErr::internal());
    };

    captcha::verify_and_consume(
        &state.settings,
        &state.captcha,
        captcha_id.as_deref(),
        captcha_value.as_deref(),
        client_platform.as_deref(),
    )
    .await?;
    let generic = || ApiErr::unauthorized("invalid credentials");

    let outcome = {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let blind = state.cryptor.blind_index(&email);
        let Some(ident) = service::identity_by_bidx(&mut tx, &blind).await? else {
            password::dummy_verify(state.hash_params).await;
            return Err(generic());
        };
        if let Some(remaining) = ident.lock_remaining_seconds {
            let retry = (remaining as i64).max(1);
            return Err(ApiErr::rate_limited(LOCKED_DETAIL, retry));
        }
        let outcome = if !password::verify_password(&ident.password_hash, &password_value).await {
            let locked_secs = service::register_failed_login(&state, &mut tx, &ident.id).await?;
            session_events::login_failed(&mut tx, &ident.id, &ctx).await?;
            LoginOutcome::Failed { locked_secs }
        } else if state.settings.require_email_verification && !ident.email_verified {
            return Err(ApiErr::forbidden(
                "please verify your email address before signing in",
            ));
        } else {
            match service::default_membership(&mut tx, &ident).await? {
                None => {
                    if service::has_any_membership(&mut tx, &ident.id).await? {
                        LoginOutcome::Deactivated
                    } else {
                        LoginOutcome::Failed { locked_secs: 0 }
                    }
                }
                Some(membership_id) => {
                    service::touch_last_user(&mut tx, &ident.id, &membership_id).await?;
                    let dto = service::user_dto(&state, &mut tx, &membership_id, false)
                        .await?
                        .ok_or_else(|| ApiErr::internal_logged("login", "membership vanished"))?;
                    let (required, must_enroll) =
                        mfa::mfa_gate(&mut tx, &membership_id, &dto.org_id, &dto.roles).await?;
                    if required {
                        let raw =
                            mfa::mint_mfa_pending(&state, &mut tx, &dto.org_id, &membership_id)
                                .await?;
                        LoginOutcome::Mfa(mfa::pending_dto(raw, must_enroll))
                    } else {
                        if ident.failed_login_count != 0 || ident.has_lock_row {
                            service::reset_identity_lockout(&mut tx, &ident.id).await?;
                        }
                        let (session, raw, family_id) =
                            service::build_session(&state, &mut tx, &membership_id).await?;
                        session_events::session_started(
                            &mut tx,
                            &session.user.org_id,
                            &membership_id,
                            &family_id,
                            &ctx,
                        )
                        .await?;
                        LoginOutcome::Session(Box::new(session), raw)
                    }
                }
            }
        };
        tx.commit().await?;
        outcome
    };

    match outcome {
        LoginOutcome::Failed { locked_secs } if locked_secs > 0 => {
            Err(ApiErr::rate_limited(LOCKED_DETAIL, locked_secs))
        }
        LoginOutcome::Failed { .. } => Err(generic()),
        LoginOutcome::Deactivated => Err(ApiErr::forbidden(
            "your account has been deactivated; contact your workspace admin",
        )),
        LoginOutcome::Mfa(pending) => {
            tracing::info!(
                enrollment_required = pending.enrollment_required,
                "login_mfa_pending"
            );
            Ok(json_with_cookie(StatusCode::OK, &pending, None))
        }
        LoginOutcome::Session(session, raw) => {
            tracing::info!(user_id = %session.user.id, "login_ok");
            let cookie = refresh_cookie_value(&state, &raw);
            Ok(json_with_cookie(StatusCode::OK, &*session, Some(&cookie)))
        }
    }
}

// ── refresh / logout ─────────────────────────────────────────────────────────

fn refresh_rejected(code: &str, clear_cookie: bool) -> Response {
    refresh_rejected_with_reason(code, code, clear_cookie)
}

/// `reason` is additive and informational (parity with Python); clients decide on `code` only.
fn refresh_rejected_with_reason(code: &str, reason: &str, clear_cookie: bool) -> Response {
    let body = json!({"detail": "invalid refresh token", "code": code, "reason": reason});
    let mut response = (StatusCode::UNAUTHORIZED, Json(body)).into_response();
    if clear_cookie {
        set_cookie(&mut response, &cleared_cookie_value());
    }
    response
}

/// `RefreshRequest | None`: the optional `token` (max 4096 characters).
fn refresh_body_token(body: &Bytes) -> ApiResult<Option<String>> {
    let Some(object) = parse_optional(body)? else {
        return Ok(None);
    };
    let mut f = Fields::from_object(object);
    let token = f.str_opt("token", 0, 4096);
    f.finish()?;
    Ok(token)
}

pub async fn refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let body_token = refresh_body_token(&body)?.filter(|t| !t.is_empty());
    let from_body = body_token.is_some();
    let Some(raw) = body_token
        .or_else(|| read_refresh_cookie(&headers))
        .filter(|t| !t.is_empty())
    else {
        // No credential at all: nothing to invalidate, and NOT terminal.
        return Ok(refresh_rejected("missing", false));
    };
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let outcome = service::rotate_refresh_token(&state, &mut tx, &raw).await?;
    // Commit in BOTH cases: a reuse/deactivation rejection revoked the family first, and that must persist.
    //
    // Everything above ran in ONE transaction: a failure before this line drops `tx` (rollback), so the old
    // token is untouched and a 503 from it is safe to retry with the same token. A failure of COMMIT itself
    // is different: Postgres may have applied it before the connection died, so the rotation can be durable
    // while the new cookie is lost with this response. That must NOT surface as a 503 ("nothing happened");
    // it is a 500 with its own code, which clients treat as "outcome unknown" and never replay automatically.
    // Mirrors the Python handler's `body_done` split.
    if let Err(error) = tx.commit().await {
        tracing::error!(error = %error, "refresh_commit_outcome_unknown");
        return Err(ApiErr::domain(
            500,
            "refresh_outcome_unknown",
            "refresh outcome unknown",
            None,
        ));
    }
    match outcome {
        Err(rejected) => {
            tracing::info!(
                error = rejected.message, code = rejected.code, reason = rejected.reason, user_id = ?rejected.user_id, family_id = ?rejected.family_id,
                source = if from_body { "body" } else { "cookie" }, "refresh_rejected"
            );
            Ok(refresh_rejected_with_reason(
                rejected.code,
                rejected.reason,
                true,
            ))
        }
        Ok((session, new_raw)) => {
            let cookie = refresh_cookie_value(&state, &new_raw);
            Ok(json_with_cookie(StatusCode::OK, &session, Some(&cookie)))
        }
    }
}

pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    body: Bytes,
) -> ApiResult<Response> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let body_token = refresh_body_token(&body)?.filter(|t| !t.is_empty());
    let raw = body_token
        .or_else(|| read_refresh_cookie(&headers))
        .filter(|t| !t.is_empty());
    if let Some(raw) = raw {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let row = sqlx::query(
            "SELECT u.id::text AS id, u.org_id::text AS org_id, rt.family_id::text AS family_id FROM refresh_tokens rt \
             JOIN users u ON u.id = rt.user_id WHERE rt.token_hash = $1",
        )
        .bind(crate::tokens::sha256_bytes(&raw).to_vec())
        .fetch_optional(tx.conn())
        .await?;
        service::revoke_family_by_token(&mut tx, &raw).await?;
        if let Some(row) = row {
            use sqlx::Row;
            let (id, org, family): (String, String, String) = (
                row.try_get("id")?,
                row.try_get("org_id")?,
                row.try_get("family_id")?,
            );
            session_events::session_ended(&mut tx, &org, &id, true, Some(&family), &ctx).await?;
        }
        tx.commit().await?;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    set_cookie(&mut response, &cleared_cookie_value());
    Ok(response)
}

// ── query helpers ────────────────────────────────────────────────────────────

pub fn query_pairs(uri: &Uri) -> Vec<(String, String)> {
    form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn query_value<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// An optional/defaulted `int` query parameter with `ge` / `le` bounds (pydantic messages); errors are pushed.
fn query_int(
    pairs: &[(String, String)],
    name: &str,
    ge: Option<i64>,
    le: Option<i64>,
    errors: &mut Vec<FieldIssue>,
) -> Option<i64> {
    let raw = query_value(pairs, name)?;
    let loc = ["query", name];
    let Ok(n) = raw.trim().parse::<i64>() else {
        errors.push(FieldIssue::new(
            "int_parsing",
            &loc,
            "Input should be a valid integer, unable to parse string as an integer",
        ));
        return None;
    };
    if let Some(ge) = ge.filter(|ge| n < *ge) {
        errors.push(FieldIssue::new(
            "greater_than_equal",
            &loc,
            format!("Input should be greater than or equal to {ge}"),
        ));
        return None;
    }
    if let Some(le) = le.filter(|le| n > *le) {
        errors.push(FieldIssue::new(
            "less_than_equal",
            &loc,
            format!("Input should be less than or equal to {le}"),
        ));
        return None;
    }
    Some(n)
}

fn query_str_max(
    pairs: &[(String, String)],
    name: &str,
    max: usize,
    errors: &mut Vec<FieldIssue>,
) -> String {
    let value = query_value(pairs, name).unwrap_or("");
    if value.chars().count() > max {
        errors.push(FieldIssue::new(
            "string_too_long",
            &["query", name],
            format!("String should have at most {max} characters"),
        ));
    }
    value.to_owned()
}

// ── org listing / switching ──────────────────────────────────────────────────

fn org_dto(m: &service::MembershipRow, active_org: &str) -> Value {
    json!({"orgId": m.org_id, "orgName": m.org_name, "roles": m.roles, "active": m.org_id == active_org})
}

pub async fn my_orgs(
    State(state): State<AppState>,
    Authed(p): Authed,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let mut errors = Vec::new();
    let limit = query_int(&pairs, "limit", Some(1), Some(50), &mut errors);
    let offset = query_int(&pairs, "offset", Some(0), None, &mut errors).unwrap_or(0);
    let search = query_str_max(&pairs, "search", 100, &mut errors);
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let identity = service::identity_id_for_user(&mut tx, &p.user_id).await?;
    let fallback = || json!({"orgId": p.org_id, "orgName": "", "roles": p.roles, "active": true});
    let body = if let Some(limit) = limit {
        let (memberships, has_more) = match &identity {
            Some(iid) => {
                service::membership_page_for_identity(&mut tx, iid, &search, limit, offset).await?
            }
            None => (Vec::new(), false),
        };
        if memberships.is_empty() && offset == 0 && search.trim().is_empty() {
            json!({"items": [fallback()], "hasMore": false})
        } else {
            json!({"items": memberships.iter().map(|m| org_dto(m, &p.org_id)).collect::<Vec<_>>(), "hasMore": has_more})
        }
    } else {
        let memberships = match &identity {
            Some(iid) => service::memberships_for_identity(&mut tx, iid).await?,
            None => Vec::new(),
        };
        if memberships.is_empty() {
            json!([fallback()])
        } else {
            Value::Array(memberships.iter().map(|m| org_dto(m, &p.org_id)).collect())
        }
    };
    tx.commit().await?;
    Ok(Json(body))
}

pub async fn switch_org(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    Authed(p): Authed,
    Path(org_id): Path<String>,
) -> ApiResult<Response> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let Some(iid) = service::identity_id_for_user(&mut tx, &p.user_id).await? else {
        return Err(ApiErr::forbidden("cannot switch organizations"));
    };
    // A non-UUID `org_id` reaches a uuid column in legacy: DataError -> 400 `invalid request`.
    dbx::parse_uuid(&org_id)?;
    let Some(target) = service::membership_in_org(&mut tx, &iid, &org_id).await? else {
        return Err(ApiErr::forbidden("not a member of that organization"));
    };
    if service::org_pending_deletion(&mut tx, &target).await? {
        return Err(ApiErr::forbidden("organization is pending deletion"));
    }
    let roles = service::roles_for_user(&mut tx, &target).await?;
    let (required, must_enroll) = mfa::mfa_gate(&mut tx, &target, &org_id, &roles).await?;
    if required {
        let raw = mfa::mint_mfa_pending(&state, &mut tx, &org_id, &target).await?;
        let pending = mfa::pending_dto(raw, must_enroll);
        tx.commit().await?;
        return Ok(json_with_cookie(StatusCode::OK, &pending, None));
    }
    service::touch_last_user(&mut tx, &iid, &target).await?;
    let (session, raw, family_id) = service::build_session(&state, &mut tx, &target).await?;
    session_events::session_ended(&mut tx, &p.org_id, &p.user_id, false, None, &ctx).await?;
    session_events::org_switched(&mut tx, &org_id, &target, &p.org_id, &family_id, &ctx).await?;
    tx.commit().await?;
    tracing::info!(user_id = %session.user.id, org_id = %org_id, "org_switched");
    let cookie = refresh_cookie_value(&state, &raw);
    Ok(json_with_cookie(StatusCode::OK, &session, Some(&cookie)))
}

// ── profile ──────────────────────────────────────────────────────────────────

pub async fn me(
    State(state): State<AppState>,
    Authed(p): Authed,
) -> ApiResult<Json<service::UserDto>> {
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let dto = service::user_dto(&state, &mut tx, &p.user_id, true).await?;
    tx.commit().await?;
    dto.map(Json)
        .ok_or_else(|| ApiErr::not_found("user not found"))
}

fn avatar_ok(v: &str) -> bool {
    let Some(rest) = v.strip_prefix("data:image/") else {
        return false;
    };
    let Some((kind, data)) = rest.split_once(";base64,") else {
        return false;
    };
    if !["jpeg", "png", "webp"].contains(&kind) {
        return false;
    }
    let body = data.trim_end_matches('=');
    !body.is_empty()
        && body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/')
}

/// `ThemePrefs` validation of the request object; pushes pydantic errors at `["body", <field>, ...]`.
fn parse_theme_prefs(
    value: &Value,
    field: &str,
    errors: &mut Vec<FieldIssue>,
) -> Option<serde_json::Map<String, Value>> {
    let Some(object) = value.as_object() else {
        errors.push(FieldIssue::new(
            "model_type",
            &["body", field],
            "Input should be a valid dictionary or object to extract fields from",
        ));
        return None;
    };
    let mut ok = true;
    match object.get("theme") {
        None => {
            errors.push(FieldIssue::new(
                "missing",
                &["body", field, "theme"],
                "Field required",
            ));
            ok = false;
        }
        Some(Value::String(t)) => {
            let base = t.strip_suffix("-dark").unwrap_or(t);
            if !((1..=24).contains(&base.chars().count())
                && base.chars().all(|c| c.is_ascii_alphabetic()))
            {
                errors.push(FieldIssue::new(
                    "string_pattern_mismatch",
                    &["body", field, "theme"],
                    "String should match pattern '^[A-Za-z]{1,24}(-dark)?$'",
                ));
                ok = false;
            }
        }
        Some(_) => {
            errors.push(FieldIssue::new(
                "string_type",
                &["body", field, "theme"],
                "Input should be a valid string",
            ));
            ok = false;
        }
    }
    if let Some(colors) = object.get("customColors").filter(|c| !c.is_null())
        && !validate_colors(colors, &["body", field, "customColors"], errors)
    {
        ok = false;
    }
    if let Some(active) = object.get("customActive")
        && !active.is_boolean()
    {
        errors.push(FieldIssue::new(
            "bool_type",
            &["body", field, "customActive"],
            "Input should be a valid boolean",
        ));
        ok = false;
    }
    ok.then(|| object.clone())
}

fn validate_colors(colors: &Value, loc: &[&str; 3], errors: &mut Vec<FieldIssue>) -> bool {
    let Some(list) = colors.as_array() else {
        errors.push(FieldIssue::new(
            "list_type",
            loc,
            "Input should be a valid list",
        ));
        return false;
    };
    if list.is_empty() {
        errors.push(FieldIssue::new(
            "too_short",
            loc,
            "List should have at least 1 item after validation, not 0",
        ));
        return false;
    }
    if list.len() > 3 {
        errors.push(FieldIssue::new(
            "too_long",
            loc,
            format!(
                "List should have at most 3 items after validation, not {}",
                list.len()
            ),
        ));
        return false;
    }
    let mut ok = true;
    for (i, c) in list.iter().enumerate() {
        let valid = c.as_str().is_some_and(|s| {
            s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|d| d.is_ascii_hexdigit())
        });
        if !valid {
            let mut issue = FieldIssue::new(
                "string_pattern_mismatch",
                loc,
                "String should match pattern '^#[0-9a-fA-F]{6}$'",
            );
            issue.loc.push(Value::from(i as u64));
            errors.push(issue);
            ok = false;
        }
    }
    ok
}

pub async fn update_me(
    State(state): State<AppState>,
    Authed(p): Authed,
    body: Bytes,
) -> ApiResult<Json<service::UserDto>> {
    let mut f = Fields::parse(&body)?;
    let display_name = f.str_opt("displayName", 1, 80);
    let avatar = f.str_opt("avatarUrl", 0, 500_000);
    if let Some(a) = &avatar
        && !avatar_ok(a)
    {
        f.push(FieldIssue::new(
            "value_error",
            &["body", "avatarUrl"],
            "Value error, avatarUrl must be a data: URI with image/jpeg, image/png, or image/webp",
        ));
    }
    let mut theme_errors = Vec::new();
    let theme = f
        .raw("themePrefs")
        .filter(|v| !v.is_null())
        .cloned()
        .and_then(|v| parse_theme_prefs(&v, "themePrefs", &mut theme_errors));
    let custom_theme_present = f.has("customTheme");
    let custom_colors: Option<Vec<Value>> = match f.raw("customTheme").cloned() {
        None | Some(Value::Null) => None,
        Some(Value::Object(o)) => match o.get("colors") {
            Some(colors)
                if validate_colors(
                    colors,
                    &["body", "customTheme", "colors"],
                    &mut theme_errors,
                ) =>
            {
                colors.as_array().cloned()
            }
            Some(_) => None,
            None => {
                theme_errors.push(FieldIssue::new(
                    "missing",
                    &["body", "customTheme", "colors"],
                    "Field required",
                ));
                None
            }
        },
        Some(_) => {
            theme_errors.push(FieldIssue::new(
                "model_type",
                &["body", "customTheme"],
                "Input should be a valid dictionary or object to extract fields from",
            ));
            None
        }
    };
    let expected_revision: Option<i64> = match f.raw("expectedThemeRevision").cloned() {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) if n.as_i64().is_some_and(|v| v >= 0) => n.as_i64(),
        Some(Value::Number(n)) if n.as_i64().is_some() => {
            f.push(FieldIssue::new(
                "greater_than_equal",
                &["body", "expectedThemeRevision"],
                "Input should be greater than or equal to 0",
            ));
            None
        }
        Some(_) => {
            f.push(FieldIssue::new(
                "int_type",
                &["body", "expectedThemeRevision"],
                "Input should be a valid integer",
            ));
            None
        }
    };
    for e in theme_errors {
        f.push(e);
    }
    f.finish()?;

    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let org_id = p.org_id.as_str();
    if let Some(name) = &display_name {
        service::update_display_name(&state, &mut tx, org_id, &p.user_id, name.trim()).await?;
    }
    if let Some(url) = &avatar {
        service::update_avatar(&state, &mut tx, org_id, &p.user_id, url).await?;
    }
    let mut theme_changed = false;
    let conflict = || ApiErr::conflict("theme preferences changed; reload and retry");
    if let Some(mut prefs) = theme {
        if custom_theme_present {
            prefs.insert(
                "customColors".into(),
                custom_colors.clone().map_or(Value::Null, Value::Array),
            );
            if custom_colors.is_none() {
                prefs.insert("customActive".into(), Value::Bool(false));
            }
        }
        theme_changed = crate::theme::update_theme_prefs(
            &mut tx,
            &p.user_id,
            &Value::Object(prefs),
            expected_revision,
        )
        .await?
        .map_err(|()| conflict())?;
    } else if custom_theme_present {
        theme_changed = crate::theme::update_custom_theme(
            &mut tx,
            &p.user_id,
            custom_colors.as_ref().map(|c| Value::Array(c.clone())),
            expected_revision,
        )
        .await?
        .map_err(|()| conflict())?;
    }
    if theme_changed {
        let event = build_event(
            "user.theme_prefs_changed",
            org_id,
            vec![("userId", json!(p.user_id))],
        );
        enqueue_event(&mut tx, TOPIC_AUTH, &p.user_id, &event).await?;
    }
    if display_name.is_some() || avatar.is_some() {
        write_audit(
            &mut tx,
            org_id,
            Some(&p.user_id),
            "user.profile_updated",
            Some(&p.user_id),
            None,
        )
        .await?;
    }
    let dto = service::user_dto(&state, &mut tx, &p.user_id, true).await?;
    tx.commit().await?;
    tracing::info!(user_id = %p.user_id, "profile_updated");
    dto.map(Json)
        .ok_or_else(|| ApiErr::not_found("user not found"))
}

// ── directory ────────────────────────────────────────────────────────────────

pub const MAX_DIRECTORY_PAGE: i64 = 5000;
const MAX_BATCH_IDS: usize = 200;

pub async fn directory(
    State(state): State<AppState>,
    Authed(p): Authed,
    uri: Uri,
) -> ApiResult<Json<Vec<service::UserDto>>> {
    let pairs = query_pairs(&uri);
    let mut errors = Vec::new();
    let include = match query_value(&pairs, "includeInactive") {
        None => false,
        Some(v) => match bliss_config::py::parse_bool(v) {
            Some(b) => b,
            None => {
                errors.push(FieldIssue::new(
                    "bool_parsing",
                    &["query", "includeInactive"],
                    "Input should be a valid boolean, unable to interpret input",
                ));
                false
            }
        },
    };
    let limit = query_int(&pairs, "limit", None, None, &mut errors).unwrap_or(MAX_DIRECTORY_PAGE);
    let offset = query_int(&pairs, "offset", None, None, &mut errors).unwrap_or(0);
    let q = query_str_max(&pairs, "q", 100, &mut errors);
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    let show_all = include && p.is_org_admin();
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let users = service::user_dtos_for_org(
        &state,
        &mut tx,
        &p.org_id,
        show_all,
        limit.clamp(1, MAX_DIRECTORY_PAGE),
        offset.max(0),
        &q,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(users))
}

/// `parse_user_ids`: de-duplicated canonical UUIDs, order preserved.
pub fn parse_user_ids(raw: Option<&str>) -> Result<Vec<String>, String> {
    let Some(raw) = raw else {
        return Err("ids is required".to_owned());
    };
    let mut out: Vec<String> = Vec::new();
    for part in raw.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        let canonical = uuid::Uuid::parse_str(token)
            .map_err(|_| "ids must be a comma-separated list of UUIDs".to_owned())?
            .hyphenated()
            .to_string();
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    if out.is_empty() {
        return Err("ids is required".to_owned());
    }
    if out.len() > MAX_BATCH_IDS {
        return Err(format!(
            "ids accepts at most {MAX_BATCH_IDS} ids per request; use /auth/directory to enumerate the organisation"
        ));
    }
    Ok(out)
}

pub async fn users_by_ids(
    State(state): State<AppState>,
    Authed(p): Authed,
    uri: Uri,
) -> ApiResult<Json<Vec<service::UserDto>>> {
    let pairs = query_pairs(&uri);
    let wanted = parse_user_ids(query_value(&pairs, "ids")).map_err(ApiErr::bad_request)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let users = service::user_dtos_by_ids(&state, &mut tx, &p.org_id, &wanted).await?;
    tx.commit().await?;
    Ok(Json(users))
}

pub async fn get_user(
    State(state): State<AppState>,
    Authed(p): Authed,
    Path(user_id): Path<String>,
) -> ApiResult<Json<service::UserDto>> {
    // A raw `str` path id handed to a uuid column in legacy: malformed -> 400 `invalid request`.
    dbx::parse_uuid(&user_id)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let dto = service::user_dto(&state, &mut tx, &user_id, false).await?;
    tx.commit().await?;
    match dto {
        Some(d) if d.org_id == p.org_id => Ok(Json(d)),
        _ => Err(ApiErr::not_found("user not found")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_rendering_matches_starlette() {
        let cleared = cleared_cookie_value();
        assert!(cleared.starts_with("refresh_token=\"\"; expires=Thu, 01 Jan 1970"));
        assert!(cleared.ends_with("Max-Age=0; Path=/; SameSite=lax"));
    }

    #[test]
    fn cookie_header_parsing() {
        let mut h = HeaderMap::new();
        h.insert("cookie", "a=1; refresh_token=abc; b=2".parse().expect("hv"));
        assert_eq!(read_refresh_cookie(&h).as_deref(), Some("abc"));
        h.insert("cookie", "refresh_token=\"q\"".parse().expect("hv"));
        assert_eq!(read_refresh_cookie(&h).as_deref(), Some("q"));
        assert_eq!(read_refresh_cookie(&HeaderMap::new()), None);
    }

    #[test]
    fn user_id_batch_parsing() {
        let a = "018f3b1e-7c3a-7b3e-8a11-0123456789ab";
        assert_eq!(
            parse_user_ids(Some(&format!("{a},,{a}"))).expect("ok"),
            vec![a.to_owned()]
        );
        assert!(parse_user_ids(None).is_err());
        assert!(parse_user_ids(Some("x")).is_err());
        assert!(parse_user_ids(Some(",")).is_err());
    }

    #[test]
    fn avatar_validation() {
        assert!(avatar_ok("data:image/png;base64,AAAA=="));
        assert!(!avatar_ok("data:image/gif;base64,AAAA"));
        assert!(!avatar_ok("data:image/png;base64,"));
        assert!(!avatar_ok("http://x"));
    }
}
