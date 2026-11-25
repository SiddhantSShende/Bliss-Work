//! `support_donations` (ports `routes/donations.py`, `donation_queries.py`, `routes/donation_confirmation.py`
//! and the donation branch of `routes/razorpay_webhook.py`). D-01 classes as in `store::purchases`
//! (O / I / S). The treatment of `support_donations` (tenant-owned or global) is D-01 question 3.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use sqlx::Row;

use super::{StoreResult, uid};

const COLS: &str = "id::text, user_id::text, org_id::text, amount_usd::text, amount_inr_paise, status, \
    gateway_order_id, gateway_payment_id, receipt";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DonationRow {
    pub id: String,
    pub user_id: String,
    pub org_id: String,
    /// `str(row.amount_usd)`: `numeric(12,2)` text, e.g. `5.00`.
    pub amount_usd: String,
    pub amount_inr_paise: i64,
    pub status: String,
    pub gateway_order_id: Option<String>,
    pub gateway_payment_id: Option<String>,
    pub receipt: String,
}

fn from_row(r: &sqlx::postgres::PgRow) -> StoreResult<DonationRow> {
    Ok(DonationRow {
        id: r.try_get(0)?,
        user_id: r.try_get(1)?,
        org_id: r.try_get(2)?,
        amount_usd: r.try_get(3)?,
        amount_inr_paise: r.try_get(4)?,
        status: r.try_get(5)?,
        gateway_order_id: r.try_get(6)?,
        gateway_payment_id: r.try_get(7)?,
        receipt: r.try_get(8)?,
    })
}

/// O. `routes/donations.py:94`.
pub async fn existing_by_key(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    key: &str,
) -> StoreResult<Option<DonationRow>> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM support_donations WHERE org_id = $1 AND user_id = $2 AND idempotency_key = $3"
    ))
    .bind(org)
    .bind(user)
    .bind(key)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

#[derive(Clone, Debug)]
pub struct NewDonation {
    pub id: uuid::Uuid,
    pub user_id: String,
    pub org_id: String,
    /// `numeric` text of the validated USD amount.
    pub amount_usd: String,
    pub amount_inr_paise: i64,
    /// Python `repr(float)` of the FX rate.
    pub fx_rate: String,
    pub idempotency_key: String,
    pub receipt: String,
}

/// O (write). `routes/donations.py:123`; `None` when another request won the idempotency race.
pub async fn insert_pending(tx: &mut Tx, d: &NewDonation) -> StoreResult<Option<DonationRow>> {
    let (user, org) = (uid(&d.user_id)?, uid(&d.org_id)?);
    let row = sqlx::query(&format!(
        "INSERT INTO support_donations ( \
            id, user_id, org_id, amount_usd, amount_inr_paise, fx_rate, status, idempotency_key, receipt \
         ) VALUES ($1, $2, $3, $4::numeric, $5, $6::numeric, 'pending', $7, $8) \
         ON CONFLICT DO NOTHING RETURNING {COLS}"
    ))
    .bind(d.id)
    .bind(user)
    .bind(org)
    .bind(&d.amount_usd)
    .bind(d.amount_inr_paise)
    .bind(&d.fx_rate)
    .bind(&d.idempotency_key)
    .bind(&d.receipt)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// O. `donation_queries._fetch_donation`.
pub async fn fetch(
    tx: &mut Tx,
    donation_id: &str,
    user_id: &str,
    org_id: &str,
) -> StoreResult<Option<DonationRow>> {
    let (id, user, org) = (uid(donation_id)?, uid(user_id)?, uid(org_id)?);
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM support_donations WHERE id = $1 AND user_id = $2 AND org_id = $3"
    ))
    .bind(id)
    .bind(user)
    .bind(org)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// I. `donation_confirmation.py:92`.
pub async fn fetch_by_id(tx: &mut Tx, donation_id: &str) -> StoreResult<Option<DonationRow>> {
    let id = uid(donation_id)?;
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM support_donations WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// I. `donation_confirmation.py:76`.
pub async fn lock_by_id(tx: &mut Tx, donation_id: &str) -> StoreResult<Option<DonationRow>> {
    let id = uid(donation_id)?;
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM support_donations WHERE id = $1 FOR UPDATE"
    ))
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// S. `razorpay_webhook.py:104`: the org is unknown until the order id resolves to this row.
pub async fn lock_by_gateway_order_id(
    tx: &mut Tx,
    gateway_order_id: &str,
) -> StoreResult<Option<DonationRow>> {
    let row = sqlx::query(&format!(
        "SELECT {COLS} FROM support_donations WHERE gateway_order_id = $1 FOR UPDATE"
    ))
    .bind(gateway_order_id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// I. `routes/donations.py:176`.
pub async fn set_gateway_order_id_if_null(
    tx: &mut Tx,
    donation_id: &str,
    order_id: &str,
) -> StoreResult<()> {
    let id = uid(donation_id)?;
    sqlx::query("UPDATE support_donations SET gateway_order_id = $1 WHERE id = $2 AND gateway_order_id IS NULL")
        .bind(order_id)
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// I. `donation_confirmation.py:85`, `razorpay_webhook.py:142`.
pub async fn mark_completed(tx: &mut Tx, donation_id: &str, payment_id: &str) -> StoreResult<()> {
    let id = uid(donation_id)?;
    sqlx::query(
        "UPDATE support_donations SET status = 'completed', gateway_payment_id = $1, completed_at = now() WHERE id = $2",
    )
    .bind(payment_id)
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// I. `donation_confirmation.py:61`: only while still pending.
pub async fn mark_failed_if_pending(tx: &mut Tx, donation_id: &str) -> StoreResult<()> {
    let id = uid(donation_id)?;
    sqlx::query(
        "UPDATE support_donations SET status = 'failed' WHERE id = $1 AND status = 'pending'",
    )
    .bind(id)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// I. `razorpay_webhook.py:133`: unconditional (the caller already checked `status != 'completed'`).
pub async fn mark_failed(tx: &mut Tx, donation_id: &str) -> StoreResult<()> {
    let id = uid(donation_id)?;
    sqlx::query("UPDATE support_donations SET status = 'failed' WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}
