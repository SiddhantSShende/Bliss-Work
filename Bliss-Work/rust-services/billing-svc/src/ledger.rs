//! Credit ledger: atomic, idempotent grants and debits against `billing_accounts` + the append-only
//! `credit_ledger` (port of `app/ledger.py`).
//!
//! * Every mutation locks the account row `FOR UPDATE` before reading the balance, inside the caller's
//!   transaction: concurrent debits serialize, `balance_after` is trustworthy, overspend is impossible.
//! * Idempotency: `(org_id, idempotency_key)` is unique; a retried call re-reads and returns the ORIGINAL
//!   entry. A debit additionally takes `pg_advisory_xact_lock(hashtext('credit-debit:{org}:{key}'))` BEFORE the
//!   exemption check so two concurrent retries cannot consume two exemption slots.
//! * Every ledger mutation re-evaluates the low-balance alert (`membership.low_balance`, at most once per org
//!   per UTC day while below the threshold; re-armed when the balance is back at/above it).
//! * Nothing here commits: the caller owns the transaction.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::json;
use uuid::Uuid;

use crate::error::{Fail, InsufficientCredits, Res};
use crate::exemptions::Exemptions;
use crate::pyval::{number_as_int, py_str, truthy};
use crate::store::ledger as db;
use crate::store::outbox::{BILLING_EVENTS_TOPIC, enqueue};
use crate::store::{catalog, uid};
use crate::timeutil::UtcTime;

pub use crate::store::ledger::LedgerEntry;

const DEFAULT_LOW_BALANCE_THRESHOLD_CREDITS: i64 = 20;

/// `_low_balance_threshold`: `billing_pricing['low_balance_threshold_credits']` as an int, else 20.
async fn low_balance_threshold(tx: &mut Tx) -> Res<i64> {
    let value = catalog::pricing_value(tx, "low_balance_threshold_credits").await?;
    Ok(value
        .as_ref()
        .and_then(number_as_int)
        .unwrap_or(DEFAULT_LOW_BALANCE_THRESHOLD_CREDITS))
}

/// `_lock_or_create_account`: lock the account row (creating it at 0 first if needed), return the balance.
async fn lock_or_create_account(tx: &mut Tx, org_id: &str) -> Res<i64> {
    if let Some(balance) = db::lock_account(tx, org_id).await? {
        return Ok(balance);
    }
    // INSERT .. ON CONFLICT DO NOTHING + re-SELECT FOR UPDATE: two concurrent first touches race the INSERT,
    // not the balance read.
    db::create_account_if_absent(tx, org_id).await?;
    db::lock_account(tx, org_id)
        .await?
        .ok_or_else(|| Fail::unexpected("billing account missing after insert"))
}

/// `_sync_low_balance_alert`.
async fn sync_low_balance_alert(tx: &mut Tx, org_id: &str, new_balance: i64) -> Res<()> {
    let threshold = low_balance_threshold(tx).await?;
    if new_balance >= threshold {
        db::rearm_low_balance(tx, org_id).await?;
        return Ok(());
    }
    let (armed, last_alerted_on) = db::lock_low_balance_state(tx, org_id).await?;
    let now = UtcTime::now();
    let today = now.date_string();
    if !armed && last_alerted_on.as_deref() == Some(today.as_str()) {
        return Ok(()); // already alerted today and still below the threshold: no duplicate
    }
    db::mark_low_balance_alerted(tx, org_id, &today).await?;
    enqueue(
        tx,
        BILLING_EVENTS_TOPIC,
        org_id,
        &json!({
            "kind": "membership.low_balance",
            "orgId": org_id,
            "balance": new_balance,
            "thresholdCredits": threshold,
            "occurredAt": now.isoformat(),
        }),
    )
    .await?;
    Ok(())
}

async fn apply_delta(
    tx: &mut Tx,
    org_id: &str,
    delta: i64,
    reason: &str,
    reference_type: Option<&str>,
    reference_id: Option<&str>,
    idempotency_key: Option<&str>,
) -> Res<LedgerEntry> {
    if let Some(key) = idempotency_key
        && let Some(existing) = db::existing_entry(tx, org_id, key).await?
    {
        return Ok(existing);
    }
    let balance = lock_or_create_account(tx, org_id).await?;
    let new_balance = balance
        .checked_add(delta)
        .ok_or_else(|| Fail::unexpected("balance overflow"))?;
    if new_balance < 0 {
        return Err(InsufficientCredits {
            org_id: org_id.to_owned(),
            balance,
            amount: delta.checked_neg().unwrap_or(i64::MAX),
        }
        .into());
    }
    db::set_balance(tx, org_id, new_balance).await?;
    let entry_id = Uuid::now_v7();
    let entry = LedgerEntry {
        id: entry_id.to_string(),
        org_id: org_id.to_owned(),
        delta,
        balance_after: new_balance,
        reason: reason.to_owned(),
        reference_type: reference_type.map(str::to_owned),
        reference_id: reference_id.map(str::to_owned),
        idempotency_key: idempotency_key.map(str::to_owned),
    };
    db::insert_entry(tx, entry_id, &entry).await?;
    // The single choke point for every balance change: grants, debits, renewals.
    sync_low_balance_alert(tx, org_id, new_balance).await?;
    Ok(entry)
}

/// `grant_credits`: `amount` must be positive and `org_id` a uuid (`ValueError` -> 500 in legacy).
pub async fn grant_credits(
    tx: &mut Tx,
    org_id: &str,
    amount: i64,
    reason: &str,
    reference_type: Option<&str>,
    reference_id: Option<&str>,
    idempotency_key: Option<&str>,
) -> Res<LedgerEntry> {
    if amount <= 0 {
        return Err(Fail::unexpected("grant amount must be positive"));
    }
    uid(org_id)?;
    apply_delta(
        tx,
        org_id,
        amount,
        reason,
        reference_type,
        reference_id,
        idempotency_key,
    )
    .await
}

pub struct DebitRequest<'a> {
    pub org_id: &'a str,
    pub amount: i64,
    pub reason: &'a str,
    pub reference_type: Option<&'a str>,
    pub reference_id: Option<&'a str>,
    pub idempotency_key: Option<&'a str>,
    pub user_id: Option<&'a str>,
    pub module_key: Option<&'a str>,
    pub feature_key: Option<&'a str>,
}

/// `debit_credits`: honours a live admin exemption first (a zero-delta `exemption_applied` entry keeps the
/// ledger append-only and the usage auditable), else debits; `InsufficientCredits` rather than going negative.
pub async fn debit_credits(
    tx: &mut Tx,
    exemptions: &Exemptions,
    req: DebitRequest<'_>,
) -> Res<LedgerEntry> {
    if req.amount <= 0 {
        return Err(Fail::unexpected("debit amount must be positive"));
    }
    uid(req.org_id)?;
    if let Some(key) = req.idempotency_key {
        db::lock_debit_idempotency(tx, req.org_id, key).await?;
        if let Some(existing) = db::existing_entry(tx, req.org_id, key).await? {
            return Ok(existing);
        }
    }
    let exemption = exemptions
        .check(
            req.org_id,
            req.user_id,
            req.module_key,
            req.feature_key,
            true,
        )
        .await;
    if let Some(exemption) = exemption {
        // `str(exemption.get("id") or "")`
        let exemption_id = match exemption.get("id") {
            Some(v) if truthy(v) => py_str(v),
            _ => String::new(),
        };
        return apply_delta(
            tx,
            req.org_id,
            0,
            "exemption_applied",
            Some("exemption"),
            Some(&exemption_id),
            req.idempotency_key,
        )
        .await;
    }
    apply_delta(
        tx,
        req.org_id,
        req.amount
            .checked_neg()
            .ok_or_else(|| Fail::unexpected("amount overflow"))?,
        req.reason,
        req.reference_type,
        req.reference_id,
        req.idempotency_key,
    )
    .await
}

/// `reconcile_balance`: recompute from the append-only ledger and compare; read-only, never corrects.
pub struct Reconciled {
    pub org_id: String,
    pub stored_balance: i64,
    pub computed_balance: i64,
    pub matches: bool,
}

pub async fn reconcile_balance(tx: &mut Tx, org_id: &str) -> Res<Reconciled> {
    let stored = db::get_balance(tx, org_id).await?;
    let computed = db::ledger_sum(tx, org_id).await?;
    Ok(Reconciled {
        org_id: org_id.to_owned(),
        stored_balance: stored,
        computed_balance: computed,
        matches: stored == computed,
    })
}
