//! `routes/sessions.py`: list and revoke one's own sessions (a session = a refresh-token family).
//!
//! * `GET /auth/sessions`: the caller's active sessions in the CURRENT membership, newest-active first; `device` and
//!   `approxLocation` are the coarsened presentation (never the raw user agent / IP); no `isCurrent` (the client compares its own
//!   `sid` claim).
//! * `DELETE /auth/sessions/{family_id}`: 204, or 404 `session not found` whether the family belongs to someone else or does not
//!   exist (IDOR-safe). Revokes the family and bumps the authorization version; the `session.revoked` event lets ws-gateway close
//!   the live socket.
//! * `POST /auth/sessions/revoke-others`: body `{"currentSessionId": <uuid>|null}` (max 64 chars; a non-UUID is 400
//!   `currentSessionId must be a valid uuid`); returns the revoked family ids.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};

use crate::dbx;
use crate::error::{ApiErr, ApiResult};
use crate::security::{Authed, RequestCtx, enforce_origin};
use crate::service;
use crate::session_events::{device_label, ip_prefix, session_origins, session_revoked};
use crate::state::AppState;
use crate::validate::Fields;

pub async fn list_sessions(
    State(state): State<AppState>,
    Authed(p): Authed,
) -> ApiResult<Json<Vec<Value>>> {
    // `refresh_tokens` has no RLS and is keyed by the membership id, so no org scope is needed for the listing itself.
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let families = service::list_active_sessions(&mut tx, &p.user_id).await?;
    if families.is_empty() {
        tx.commit().await?;
        return Ok(Json(Vec::new()));
    }
    let ids: Vec<String> = families.iter().map(|f| f.family_id.clone()).collect();
    let origins = session_origins(&mut tx, &p.org_id, &ids).await?;
    tx.commit().await?;
    let out = families
        .iter()
        .map(|f| {
            let (ip, ua) = origins.get(&f.family_id).cloned().unwrap_or((None, None));
            json!({
                "id": f.family_id,
                "createdAt": f.created_at,
                "lastSeenAt": f.last_seen_at,
                "device": device_label(ua.as_deref()),
                "approxLocation": ip_prefix(ip.as_deref()),
            })
        })
        .collect();
    Ok(Json(out))
}

pub async fn revoke_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    Authed(p): Authed,
    Path(family_id): Path<String>,
) -> ApiResult<StatusCode> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    // `family_id` is a raw `str` handed to a uuid column in legacy: malformed -> 400 `invalid request`.
    dbx::parse_uuid(&family_id)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let revoked = service::revoke_family_by_id(&mut tx, &p.user_id, &family_id).await?;
    if revoked {
        session_revoked(
            &mut tx, &p.org_id, &p.user_id, &family_id, &p.user_id, "self", &ctx,
        )
        .await?;
    }
    tx.commit().await?;
    if !revoked {
        return Err(ApiErr::not_found("session not found"));
    }
    tracing::info!(user_id = %p.user_id, family_id = %family_id, by = "self", "session_revoked");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn revoke_other_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    Authed(p): Authed,
    body: Bytes,
) -> ApiResult<Json<Vec<String>>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    // The body is required (`body: RevokeOtherSessionsRequest`); an empty object is fine.
    let mut f = Fields::parse(&body)?;
    let current = f.str_opt("currentSessionId", 0, 64);
    f.finish()?;
    let keep = match current {
        Some(raw) => Some(
            uuid::Uuid::parse_str(&raw)
                .map_err(|_| ApiErr::bad_request("currentSessionId must be a valid uuid"))?
                .hyphenated()
                .to_string(),
        ),
        None => None,
    };
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let revoked = service::revoke_other_sessions(&mut tx, &p.user_id, keep.as_deref()).await?;
    for family in &revoked {
        session_revoked(
            &mut tx, &p.org_id, &p.user_id, family, &p.user_id, "self", &ctx,
        )
        .await?;
    }
    tx.commit().await?;
    tracing::info!(user_id = %p.user_id, count = revoked.len(), kept = ?keep, "sessions_revoked_bulk");
    Ok(Json(revoked))
}
