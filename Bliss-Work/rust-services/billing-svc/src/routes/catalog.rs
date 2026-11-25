//! Credit packages and pricing (`routes/packages.py`, `routes/pricing.py`). Global data (D-01 class G).
//! Reads need any authenticated member; writes need a `platform_operators` row (never a JWT role).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use serde_json::json;
use uuid::Uuid;

use crate::auth;
use crate::dto::{
    CreatePackageRequest, PackageDto, PricingEntryDto, UpdatePackageRequest, UpdatePricingRequest,
};
use crate::error::{Fail, Res};
use crate::routes::reject;
use crate::state::AppState;
use crate::store::catalog as db;
use crate::store::org_scope;
use crate::store::outbox::{PRICING_CHANGED_TOPIC, enqueue};
use crate::validate::parse_body;

const ALLOWED_CURRENCIES: [&str; 1] = ["usd"];

const KNOWN_PRICING_KEYS: [&str; 6] = [
    "admin_monthly_credits",
    "member_monthly_credits",
    "admin_reference_price_cents",
    "member_reference_price_cents",
    "admin_current_price_cents",
    "member_current_price_cents",
];

fn package_dto(row: db::PackageRow) -> PackageDto {
    PackageDto {
        id: row.id,
        name: row.name,
        credits: row.credits,
        price_cents: row.price_cents,
        currency: row.currency,
        active: row.active,
    }
}

/// Active packages only: the purchase catalog a member sees.
pub async fn list_packages(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
) -> Res<Json<Vec<PackageDto>>> {
    let principal = auth::principal(&state, &headers, method.as_str()).await?;
    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let rows = db::list_active_packages(&mut tx).await?;
    tx.commit().await?;
    Ok(Json(rows.into_iter().map(package_dto).collect()))
}

/// Deliberately NOT filtered on `active`: a purchase against a since-deactivated package must still resolve it.
pub async fn get_package(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(package_id): Path<String>,
) -> Res<Json<PackageDto>> {
    let principal = auth::principal(&state, &headers, method.as_str()).await?;
    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let row = db::get_package(&mut tx, &package_id).await?;
    tx.commit().await?;
    match row {
        Some(row) => Ok(Json(package_dto(row))),
        None => Err(Fail::http(404, "package not found")),
    }
}

pub async fn create_package(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Res<(StatusCode, Json<PackageDto>)> {
    let raw = parse_body(&headers, &body)?;
    let principal = auth::platform_operator(&state, &headers, method.as_str()).await?;
    let request = CreatePackageRequest::parse(&raw).map_err(reject)?;

    let currency = request.currency.to_lowercase();
    if !ALLOWED_CURRENCIES.contains(&currency.as_str()) {
        return Err(Fail::http(
            400,
            format!("unsupported currency: {}", request.currency),
        ));
    }
    let package_id = Uuid::now_v7();
    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    db::insert_package(
        &mut tx,
        package_id,
        &request.name,
        request.credits,
        request.price_cents,
        &currency,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(PackageDto {
            id: package_id.to_string(),
            name: request.name,
            credits: request.credits,
            price_cents: request.price_cents,
            currency,
            active: true,
        }),
    ))
}

/// Deactivating/repricing never touches `credit_purchases` (they snapshot credits/amount at purchase time).
pub async fn update_package(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(package_id): Path<String>,
    body: Bytes,
) -> Res<Json<PackageDto>> {
    let raw = parse_body(&headers, &body)?;
    let principal = auth::platform_operator(&state, &headers, method.as_str()).await?;
    let request = UpdatePackageRequest::parse(&raw).map_err(reject)?;
    if request.is_empty() {
        return Err(Fail::http(400, "no fields to update"));
    }
    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let row = db::update_package(
        &mut tx,
        &package_id,
        request.name.as_deref(),
        request.credits,
        request.price_cents,
        request.active,
    )
    .await?;
    let Some(row) = row else {
        return Err(Fail::http(404, "package not found"));
    };
    tx.commit().await?;
    Ok(Json(package_dto(row)))
}

fn pricing_dto(row: db::PricingRow) -> PricingEntryDto {
    PricingEntryDto {
        key: row.key,
        value: row.value,
        updated_at: row.updated_at.isoformat(),
        updated_by: row.updated_by,
    }
}

/// Read-only for any authenticated caller.
pub async fn list_pricing(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
) -> Res<Json<Vec<PricingEntryDto>>> {
    let principal = auth::principal(&state, &headers, method.as_str()).await?;
    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let rows = db::list_pricing(&mut tx).await?;
    tx.commit().await?;
    Ok(Json(rows.into_iter().map(pricing_dto).collect()))
}

/// Platform-operator only. Every change is recorded in `billing_pricing.updated_at/updated_by` AND as a
/// `billing.pricing_changed.v1` outbox event (append-only audit trail), in the same transaction.
pub async fn update_pricing(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(key): Path<String>,
    body: Bytes,
) -> Res<Json<PricingEntryDto>> {
    let raw = parse_body(&headers, &body)?;
    let principal = auth::platform_operator(&state, &headers, method.as_str()).await?;
    let request = UpdatePricingRequest::parse(&raw).map_err(reject)?;
    if !KNOWN_PRICING_KEYS.contains(&key.as_str()) {
        return Err(Fail::http(404, format!("unknown pricing key: {key}")));
    }

    let mut tx = state.store.begin(org_scope(&principal.org_id)?).await?;
    let previous = db::pricing_value(&mut tx, &key).await?;
    let row = db::update_pricing(
        &mut tx,
        &key,
        &request.value.to_string(),
        &principal.user_id,
    )
    .await?;
    let Some(row) = row else {
        return Err(Fail::http(404, format!("unknown pricing key: {key}")));
    };
    enqueue(
        &mut tx,
        PRICING_CHANGED_TOPIC,
        &key,
        &json!({
            "key": key,
            "previousValue": previous,
            "newValue": request.value,
            "changedBy": principal.user_id,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(pricing_dto(row)))
}
