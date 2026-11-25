//! `credit_purchase_attempts` (ports the SQL of `purchase_attempts.py`, `purchase_resolution.py`,
//! `reconciliation.py`). The table has NO `org_id`; it resolves to a tenant only through
//! `purchase_id -> credit_purchases.id`, so every statement here is D-01 class I (by purchase / attempt /
//! gateway order id) and D-01 option B would need `org_id` added to this table first (see the D-01 packet).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use sqlx::Row;

use super::{StoreResult, uid};
use crate::timeutil::UtcTime;

const COLS: &str = "id::text, purchase_id::text, gateway_order_id, pending_receipt, status";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttemptRow {
    pub id: String,
    pub purchase_id: String,
    pub gateway_order_id: Option<String>,
    pub pending_receipt: Option<String>,
    pub status: String,
}

fn from_row(r: &sqlx::postgres::PgRow) -> StoreResult<AttemptRow> {
    Ok(AttemptRow {
        id: r.try_get(0)?,
        purchase_id: r.try_get(1)?,
        gateway_order_id: r.try_get(2)?,
        pending_receipt: r.try_get(3)?,
        status: r.try_get(4)?,
    })
}

/// I. `purchase_attempts.py:33`: persist an attempt BEFORE its order id is known.
pub async fn insert_pending(
    tx: &mut Tx,
    attempt_id: uuid::Uuid,
    purchase_id: &str,
    receipt: &str,
) -> StoreResult<()> {
    let pid = uid(purchase_id)?;
    sqlx::query(
        "INSERT INTO credit_purchase_attempts (id, purchase_id, gateway_order_id, pending_receipt, status) \
         VALUES ($1, $2, NULL, $3, 'pending')",
    )
    .bind(attempt_id)
    .bind(pid)
    .bind(receipt)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// I. `purchase_attempts.py:50`: newest attempt whose order id is still unknown.
pub async fn find_ambiguous(tx: &mut Tx, purchase_id: &str) -> StoreResult<Option<AttemptRow>> {
    let pid = uid(purchase_id)?;
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM credit_purchase_attempts WHERE purchase_id = $1 \
         AND gateway_order_id IS NULL AND status = 'pending' ORDER BY created_at DESC LIMIT 1"
    ))
    .bind(pid)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// I. `purchase_attempts.py:63`.
pub async fn resolve_order_id(
    tx: &mut Tx,
    attempt_id: &str,
    gateway_order_id: &str,
) -> StoreResult<()> {
    let id = uid(attempt_id)?;
    sqlx::query("UPDATE credit_purchase_attempts SET gateway_order_id = $1 WHERE id = $2")
        .bind(gateway_order_id)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// I/S. `purchase_attempts.py:112`: which purchase a Razorpay order id belongs to (superseded orders too).
pub async fn resolve_purchase_id(
    tx: &mut Tx,
    gateway_order_id: &str,
) -> StoreResult<Option<String>> {
    let id: Option<String> = sqlx::query_scalar(
        "SELECT purchase_id::text FROM credit_purchase_attempts WHERE gateway_order_id = $1",
    )
    .bind(gateway_order_id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(id)
}

/// I. `purchase_attempts.py:122`.
pub async fn mark_captured(tx: &mut Tx, gateway_order_id: &str) -> StoreResult<()> {
    sqlx::query(
        "UPDATE credit_purchase_attempts SET status = 'captured' \
         WHERE gateway_order_id = $1 AND status != 'captured'",
    )
    .bind(gateway_order_id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// I. `purchase_attempts.py:136`.
pub async fn mark_failed(tx: &mut Tx, gateway_order_id: &str) -> StoreResult<()> {
    sqlx::query("UPDATE credit_purchase_attempts SET status = 'failed' WHERE gateway_order_id = $1 AND status = 'pending'")
        .bind(gateway_order_id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// I. `purchase_attempts.py:149`: the order id that actually settled the purchase.
pub async fn captured_order_id(tx: &mut Tx, purchase_id: &str) -> StoreResult<Option<String>> {
    let pid = uid(purchase_id)?;
    let row: Option<Option<String>> = sqlx::query_scalar(
        "SELECT gateway_order_id FROM credit_purchase_attempts WHERE purchase_id = $1 AND status = 'captured' LIMIT 1",
    )
    .bind(pid)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.flatten())
}

/// I. `purchase_attempts.py:165` / `purchase_queries.py:61`: the newest attempt.
pub async fn latest(tx: &mut Tx, purchase_id: &str) -> StoreResult<Option<AttemptRow>> {
    let pid = uid(purchase_id)?;
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM credit_purchase_attempts WHERE purchase_id = $1 ORDER BY created_at DESC LIMIT 1"
    ))
    .bind(pid)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// I. `purchase_resolution.py:94`: supersede a resolved, non-captured attempt.
pub async fn supersede(tx: &mut Tx, attempt_id: &str) -> StoreResult<()> {
    let id = uid(attempt_id)?;
    sqlx::query("UPDATE credit_purchase_attempts SET status = 'superseded', superseded_at = now() WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// I. `reconciliation.py:123`: attempts that might still capture (`pending` and `superseded`), oldest first,
/// excluding ones younger than `grace_cutoff`.
pub async fn non_final(
    tx: &mut Tx,
    purchase_id: &str,
    grace_cutoff: UtcTime,
) -> StoreResult<Vec<AttemptRow>> {
    let pid = uid(purchase_id)?;
    let rows = sqlx::query(&format!(
        "SELECT {COLS} FROM credit_purchase_attempts WHERE purchase_id = $1 \
         AND status IN ('pending', 'superseded') AND created_at < $2::timestamptz ORDER BY created_at ASC"
    ))
    .bind(pid)
    .bind(grace_cutoff.isoformat())
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(from_row).collect()
}

/// S. `reconciliation.py:142`: ambiguous attempts across all purchases.
pub async fn ambiguous_before(
    tx: &mut Tx,
    grace_cutoff: UtcTime,
    limit: i64,
) -> StoreResult<Vec<AttemptRow>> {
    let rows = sqlx::query(&format!(
        "SELECT {COLS} FROM credit_purchase_attempts WHERE gateway_order_id IS NULL \
         AND status = 'pending' AND created_at < $1::timestamptz ORDER BY created_at ASC LIMIT $2"
    ))
    .bind(grace_cutoff.isoformat())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(from_row).collect()
}
