//! Support donations (`routes/donations.py`, `routes/donation_confirmation.py`, `donation_queries.py`). Donations
//! share the Razorpay gateway but create no `credit_purchases` row and grant no credits. Any authenticated
//! member may donate; rows are scoped by (org, user).
//!
//! * Idempotency: `Idempotency-Key` unique per (org, user); insert `ON CONFLICT DO NOTHING` + re-read. The row
//!   (and its FX-derived INR amount) is committed before the Razorpay call, so a gateway failure leaves a
//!   recoverable `pending` row; replaying the key retries only order creation, never re-prices.
//! * Order creation is serialized per donation by `OrderLock` (`donation_order:{id}`, a different key space
//!   from purchases) and recovers ambiguous outcomes by the SAME persisted receipt (`donation_{id}`).
//! * A definite, non-ambiguous Razorpay error is reported with Razorpay's own status and
//!   `donation gateway error`; with the gateway disabled, `create_order` raises and legacy lets it escape (500).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth;
use crate::dec::Dec;
use crate::dto::{ConfirmRequest, DonationRequest, DonationResponse};
use crate::error::{Fail, Res};
use crate::log_event;
use crate::pricing::round_paise;
use crate::razorpay::{RzError, is_duplicate_receipt_error};
use crate::routes::{donation_response, idempotency_key, reject};
use crate::state::AppState;
use crate::store::donations::{self, DonationRow, NewDonation};
use crate::store::{OrderLock, Scope, org_scope};
use crate::validate::parse_body;

/// `_create_or_recover_order(donation)`: holds NO database connection across the Razorpay call(s).
async fn create_or_recover_order(state: &AppState, donation: &DonationRow) -> Res<Option<Value>> {
    let notes = json!({"donation_id": donation.id});
    match state
        .razorpay
        .create_order(donation.amount_inr_paise, &donation.receipt, Some(notes))
        .await
    {
        Ok(order) => Ok(Some(order)),
        Err(RzError::Api { status, body }) => {
            if is_duplicate_receipt_error(status, &body) {
                log_event!(
                    info,
                    "razorpay_donation_receipt_already_used_recovering",
                    donation_id = donation.id
                );
                Ok(state
                    .razorpay
                    .find_order_by_receipt(&donation.receipt)
                    .await
                    .ok()
                    .flatten())
            } else {
                // Definite, non-ambiguous gateway error: nothing was created remotely; the caller sees it now.
                Err(Fail::http(status, "donation gateway error"))
            }
        }
        Err(RzError::Connect(_)) => {
            log_event!(
                warn,
                "razorpay_donation_create_order_connect_error",
                donation_id = donation.id,
                error = "ConnectError"
            );
            Ok(None)
        }
        Err(RzError::Transport(_)) => {
            log_event!(
                warn,
                "razorpay_donation_create_order_network_error",
                donation_id = donation.id,
                error = "HTTPError"
            );
            Ok(state
                .razorpay
                .find_order_by_receipt(&donation.receipt)
                .await
                .ok()
                .flatten())
        }
        Err(other) => Err(other.into()),
    }
}

async fn fetch_donation(
    state: &AppState,
    scope: Scope,
    id: &str,
    user: &str,
    org: &str,
) -> Res<Option<DonationRow>> {
    let mut tx = state.store.begin(scope).await?;
    let row = donations::fetch(&mut tx, id, user, org).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn initiate_donation(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Res<(StatusCode, Json<DonationResponse>)> {
    let raw = parse_body(&headers, &body)?;
    let principal = auth::principal(&state, &headers, method.as_str()).await?;
    let request = DonationRequest::parse(&raw).map_err(reject)?;
    let key = idempotency_key(&headers);
    let (org, user) = (principal.org_id.as_str(), principal.user_id.as_str());
    let scope = org_scope(org)?;

    let mut tx = state.store.begin(scope).await?;
    let mut donation = match donations::existing_by_key(&mut tx, org, user, &key).await? {
        Some(existing) => {
            tx.commit().await?;
            existing
        }
        None => {
            let (rate, _source, _quoted_at) = state.fx.get_usd_rate(&mut tx, "INR").await?;
            let rate_dec = Dec::from_float_repr(rate)
                .ok_or_else(|| Fail::Fx("fx rate is not finite".to_owned()))?;
            let overflow = || Fail::unexpected("decimal arithmetic out of range");
            let rupees = round_paise(request.amount_usd.mul(rate_dec).ok_or_else(overflow)?)?;
            let paise = rupees
                .times_100()
                .and_then(Dec::to_integral_half_up)
                .and_then(|n| i64::try_from(n).ok())
                .ok_or_else(overflow)?;
            let donation_id = Uuid::now_v7();
            let new = NewDonation {
                id: donation_id,
                user_id: user.to_owned(),
                org_id: org.to_owned(),
                amount_usd: request.amount_usd.to_python_string(),
                amount_inr_paise: paise,
                fx_rate: bliss_observability::python_float_repr(rate),
                idempotency_key: key.clone(),
                receipt: format!("donation_{donation_id}"),
            };
            let inserted = donations::insert_pending(&mut tx, &new).await?;
            tx.commit().await?;
            match inserted {
                Some(row) => row,
                None => {
                    // Another request won the race on the same idempotency key.
                    let mut reread = state.store.begin(scope).await?;
                    let existing = donations::existing_by_key(&mut reread, org, user, &key).await?;
                    reread.commit().await?;
                    existing
                        .ok_or_else(|| Fail::http(409, "idempotent donation conflict; retry"))?
                }
            }
        }
    };

    if donation.status == "pending" && donation.gateway_order_id.is_none() {
        let lock_key = format!("donation_order:{}", donation.id);
        let Some(claim) = OrderLock::try_acquire(&state.store, scope, &lock_key).await? else {
            // Another request is creating/recovering this order: never race it; return the row as-is.
            return Ok((
                StatusCode::CREATED,
                Json(donation_response(&state.settings, &donation)),
            ));
        };
        let outcome = async {
            // Re-check under the lock: another request may have resolved the order while we waited.
            if let Some(fresh) = fetch_donation(&state, scope, &donation.id, user, org).await? {
                donation = fresh;
            }
            if donation.status == "pending"
                && donation.gateway_order_id.is_none()
                && let Some(order) = create_or_recover_order(&state, &donation).await?
            {
                let order_id = order
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Fail::unexpected("razorpay order response has no string id"))?
                    .to_owned();
                let mut tx = state.store.begin(scope).await?;
                donations::set_gateway_order_id_if_null(&mut tx, &donation.id, &order_id).await?;
                tx.commit().await?;
                donation = fetch_donation(&state, scope, &donation.id, user, org)
                    .await?
                    .ok_or_else(|| Fail::unexpected("donation vanished after order creation"))?;
            }
            Ok::<(), Fail>(())
        }
        .await;
        claim.release().await;
        outcome?;
    }

    Ok((
        StatusCode::CREATED,
        Json(donation_response(&state.settings, &donation)),
    ))
}

pub async fn get_donation(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(donation_id): Path<String>,
) -> Res<Json<DonationResponse>> {
    let principal = auth::principal(&state, &headers, method.as_str()).await?;
    let scope = org_scope(&principal.org_id)?;
    match fetch_donation(
        &state,
        scope,
        &donation_id,
        &principal.user_id,
        &principal.org_id,
    )
    .await?
    {
        Some(row) => Ok(Json(donation_response(&state.settings, &row))),
        None => Err(Fail::http(404, "donation not found")),
    }
}

pub async fn confirm_donation(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(donation_id): Path<String>,
    body: Bytes,
) -> Res<Json<DonationResponse>> {
    let raw = parse_body(&headers, &body)?;
    let principal = auth::principal(&state, &headers, method.as_str()).await?;
    let request = ConfirmRequest::parse(&raw).map_err(reject)?;
    let (org, user) = (principal.org_id.as_str(), principal.user_id.as_str());
    let scope = org_scope(org)?;

    let Some(row) = fetch_donation(&state, scope, &donation_id, user, org).await? else {
        return Err(Fail::http(404, "donation not found"));
    };
    if row.status == "completed" {
        return Ok(Json(donation_response(&state.settings, &row)));
    }
    if Some(request.razorpay_order_id.as_str()) != row.gateway_order_id.as_deref() {
        return Err(Fail::http(409, "order id does not match this donation"));
    }
    let Some(order_id) = row.gateway_order_id.clone() else {
        return Err(Fail::http(409, "order id does not match this donation"));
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
        Ok(p) => p,
        Err(error) if error.is_httpx_error() || matches!(error, RzError::Api { .. }) => {
            log_event!(
                warn,
                "razorpay_donation_confirmation_failed",
                donation_id = donation_id,
                error = "HTTPError"
            );
            return Err(Fail::http(503, "could not verify donation payment yet"));
        }
        Err(other) => return Err(other.into()),
    };
    let str_of = |key: &str| payment.get(key).and_then(Value::as_str).map(str::to_owned);
    if str_of("id").as_deref() != Some(request.razorpay_payment_id.as_str())
        || str_of("order_id").as_deref() != Some(order_id.as_str())
    {
        return Err(Fail::http(409, "payment does not match this donation"));
    }
    if str_of("status").as_deref() != Some("captured") {
        if str_of("status").as_deref() == Some("failed") {
            let mut tx = state.store.begin(scope).await?;
            donations::mark_failed_if_pending(&mut tx, &donation_id).await?;
            tx.commit().await?;
            let refreshed = fetch_donation(&state, scope, &donation_id, user, org)
                .await?
                .ok_or_else(|| Fail::unexpected("donation vanished"))?;
            return Ok(Json(donation_response(&state.settings, &refreshed)));
        }
        return Ok(Json(donation_response(&state.settings, &row)));
    }
    if !crate::routes::webhook::json_eq_i64(payment.get("amount"), row.amount_inr_paise)
        || str_of("currency").as_deref() != Some("INR")
    {
        log_event!(
            error,
            "razorpay_donation_amount_mismatch",
            donation_id = donation_id
        );
        return Err(Fail::http(
            409,
            "payment amount does not match this donation",
        ));
    }

    let mut tx = state.store.begin(scope).await?;
    let Some(locked) = donations::lock_by_id(&mut tx, &donation_id).await? else {
        return Err(Fail::http(404, "donation not found"));
    };
    if locked.status != "completed" {
        donations::mark_completed(&mut tx, &donation_id, &request.razorpay_payment_id).await?;
    }
    tx.commit().await?;
    let mut tx = state.store.begin(scope).await?;
    let refreshed = donations::fetch_by_id(&mut tx, &donation_id).await?;
    tx.commit().await?;
    let refreshed = refreshed.ok_or_else(|| Fail::unexpected("donation vanished"))?;
    Ok(Json(donation_response(&state.settings, &refreshed)))
}
