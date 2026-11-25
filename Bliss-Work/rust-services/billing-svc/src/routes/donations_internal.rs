//! Service-to-service donation endpoints (`routes/internal_donations.py`) under
//! `/internal/v1/billing/donations`: auth-svc only, validated by `X-Internal-Token` (the model of
//! `routes::internal`; never JWT/principal authenticated; the edge answers 404 to any public `/internal/` path and
//! the token check is the second, independent gate).
//!
//! auth-svc owns the AEIV credentials, the public webhook and the reconciliation job. It calls here to:
//!
//! * read a donation's own record before signing a hand-over token for it (`GET /{id}`);
//! * list donations still pending after a few minutes, for reconciliation (`GET /pending`);
//! * apply an authoritative AEIV snapshot, from a verified event or from the pull API (`POST /apply`).
//!
//! Applying is idempotent and ordered by version (`donation_sync`), so a retried call or a replayed event is
//! harmless. HTTP 200 + an `outcome` word is the answer for anything semantic (stale, mismatch, orphaned, invalid):
//! only a failure to store or reach us is an error status, because auth-svc keeps an event queued and retries on
//! one, and retrying a mismatch would never change the answer.
//!
//! Order of checks (FastAPI): query / body validation (422) BEFORE the token check (401), because the token is
//! read inside the handler; a path id that is not a uuid is a 404 AFTER the token check.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use serde_json::{Value, json};

use crate::donation_metrics;
use crate::donation_sync::{self, InvalidSnapshot, py_uuid};
use crate::dto::ApplyRequest;
use crate::error::{Fail, Res};
use crate::log_event;
use crate::routes::internal::require_internal;
use crate::routes::reject;
use crate::state::AppState;
use crate::store::donations;
use crate::store::{Purpose, Scope};
use crate::validate::{IntBounds, last_param, parse_body, query_int, query_pairs};

/// `GET /pending`: AEIV-owned donations still `pending`, older than `min_age_minutes` (the donor may still be
/// paying before that) and younger than `max_age_days` (an abandoned checkout is not worth asking about forever).
pub async fn list_pending(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Res<Json<Value>> {
    let pairs = query_pairs(uri.query());
    let mut errors = Vec::new();
    let mut int = |name: &str, default: i64, min: i64, max: i64| {
        query_int(
            last_param(&pairs, name),
            name,
            default,
            IntBounds::ge_le(min, max),
        )
        .map_err(|e| errors.push(e))
        .ok()
    };
    let min_age = int("min_age_minutes", 5, 1, 1440);
    let max_age = int("max_age_days", 30, 1, 365);
    let limit = int("limit", 200, 1, 500);
    let (Some(min_age), Some(max_age), Some(limit)) = (min_age, max_age, limit) else {
        return Err(reject(errors));
    };
    require_internal(&headers, &state)?;

    let mut tx = state
        .store
        .begin(Scope::System(Purpose::DonationSync))
        .await?;
    let rows = donations::list_pending(&mut tx, min_age, max_age, limit).await?;
    tx.commit().await?;
    let donations: Vec<Value> = rows
        .iter()
        .map(|r| json!({"id": r.id, "orgId": r.org_id, "createdAt": r.created_at.isoformat()}))
        .collect();
    Ok(Json(json!({ "donations": donations })))
}

/// `GET /apply` is legacy's `GET /{donation_id}` with the id `apply` (the static POST route does not take GET).
pub async fn get_donation_named_apply(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Res<Json<Value>> {
    get_donation(State(state), headers, Path("apply".to_owned())).await
}

/// `GET /{donation_id}`: the facts auth-svc signs into a hand-over token. It reads them here rather than trusting
/// the browser, so the amount in a token is always the amount billing-svc recorded.
pub async fn get_donation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(donation_id): Path<String>,
) -> Res<Json<Value>> {
    require_internal(&headers, &state)?;
    let Some(key) = py_uuid(&donation_id) else {
        return Err(Fail::http(404, "donation not found"));
    };
    let mut tx = state
        .store
        .begin(Scope::System(Purpose::DonationSync))
        .await?;
    let row = donations::fetch_by_id(&mut tx, &key).await?;
    tx.commit().await?;
    let Some(row) = row else {
        return Err(Fail::http(404, "donation not found"));
    };
    Ok(Json(json!({
        "id": row.id,
        "orgId": row.org_id,
        "userId": row.user_id,
        "provider": row.payment_provider,
        "status": row.status,
        "amountMinor": row.amount_minor,
        "currency": row.currency,
    })))
}

/// `POST /apply`.
pub async fn apply(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Res<Json<Value>> {
    let raw = parse_body(&headers, &body)?;
    let request = ApplyRequest::parse(&raw).map_err(reject)?;
    require_internal(&headers, &state)?;

    let trigger = request.trigger;
    let parsed = donation_sync::validate(trigger, request.event_type.as_deref(), &request.data);
    let snapshot = match parsed {
        Ok(snapshot) => snapshot,
        Err(InvalidSnapshot(reason)) => {
            donation_metrics::snapshot("invalid", trigger.as_str());
            log_event!(
                error,
                "aeiv_donation_snapshot_invalid",
                event_id = request.event_id,
                trigger = trigger.as_str(),
                reason = reason
            );
            return Ok(Json(json!({"outcome": "invalid"})));
        }
    };
    let mut tx = state
        .store
        .begin(Scope::System(Purpose::DonationSync))
        .await?;
    let outcome =
        donation_sync::apply_snapshot(&mut tx, &snapshot, trigger, request.event_id.as_deref())
            .await?;
    tx.commit().await?;
    Ok(Json(json!({"outcome": outcome.as_str()})))
}
