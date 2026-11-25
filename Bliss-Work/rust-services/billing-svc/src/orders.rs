//! Razorpay order creation for credit purchases: the advisory-lock-guarded, 3-phase, durable-receipt state
//! machine (port of `app/purchase_order_orchestration.py`) plus the pure attempt rules of
//! `app/purchase_attempts.py`.
//!
//! * Phase 1 (own short transaction, COMMITTED before any network call): find an existing ambiguous attempt
//!   (order id still unknown) to REUSE its persisted receipt, or persist a new attempt + receipt.
//! * Phase 2 (NO transaction open): `create_order`; on a duplicate-receipt rejection or an ambiguous transport
//!   error look the order up by the SAME receipt (`find_order_by_receipt`); a connect error means the request
//!   never left, so nothing to recover. Anything unresolved returns `None` and leaves the durable attempt for a
//!   later call or the reconciliation job to resolve with the same receipt.
//! * Phase 3 (fresh short transaction): record the order id on the attempt, and on the purchase ONLY if it is
//!   still `pending` (a webhook may have settled it via another attempt meanwhile).
//! * The whole window is serialized per purchase by [`OrderLock`] (`purchase_order:{id}`); see its docs for the
//!   session-lock -> transaction-lock equivalence.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{Fail, Res};
use crate::log_event;
use crate::razorpay::{Razorpay, RzError, is_duplicate_receipt_error};
use crate::store::attempts as attempts_db;
use crate::store::purchases::{self, PurchaseRow};
use crate::store::{OrderLock, Scope, Store};

/// `attempt_cannot_succeed`: authoritative "this order can never capture; a NEW order is required and safe".
/// `failed` and `refunded` are both terminal for RETRY AUTHORIZATION; `created`/`authorized`/`captured` never
/// are, whatever else is listed. An empty list is NOT terminal.
pub fn attempt_cannot_succeed(payments: &[Value]) -> bool {
    if payments.is_empty() {
        return false;
    }
    let status_of = |p: &Value| p.get("status").and_then(Value::as_str).map(str::to_owned);
    if payments.iter().any(|p| {
        matches!(
            status_of(p).as_deref(),
            Some("created" | "authorized" | "captured")
        )
    }) {
        return false;
    }
    payments
        .iter()
        .all(|p| matches!(status_of(p).as_deref(), Some("failed" | "refunded")))
}

/// `log_double_capture`: a SECOND order reported captured after the purchase settled from a different one (the
/// customer was really charged twice). Never grants again; surfaced at ERROR for a human refund.
pub fn log_double_capture(purchase_id: &str, settled_order_id: &str, duplicate_order_id: &str) {
    log_event!(
        error,
        "purchase_double_capture_detected",
        purchase_id = purchase_id,
        settled_order_id = settled_order_id,
        duplicate_order_id = duplicate_order_id
    );
}

/// `_claim_order_lock` (non-blocking).
pub async fn claim_order_lock(
    store: &Store,
    scope: Scope,
    purchase_id: &str,
) -> Res<Option<OrderLock>> {
    Ok(OrderLock::try_acquire(store, scope, &format!("purchase_order:{purchase_id}")).await?)
}

/// Phase 1.
async fn persist_pending_attempt(
    store: &Store,
    scope: Scope,
    purchase_id: &str,
) -> Res<(String, String)> {
    let mut tx = store.begin(scope).await?;
    let (attempt_id, receipt) = match attempts_db::find_ambiguous(&mut tx, purchase_id).await? {
        Some(ambiguous) => (
            ambiguous.id,
            ambiguous
                .pending_receipt
                .ok_or_else(|| Fail::unexpected("ambiguous attempt has no receipt"))?,
        ),
        None => {
            let attempt_id = Uuid::now_v7();
            let receipt = Uuid::now_v7().to_string();
            attempts_db::insert_pending(&mut tx, attempt_id, purchase_id, &receipt).await?;
            (attempt_id.to_string(), receipt)
        }
    };
    // Durable BEFORE the network call.
    tx.commit().await?;
    Ok((attempt_id, receipt))
}

/// Phase 2: no database connection is held here. `Ok(None)` = still unresolved.
async fn call_razorpay_for_order(
    rz: &Razorpay,
    purchase_id: &str,
    amount_paise: i64,
    receipt: &str,
) -> Res<Option<Value>> {
    match rz
        .create_order(
            amount_paise,
            receipt,
            Some(json!({"purchase_id": purchase_id})),
        )
        .await
    {
        Ok(order) => Ok(Some(order)),
        Err(RzError::Api { status, body }) => {
            if is_duplicate_receipt_error(status, &body) {
                // Razorpay itself confirms an order for this receipt exists: recover it.
                log_event!(
                    info,
                    "razorpay_receipt_already_used_recovering",
                    purchase_id = purchase_id,
                    receipt = receipt
                );
                Ok(rz.find_order_by_receipt(receipt).await.ok().flatten())
            } else {
                log_event!(
                    warn,
                    "razorpay_create_order_failed",
                    purchase_id = purchase_id,
                    receipt = receipt,
                    status_code = status
                );
                Ok(None)
            }
        }
        Err(RzError::Connect(_)) => {
            // Definite pre-request failure: nothing to recover; the same receipt is safe to retry later.
            log_event!(
                warn,
                "razorpay_create_order_connect_error",
                purchase_id = purchase_id,
                receipt = receipt,
                error = "ConnectError"
            );
            Ok(None)
        }
        Err(RzError::Transport(_)) => {
            // Ambiguous (e.g. read timeout): Razorpay may have processed it. Recover by receipt.
            log_event!(
                warn,
                "razorpay_create_order_network_error",
                purchase_id = purchase_id,
                receipt = receipt,
                error = "HTTPError"
            );
            Ok(rz.find_order_by_receipt(receipt).await.ok().flatten())
        }
        // Disabled / undecodable body: legacy lets these escape (500).
        Err(other) => Err(other.into()),
    }
}

fn order_id_of(order: &Value) -> Res<String> {
    match order.get("id") {
        Some(Value::String(id)) => Ok(id.clone()),
        _ => Err(Fail::unexpected("razorpay order response has no string id")),
    }
}

/// Phase 3.
async fn persist_order_result(
    store: &Store,
    scope: Scope,
    purchase_id: &str,
    attempt_id: &str,
    gateway_order_id: &str,
) -> Res<()> {
    let mut tx = store.begin(scope).await?;
    attempts_db::resolve_order_id(&mut tx, attempt_id, gateway_order_id).await?;
    let row = purchases::fetch_by_id(&mut tx, purchase_id).await?;
    if let Some(row) = row
        && row.status == "pending"
    {
        purchases::set_gateway_order_id(&mut tx, purchase_id, gateway_order_id).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// `_create_or_recover_order`: MUST be called while holding the purchase's [`OrderLock`] and with no ordinary
/// transaction open. Returns the resolved Razorpay order id, or `None` if still unresolved (state is then left
/// exactly as it is, the persisted receipt reused by the next call).
pub async fn create_or_recover_order(
    store: &Store,
    scope: Scope,
    rz: &Razorpay,
    purchase_id: &str,
    amount_paise: i64,
) -> Res<Option<String>> {
    let (attempt_id, receipt) = persist_pending_attempt(store, scope, purchase_id).await?;
    let Some(order) = call_razorpay_for_order(rz, purchase_id, amount_paise, &receipt).await?
    else {
        return Ok(None);
    };
    let gateway_order_id = order_id_of(&order)?;
    persist_order_result(store, scope, purchase_id, &attempt_id, &gateway_order_id).await?;
    Ok(Some(gateway_order_id))
}

fn has_order_id(row: &PurchaseRow) -> bool {
    row.gateway_order_id
        .as_deref()
        .is_some_and(|s| !s.is_empty())
}

async fn fetch_fresh(store: &Store, scope: Scope, purchase_id: &str) -> Res<Option<PurchaseRow>> {
    let mut tx = store.begin(scope).await?;
    let row = purchases::fetch_by_id(&mut tx, purchase_id).await?;
    tx.commit().await?;
    Ok(row)
}

/// `_try_create_first_order`: create the FIRST (and only automatic) order for a pending purchase if none has been
/// created/recovered yet. Safe to call repeatedly: once an order id is set this is a no-op, so replaying the same
/// Idempotency-Key never creates a second order. A genuine second attempt is the retry endpoint's job.
pub async fn try_create_first_order(
    store: &Store,
    scope: Scope,
    rz: &Razorpay,
    row: PurchaseRow,
) -> Res<PurchaseRow> {
    if !rz.ready() || row.status != "pending" || has_order_id(&row) {
        return Ok(row);
    }
    let Some(claim) = claim_order_lock(store, scope, &row.id).await? else {
        // Another request is creating/recovering this order: never race it.
        return Ok(row);
    };
    let outcome = async {
        let fresh = fetch_fresh(store, scope, &row.id).await?;
        match fresh {
            None => return Ok(row.clone()),
            Some(f) if f.status != "pending" || has_order_id(&f) => return Ok(f),
            Some(f) => {
                create_or_recover_order(store, scope, rz, &row.id, f.order_amount_paise()).await?;
            }
        }
        let refreshed = fetch_fresh(store, scope, &row.id).await?;
        Ok::<PurchaseRow, Fail>(refreshed.unwrap_or_else(|| row.clone()))
    }
    .await;
    claim.release().await;
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(status: &str) -> Value {
        json!({"status": status})
    }

    #[test]
    fn retry_authorization_needs_only_failed_or_refunded_evidence() {
        assert!(!attempt_cannot_succeed(&[]));
        assert!(attempt_cannot_succeed(&[p("failed")]));
        assert!(attempt_cannot_succeed(&[p("failed"), p("refunded")]));
        assert!(!attempt_cannot_succeed(&[p("failed"), p("authorized")]));
        assert!(!attempt_cannot_succeed(&[p("captured")]));
        assert!(!attempt_cannot_succeed(&[p("created")]));
        assert!(!attempt_cannot_succeed(&[
            p("failed"),
            json!({"status": "weird"})
        ]));
        assert!(!attempt_cannot_succeed(&[json!({})]));
    }
}
