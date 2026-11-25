//! The two ways a `pending` purchase reaches a resolved outcome (`routes/purchase_resolution.py`).
//!
//! * `POST /purchases/{id}/retry`: a genuine retry (NEW order), gated on an AUTHORITATIVE server-side check that
//!   the current attempt can no longer succeed (`orders::attempt_cannot_succeed`), never on a client dismiss or
//!   an ambiguous timeout. Shares the advisory-lock order-creation state machine with `initiate_purchase`.
//! * `POST /purchases/{id}/confirm`: checkout-success confirmation. A valid checkout signature proves the
//!   Checkout response is authentic, NOT that a payment was captured, so credits are never granted on it alone:
//!   the authoritative payment is fetched from Razorpay and only then handed to the same centralized settlement
//!   function the webhook uses, under the same row lock and FINAL_STATUSES guard.
//!
//! Legacy error quirks kept: any Razorpay failure in `retry` and any non-`Api` failure in `confirm` (disabled
//! gateway, transport error, undecodable body) is an unhandled exception (500); only an HTTP >= 400 answer from
//! Razorpay in `confirm` degrades to "report the current unsettled state".
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method};
use serde_json::Value;

use crate::auth;
use crate::dto::{ConfirmRequest, PurchaseResponse};
use crate::error::{Fail, Res};
use crate::orders;
use crate::pyval::{paise_to_rupees_str, py_str};
use crate::razorpay::RzError;
use crate::routes::{purchase_response, reject};
use crate::settlement::{is_final, settle_purchase_success};
use crate::state::AppState;
use crate::store::attempts as attempts_db;
use crate::store::org_scope;
use crate::store::purchases;
use crate::validate::parse_body;

pub async fn retry_purchase(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(purchase_id): Path<String>,
) -> Res<Json<PurchaseResponse>> {
    let principal = auth::org_admin(&state, &headers, method.as_str()).await?;
    let scope = org_scope(&principal.org_id)?;

    let mut tx = state.store.begin(scope).await?;
    let Some(row) = purchases::fetch_for_org(&mut tx, &purchase_id, &principal.org_id).await?
    else {
        return Err(Fail::http(404, "purchase not found"));
    };
    if row.status != "pending" {
        return Err(Fail::http(409, "purchase is not retryable"));
    }
    let attempt = attempts_db::latest(&mut tx, &purchase_id).await?;
    tx.commit().await?;

    if let Some(a) = &attempt
        && a.status == "captured"
    {
        return Err(Fail::http(409, "purchase already captured"));
    }
    if let Some(a) = &attempt
        && let Some(order_id) = &a.gateway_order_id
        && a.status == "pending"
    {
        // Authoritative check: can this specific order still succeed? Never trust a client-reported dismiss.
        let payments = state.razorpay.list_order_payments(order_id).await?;
        if !orders::attempt_cannot_succeed(&payments) {
            return Err(Fail::http(
                409,
                "current attempt is not confirmed failed yet; cannot retry",
            ));
        }
    }
    // Remaining cases are all allowed: no attempt yet, an earlier create_order still ambiguous (the claim below
    // resolves it by its persisted receipt), or the attempt already `failed`.

    let Some(claim) = orders::claim_order_lock(&state.store, scope, &purchase_id).await? else {
        return Err(Fail::http(
            409,
            "a retry is already in progress for this purchase",
        ));
    };
    let outcome = retry_locked(&state, scope, &principal.org_id, &purchase_id, attempt).await;
    claim.release().await;
    outcome
}

async fn retry_locked(
    state: &AppState,
    scope: crate::store::Scope,
    org_id: &str,
    purchase_id: &str,
    attempt: Option<attempts_db::AttemptRow>,
) -> Res<Json<PurchaseResponse>> {
    // Short dedicated transaction: re-verify nothing changed since the pre-check and supersede the old attempt;
    // closed BEFORE any network call.
    let mut tx = state.store.begin(scope).await?;
    let row = purchases::fetch_for_org(&mut tx, purchase_id, org_id).await?;
    let Some(row) = row.filter(|r| r.status == "pending") else {
        return Err(Fail::http(409, "purchase is no longer retryable"));
    };
    let current = attempts_db::latest(&mut tx, purchase_id).await?;
    let changed = match (&attempt, &current) {
        (None, None) => false,
        (Some(a), Some(c)) => a.id != c.id,
        _ => true,
    };
    if changed {
        return Err(Fail::http(409, "a different retry already completed"));
    }
    // Only supersede a RESOLVED, confirmed-terminal attempt; an ambiguous one (no order id) is left for
    // create_or_recover_order to find and reuse.
    if let Some(a) = &attempt
        && a.gateway_order_id.is_some()
        && a.status != "captured"
    {
        attempts_db::supersede(&mut tx, &a.id).await?;
    }
    tx.commit().await?;
    let amount_paise = row.order_amount_paise();

    // No ordinary transaction is open here: only the advisory-lock transaction (no row, no table) spans the call.
    let gateway_order_id = orders::create_or_recover_order(
        &state.store,
        scope,
        &state.razorpay,
        purchase_id,
        amount_paise,
    )
    .await?;
    if gateway_order_id.is_none() {
        return Err(Fail::http(
            503,
            "gateway timeout; retry status unconfirmed, check back before retrying again",
        ));
    }

    let mut tx = state.store.begin(scope).await?;
    let refreshed = purchases::fetch_by_id(&mut tx, purchase_id).await?;
    tx.commit().await?;
    let refreshed = refreshed.ok_or_else(|| Fail::unexpected("purchase vanished after retry"))?;
    Ok(Json(purchase_response(&state.settings, &refreshed)))
}

pub async fn confirm_purchase(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(purchase_id): Path<String>,
    body: Bytes,
) -> Res<Json<PurchaseResponse>> {
    let raw = parse_body(&headers, &body)?;
    let principal = auth::org_admin(&state, &headers, method.as_str()).await?;
    let request = ConfirmRequest::parse(&raw).map_err(reject)?;
    let scope = org_scope(&principal.org_id)?;

    let mut tx = state.store.begin(scope).await?;
    let row = purchases::fetch_for_org(&mut tx, &purchase_id, &principal.org_id).await?;
    tx.commit().await?;
    let Some(row) = row else {
        return Err(Fail::http(404, "purchase not found"));
    };

    if is_final(&row.status) {
        return Ok(Json(purchase_response(&state.settings, &row)));
    }

    // The signature is checked against the order id THIS SERVER stored, never the client-supplied one.
    if Some(request.razorpay_order_id.as_str()) != row.gateway_order_id.as_deref() {
        return Err(Fail::http(
            409,
            "order id does not match this purchase's current attempt",
        ));
    }
    let Some(order_id) = row.gateway_order_id.clone() else {
        return Err(Fail::http(
            409,
            "order id does not match this purchase's current attempt",
        ));
    };
    if !state.razorpay.verify_checkout_signature(
        &order_id,
        &request.razorpay_payment_id,
        &request.razorpay_signature,
    ) {
        return Err(Fail::http(401, "invalid checkout signature"));
    }

    let payment = match state
        .razorpay
        .get_payment(&request.razorpay_payment_id)
        .await
    {
        Ok(payment) => payment,
        // Can't confirm right now; the webhook or reconciliation will catch it. Report the unsettled state.
        Err(RzError::Api { .. }) => return Ok(Json(purchase_response(&state.settings, &row))),
        Err(other) => return Err(other.into()),
    };

    let same_order = payment.get("order_id").and_then(Value::as_str) == Some(order_id.as_str());
    let captured = payment.get("status").and_then(Value::as_str) == Some("captured");
    if !same_order || !captured {
        // Not captured (yet): the frontend keeps polling; never settle on an authorization.
        return Ok(Json(purchase_response(&state.settings, &row)));
    }

    let mut tx = state.store.begin(scope).await?;
    let Some(locked) = purchases::lock_by_id(&mut tx, &purchase_id).await? else {
        return Err(Fail::http(404, "purchase not found"));
    };
    if is_final(&locked.status) {
        tx.commit().await?;
        return Ok(Json(purchase_response(&state.settings, &locked)));
    }

    let paid_amount = payment
        .get("amount")
        .and_then(paise_to_rupees_str)
        .ok_or_else(|| Fail::unexpected("razorpay payment has no usable amount"))?;
    let payment_id = payment
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| Fail::unexpected("razorpay payment has no id"))?
        .to_owned();
    let paid_currency = match payment.get("currency") {
        None | Some(Value::Null) => None,
        Some(v) => Some(py_str(v)),
    };
    match settle_purchase_success(
        &mut tx,
        &locked,
        Some(&payment_id),
        Some(&paid_amount),
        paid_currency.as_deref(),
        "checkout_confirm",
    )
    .await
    {
        Ok(_) => {}
        Err(Fail::Mismatch(_)) => {
            tx.commit().await?;
            return Ok(Json(purchase_response(&state.settings, &locked)));
        }
        Err(other) => return Err(other),
    }
    attempts_db::mark_captured(&mut tx, &order_id).await?;
    tx.commit().await?;

    let mut tx = state.store.begin(scope).await?;
    let refreshed = purchases::fetch_by_id(&mut tx, &purchase_id).await?;
    tx.commit().await?;
    let refreshed =
        refreshed.ok_or_else(|| Fail::unexpected("purchase vanished after settlement"))?;
    Ok(Json(purchase_response(&state.settings, &refreshed)))
}
