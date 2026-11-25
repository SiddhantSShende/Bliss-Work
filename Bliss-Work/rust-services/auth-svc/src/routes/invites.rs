//! `routes/invites.py` + `routes/invites_service.py`: the invite lifecycle.
//!
//! * `POST /auth/invites` (org_admin, CSRF-guarded, 201 `{"id"}`): the caller is re-verified against the DATABASE; any live admin may invite with
//!   any role, `org_admin` included (no Owner-only rule); mints a 72 h single-use token (only its SHA-256 stored), supersedes any earlier
//!   PENDING invite for the same (org, email) (a partial unique index backstops a race: one retry), reserves a seat (402 at the limit,
//!   403 suspended), stamps the invite with the ORG's home site in the routing directory (+ `routing.upserted`), queues `invite.created`
//!   (secret URL stripped before Kafka, `outboxId` added) and audits `invite.created`.
//! * `GET /auth/invites` (pending, newest first), `DELETE /auth/invites/{id}` (204 / 404 `invite not found`, audit `invite.revoked`).
//! * `GET /auth/invites/verify?token=`: routing decision first (a REDIRECT answers 307 to the home site), then `{email, orgName, valid}`.
//! * `POST /auth/invites/accept`: password POLICY (422), routing decision (RETRY 503 `Retry-After: 2`, GONE 400, REDIRECT 307), the invite
//!   row `FOR UPDATE`, then under the ORG scope: seat check excluding this invite; an `org_admin` invite is honoured only if its issuer is STILL
//!   an active admin of the live org; find-or-create the shared identity (existing identities prove their password, counted against the lockout); reuse a
//!   `removed` membership or create one; role, invite -> accepted, `user.created`, MFA-pending for an existing identity that owes a second
//!   factor else a session; audit `invite.accepted`.
//!
//! Not ported yet: `/auth/invites/batch` and `/auth/invites/import/parse` (`invites_batch.py`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::Row;

use crate::audit::{context_meta, write_audit};
use crate::billing::{self, Policy};
use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::events::{TOPIC_AUTH, build_event, enqueue_event};
use crate::members::{lock_org_admins, require_live_admin};
use crate::mfa::{self, StepErr};
use crate::password::{PASSWORD_POLICY_MESSAGE, password_meets_policy};
use crate::routes::auth::{query_pairs, refresh_cookie_value, set_cookie};
use crate::routing::{self, KEY_INVITE, Route};
use crate::security::{OrgAdmin, Principal, RequestCtx, enforce_origin};
use crate::service;
use crate::state::AppState;
use crate::tokens;
use crate::validate::Fields;

/// `INVITE_TTL`.
pub const INVITE_TTL_HOURS: i32 = 72;

fn redirect_response(location: &str) -> Response {
    let mut response = StatusCode::TEMPORARY_REDIRECT.into_response();
    if let Ok(v) = HeaderValue::from_str(location) {
        response.headers_mut().insert("location", v);
    }
    response
}

fn path_and_query(uri: &Uri) -> String {
    uri.path_and_query()
        .map_or_else(|| uri.path().to_owned(), |p| p.as_str().to_owned())
}

pub(crate) async fn create_invite_tx(
    state: &AppState,
    tx: &mut bliss_db::Tx,
    email: &str,
    role: &str,
    principal: &Principal,
    ctx: &RequestCtx,
) -> ApiResult<String> {
    let raw = tokens::new_secret()?;
    let invite_id = dbx::new_uuid();
    let role_id = service::role_id(tx, role).await?;
    let org_name: Option<String> = sqlx::query_scalar("SELECT name FROM orgs WHERE id = $1::uuid")
        .bind(&principal.org_id)
        .fetch_optional(tx.conn())
        .await?;
    let org_name = org_name.ok_or_else(|| ApiErr::not_found("org not found"))?;
    let policy = Policy::from_settings(&state.settings);
    let token_hash = tokens::sha256_bytes(&raw);
    let insert_sql = format!(
        "INSERT INTO invites (id, org_id, email, role_id, token_hash, invited_by, expires_at) \
         VALUES ($1, $2::uuid, $3, $4, $5, $6::uuid, now() + make_interval(hours => $7::int)) RETURNING {} AS iso_z, {} AS iso",
        dbx::iso_z("expires_at"),
        dbx::isoformat("expires_at")
    );
    let mut stamped: Option<(String, String)> = None;
    for attempt in 0..2 {
        sqlx::query("UPDATE invites SET status = 'superseded' WHERE org_id = $1::uuid AND email = $2 AND status = 'pending'")
            .bind(&principal.org_id)
            .bind(email)
            .execute(tx.conn())
            .await?;
        billing::reserve_seat(tx, &principal.org_id, &policy, 1, None).await?;
        dbx::savepoint(tx, "invite_insert").await?;
        let inserted = sqlx::query(&insert_sql)
            .bind(invite_id)
            .bind(&principal.org_id)
            .bind(email)
            .bind(role_id)
            .bind(token_hash.to_vec())
            .bind(&principal.user_id)
            .bind(INVITE_TTL_HOURS)
            .fetch_one(tx.conn())
            .await;
        match inserted {
            Ok(row) => {
                dbx::release_savepoint(tx, "invite_insert").await?;
                stamped = Some((row.try_get("iso_z")?, row.try_get("iso")?));
                break;
            }
            Err(e) => {
                dbx::rollback_to_savepoint(tx, "invite_insert").await?;
                if attempt == 1 || !dbx::is_unique_violation(&e) {
                    return Err(e.into());
                }
                tracing::info!(org_id = %principal.org_id, detail = "concurrent create for the same (org, email); retrying", "invite_create_race_retry");
            }
        }
    }
    let (expires_z, expires_iso) = stamped.ok_or_else(ApiErr::internal)?;
    let home = routing::home_site_of_org(tx, &principal.org_id)
        .await?
        .unwrap_or_else(|| state.settings.site_id.clone());
    routing::record_invite_placement(tx, &routing::invite_key(&token_hash), &home, &expires_iso)
        .await?;
    let invite_url = format!("{}?token={raw}", state.settings.invite_base_url);
    let event = build_event(
        "invite.created",
        &principal.org_id,
        vec![
            ("inviteId", json!(dbx::s(invite_id))),
            ("email", json!(email)),
            ("inviteUrl", json!(invite_url)),
            ("orgName", json!(org_name)),
            ("invitedByUsername", json!(principal.username)),
            ("expiresAt", json!(expires_z)),
        ],
    );
    enqueue_event(tx, TOPIC_AUTH, &principal.user_id, &event).await?;
    let meta = context_meta(
        None,
        ctx.ip.as_deref(),
        ctx.user_agent.as_deref(),
        ctx.request_id.as_deref(),
        vec![("email", json!(email)), ("role", json!(role))],
    );
    write_audit(
        tx,
        &principal.org_id,
        Some(&principal.user_id),
        "invite.created",
        Some(&dbx::s(invite_id)),
        Some(&meta),
    )
    .await?;
    Ok(dbx::s(invite_id))
}

pub async fn create_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    OrgAdmin(p): OrgAdmin,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let email = f.email_req("email");
    let role = match f.raw("role").cloned() {
        None => {
            f.push(FieldIssue::body_missing("role"));
            None
        }
        Some(Value::String(r)) if r == "org_admin" || r == "member" => Some(r),
        Some(_) => {
            f.push(FieldIssue::new(
                "literal_error",
                &["body", "role"],
                "Input should be 'org_admin' or 'member'",
            ));
            None
        }
    };
    f.finish()?;
    let (Some(email), Some(role)) = (email, role) else {
        return Err(ApiErr::internal());
    };
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    require_live_admin(&mut tx, &p).await?;
    // Any live admin may invite with any role, `org_admin` included. An admin invite is only honoured at acceptance while its issuer is still an
    // active admin (`accept_invite_tx`), so a demotion that lands after this point still kills the invite.
    let id = create_invite_tx(&state, &mut tx, &email, &role, &p, &ctx).await?;
    tx.commit().await?;
    tracing::info!(invite_id = %id, org_id = %p.org_id, "invite_created");
    Ok((StatusCode::CREATED, Json(json!({"id": id}))))
}

pub async fn list_invites(
    State(state): State<AppState>,
    OrgAdmin(p): OrgAdmin,
) -> ApiResult<Json<Vec<Value>>> {
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let sql = format!(
        "SELECT i.id::text AS id, i.email, r.name AS role, i.status, {} AS expires_at, {} AS created_at FROM invites i JOIN roles r ON r.id = i.role_id \
         WHERE i.org_id = $1::uuid AND i.status = 'pending' ORDER BY i.created_at DESC",
        dbx::iso_z("i.expires_at"),
        dbx::iso_z("i.created_at")
    );
    let rows = sqlx::query(&sql)
        .bind(&p.org_id)
        .fetch_all(tx.conn())
        .await?;
    tx.commit().await?;
    let out = rows
        .iter()
        .map(|r| {
            Ok(json!({
                "id": r.try_get::<String, _>("id")?, "email": r.try_get::<String, _>("email")?, "role": r.try_get::<String, _>("role")?,
                "status": r.try_get::<String, _>("status")?, "expiresAt": r.try_get::<String, _>("expires_at")?, "createdAt": r.try_get::<String, _>("created_at")?,
            }))
        })
        .collect::<Result<Vec<Value>, sqlx::Error>>()?;
    Ok(Json(out))
}

pub async fn revoke_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    OrgAdmin(p): OrgAdmin,
    Path(invite_id): Path<String>,
) -> ApiResult<StatusCode> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    require_live_admin(&mut tx, &p).await?;
    // Raw `str` id into a uuid column in legacy: malformed -> 400 `invalid request`.
    dbx::parse_uuid(&invite_id)?;
    let result = sqlx::query("UPDATE invites SET status = 'revoked' WHERE id = $1::uuid AND org_id = $2::uuid AND status = 'pending'")
        .bind(&invite_id)
        .bind(&p.org_id)
        .execute(tx.conn())
        .await?;
    if result.rows_affected() == 0 {
        return Err(ApiErr::not_found("invite not found"));
    }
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
        "invite.revoked",
        Some(&invite_id),
        Some(&meta),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn verify_invite(State(state): State<AppState>, uri: Uri) -> ApiResult<Response> {
    let pairs = query_pairs(&uri);
    let Some((_, token)) = pairs.iter().find(|(k, _)| k == "token") else {
        return Err(ApiErr::validation(vec![FieldIssue::new(
            "missing",
            &["query", "token"],
            "Field required",
        )]));
    };
    let token_hash = tokens::sha256_bytes(token);
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let entry = routing::lookup(&mut tx, KEY_INVITE, &routing::invite_key(&token_hash)).await?;
    let now = crate::billing::db_now(&mut tx).await?;
    let decision = routing::route_for(entry.as_ref(), &state.settings.site_id, now);
    if decision.route == Route::Redirect {
        tracing::info!(home_site = ?decision.home_site, "invite_verify_redirected");
        let location = routing::enforce(
            &decision,
            &path_and_query(&uri),
            &state.settings.site_endpoint_map(),
            "this invite",
        )?
        .ok_or_else(ApiErr::internal)?;
        return Ok(redirect_response(&location));
    }
    let row = sqlx::query(
        "SELECT i.email, i.status, (i.expires_at <= now()) AS expired, o.name AS org_name FROM invites i JOIN orgs o ON o.id = i.org_id WHERE i.token_hash = $1",
    )
    .bind(token_hash.to_vec())
    .fetch_optional(tx.conn())
    .await?;
    tx.commit().await?;
    let body = match row {
        Some(r)
            if r.try_get::<String, _>("status")? == "pending"
                && !r.try_get::<bool, _>("expired")? =>
        {
            json!({"email": r.try_get::<String, _>("email")?, "orgName": r.try_get::<String, _>("org_name")?, "valid": true})
        }
        _ => json!({"email": null, "orgName": null, "valid": false}),
    };
    Ok(Json(body).into_response())
}

enum Accepted {
    Session(Box<service::SessionDto>, String, String),
    Mfa(mfa::MfaPending, String),
    Elsewhere(String),
}

#[allow(clippy::too_many_lines)]
async fn accept_invite_tx(
    state: &AppState,
    tx: &mut bliss_db::Tx,
    token: &str,
    password_value: &str,
    display_name: &str,
    username: &str,
    ctx: &RequestCtx,
) -> Result<Accepted, StepErr> {
    if !password_meets_policy(password_value) {
        return Err(ApiErr::new(422, PASSWORD_POLICY_MESSAGE).into());
    }
    let token_hash = tokens::sha256_bytes(token);
    let entry = routing::lookup(tx, KEY_INVITE, &routing::invite_key(&token_hash)).await?;
    let now = crate::billing::db_now(tx).await?;
    let decision = routing::route_for(entry.as_ref(), &state.settings.site_id, now);
    match decision.route {
        Route::Retry => {
            return Err(ApiErr::new(
                503,
                "this invite is not available at this site yet \u{2014} retry shortly",
            )
            .with_header("Retry-After", "2")
            .into());
        }
        Route::Redirect => return Ok(Accepted::Elsewhere(decision.home_site.unwrap_or_default())),
        Route::Gone => return Err(ApiErr::bad_request("invalid or expired invite").into()),
        Route::Local => {}
    }
    let invalid = || ApiErr::bad_request("invalid or expired invite");
    let invite = sqlx::query(
        "SELECT id::text AS id, org_id::text AS org_id, email, role_id, status, (expires_at <= now()) AS expired, invited_by::text AS invited_by \
           FROM invites WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(token_hash.to_vec())
    .fetch_optional(tx.conn())
    .await?;
    let Some(invite) = invite else {
        return Err(invalid().into());
    };
    if invite.try_get::<String, _>("status")? != "pending"
        || invite.try_get::<bool, _>("expired")?
    {
        return Err(invalid().into());
    }
    let (invite_id, org_id, email): (String, String, String) = (
        invite.try_get("id")?,
        invite.try_get("org_id")?,
        invite.try_get("email")?,
    );
    let role_id: i32 = invite.try_get("role_id")?;
    let invited_by: Option<String> = invite.try_get("invited_by")?;
    dbx::rescope_to_org(tx, dbx::parse_uuid(&org_id)?).await?;
    billing::reserve_seat(
        tx,
        &org_id,
        &Policy::from_settings(&state.settings),
        1,
        Some(&invite_id),
    )
    .await?;
    let role_name: Option<String> = sqlx::query_scalar("SELECT name FROM roles WHERE id = $1")
        .bind(role_id)
        .fetch_optional(tx.conn())
        .await?;
    // An administrator invitation is only honoured while the person who issued it is STILL an active administrator of this org (and the org is live).
    // An invite minted by someone who has since been demoted, suspended or removed is dead, so a demotion cannot be outrun by a pending admin invite.
    // Any active admin, the Owner or not, may issue one. The answer is the same generic one as for an expired invite.
    if role_name.as_deref() == Some("org_admin") {
        lock_org_admins(tx, &org_id).await?;
        let issuer_is_admin = sqlx::query_scalar::<_, i32>(
            "SELECT 1 FROM orgs o \
             JOIN users u ON u.id = $2::uuid AND u.org_id = o.id AND u.status = 'active' \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id AND r.name = 'org_admin' \
             WHERE o.id = $1::uuid AND o.deleted_at IS NULL",
        )
        .bind(&org_id)
        .bind(invited_by)
        .fetch_optional(tx.conn())
        .await?;
        if issuer_is_admin.is_none() {
            tracing::warn!(invite_id = %invite_id, org_id = %org_id, "admin_invite_refused_issuer_not_admin");
            return Err(invalid().into());
        }
    }
    let email_enc = state.cryptor.encrypt(tx, &org_id, Some(&email)).await?;
    let email_bidx = state.cryptor.blind_index(&email);
    let dn_enc = state
        .cryptor
        .encrypt(tx, &org_id, Some(display_name))
        .await?;
    let identity = service::resolve_or_create_identity(
        state,
        tx,
        &email_bidx,
        password_value,
        true,
        ApiErr::unauthorized(
            "that email already has an account \u{2014} use your existing password to join",
        ),
    )
    .await?;
    let existing = sqlx::query(
        "SELECT id::text AS id, status FROM users WHERE org_id = $1::uuid AND email_bidx = $2",
    )
    .bind(&org_id)
    .bind(email_bidx.to_vec())
    .fetch_optional(tx.conn())
    .await?;
    if let Some(row) = &existing
        && row.try_get::<String, _>("status")? != "removed"
    {
        return Err(ApiErr::conflict(
            "this email already belongs to a member of this organization",
        )
        .into());
    }
    let user_id = match &existing {
        Some(row) => row.try_get::<String, _>("id")?,
        None => dbx::s(dbx::new_uuid()),
    };
    dbx::savepoint(tx, "member_write").await?;
    let written = if existing.is_some() {
        sqlx::query(
            "UPDATE users SET identity_id = $2::uuid, email_enc = $3, email_bidx = $4, username = $5, password_hash = $6, display_name_enc = $7, \
             email_verified = true, status = 'active', removed_at = NULL WHERE id = $1::uuid",
        )
        .bind(&user_id)
        .bind(&identity.id)
        .bind(&email_enc)
        .bind(email_bidx.to_vec())
        .bind(username)
        .bind(&identity.password_hash)
        .bind(&dn_enc)
        .execute(tx.conn())
        .await
    } else {
        sqlx::query(
            "INSERT INTO users (id, org_id, identity_id, email_enc, email_bidx, username, password_hash, display_name_enc, email_verified) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, $7, $8, true)",
        )
        .bind(&user_id)
        .bind(&org_id)
        .bind(&identity.id)
        .bind(&email_enc)
        .bind(email_bidx.to_vec())
        .bind(username)
        .bind(&identity.password_hash)
        .bind(&dn_enc)
        .execute(tx.conn())
        .await
    };
    match written {
        Ok(_) => dbx::release_savepoint(tx, "member_write").await?,
        Err(e) => {
            let constraint = dbx::unique_violation_constraint(&e);
            dbx::rollback_to_savepoint(tx, "member_write").await?;
            if constraint.as_deref() == Some("users_org_id_username_key") {
                return Err(
                    ApiErr::conflict("username is already in use in this organization").into(),
                );
            }
            return Err(ApiErr::from(e).into());
        }
    }
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id, org_id) VALUES ($1::uuid, $2, $3::uuid)",
    )
    .bind(&user_id)
    .bind(role_id)
    .bind(&org_id)
    .execute(tx.conn())
    .await?;
    sqlx::query("UPDATE invites SET status = 'accepted', accepted_at = now(), accepted_user_id = $1::uuid WHERE id = $2::uuid").bind(&user_id).bind(&invite_id).execute(tx.conn()).await?;
    let dto = service::user_dto(state, tx, &user_id, false)
        .await?
        .ok_or_else(|| ApiErr::internal_logged("accept_invite", "user vanished"))?;
    let event = build_event(
        "user.created",
        &org_id,
        vec![
            ("userId", json!(user_id)),
            ("username", json!(dto.username)),
            ("displayName", json!(dto.display_name)),
            ("email", json!(dto.email)),
        ],
    );
    enqueue_event(tx, TOPIC_AUTH, &user_id, &event).await?;
    let pending = if identity.is_new {
        None
    } else {
        mfa::pending_for_new_membership(state, tx, &identity.id, &user_id, &org_id, &dto.roles)
            .await?
    };
    if let Some(p) = pending {
        let meta = context_meta(
            None,
            ctx.ip.as_deref(),
            ctx.user_agent.as_deref(),
            ctx.request_id.as_deref(),
            vec![],
        );
        write_audit(
            tx,
            &org_id,
            Some(&user_id),
            "invite.accepted",
            Some(&invite_id),
            Some(&meta),
        )
        .await?;
        return Ok(Accepted::Mfa(p, user_id));
    }
    let (session, raw, family_id) = service::build_session(state, tx, &user_id).await?;
    let meta = context_meta(
        Some(&family_id),
        ctx.ip.as_deref(),
        ctx.user_agent.as_deref(),
        ctx.request_id.as_deref(),
        vec![],
    );
    write_audit(
        tx,
        &org_id,
        Some(&user_id),
        "invite.accepted",
        Some(&invite_id),
        Some(&meta),
    )
    .await?;
    Ok(Accepted::Session(Box::new(session), raw, user_id))
}

pub async fn accept_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    uri: Uri,
    body: Bytes,
) -> ApiResult<Response> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let token = f.str_req("token", 1, 512);
    let password = f.str_req("password", 8, 256);
    let display_name = f.str_req("displayName", 1, 80);
    let username = f.str_req("username", 1, 50);
    f.finish()?;
    let (Some(token), Some(password), Some(display_name), Some(username)) =
        (token, password, display_name, username)
    else {
        return Err(ApiErr::internal());
    };
    let outcome: Result<Accepted, StepErr> = async {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let accepted = accept_invite_tx(
            &state,
            &mut tx,
            &token,
            &password,
            &display_name,
            &username,
            &ctx,
        )
        .await?;
        if !matches!(accepted, Accepted::Elsewhere(_)) {
            tx.commit().await.map_err(ApiErr::from)?;
        }
        Ok(accepted)
    }
    .await;
    match outcome {
        Err(e) => Err(e.resolve(&state).await),
        Ok(Accepted::Elsewhere(home)) => {
            let decision = routing::RouteDecision {
                route: Route::Redirect,
                home_site: Some(home.clone()),
                reason: String::new(),
            };
            let location = routing::enforce(
                &decision,
                &path_and_query(&uri),
                &state.settings.site_endpoint_map(),
                "this invite",
            )?
            .ok_or_else(ApiErr::internal)?;
            tracing::info!(home_site = %home, "invite_redirected");
            Ok(redirect_response(&location))
        }
        Ok(Accepted::Mfa(pending, user_id)) => {
            tracing::info!(user_id = %user_id, "invite_accepted_mfa_pending");
            Ok(Json(pending).into_response())
        }
        Ok(Accepted::Session(session, raw, user_id)) => {
            tracing::info!(user_id = %user_id, org_id = %session.user.org_id, "invite_accepted");
            let mut response = Json(&*session).into_response();
            set_cookie(&mut response, &refresh_cookie_value(&state, &raw));
            Ok(response)
        }
    }
}
