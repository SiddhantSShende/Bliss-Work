//! The purchase-settlement state machine (port of `app/purchase_settlement.py`): applies a gateway outcome
//! (captured payment / failed attempt / terminal order failure) to ONE `credit_purchases` row, and is the ONLY
//! place a purchase transitions and credits are granted. The webhook, the checkout-confirm endpoint and the
//! reconciliation job all call it, so they cannot diverge or double-grant.
//!
//! Contract for callers (unchanged from legacy):
//! * the row must already be `SELECT ... FOR UPDATE`-locked in the open transaction; the caller commits;
//! * credits and amount come ONLY from the stored row, never from caller-supplied fields;
//! * success requires the gateway's authoritative paid amount + currency, compared with the stored purchase
//!   BEFORE any state change ([`validate_paid_amount`]); a mismatch changes nothing;
//! * the credit grant's idempotency key is `purchase:{row.id}`, so settling twice is a no-op;
//! * `completed` / `refunded` are final: never regressed by a late failure, never re-credited by a duplicate
//!   success. A `failed` / `expired` row CAN still complete on a verified success.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;

use crate::dec::Dec;
use crate::error::{PaidAmountMismatch, Res};
use crate::ledger;
use crate::log_event;
use crate::store::purchases::{self, PurchaseRow};

/// Genuinely final for credit-granting purposes.
pub const FINAL_STATUSES: [&str; 2] = ["completed", "refunded"];

pub fn is_final(status: &str) -> bool {
    FINAL_STATUSES.contains(&status)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettlementOutcome {
    pub purchase_id: String,
    pub status: String,
    /// `noop_already_terminal` | `completed` | `attempt_failed` | `failed` | `expired`.
    pub action: &'static str,
}

fn expected_amount(row: &PurchaseRow) -> (i64, String) {
    // `cents = row.total_payable_inr_cents; if cents is None: cents = row.amount_cents`
    let cents = row.total_payable_inr_cents.unwrap_or(row.amount_cents);
    // `str(row.currency or "inr").lower()`
    let currency = if row.currency.is_empty() {
        "inr".to_owned()
    } else {
        row.currency.to_lowercase()
    };
    (cents, currency)
}

/// `validate_paid_amount`: the gateway's paid amount/currency must equal the stored purchase.
pub fn validate_paid_amount(
    row: &PurchaseRow,
    paid_amount: Option<&str>,
    paid_currency: Option<&str>,
) -> Result<(), PaidAmountMismatch> {
    let (expected_cents, expected_currency) = expected_amount(row);
    let mismatch = || PaidAmountMismatch {
        expected_cents,
        expected_currency: expected_currency.clone(),
        paid_amount: paid_amount.map(str::to_owned),
        paid_currency: paid_currency.map(str::to_owned),
    };
    match paid_currency {
        Some(c) if c.trim().to_lowercase() == expected_currency => {}
        _ => return Err(mismatch()),
    }
    let Some(paid_amount) = paid_amount else {
        return Err(mismatch());
    };
    let Some(amount) = Dec::parse(paid_amount) else {
        return Err(mismatch()); // not a finite decimal (`InvalidOperation` / NaN / Infinity)
    };
    if amount.is_negative() {
        return Err(mismatch());
    }
    let Some(paid_cents) = amount.times_100() else {
        return Err(mismatch());
    };
    if !paid_cents.is_integral() {
        return Err(mismatch());
    }
    match paid_cents.to_integral_half_up() {
        Some(n) if n == i128::from(expected_cents) => Ok(()),
        _ => Err(mismatch()),
    }
}

/// `settle_purchase_success`: validate, mark `completed`, grant credits exactly once.
pub async fn settle_purchase_success(
    tx: &mut Tx,
    row: &PurchaseRow,
    payment_reference: Option<&str>,
    paid_amount: Option<&str>,
    paid_currency: Option<&str>,
    source: &str,
) -> Res<SettlementOutcome> {
    if is_final(&row.status) {
        log_event!(
            info,
            "purchase_settlement_noop_terminal",
            purchase_id = row.id,
            current_status = row.status,
            attempted = "completed",
            source = source
        );
        return Ok(SettlementOutcome {
            purchase_id: row.id.clone(),
            status: row.status.clone(),
            action: "noop_already_terminal",
        });
    }
    // Validate BEFORE any UPDATE so a mismatch leaves the row exactly as it was.
    validate_paid_amount(row, paid_amount, paid_currency)?;

    purchases::mark_completed(tx, &row.id, payment_reference).await?;
    let credits = row.credits_to_grant();
    ledger::grant_credits(
        tx,
        &row.org_id,
        credits,
        "credit_purchase",
        Some("credit_purchase"),
        Some(&row.id),
        Some(&format!("purchase:{}", row.id)),
    )
    .await?;
    log_event!(
        info,
        "purchase_settlement_completed",
        purchase_id = row.id,
        org_id = row.org_id,
        credits = credits,
        source = source
    );
    Ok(SettlementOutcome {
        purchase_id: row.id.clone(),
        status: "completed".to_owned(),
        action: "completed",
    })
}

/// `record_payment_attempt_failure`: an attempt-level failure never makes the purchase terminal (the customer
/// can retry with a NEW order); only `failed_reason` is recorded.
pub async fn record_payment_attempt_failure(
    tx: &mut Tx,
    row: &PurchaseRow,
    event_type: &str,
    payment_reference: Option<&str>,
    source: &str,
) -> Res<SettlementOutcome> {
    if is_final(&row.status) || row.status == "expired" {
        log_event!(
            info,
            "purchase_settlement_noop_terminal",
            purchase_id = row.id,
            current_status = row.status,
            attempted = "attempt_failed",
            source = source
        );
        return Ok(SettlementOutcome {
            purchase_id: row.id.clone(),
            status: row.status.clone(),
            action: "noop_already_terminal",
        });
    }
    purchases::set_failed_reason(tx, &row.id, event_type).await?;
    log_event!(
        info,
        "purchase_attempt_failed",
        purchase_id = row.id,
        event_type = event_type,
        payment_reference = payment_reference,
        source = source
    );
    Ok(SettlementOutcome {
        purchase_id: row.id.clone(),
        status: row.status.clone(),
        action: "attempt_failed",
    })
}

/// `settle_purchase_order_failure`: a genuinely terminal ORDER failure. Currently unused by the Razorpay
/// integration (Razorpay orders expose no EXPIRED/TERMINATED state) but part of the module's contract.
#[allow(dead_code)]
pub async fn settle_purchase_order_failure(
    tx: &mut Tx,
    row: &PurchaseRow,
    order_status: &str,
    payment_reference: Option<&str>,
    source: &str,
) -> Res<SettlementOutcome> {
    if is_final(&row.status) {
        log_event!(
            info,
            "purchase_settlement_noop_terminal",
            purchase_id = row.id,
            current_status = row.status,
            attempted = "order_failed",
            source = source
        );
        return Ok(SettlementOutcome {
            purchase_id: row.id.clone(),
            status: row.status.clone(),
            action: "noop_already_terminal",
        });
    }
    let upper = order_status.to_uppercase();
    let expired = upper == "EXPIRED";
    let terminated = matches!(
        upper.as_str(),
        "TERMINATED" | "TERMINATION_REQUESTED" | "CANCELLED"
    );
    let status = if expired { "expired" } else { "failed" };
    let reason = if expired || terminated {
        format!("order:{upper}")
    } else {
        format!("order:{order_status}")
    };
    purchases::mark_order_failure(tx, &row.id, status, &reason, payment_reference).await?;
    log_event!(
        info,
        "purchase_settlement_failed",
        purchase_id = row.id,
        status = status,
        reason = reason,
        source = source
    );
    Ok(SettlementOutcome {
        purchase_id: row.id.clone(),
        status: status.to_owned(),
        action: if expired { "expired" } else { "failed" },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(total: Option<i64>, amount: i64, currency: &str) -> PurchaseRow {
        PurchaseRow {
            id: "id".into(),
            org_id: "org".into(),
            status: "pending".into(),
            credits: 10,
            requested_credits: Some(10),
            amount_cents: amount,
            currency: currency.into(),
            total_payable_inr_cents: total,
            base_inr_cents: None,
            gst_inr_cents: None,
            display_currency: None,
            display_currency_amount: None,
            gateway_order_id: None,
            idempotency_key: None,
        }
    }

    #[test]
    fn exact_amount_and_currency_pass() {
        let r = row(Some(107_268), 107_268, "inr");
        assert!(validate_paid_amount(&r, Some("1072.68"), Some("INR")).is_ok());
        assert!(validate_paid_amount(&r, Some(" 1072.68 "), Some(" inr ")).is_ok());
        assert!(validate_paid_amount(&r, Some("1072.680"), Some("INR")).is_ok());
    }

    #[test]
    fn every_mismatch_is_refused() {
        let r = row(Some(107_268), 5, "inr");
        for (amount, ccy) in [
            (Some("1072.67"), Some("INR")),
            (Some("1072.68"), Some("USD")),
            (Some("1072.68"), None),
            (None, Some("INR")),
            (Some("abc"), Some("INR")),
            (Some("NaN"), Some("INR")),
            (Some("-1072.68"), Some("INR")),
            (Some("1072.675"), Some("INR")),
        ] {
            assert!(
                validate_paid_amount(&r, amount, ccy).is_err(),
                "{amount:?} {ccy:?}"
            );
        }
    }

    #[test]
    fn a_missing_inr_total_falls_back_to_amount_cents() {
        let r = row(None, 500, "inr");
        assert!(validate_paid_amount(&r, Some("5.0"), Some("INR")).is_ok());
    }

    #[test]
    fn final_statuses_are_completed_and_refunded_only() {
        assert!(is_final("completed") && is_final("refunded"));
        assert!(!is_final("pending") && !is_final("failed") && !is_final("expired"));
    }
}
