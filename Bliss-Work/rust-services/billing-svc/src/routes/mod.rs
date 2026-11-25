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
use crate::timeutil::UtcTime;

pub mod balance;
pub mod catalog;
pub mod donations;
pub mod donations_internal;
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

/// `_donation_to_response` (`donation_queries.py`).
pub fn donation_response(row: &DonationRow) -> DonationResponse {
    let settled = row.status != "pending";
    // AEIV's payment reference; rows of the earlier direct flow carry Razorpay's id in `gateway_payment_id`.
    // Python `a or b`: an empty string falls through to the second value.
    let reference = row
        .payment_reference
        .clone()
        .filter(|r| !r.is_empty())
        .or_else(|| row.gateway_payment_id.clone());
    DonationResponse {
        id: row.id.clone(),
        status: row.status.clone(),
        amount_usd: row.amount_usd.clone(),
        amount_minor: row.amount_minor,
        currency: row.currency.clone(),
        amount_refunded_minor: row.amount_refunded_minor,
        aeiv_reference: row.aeiv_order_id.clone(),
        transaction_reference: if settled { reference } else { None },
        created_at: row.created_at.isoformat(),
        completed_at: row.completed_at.map(UtcTime::isoformat),
        updated_at: row.updated_at.isoformat(),
        provider: row.payment_provider.clone(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn row(status: &str) -> DonationRow {
        DonationRow {
            id: "0190d7a2-0000-7000-8000-000000000001".into(),
            user_id: "u".into(),
            org_id: "o".into(),
            amount_usd: "25.50".into(),
            amount_minor: 2550,
            currency: "USD".into(),
            amount_refunded_minor: 0,
            status: status.into(),
            payment_provider: "aeiv".into(),
            aeiv_order_id: Some("ord_1".into()),
            payment_reference: Some("pay_1".into()),
            gateway_order_id: None,
            gateway_payment_id: None,
            amount_inr_paise: None,
            created_at: UtcTime::from_ymd(2026, 11, 25),
            completed_at: None,
            updated_at: UtcTime::from_ymd(2026, 11, 25).add_micros(1),
        }
    }

    #[test]
    fn donation_json_has_the_legacy_fields_in_the_legacy_order_and_nothing_gateway_related() {
        let body = serde_json::to_string(&donation_response(&row("pending"))).unwrap();
        assert_eq!(
            body,
            r#"{"id":"0190d7a2-0000-7000-8000-000000000001","status":"pending","amountUsd":"25.50","amountMinor":2550,"currency":"USD","amountRefundedMinor":0,"aeivReference":"ord_1","transactionReference":null,"createdAt":"2026-11-25T00:00:00+00:00","completedAt":null,"updatedAt":"2026-11-25T00:00:00.000001+00:00","provider":"aeiv"}"#
        );
        for gone in [
            "gatewayOrderId",
            "razorpayKeyId",
            "gatewayEnabled",
            "amountInrPaise",
        ] {
            assert!(!body.contains(gone), "{gone}");
        }
    }

    #[test]
    fn the_transaction_reference_is_shown_only_once_settled() {
        assert_eq!(
            donation_response(&row("pending")).transaction_reference,
            None
        );
        let mut done = row("completed");
        done.completed_at = Some(UtcTime::from_ymd(2026, 11, 26));
        let response = donation_response(&done);
        assert_eq!(response.transaction_reference.as_deref(), Some("pay_1"));
        assert_eq!(
            response.completed_at.as_deref(),
            Some("2026-11-26T00:00:00+00:00")
        );
        // rows of the earlier direct flow carry Razorpay's payment id; an empty AEIV reference falls through
        let mut legacy = row("completed");
        legacy.payment_provider = "razorpay".into();
        legacy.payment_reference = Some(String::new());
        legacy.gateway_payment_id = Some("pay_rzp".into());
        let response = donation_response(&legacy);
        assert_eq!(response.transaction_reference.as_deref(), Some("pay_rzp"));
        assert_eq!(response.provider, "razorpay");
        // a refunded / disputed donation is settled too
        assert!(
            donation_response(&row("refunded"))
                .transaction_reference
                .is_some()
        );
    }
}
