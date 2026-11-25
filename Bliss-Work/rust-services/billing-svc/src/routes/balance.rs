//! `GET /api/v1/billing/balance`, `/ledger`, `/balance/reconcile` (`routes/balance.py`). Org-scoped: always the
//! caller's own org from the verified token, never a client-supplied id.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Uri};

use crate::auth;
use crate::dto::{BalanceResponse, LedgerEntryDto, ReconcileResponse};
use crate::error::Res;
use crate::ledger;
use crate::routes::reject;
use crate::state::AppState;
use crate::store::ledger as db;
use crate::store::org_scope;
use crate::validate::{IntBounds, last_param, query_int, query_pairs};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

pub async fn get_balance(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
) -> Res<Json<BalanceResponse>> {
    let principal = auth::principal(&state, &headers, method.as_str()).await?;
    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let balance = db::get_balance(&mut tx, &principal.org_id).await?;
    tx.commit().await?;
    Ok(Json(BalanceResponse {
        org_id: principal.org_id,
        balance,
    }))
}

pub async fn list_ledger(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
) -> Res<Json<Vec<LedgerEntryDto>>> {
    let principal = auth::principal(&state, &headers, method.as_str()).await?;
    let pairs = query_pairs(uri.query());
    let limit = query_int(
        last_param(&pairs, "limit"),
        "limit",
        DEFAULT_LIMIT,
        IntBounds::ge_le(1, MAX_LIMIT),
    )
    .map_err(|e| reject(vec![e]))?;
    // `if before:` (empty string is no cursor)
    let before = last_param(&pairs, "before").filter(|b| !b.is_empty());

    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let rows = db::list_ledger(&mut tx, &principal.org_id, limit, before).await?;
    tx.commit().await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| LedgerEntryDto {
                id: r.id,
                delta: r.delta,
                balance_after: r.balance_after,
                reason: r.reason,
                reference_type: r.reference_type,
                reference_id: r.reference_id,
                created_at: r.created_at.isoformat(),
            })
            .collect(),
    ))
}

/// Diagnostic only: reports a mismatch between the stored balance and the ledger sum, never corrects one.
pub async fn reconcile(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
) -> Res<Json<ReconcileResponse>> {
    let principal = auth::org_admin(&state, &headers, method.as_str()).await?;
    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let result = ledger::reconcile_balance(&mut tx, &principal.org_id).await?;
    tx.commit().await?;
    Ok(Json(ReconcileResponse {
        org_id: result.org_id,
        stored_balance: result.stored_balance,
        computed_balance: result.computed_balance,
        matches: result.matches,
    }))
}
