//! Request authentication and authorization dependencies (port of `app/auth.py` and `app/platform_authz.py`).
//!
//! * `principal`: bearer JWT via `bliss_auth::Authenticator` (EdDSA, JWKS cache, issuer check, `sub`/`org_id`
//!   required, stale-authorization guard) with legacy's exact `401/403/503` details. No audience is checked
//!   (legacy passes none).
//! * `org_admin`: `org_admin` in the token's roles, else `403 org_admin role required`.
//! * `platform_operator`: a row in `platform_operators` for the caller's user id (NOT a JWT role), else
//!   `403 platform operator role required`.
//!
//! These run AFTER the body has been JSON-decoded and BEFORE field validation, as FastAPI dependencies do.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::http::HeaderMap;
use bliss_auth::authenticate::Principal;
use bliss_error::request_id;

use crate::error::{Fail, Res};
use crate::log_event;
use crate::state::AppState;
use crate::store::catalog;
use crate::store::org_scope;

/// `require_principal` / `verify_bearer(authorization, request.method)`.
pub async fn principal(state: &AppState, headers: &HeaderMap, method: &str) -> Res<Principal> {
    let authorization = headers.get("authorization").and_then(|v| v.to_str().ok());
    let rid = request_id::current();
    let rid = if rid.is_empty() { None } else { Some(rid) };
    state
        .auth
        .verify_bearer(authorization, method, rid.as_deref())
        .await
        .map_err(|failure| {
            log_event!(
                warn,
                "authentication_rejected",
                reason = failure.reason,
                status = failure.status
            );
            Fail::http(failure.status, failure.detail)
        })
}

/// `require_org_admin`.
pub async fn org_admin(state: &AppState, headers: &HeaderMap, method: &str) -> Res<Principal> {
    let principal = principal(state, headers, method).await?;
    if !principal.roles.iter().any(|r| r == "org_admin") {
        return Err(Fail::http(403, "org_admin role required"));
    }
    Ok(principal)
}

/// `require_platform_operator`.
pub async fn platform_operator(
    state: &AppState,
    headers: &HeaderMap,
    method: &str,
) -> Res<Principal> {
    let principal = principal(state, headers, method).await?;
    // D-01 class G lookup, run in the caller's org scope (no tenant column is read).
    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let operator = catalog::is_platform_operator(&mut tx, &principal.user_id).await?;
    tx.commit().await?;
    if !operator {
        return Err(Fail::http(403, "platform operator role required"));
    }
    Ok(principal)
}
