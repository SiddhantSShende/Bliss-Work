//! Credit-purchase quote, initiation and lookup (`routes/purchases.py`). All `org_admin`-gated.
//!
//! Pricing is computed ENTIRELY server-side (`pricing::compute_quote`); the org comes from the token, never the
//! body. Idempotency: `Idempotency-Key` is unique per org; the insert is `ON CONFLICT DO NOTHING` + re-read, so
//! concurrent requests with one key get the SAME row. The purchase row is committed BEFORE the Razorpay call, so
//! a gateway timeout leaves a recoverable `pending` row; `initiate_purchase` creates at most ONE order.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use uuid::Uuid;

use crate::auth;
use crate::dto::{CreditsRequest, PurchaseResponse, QuoteResponse};
use crate::error::{Fail, Res};
use crate::orders;
use crate::pricing::{self, Quote};
use crate::routes::{idempotency_key, purchase_response, reject};
use crate::state::AppState;
use crate::store::org_scope;
use crate::store::purchases::{self, NewPurchase};
use crate::validate::parse_body;

fn first_purchase_error(min_credits: i64) -> Fail {
    Fail::http(
        422,
        format!("first purchase must be at least {min_credits} credits"),
    )
}

pub async fn quote_purchase(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Res<Json<QuoteResponse>> {
    let raw = parse_body(&headers, &body)?;
    let principal = auth::org_admin(&state, &headers, method.as_str()).await?;
    let request = CreditsRequest::parse(&raw).map_err(reject)?;

    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let min_credits = pricing::first_purchase_min_credits(&mut tx).await?;
    if request.credits < min_credits
        && !purchases::has_completed(&mut tx, &principal.org_id).await?
    {
        return Err(first_purchase_error(min_credits));
    }
    let quote = pricing::compute_quote(
        &mut tx,
        &state.fx,
        request.credits,
        request.display_currency.as_deref(),
    )
    .await?;
    tx.commit().await?; // fx_rate_cache may have been written

    Ok(Json(QuoteResponse {
        credits: quote.credits,
        base_usd: quote.base_usd.to_python_string(),
        base_inr: quote.base_inr.to_python_string(),
        gst_inr: quote.gst_inr.to_python_string(),
        total_payable_inr: quote.total_inr.to_python_string(),
        display_currency: quote.display_currency.clone(),
        display_currency_amount: quote.display_currency_amount.map(|d| d.to_python_string()),
        fx_rate: quote.usd_to_inr_rate.to_python_string(),
        fx_source: quote.fx_source.clone(),
        min_credits,
    }))
}

pub async fn initiate_purchase(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Res<(StatusCode, Json<PurchaseResponse>)> {
    let raw = parse_body(&headers, &body)?;
    let principal = auth::org_admin(&state, &headers, method.as_str()).await?;
    let request = CreditsRequest::parse(&raw).map_err(reject)?;
    let key = idempotency_key(&headers);

    let scope = org_scope(&principal.org_id)?;
    let created = (StatusCode::CREATED, ());
    let mut tx = state.store.begin(scope).await?;

    if let Some(existing) = purchases::existing_by_key(&mut tx, &principal.org_id, &key).await? {
        // Retry with the same key: return the SAME row, never create a second one, never recompute the price.
        // If the previous order creation failed/timed out, this is the recovery path for the FIRST attempt.
        tx.commit().await?;
        let row =
            orders::try_create_first_order(&state.store, scope, &state.razorpay, existing).await?;
        return Ok((created.0, Json(purchase_response(&state.settings, &row))));
    }

    let min_credits = pricing::first_purchase_min_credits(&mut tx).await?;
    if request.credits < min_credits
        && !purchases::has_completed(&mut tx, &principal.org_id).await?
    {
        return Err(first_purchase_error(min_credits));
    }

    let quote = pricing::compute_quote(
        &mut tx,
        &state.fx,
        request.credits,
        request.display_currency.as_deref(),
    )
    .await?;
    let amount_cents = Quote::as_cents(quote.total_inr)?;
    let new = NewPurchase {
        id: Uuid::now_v7(),
        org_id: principal.org_id.clone(),
        credits: quote.credits,
        amount_cents,
        idempotency_key: key.clone(),
        display_currency: quote.display_currency.clone(),
        display_currency_amount: quote.display_currency_amount.map(|d| d.to_python_string()),
        uplift_pct: quote.uplift_pct.to_python_string(),
        breakdown_json: quote.breakdown.to_string(),
        fx_rate_used: quote.usd_to_inr_rate.to_python_string(),
        fx_rate_source: quote.fx_source.clone(),
        fx_quoted_at: quote.fx_quoted_at,
        base_inr_cents: Quote::as_cents(quote.base_inr)?,
        gst_inr_cents: Quote::as_cents(quote.gst_inr)?,
        total_payable_inr_cents: amount_cents,
    };
    let inserted = purchases::insert_pending(&mut tx, &new).await?;

    // Commit the purchase BEFORE the outbound call: a gateway timeout must not roll back the only record of it.
    tx.commit().await?;
    let row = match inserted {
        Some(row) => row,
        None => {
            // Another request won the race: read ITS committed row; both callers observe the same purchase.
            let mut reread = state.store.begin(scope).await?;
            let existing = purchases::existing_by_key(&mut reread, &principal.org_id, &key).await?;
            reread.commit().await?;
            existing.ok_or_else(|| Fail::http(409, "idempotent purchase conflict; retry"))?
        }
    };
    let row = orders::try_create_first_order(&state.store, scope, &state.razorpay, row).await?;
    Ok((created.0, Json(purchase_response(&state.settings, &row))))
}

pub async fn get_purchase(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(purchase_id): Path<String>,
) -> Res<Json<PurchaseResponse>> {
    let principal = auth::org_admin(&state, &headers, method.as_str()).await?;
    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let row = purchases::fetch_for_org(&mut tx, &purchase_id, &principal.org_id).await?;
    tx.commit().await?;
    match row {
        Some(row) => Ok(Json(purchase_response(&state.settings, &row))),
        None => Err(Fail::http(404, "purchase not found")),
    }
}
