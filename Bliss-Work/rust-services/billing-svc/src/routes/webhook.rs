//! `POST /webhooks/razorpay` (`routes/razorpay_webhook.py`). No principal auth: authenticity is the HMAC-SHA256
//! signature over the EXACT raw request bytes (`X-Razorpay-Signature`, webhook secret; with no secret
//! configured every request is 401).
//!
//! * The order id is resolved to its purchase through `credit_purchase_attempts` (so a delayed event for a
//!   superseded order still finds its purchase), then the purchase row is locked `FOR UPDATE` before any
//!   transition. An order id unknown to purchases is looked up as a donation of the earlier direct-Razorpay flow
//!   (`payment_provider = 'razorpay'` only): a donation owned by AEIV is settled solely by AEIV's events, so a
//!   Razorpay event naming its order id is `ignored / unknown order`.
//! * Org is NEVER read from the payload: settlement uses the stored row (D-01 class S/I statements).
//! * `payment.captured` is the only settlement signal (`order.paid` / `payment.authorized` are acknowledged);
//!   `payment.failed` is an ATTEMPT failure and never makes the purchase terminal.
//! * Every response is 200 with a small JSON status (so Razorpay does not retry forever) except the 401.
//!   Malformed bodies that pass the signature (invalid JSON, non-object shapes) are unhandled exceptions: 500.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use serde_json::{Map, Value};

use crate::error::{Fail, Res};
use crate::log_event;
use crate::orders::log_double_capture;
use crate::pyval::{paise_to_rupees_str, py_str, truthy};
use crate::settlement::{is_final, record_payment_attempt_failure, settle_purchase_success};
use crate::state::AppState;
use crate::store::attempts as attempts_db;
use crate::store::donations;
use crate::store::purchases;
use crate::store::{Purpose, Scope};

const CAPTURED_EVENTS: [&str; 1] = ["payment.captured"];
const FAILED_EVENTS: [&str; 1] = ["payment.failed"];
const INFORMATIONAL_EVENTS: [&str; 2] = ["payment.authorized", "order.paid"];

/// Python `a == b` between a JSON value and an int (`100 == 100.0` is true; a bool is an int).
pub fn json_eq_i64(value: Option<&Value>, expected: i64) -> bool {
    match value {
        Some(Value::Number(n)) => match n.as_i64() {
            Some(i) => i == expected,
            None => n.as_f64().is_some_and(|f| f == expected as f64),
        },
        Some(Value::Bool(b)) => i64::from(*b) == expected,
        _ => false,
    }
}

/// `(x or {})` then require an object (a truthy non-dict makes the next `.get` raise in Python).
fn obj_or_empty(value: Option<&Value>) -> Res<Map<String, Value>> {
    match value {
        None => Ok(Map::new()),
        Some(v) if !truthy(v) => Ok(Map::new()),
        Some(Value::Object(m)) => Ok(m.clone()),
        Some(_) => Err(Fail::unexpected("webhook payload has an unexpected shape")),
    }
}

/// A gateway string id as the driver would receive it: a truthy non-string is a driver error (500).
fn id_string(value: Option<&Value>) -> Res<Option<String>> {
    match value {
        None => Ok(None),
        Some(v) if !truthy(v) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(Fail::unexpected("webhook id is not a string")),
    }
}

fn status_json(pairs: &[(&str, &str)]) -> Json<Value> {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert((*k).to_owned(), Value::String((*v).to_owned()));
    }
    Json(Value::Object(map))
}

pub async fn razorpay_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    raw_body: Bytes,
) -> Res<Json<Value>> {
    let signature = headers
        .get("x-razorpay-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !state
        .razorpay
        .verify_webhook_signature(&raw_body, signature)
    {
        return Err(Fail::http(401, "invalid webhook signature"));
    }

    let payload: Value = serde_json::from_slice(&raw_body)
        .map_err(|e| Fail::unexpected(format!("webhook body is not JSON: {e}")))?;
    let Value::Object(top) = &payload else {
        return Err(Fail::unexpected("webhook body is not an object"));
    };
    // `payload.get("event", "")`: a list/dict is unhashable in `in {..}` (TypeError); other types never match.
    let event_type: String = match top.get("event") {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(_) | Value::Object(_)) => {
            return Err(Fail::unexpected("webhook event is unhashable"));
        }
        Some(other) => py_str(other),
    };
    let level1 = obj_or_empty(top.get("payload"))?;
    let level2 = obj_or_empty(level1.get("payment"))?;
    let entity = obj_or_empty(level2.get("entity"))?;
    let Some(gateway_order_id) = id_string(entity.get("order_id"))? else {
        // Malformed/unexpected shape: ack with 200 so Razorpay does not retry forever, do nothing.
        return Ok(status_json(&[
            ("status", "ignored"),
            ("reason", "missing order_id"),
        ]));
    };
    let payment_id = id_string(entity.get("id"))?;
    let captured = CAPTURED_EVENTS.contains(&event_type.as_str());
    let failed = FAILED_EVENTS.contains(&event_type.as_str());

    let mut tx = state.store.begin(Scope::System(Purpose::Webhook)).await?;
    let purchase_id = attempts_db::resolve_purchase_id(&mut tx, &gateway_order_id).await?;

    let Some(purchase_id) = purchase_id else {
        // Not a purchase order: maybe a donation.
        let Some(donation) =
            donations::lock_razorpay_by_gateway_order_id(&mut tx, &gateway_order_id).await?
        else {
            tx.commit().await?;
            return Ok(status_json(&[
                ("status", "ignored"),
                ("reason", "unknown order"),
            ]));
        };
        if captured {
            let Some(payment_id) = payment_id else {
                tx.commit().await?;
                return Ok(status_json(&[
                    ("status", "ignored"),
                    ("reason", "missing payment id"),
                ]));
            };
            let currency_ok = entity.get("currency") == Some(&Value::String("INR".to_owned()));
            // Only direct-Razorpay rows reach here, and those always carry an INR amount; a NULL cannot match.
            let amount_ok = donation
                .amount_inr_paise
                .is_some_and(|paise| json_eq_i64(entity.get("amount"), paise));
            if !amount_ok || !currency_ok {
                log_event!(
                    error,
                    "razorpay_donation_webhook_amount_mismatch",
                    donation_id = donation.id
                );
                tx.commit().await?;
                return Ok(status_json(&[
                    ("status", "amount_mismatch"),
                    ("donationStatus", donation.status.as_str()),
                ]));
            }
            if donation.status == "completed" {
                if donation.gateway_payment_id.as_deref() != Some(payment_id.as_str()) {
                    log_event!(
                        error,
                        "razorpay_donation_double_capture",
                        donation_id = donation.id,
                        captured_payment_id = payment_id
                    );
                }
                tx.commit().await?;
                return Ok(status_json(&[
                    ("status", "noop"),
                    ("donationStatus", donation.status.as_str()),
                ]));
            }
            donations::mark_completed(&mut tx, &donation.id, &payment_id).await?;
            tx.commit().await?;
            return Ok(status_json(&[("status", "completed")]));
        }
        if failed && donation.status != "completed" {
            donations::mark_failed(&mut tx, &donation.id).await?;
            tx.commit().await?;
            return Ok(status_json(&[
                ("status", "failed"),
                ("donationStatus", "failed"),
            ]));
        }
        tx.commit().await?;
        return Ok(status_json(&[
            ("status", "noop"),
            ("donationStatus", donation.status.as_str()),
        ]));
    };

    let Some(row) = purchases::lock_by_id(&mut tx, &purchase_id).await? else {
        tx.commit().await?;
        return Ok(status_json(&[
            ("status", "ignored"),
            ("reason", "unknown purchase"),
        ]));
    };
    purchases::set_gateway_last_event(&mut tx, &row.id, &payload.to_string()).await?;

    if is_final(&row.status) {
        if captured {
            let settled = attempts_db::captured_order_id(&mut tx, &row.id).await?;
            if let Some(settled) = settled
                && settled != gateway_order_id
            {
                // A DIFFERENT order than the one that settled this purchase also captured: a real double
                // charge, not a duplicate delivery of the same capture.
                log_double_capture(&row.id, &settled, &gateway_order_id);
            }
            attempts_db::mark_captured(&mut tx, &gateway_order_id).await?;
        }
        tx.commit().await?;
        return Ok(status_json(&[
            ("status", "noop"),
            ("purchaseStatus", row.status.as_str()),
        ]));
    }

    if captured {
        let paid_amount = entity.get("amount").and_then(paise_to_rupees_str);
        let paid_currency = match entity.get("currency") {
            None | Some(Value::Null) => None,
            Some(v) => Some(py_str(v)),
        };
        match settle_purchase_success(
            &mut tx,
            &row,
            payment_id.as_deref(),
            paid_amount.as_deref(),
            paid_currency.as_deref(),
            "webhook",
        )
        .await
        {
            Ok(outcome) => {
                attempts_db::mark_captured(&mut tx, &gateway_order_id).await?;
                tx.commit().await?;
                return Ok(status_json(&[("status", outcome.status.as_str())]));
            }
            Err(Fail::Mismatch(m)) => {
                log_event!(
                    error,
                    "razorpay_webhook_amount_mismatch",
                    purchase_id = row.id,
                    gateway_order_id = gateway_order_id,
                    expected_cents = m.expected_cents,
                    expected_currency = m.expected_currency,
                    paid_amount = m.paid_amount,
                    paid_currency = m.paid_currency
                );
                tx.commit().await?;
                return Ok(status_json(&[
                    ("status", "amount_mismatch"),
                    ("purchaseStatus", row.status.as_str()),
                ]));
            }
            Err(other) => return Err(other),
        }
    }

    if failed {
        let outcome = record_payment_attempt_failure(
            &mut tx,
            &row,
            &event_type,
            payment_id.as_deref(),
            "webhook",
        )
        .await?;
        attempts_db::mark_failed(&mut tx, &gateway_order_id).await?;
        tx.commit().await?;
        return Ok(status_json(&[
            ("status", outcome.action),
            ("purchaseStatus", outcome.status.as_str()),
        ]));
    }

    tx.commit().await?;
    if INFORMATIONAL_EVENTS.contains(&event_type.as_str()) {
        return Ok(status_json(&[
            ("status", "noop"),
            ("reason", "informational event"),
        ]));
    }
    Ok(status_json(&[
        ("status", "noop"),
        ("reason", "unhandled event type"),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn json_numbers_compare_like_python_ints() {
        assert!(json_eq_i64(Some(&json!(100)), 100));
        assert!(json_eq_i64(Some(&json!(100.0)), 100));
        assert!(!json_eq_i64(Some(&json!(100.5)), 100));
        assert!(!json_eq_i64(Some(&json!("100")), 100));
        assert!(!json_eq_i64(None, 100));
    }

    #[test]
    fn payload_chain_follows_python_or_semantics() {
        assert!(obj_or_empty(None).unwrap().is_empty());
        assert!(obj_or_empty(Some(&json!(null))).unwrap().is_empty());
        assert!(obj_or_empty(Some(&json!(0))).unwrap().is_empty());
        assert_eq!(obj_or_empty(Some(&json!({"a": 1}))).unwrap().len(), 1);
        assert!(obj_or_empty(Some(&json!([1]))).is_err());
        assert!(obj_or_empty(Some(&json!("x"))).is_err());
    }

    #[test]
    fn ids_must_be_strings_when_truthy() {
        assert_eq!(id_string(Some(&json!(""))).unwrap(), None);
        assert_eq!(
            id_string(Some(&json!("order_1"))).unwrap().as_deref(),
            Some("order_1")
        );
        assert!(id_string(Some(&json!(5))).is_err());
    }
}
