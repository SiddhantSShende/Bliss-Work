//! Service-to-service endpoints under `/internal/v1/billing` (`routes/internal.py`), called by auth-svc only.
//! Authenticated by this service's own `X-Internal-Token` (`BILLING_INTERNAL_TOKEN`), compared in constant time
//! and failing closed when unset (`bliss_internal_auth`), NEVER by JWT. The org/user come from the URL path,
//! not from verified claims: this is the trust boundary D-01 question 7 asks the owner to accept or replace; it
//! is reproduced unchanged here (an unset secret means every call is 401).
//!
//! Order of checks (FastAPI): body JSON decode and body validation (422) happen BEFORE the token check (401),
//! because the token is read inside the handler. Path ids are plain strings in legacy: a malformed uuid reaches
//! the driver and is a 500 (after the token check).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use serde_json::{Value, json};

use crate::commitment::{self, Commitment};
use crate::dto::{InitOrgRequest, MembershipRoleRequest};
use crate::error::{Fail, Res};
use crate::renewal;
use crate::routes::reject;
use crate::state::AppState;
use crate::store::org_scope;
use crate::validate::parse_body;

pub(crate) fn require_internal(headers: &HeaderMap, state: &AppState) -> Res<()> {
    let provided = headers
        .get("x-internal-token")
        .and_then(|v| v.to_str().ok());
    if bliss_internal_auth::matches(provided, &state.settings.internal_token) {
        Ok(())
    } else {
        Err(Fail::http(401, "invalid internal token"))
    }
}

/// `PUT /orgs/{org_id}/init`: called once by auth-svc right after an org is created; hands over `createdAt` (the
/// renewal anchor). Idempotent: a duplicate call never moves an already-set anchor.
pub async fn init_org_billing(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    body: Bytes,
) -> Res<Json<Value>> {
    let raw = parse_body(&headers, &body)?;
    let request = InitOrgRequest::parse(&raw).map_err(reject)?;
    require_internal(&headers, &state)?;

    let mut tx = state.store.begin(org_scope(&org_id)?).await?;
    renewal::ensure_org_billing_state(&mut tx, &org_id, request.year, request.month, request.day)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"ok": true})))
}

/// `POST /orgs/{org_id}/memberships/{user_id}`: may the org afford this member/role? 200 with the projection,
/// 400 unknown role, 402 not affordable (nothing written in either failure case).
pub async fn set_membership_commitment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((org_id, user_id)): Path<(String, String)>,
    body: Bytes,
) -> Res<Json<Value>> {
    let raw = parse_body(&headers, &body)?;
    let request = MembershipRoleRequest::parse(&raw).map_err(reject)?;
    require_internal(&headers, &state)?;

    let mut tx = state.store.begin(org_scope(&org_id)?).await?;
    match commitment::apply_membership_commitment(&mut tx, &org_id, &user_id, &request.role).await?
    {
        Commitment::UnknownRole => {
            tx.rollback().await?;
            Err(Fail::http(400, format!("unknown role: {}", request.role)))
        }
        Commitment::Unaffordable {
            projected_total,
            balance,
        } => {
            tx.rollback().await?;
            Err(Fail::http(
                402,
                format!("org requires {projected_total} credits/month, has {balance}"),
            ))
        }
        Commitment::Committed {
            projected_total,
            balance,
        } => {
            tx.commit().await?;
            Ok(Json(
                json!({"ok": true, "projectedTotal": projected_total, "balance": balance}),
            ))
        }
    }
}

/// `DELETE /orgs/{org_id}/memberships/{user_id}`: release the commitment (idempotent).
pub async fn release_membership_commitment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((org_id, user_id)): Path<(String, String)>,
) -> Res<Json<Value>> {
    require_internal(&headers, &state)?;
    let mut tx = state.store.begin(org_scope(&org_id)?).await?;
    commitment::release_membership_commitment(&mut tx, &org_id, &user_id).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok": true})))
}
