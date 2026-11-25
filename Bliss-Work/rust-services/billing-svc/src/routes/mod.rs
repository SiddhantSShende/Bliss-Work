//! HTTP handlers. Every handler follows FastAPI's order: (1) decode the body (JSON errors are 422 even for an
//! unauthenticated caller), (2) run the auth dependencies, (3) validate query/body fields (all errors at once),
//! (4) run the handler. No handler contains SQL (see `store`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bliss_error::{ApiError, FieldError};
use uuid::Uuid;

use crate::config::Settings;
use crate::dto::{DonationResponse, PurchaseResponse};
use crate::error::Fail;
use crate::store::donations::DonationRow;
use crate::store::purchases::PurchaseRow;

pub mod balance;
pub mod catalog;
pub mod donations;
pub mod health;
pub mod internal;
pub mod purchases;
pub mod resolution;
pub mod webhook;

/// A 422 from collected field errors.
pub fn reject(errors: Vec<FieldError>) -> Fail {
    Fail::Api(ApiError::validation(&errors))
}

/// `Idempotency-Key` header, else a fresh uuid7 (`idempotency_key or str(uuid6.uuid7())`).
pub fn idempotency_key(headers: &HeaderMap) -> String {
    match headers.get("idempotency-key").and_then(|v| v.to_str().ok()) {
        Some(k) if !k.is_empty() => k.to_owned(),
        _ => Uuid::now_v7().to_string(),
    }
}

/// `_row_to_response`.
pub fn purchase_response(settings: &Settings, row: &PurchaseRow) -> PurchaseResponse {
    let ready = settings.razorpay_ready();
    PurchaseResponse {
        id: row.id.clone(),
        status: row.status.clone(),
        credits: row.credits_to_grant(),
        base_inr_cents: row.base_inr_cents.unwrap_or(0),
        gst_inr_cents: row.gst_inr_cents.unwrap_or(0),
        total_payable_inr_cents: row.total_payable_inr_cents.unwrap_or(0),
        display_currency: row.display_currency.clone(),
        display_currency_amount: row.display_currency_amount.clone(),
        gateway_order_id: row.gateway_order_id.clone(),
        razorpay_key_id: ready.then(|| settings.razorpay_key_id.clone()),
        gateway_enabled: ready,
        idempotency_key: row.idempotency_key.clone(),
    }
}

/// `_donation_to_response`.
pub fn donation_response(settings: &Settings, row: &DonationRow) -> DonationResponse {
    let ready = settings.razorpay_ready();
    DonationResponse {
        id: row.id.clone(),
        amount_usd: row.amount_usd.clone(),
        amount_inr_paise: row.amount_inr_paise,
        status: row.status.clone(),
        gateway_order_id: row.gateway_order_id.clone(),
        razorpay_key_id: ready.then(|| settings.razorpay_key_id.clone()),
        gateway_enabled: ready,
    }
}

/// Starlette's own 404/405 bodies (`starlette.exceptions.HTTPException` is NOT the FastAPI exception the
/// envelope handler is registered for, so these are the plain `{"detail": ...}` shape).
pub fn detail_response(status: StatusCode, detail: &str, allow: Option<&str>) -> Response {
    let mut response =
        (status, axum::Json(serde_json::json!({ "detail": detail }))).into_response();
    if let Some(allow) = allow
        && let Ok(value) = HeaderValue::from_str(allow)
    {
        response.headers_mut().insert("allow", value);
    }
    response
}

/// Handler for the methods a route does not implement: `405 {"detail": "Method Not Allowed"}`.
pub fn method_not_allowed(
    allow: &'static str,
) -> impl Fn() -> std::future::Ready<Response> + Clone + Send + Sync + 'static {
    move || {
        std::future::ready(detail_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "Method Not Allowed",
            Some(allow),
        ))
    }
}

/// Router fallback: `404 {"detail": "Not Found"}`.
pub async fn not_found() -> Response {
    detail_response(StatusCode::NOT_FOUND, "Not Found", None)
}
