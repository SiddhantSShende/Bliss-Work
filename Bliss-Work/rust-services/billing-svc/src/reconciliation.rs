//! Reconciliation of stale `pending` purchases against Razorpay (port of `app/reconciliation.py`, run by the
//! `run-reconciliation` CLI).
//!
//! A webhook can be lost and leave a purchase `pending` although Razorpay captured the payment. This lists the
//! payments of EVERY non-final attempt (`pending` and `superseded`, oldest first, older than a 5-minute grace
//! used only to decide when an ambiguous attempt is worth rechecking, never as a failure timeout) of each
//! `pending` purchase older than `max_age_minutes`, and applies the SAME settlement state machine the webhook
//! uses, under the same row lock, so a concurrent webhook can never double-grant or regress a completed
//! purchase. `completed` / `refunded` rows are never scanned or downgraded; an `authorized`-but-uncaptured or
//! empty order is left alone (elapsed time is never proof of failure).
//!
//! `resolve_ambiguous_order_creations` is the durable half of ambiguous-timeout recovery: attempts whose
//! `create_order` outcome was never confirmed (order id still NULL) are looked up by their PERSISTED receipt
//! (never a new one), so it can run any number of times without risking a second order.
//!
//! Both no-op when Razorpay is not ready. Scans are cross-org (D-01 class S, system scope).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use serde_json::Value;

use crate::error::{Fail, Res};
use crate::log_event;
use crate::orders::{attempt_cannot_succeed, log_double_capture};
use crate::pyval::{paise_to_rupees_str, py_str};
use crate::razorpay::RzError;
use crate::settlement::{is_final, settle_purchase_success};
use crate::state::JobDeps;
use crate::store::attempts as attempts_db;
use crate::store::purchases;
use crate::store::{Purpose, Scope};
use crate::timeutil::UtcTime;

pub const DEFAULT_MAX_AGE_MINUTES: i64 = 15;
pub const DEFAULT_LIMIT: i64 = 50;
const LIST_PAYMENTS_RETRIES: u32 = 2;
const LIST_PAYMENTS_RETRY_BACKOFF_SECONDS: f64 = 1.0;
const GRACE_PERIOD_MINUTES: i64 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconciliationResult {
    pub purchase_id: String,
    pub gateway_order_id: String,
    /// `completed` | `attempt_failed` | `left_pending` | `api_error` | `amount_mismatch` | `would_complete` |
    /// `would_leave_pending` | `double_capture` | `order_recovered` | `would_recover_order`.
    pub action: &'static str,
}

fn result(purchase_id: &str, order_id: &str, action: &'static str) -> ReconciliationResult {
    ReconciliationResult {
        purchase_id: purchase_id.to_owned(),
        gateway_order_id: order_id.to_owned(),
        action,
    }
}

fn minutes_ago(minutes: i64) -> UtcTime {
    UtcTime::now().add_micros(minutes.saturating_mul(-60_000_000))
}

/// `_list_payments_with_retries`: bounded retries; `None` (leave alone, log, move on) when every attempt fails,
/// so an API outage or rate limit never corrupts local state. A disabled gateway is not retried.
async fn list_payments_with_retries(deps: &JobDeps, order_id: &str) -> Res<Option<Vec<Value>>> {
    let mut last_error = String::new();
    for attempt in 0..=LIST_PAYMENTS_RETRIES {
        match deps.razorpay.list_order_payments(order_id).await {
            Ok(payments) => return Ok(Some(payments)),
            Err(RzError::Disabled) => return Err(RzError::Disabled.into()),
            Err(error) => {
                last_error = error.to_string();
                if attempt < LIST_PAYMENTS_RETRIES {
                    let delay = LIST_PAYMENTS_RETRY_BACKOFF_SECONDS * f64::from(attempt + 1);
                    tokio::time::sleep(Duration::from_secs_f64(delay)).await;
                }
            }
        }
    }
    log_event!(
        warn,
        "reconciliation_list_payments_failed",
        order_id = order_id,
        error = last_error
    );
    Ok(None)
}

/// `resolve_ambiguous_order_creations`.
pub async fn resolve_ambiguous_order_creations(
    deps: &JobDeps,
    dry_run: bool,
    limit: i64,
) -> Res<Vec<ReconciliationResult>> {
    if !deps.razorpay.ready() {
        return Ok(Vec::new());
    }
    let grace_cutoff = minutes_ago(GRACE_PERIOD_MINUTES);
    let mut tx = deps
        .store
        .begin(Scope::System(Purpose::Reconciliation))
        .await?;
    let ambiguous = attempts_db::ambiguous_before(&mut tx, grace_cutoff, limit).await?;
    tx.commit().await?;

    let mut results = Vec::new();
    for attempt in ambiguous {
        let purchase_id = attempt.purchase_id.clone();
        let receipt = attempt
            .pending_receipt
            .clone()
            .ok_or_else(|| Fail::unexpected("ambiguous attempt has no receipt"))?;
        let order = match deps.razorpay.find_order_by_receipt(&receipt).await {
            Ok(order) => order,
            Err(RzError::Disabled) => return Err(RzError::Disabled.into()),
            Err(error) => {
                log_event!(
                    warn,
                    "reconciliation_ambiguous_order_lookup_failed",
                    purchase_id = purchase_id,
                    error = error.to_string()
                );
                results.push(result(&purchase_id, "", "api_error"));
                continue;
            }
        };
        let Some(order) = order else {
            // Still unresolved: NOT proof the order does not exist; eligible for the next pass.
            results.push(result(
                &purchase_id,
                "",
                if dry_run {
                    "would_leave_pending"
                } else {
                    "left_pending"
                },
            ));
            continue;
        };
        let order_id = match order.get("id") {
            Some(Value::String(id)) => id.clone(),
            _ => return Err(Fail::unexpected("razorpay order response has no string id")),
        };
        if dry_run {
            results.push(result(&purchase_id, &order_id, "would_recover_order"));
            continue;
        }
        let mut tx = deps
            .store
            .begin(Scope::System(Purpose::Reconciliation))
            .await?;
        attempts_db::resolve_order_id(&mut tx, &attempt.id, &order_id).await?;
        // The purchase only needs backfilling if it still has no order id (it may have been superseded by a
        // retry, in which case its own order id must not be touched).
        purchases::backfill_gateway_order_id(&mut tx, &purchase_id, &order_id).await?;
        tx.commit().await?;
        results.push(result(&purchase_id, &order_id, "order_recovered"));
    }
    Ok(results)
}

/// `reconcile_stale_purchases`.
pub async fn reconcile_stale_purchases(
    deps: &JobDeps,
    dry_run: bool,
    max_age_minutes: i64,
    limit: i64,
) -> Res<Vec<ReconciliationResult>> {
    if !deps.razorpay.ready() {
        log_event!(info, "reconciliation_skipped_razorpay_disabled");
        return Ok(Vec::new());
    }
    let grace_cutoff = minutes_ago(GRACE_PERIOD_MINUTES);
    let mut tx = deps
        .store
        .begin(Scope::System(Purpose::Reconciliation))
        .await?;
    let purchase_ids =
        purchases::stale_pending_ids(&mut tx, minutes_ago(max_age_minutes), limit).await?;
    tx.commit().await?;

    let mut results = Vec::new();
    for purchase_id in &purchase_ids {
        let mut tx = deps
            .store
            .begin(Scope::System(Purpose::Reconciliation))
            .await?;
        let attempts = attempts_db::non_final(&mut tx, purchase_id, grace_cutoff).await?;
        tx.commit().await?;
        if attempts.is_empty() {
            results.push(result(purchase_id, "", "left_pending"));
            continue;
        }

        // Oldest first: a late capture on an older, superseded attempt is as real as one on the current one.
        for attempt in attempts {
            // `attempt.gateway_order_id` is not filtered for NULL by legacy (an ambiguous attempt old enough
            // lands here and is listed as "None", which Razorpay rejects: an `api_error` result).
            let order_id = attempt
                .gateway_order_id
                .clone()
                .unwrap_or_else(|| "None".to_owned());
            let Some(payments) = list_payments_with_retries(deps, &order_id).await? else {
                results.push(result(purchase_id, &order_id, "api_error"));
                continue;
            };

            let captured = payments
                .iter()
                .find(|p| p.get("status").and_then(Value::as_str) == Some("captured"));
            let Some(captured) = captured else {
                if attempt_cannot_succeed(&payments) {
                    if !dry_run {
                        let mut tx = deps
                            .store
                            .begin(Scope::System(Purpose::Reconciliation))
                            .await?;
                        let row = purchases::lock_by_id(&mut tx, purchase_id).await?;
                        if let Some(row) = row
                            && !is_final(&row.status)
                        {
                            attempts_db::mark_failed(&mut tx, &order_id).await?;
                        }
                        tx.commit().await?;
                    }
                    results.push(result(purchase_id, &order_id, "attempt_failed"));
                } else {
                    // Authorized-but-uncaptured, or no payment attempts yet: genuinely ambiguous.
                    results.push(result(
                        purchase_id,
                        &order_id,
                        if dry_run {
                            "would_leave_pending"
                        } else {
                            "left_pending"
                        },
                    ));
                }
                continue;
            };

            // Authoritative captured-payment evidence.
            let mut tx = deps
                .store
                .begin(Scope::System(Purpose::Reconciliation))
                .await?;
            let Some(row) = purchases::lock_by_id(&mut tx, purchase_id).await? else {
                tx.commit().await?;
                continue;
            };

            if is_final(&row.status) {
                let settled = attempts_db::captured_order_id(&mut tx, purchase_id).await?;
                if let Some(settled) = settled
                    && settled != order_id
                {
                    log_double_capture(purchase_id, &settled, &order_id);
                    if !dry_run {
                        attempts_db::mark_captured(&mut tx, &order_id).await?;
                    }
                    tx.commit().await?;
                    results.push(result(purchase_id, &order_id, "double_capture"));
                    continue;
                }
                tx.commit().await?;
                results.push(result(purchase_id, &order_id, "left_pending"));
                continue;
            }

            let paid_amount = captured
                .get("amount")
                .and_then(paise_to_rupees_str)
                .ok_or_else(|| Fail::unexpected("captured payment has no usable amount"))?;
            let paid_currency = match captured.get("currency") {
                None | Some(Value::Null) => None,
                Some(v) => Some(py_str(v)),
            };

            if dry_run {
                log_event!(
                    info,
                    "reconciliation_dry_run_would_complete",
                    purchase_id = purchase_id,
                    gateway_order_id = order_id
                );
                tx.rollback().await?;
                results.push(result(purchase_id, &order_id, "would_complete"));
                continue;
            }

            let payment_reference = captured.get("id").and_then(Value::as_str);
            match settle_purchase_success(
                &mut tx,
                &row,
                payment_reference,
                Some(&paid_amount),
                paid_currency.as_deref(),
                "reconciliation",
            )
            .await
            {
                Ok(_) => {}
                Err(Fail::Mismatch(m)) => {
                    log_event!(
                        error,
                        "reconciliation_amount_mismatch",
                        purchase_id = purchase_id,
                        gateway_order_id = order_id,
                        expected_cents = m.expected_cents,
                        expected_currency = m.expected_currency,
                        paid_amount = m.paid_amount,
                        paid_currency = m.paid_currency
                    );
                    tx.rollback().await?;
                    results.push(result(purchase_id, &order_id, "amount_mismatch"));
                    continue;
                }
                Err(other) => return Err(other),
            }
            attempts_db::mark_captured(&mut tx, &order_id).await?;
            tx.commit().await?;
            results.push(result(purchase_id, &order_id, "completed"));
        }
    }

    log_event!(
        info,
        "reconciliation_run_complete",
        candidates = purchase_ids.len(),
        dry_run = dry_run,
        max_age_minutes = max_age_minutes
    );
    Ok(results)
}
