//! Support donations, paid on AEIV International's hosted checkout ("Design 1") (`routes/donations.py`,
//! `routes/donation_confirmation.py`, `donation_queries.py`).
//!
//! BlissWork owns the donation RECORD and its amount; AEIV owns payment, Razorpay and verification. This module
//! only creates the pending record and reads the caller's history. It never contacts AEIV or Razorpay and never
//! decides that a payment succeeded: the donor is handed to AEIV by auth-svc (a signed, short-lived hand-over token
//! of the amount recorded here), and a donation changes state only when a verified AEIV event or pull snapshot is
//! applied (`donation_sync`, reached through `routes::donations_internal`). There is NO `confirm` route: returning
//! from AEIV's checkout settles nothing (`POST /donations/{id}/confirm` is the router's plain 404).
//!
//! Routes: `GET /donations/limits`, `POST /donations` (201), `GET /donations` (history, keyset-paged by `before`),
//! `GET /donations/{id}` (one donation; a malformed id is a 404, not a 500).
//!
//! Idempotency: `Idempotency-Key` is unique per (org, user). The insert is `ON CONFLICT DO NOTHING` + re-read, so
//! concurrent requests with one key resolve to ONE donation row. The amount is fixed at creation: reusing a key
//! with a different amount is a 409, never a silent reuse of the old amount.
//!
//! Gates: `DONATIONS_ENABLED=false` refuses NEW donations only (503; a retry with a known key, history, one-donation
//! status, AEIV snapshots and webhooks keep working). `DONATION_MAX_USD` is a 422 naming the limit,
//! `DONATION_MAX_PER_HOUR` a 429 with `Retry-After`, and one open (pending, AEIV, younger than
//! `DONATION_OPEN_MINUTES`) donation per user a 409. The last two are soft limits (two simultaneous requests can
//! both pass); the money is protected by AEIV, not by them.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use bliss_error::ApiError;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth;
use crate::dec::Dec;
use crate::donation_metrics;
use crate::donation_sync::py_uuid;
use crate::dto::{DonationRequest, DonationResponse};
use crate::error::{Fail, Res};
use crate::routes::{donation_response, idempotency_key, reject};
use crate::state::AppState;
use crate::store::donations::{self, DonationRow, NewDonation};
use crate::store::org_scope;
use crate::validate::{
    IntBounds, last_param, parse_body, query_int, query_pairs, query_string_max,
};

const MAX_IDEMPOTENCY_KEY: usize = 128;
const DEFAULT_LIMIT: i64 = 20;
const MAX_LIMIT: i64 = 50;
const BEFORE_MAX_LENGTH: usize = 36;

/// `parse_donation_id`: a path/query id as a canonical UUID string, or 404 (the column is a uuid; anything else
/// would reach Postgres as a type error and surface as a 500).
pub fn parse_donation_id(value: &str) -> Res<String> {
    py_uuid(value).ok_or_else(|| Fail::http(404, "donation not found"))
}

/// `_refuse_if_abusive`: called only before creating a NEW donation (a retry with a known key never gets here).
async fn refuse_if_abusive(
    state: &AppState,
    tx: &mut bliss_db::Tx,
    org: &str,
    user: &str,
) -> Res<()> {
    let recent = donations::recent_creations(tx, user, org).await?;
    if recent.count >= state.settings.donation_max_per_hour {
        donation_metrics::rate_limited();
        let retry_after = recent.seconds_until_oldest_expires.unwrap_or(1).max(1);
        return Err(Fail::Api(
            ApiError::new(429, "too many donations; try again later")
                .with_header("Retry-After", &retry_after.to_string()),
        ));
    }
    if donations::has_open_aeiv_donation(tx, user, org, state.settings.donation_open_minutes)
        .await?
    {
        donation_metrics::in_progress_refused();
        return Err(Fail::http(
            409,
            "a donation is already in progress; continue to pay it, or wait for it to expire",
        ));
    }
    Ok(())
}

pub async fn donation_limits(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
) -> Res<Json<Value>> {
    auth::principal(&state, &headers, method.as_str()).await?;
    Ok(Json(json!({
        "currency": "USD",
        "minUsd": 1,
        "maxUsd": state.settings.donation_max_usd,
    })))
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
    if request.amount_usd.gt_i64(state.settings.donation_max_usd) {
        // A clear, specific refusal: the amount is the problem, not the payment service.
        return Err(Fail::http(
            422,
            format!(
                "the maximum donation is {} USD",
                state.settings.donation_max_usd
            ),
        ));
    }
    let key = idempotency_key(&headers);
    if key.chars().count() > MAX_IDEMPOTENCY_KEY {
        return Err(Fail::http(400, "Idempotency-Key is too long"));
    }
    let (org, user) = (principal.org_id.as_str(), principal.user_id.as_str());

    let mut tx = state.store.begin(org_scope(org)?).await?;
    let mut donation = donations::existing_by_key(&mut tx, org, user, &key).await?;
    if donation.is_none() {
        if !state.settings.donations_enabled {
            return Err(Fail::http(503, "donations are temporarily unavailable"));
        }
        match refuse_if_abusive(&state, &mut tx, org, user).await {
            Ok(()) => {}
            Err(refusal @ Fail::Api(_)) => {
                // A concurrent request with THIS key may have created the donation an instant ago, and it is
                // what the guard just saw. A retry of one request is never "another donation": answer with that
                // one. A genuine refusal (nothing under this key) stays a refusal.
                donation = donations::existing_by_key(&mut tx, org, user, &key).await?;
                if donation.is_none() {
                    return Err(refusal);
                }
            }
            Err(other) => return Err(other),
        }
    }
    let donation: DonationRow = match donation {
        Some(existing) => {
            tx.commit().await?;
            existing
        }
        None => {
            let id = Uuid::now_v7();
            let new = NewDonation {
                id,
                user_id: user.to_owned(),
                org_id: org.to_owned(),
                amount_usd: request.amount_usd.to_python_string(),
                idempotency_key: key.clone(),
                receipt: format!("donation_{id}"),
            };
            let inserted = donations::insert_pending(&mut tx, &new).await?;
            tx.commit().await?;
            match inserted {
                Some(row) => row,
                None => {
                    // Another request won the race on the same idempotency key.
                    let mut reread = state.store.begin(org_scope(org)?).await?;
                    let existing = donations::existing_by_key(&mut reread, org, user, &key).await?;
                    reread.commit().await?;
                    existing
                        .ok_or_else(|| Fail::http(409, "idempotent donation conflict; retry"))?
                }
            }
        }
    };
    let stored = Dec::parse(&donation.amount_usd)
        .ok_or_else(|| Fail::unexpected("stored donation amount is not a decimal"))?;
    if stored != request.amount_usd {
        return Err(Fail::http(
            409,
            "Idempotency-Key was already used for a different amount",
        ));
    }
    Ok((StatusCode::CREATED, Json(donation_response(&donation))))
}

/// `GET /donations`: the caller's own donations, newest first. Page with `before` = the last id seen.
pub async fn list_donations(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
) -> Res<Json<Vec<DonationResponse>>> {
    let principal = auth::principal(&state, &headers, method.as_str()).await?;
    let pairs = query_pairs(uri.query());
    let mut errors = Vec::new();
    let limit = query_int(
        last_param(&pairs, "limit"),
        "limit",
        DEFAULT_LIMIT,
        IntBounds::ge_le(1, MAX_LIMIT),
    )
    .map_err(|e| errors.push(e))
    .ok();
    let before = query_string_max(last_param(&pairs, "before"), "before", BEFORE_MAX_LENGTH)
        .map_err(|e| errors.push(e))
        .ok()
        .flatten();
    let (Some(limit), true) = (limit, errors.is_empty()) else {
        return Err(reject(errors));
    };
    // `if before is not None`: an empty value is a (malformed) cursor, a 404, not "no cursor".
    let before = before.as_deref().map(parse_donation_id).transpose()?;

    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let rows = donations::list(
        &mut tx,
        &principal.user_id,
        &principal.org_id,
        limit,
        before.as_deref(),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(rows.iter().map(donation_response).collect()))
}

/// `GET /donations/{id}`: read-only. Shows what billing-svc has recorded from AEIV's verified events and pull
/// snapshots and nothing else; while pending the donor sees "waiting for confirmation".
pub async fn get_donation(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(donation_id): Path<String>,
) -> Res<Json<DonationResponse>> {
    let principal = auth::principal(&state, &headers, method.as_str()).await?;
    let id = parse_donation_id(&donation_id)?;
    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let row = donations::fetch(&mut tx, &id, &principal.user_id, &principal.org_id).await?;
    tx.commit().await?;
    match row {
        Some(row) => Ok(Json(donation_response(&row))),
        None => Err(Fail::http(404, "donation not found")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_ids_are_404_not_500() {
        for bad in ["not-a-uuid", "1' OR '1'='1", "", "0190d7a2"] {
            match parse_donation_id(bad) {
                Err(Fail::Api(e)) => assert_eq!(e.status(), 404, "{bad}"),
                other => panic!("{bad}: {other:?}"),
            }
        }
        assert_eq!(
            parse_donation_id("0190D7A2-0000-7000-8000-000000000001").unwrap(),
            "0190d7a2-0000-7000-8000-000000000001"
        );
    }
}
