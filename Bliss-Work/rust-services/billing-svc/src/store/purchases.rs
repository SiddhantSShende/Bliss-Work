//! `credit_purchases` (ports `purchase_queries.py`, the SQL of `routes/purchases.py`,
//! `purchase_settlement.py`, `purchase_order_orchestration.py`, `routes/razorpay_webhook.py`,
//! `reconciliation.py`).
//!
//! D-01 classes: O = `org_id` predicate; I = by `id` only, reached after an org-scoped check (request paths) or
//! after resolving a gateway order id (webhook / reconciliation, where the org is unknown by design);
//! S = scan across orgs. The I and S statements are the ones D-01 may change.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use sqlx::Row;

use super::{StoreResult, ts, uid};
use crate::timeutil::UtcTime;

/// The columns the service reads (legacy used `SELECT *`; no other column is read anywhere).
const COLS: &str = "id::text, org_id::text, status, credits, requested_credits, amount_cents, currency, \
    total_payable_inr_cents, base_inr_cents, gst_inr_cents, display_currency, \
    display_currency_amount::text, gateway_order_id, idempotency_key";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PurchaseRow {
    pub id: String,
    pub org_id: String,
    pub status: String,
    pub credits: i64,
    pub requested_credits: Option<i64>,
    pub amount_cents: i64,
    pub currency: String,
    pub total_payable_inr_cents: Option<i64>,
    pub base_inr_cents: Option<i64>,
    pub gst_inr_cents: Option<i64>,
    pub display_currency: Option<String>,
    pub display_currency_amount: Option<String>,
    pub gateway_order_id: Option<String>,
    pub idempotency_key: Option<String>,
}

impl PurchaseRow {
    /// `int(row.requested_credits or row.credits)`.
    pub fn credits_to_grant(&self) -> i64 {
        match self.requested_credits {
            Some(n) if n != 0 => n,
            _ => self.credits,
        }
    }

    /// `int(row.total_payable_inr_cents or row.amount_cents)` as used for the Razorpay order amount.
    /// (Python's `or` also falls through on 0.)
    pub fn order_amount_paise(&self) -> i64 {
        match self.total_payable_inr_cents {
            Some(n) if n != 0 => n,
            _ => self.amount_cents,
        }
    }
}

fn from_row(r: &sqlx::postgres::PgRow) -> StoreResult<PurchaseRow> {
    Ok(PurchaseRow {
        id: r.try_get(0)?,
        org_id: r.try_get(1)?,
        status: r.try_get(2)?,
        credits: r.try_get(3)?,
        requested_credits: r.try_get(4)?,
        amount_cents: r.try_get(5)?,
        currency: r.try_get(6)?,
        total_payable_inr_cents: r.try_get(7)?,
        base_inr_cents: r.try_get(8)?,
        gst_inr_cents: r.try_get(9)?,
        display_currency: r.try_get(10)?,
        display_currency_amount: r.try_get(11)?,
        gateway_order_id: r.try_get(12)?,
        idempotency_key: r.try_get(13)?,
    })
}

/// O. `purchase_queries.py:_has_completed_purchase`.
pub async fn has_completed(tx: &mut Tx, org_id: &str) -> StoreResult<bool> {
    let org = uid(org_id)?;
    let row = sqlx::query(
        "SELECT 1 FROM credit_purchases WHERE org_id = $1 AND status = 'completed' LIMIT 1",
    )
    .bind(org)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.is_some())
}

/// O. `_fetch_purchase_for_org`.
pub async fn fetch_for_org(
    tx: &mut Tx,
    purchase_id: &str,
    org_id: &str,
) -> StoreResult<Option<PurchaseRow>> {
    let (id, org) = (uid(purchase_id)?, uid(org_id)?);
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM credit_purchases WHERE id = $1 AND org_id = $2"
    ))
    .bind(id)
    .bind(org)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// I. `_fetch_purchase` (`purchase_queries.py:44`; callers `purchase_resolution.py:114,184`,
/// `purchase_order_orchestration.py:163,221,230`): by id only.
pub async fn fetch_by_id(tx: &mut Tx, purchase_id: &str) -> StoreResult<Option<PurchaseRow>> {
    let id = uid(purchase_id)?;
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM credit_purchases WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// I. `SELECT * ... WHERE id FOR UPDATE` (`purchase_resolution.py:159`, `razorpay_webhook.py:152`,
/// `reconciliation.py:271,294`): the row lock every settlement starts from.
pub async fn lock_by_id(tx: &mut Tx, purchase_id: &str) -> StoreResult<Option<PurchaseRow>> {
    let id = uid(purchase_id)?;
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM credit_purchases WHERE id = $1 FOR UPDATE"
    ))
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// O. `_existing_by_key`.
pub async fn existing_by_key(
    tx: &mut Tx,
    org_id: &str,
    key: &str,
) -> StoreResult<Option<PurchaseRow>> {
    let org = uid(org_id)?;
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM credit_purchases WHERE org_id = $1 AND idempotency_key = $2"
    ))
    .bind(org)
    .bind(key)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

#[derive(Clone, Debug)]
pub struct NewPurchase {
    pub id: uuid::Uuid,
    pub org_id: String,
    pub credits: i64,
    pub amount_cents: i64,
    pub idempotency_key: String,
    pub display_currency: Option<String>,
    /// `str(Decimal)`.
    pub display_currency_amount: Option<String>,
    pub uplift_pct: String,
    /// `json.dumps(q.breakdown)`.
    pub breakdown_json: String,
    pub fx_rate_used: String,
    pub fx_rate_source: String,
    pub fx_quoted_at: UtcTime,
    pub base_inr_cents: i64,
    pub gst_inr_cents: i64,
    pub total_payable_inr_cents: i64,
}

/// O (write). `routes/purchases.py:113`. `ON CONFLICT DO NOTHING` with no target on purpose (it also covers
/// the partial unique index on `(org_id, idempotency_key)`); `None` means another request won the race.
pub async fn insert_pending(tx: &mut Tx, p: &NewPurchase) -> StoreResult<Option<PurchaseRow>> {
    let org = uid(&p.org_id)?;
    let row = sqlx::query(&format!(
        "INSERT INTO credit_purchases ( \
            id, org_id, credits, amount_cents, currency, payment_provider, status, \
            idempotency_key, requested_credits, display_currency, display_currency_amount, \
            uplift_pct, calculation_breakdown, fx_rate_used, fx_rate_source, fx_quoted_at, \
            base_inr_cents, gst_inr_cents, total_payable_inr_cents \
         ) VALUES ( \
            $1, $2, $3, $4, 'inr', 'razorpay', 'pending', \
            $5, $6, $7, $8::numeric, \
            $9::numeric, CAST($10 AS jsonb), $11::numeric, $12, $13::timestamptz, \
            $14, $15, $16 \
         ) ON CONFLICT DO NOTHING RETURNING {COLS}"
    ))
    .bind(p.id)
    .bind(org)
    .bind(p.credits)
    .bind(p.amount_cents)
    .bind(&p.idempotency_key)
    .bind(p.credits)
    .bind(&p.display_currency)
    .bind(&p.display_currency_amount)
    .bind(&p.uplift_pct)
    .bind(&p.breakdown_json)
    .bind(&p.fx_rate_used)
    .bind(&p.fx_rate_source)
    .bind(p.fx_quoted_at.isoformat())
    .bind(p.base_inr_cents)
    .bind(p.gst_inr_cents)
    .bind(p.total_payable_inr_cents)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// I. `purchase_order_orchestration.py:166`: set the current attempt's order id.
pub async fn set_gateway_order_id(
    tx: &mut Tx,
    purchase_id: &str,
    order_id: &str,
) -> StoreResult<()> {
    let id = uid(purchase_id)?;
    sqlx::query("UPDATE credit_purchases SET gateway_order_id = $1 WHERE id = $2")
        .bind(order_id)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// S. `reconciliation.py:208`: backfill only while the purchase still has no order id.
pub async fn backfill_gateway_order_id(
    tx: &mut Tx,
    purchase_id: &str,
    order_id: &str,
) -> StoreResult<()> {
    let id = uid(purchase_id)?;
    sqlx::query("UPDATE credit_purchases SET gateway_order_id = $1 WHERE id = $2 AND gateway_order_id IS NULL")
        .bind(order_id)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// I. `purchase_settlement.py:159`: complete a locked purchase.
pub async fn mark_completed(
    tx: &mut Tx,
    purchase_id: &str,
    payment_reference: Option<&str>,
) -> StoreResult<()> {
    let id = uid(purchase_id)?;
    sqlx::query(
        "UPDATE credit_purchases SET status = 'completed', completed_at = now(), \
         payment_reference = $1, failed_reason = NULL WHERE id = $2",
    )
    .bind(payment_reference)
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// I. `purchase_settlement.py:208`: record an attempt-level failure without changing the status.
pub async fn set_failed_reason(tx: &mut Tx, purchase_id: &str, reason: &str) -> StoreResult<()> {
    let id = uid(purchase_id)?;
    sqlx::query("UPDATE credit_purchases SET failed_reason = $1 WHERE id = $2")
        .bind(reason)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// I. `purchase_settlement.py:251`: terminal order-level failure.
pub async fn mark_order_failure(
    tx: &mut Tx,
    purchase_id: &str,
    status: &str,
    reason: &str,
    payment_reference: Option<&str>,
) -> StoreResult<()> {
    let id = uid(purchase_id)?;
    sqlx::query(
        "UPDATE credit_purchases SET status = $1, failed_reason = $2, \
         payment_reference = COALESCE(payment_reference, $3) WHERE id = $4",
    )
    .bind(status)
    .bind(reason)
    .bind(payment_reference)
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// I. `razorpay_webhook.py:161`: the whole webhook payload, kept for audit.
pub async fn set_gateway_last_event(
    tx: &mut Tx,
    purchase_id: &str,
    event_json: &str,
) -> StoreResult<()> {
    let id = uid(purchase_id)?;
    sqlx::query("UPDATE credit_purchases SET gateway_last_event = CAST($1 AS jsonb) WHERE id = $2")
        .bind(event_json)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// S. `reconciliation.py:102`: pending purchases with an order id older than `cutoff`, oldest first.
pub async fn stale_pending_ids(
    tx: &mut Tx,
    cutoff: UtcTime,
    limit: i64,
) -> StoreResult<Vec<String>> {
    let rows = sqlx::query(
        "SELECT id::text FROM credit_purchases WHERE status = 'pending' \
         AND gateway_order_id IS NOT NULL AND created_at < $1::timestamptz \
         ORDER BY created_at ASC LIMIT $2",
    )
    .bind(cutoff.isoformat())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|r| -> StoreResult<String> { Ok(r.try_get::<String, _>(0)?) })
        .collect()
}

/// Created-at as text, for the tests/diagnostics that need it.
#[allow(dead_code)]
pub fn created_at_sql() -> String {
    ts("created_at")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(requested: Option<i64>, total: Option<i64>) -> PurchaseRow {
        PurchaseRow {
            id: "i".into(),
            org_id: "o".into(),
            status: "pending".into(),
            credits: 7,
            requested_credits: requested,
            amount_cents: 500,
            currency: "inr".into(),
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
    fn python_or_semantics_fall_through_on_none_and_zero() {
        assert_eq!(row(Some(10), None).credits_to_grant(), 10);
        assert_eq!(row(None, None).credits_to_grant(), 7);
        assert_eq!(row(Some(0), None).credits_to_grant(), 7);
        assert_eq!(row(None, Some(900)).order_amount_paise(), 900);
        assert_eq!(row(None, Some(0)).order_amount_paise(), 500);
        assert_eq!(row(None, None).order_amount_paise(), 500);
    }
}
