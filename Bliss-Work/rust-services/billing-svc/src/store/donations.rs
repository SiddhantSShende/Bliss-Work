//! `support_donations` and `support_donation_transitions` (ports `routes/donations.py`, `donation_queries.py`,
//! `routes/internal_donations.py`, `donation_sync.py` and the donation branch of `routes/razorpay_webhook.py`,
//! schema of migration `0011_donations_via_aeiv.sql`). D-01 classes as in `store::purchases`
//! (O = org-filtered / I = by id only / S = system-wide by design). The treatment of `support_donations`
//! (tenant-owned or global) is D-01 question 3.
//!
//! Donations emit NO outbox events and no Kafka messages (legacy neither): the only writers are the donor's
//! `POST /donations` (a pending row), `donation_sync` (AEIV snapshots) and the legacy Razorpay webhook branch.

use bliss_db::Tx;
use sqlx::Row;

use super::{StoreResult, parse_ts, ts, uid};
use crate::timeutil::UtcTime;

fn cols() -> String {
    format!(
        "id::text, user_id::text, org_id::text, amount_usd::text, amount_minor, currency, \
         amount_refunded_minor, status, payment_provider, aeiv_order_id, payment_reference, gateway_order_id, \
         gateway_payment_id, amount_inr_paise, {}, {}, {}",
        ts("created_at"),
        ts("completed_at"),
        ts("updated_at")
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DonationRow {
    pub id: String,
    pub user_id: String,
    pub org_id: String,
    /// `str(row.amount_usd)`: `numeric(12,2)` text, e.g. `5.00`.
    pub amount_usd: String,
    /// Generated column `(amount_usd * 100)::bigint`.
    pub amount_minor: i64,
    pub currency: String,
    pub amount_refunded_minor: i64,
    pub status: String,
    pub payment_provider: String,
    pub aeiv_order_id: Option<String>,
    pub payment_reference: Option<String>,
    pub gateway_order_id: Option<String>,
    pub gateway_payment_id: Option<String>,
    /// NULL for AEIV-owned rows (migration 0011 relaxed the column).
    pub amount_inr_paise: Option<i64>,
    pub created_at: UtcTime,
    pub completed_at: Option<UtcTime>,
    pub updated_at: UtcTime,
}

fn from_row(r: &sqlx::postgres::PgRow) -> StoreResult<DonationRow> {
    let required = |text: Option<String>| parse_ts(text)?.ok_or(bliss_db::DbError::Other(None));
    Ok(DonationRow {
        id: r.try_get(0)?,
        user_id: r.try_get(1)?,
        org_id: r.try_get(2)?,
        amount_usd: r.try_get(3)?,
        amount_minor: r.try_get(4)?,
        currency: r.try_get(5)?,
        amount_refunded_minor: r.try_get(6)?,
        status: r.try_get(7)?,
        payment_provider: r.try_get(8)?,
        aeiv_order_id: r.try_get(9)?,
        payment_reference: r.try_get(10)?,
        gateway_order_id: r.try_get(11)?,
        gateway_payment_id: r.try_get(12)?,
        amount_inr_paise: r.try_get(13)?,
        created_at: required(r.try_get(14)?)?,
        completed_at: parse_ts(r.try_get(15)?)?,
        updated_at: required(r.try_get(16)?)?,
    })
}

/// O. `routes/donations.py::_existing_donation_by_key`.
pub async fn existing_by_key(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    key: &str,
) -> StoreResult<Option<DonationRow>> {
    let (org, user) = (uid(org_id)?, uid(user_id)?);
    let row = sqlx::query(&format!(
        "SELECT {} FROM support_donations WHERE org_id = $1 AND user_id = $2 AND idempotency_key = $3",
        cols()
    ))
    .bind(org)
    .bind(user)
    .bind(key)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// What `_refuse_if_abusive` reads: this user's creations in the last hour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecentCreations {
    pub count: i64,
    /// `ceil(seconds until the oldest of them leaves the one-hour window)`, `None` when there are none.
    pub seconds_until_oldest_expires: Option<i64>,
}

/// O. `_refuse_if_abusive`, first query (counts every row of the user, whatever its provider or status).
pub async fn recent_creations(
    tx: &mut Tx,
    user_id: &str,
    org_id: &str,
) -> StoreResult<RecentCreations> {
    let (user, org) = (uid(user_id)?, uid(org_id)?);
    let row = sqlx::query(
        "SELECT count(*)::bigint, \
                CEIL(EXTRACT(EPOCH FROM (min(created_at) + interval '1 hour' - now()))::numeric)::bigint \
         FROM support_donations \
         WHERE user_id = $1 AND org_id = $2 AND created_at > now() - interval '1 hour'",
    )
    .bind(user)
    .bind(org)
    .fetch_one(tx.conn())
    .await?;
    Ok(RecentCreations {
        count: row.try_get(0)?,
        seconds_until_oldest_expires: row.try_get(1)?,
    })
}

/// O. `_refuse_if_abusive`, second query: an AEIV donation still pending and younger than `open_minutes`.
pub async fn has_open_aeiv_donation(
    tx: &mut Tx,
    user_id: &str,
    org_id: &str,
    open_minutes: i64,
) -> StoreResult<bool> {
    let (user, org) = (uid(user_id)?, uid(org_id)?);
    let row = sqlx::query(
        "SELECT 1 FROM support_donations WHERE user_id = $1 AND org_id = $2 AND status = 'pending' \
         AND payment_provider = 'aeiv' AND created_at > now() - make_interval(mins => $3::int) LIMIT 1",
    )
    .bind(user)
    .bind(org)
    .bind(i32::try_from(open_minutes).unwrap_or(i32::MAX))
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.is_some())
}

#[derive(Clone, Debug)]
pub struct NewDonation {
    pub id: uuid::Uuid,
    pub user_id: String,
    pub org_id: String,
    /// `numeric` text of the validated USD amount.
    pub amount_usd: String,
    pub idempotency_key: String,
    pub receipt: String,
}

/// O (write). `_insert_donation`; `None` when another request won the idempotency race.
pub async fn insert_pending(tx: &mut Tx, d: &NewDonation) -> StoreResult<Option<DonationRow>> {
    let (user, org) = (uid(&d.user_id)?, uid(&d.org_id)?);
    let row = sqlx::query(&format!(
        "INSERT INTO support_donations ( \
            id, user_id, org_id, amount_usd, status, idempotency_key, receipt, payment_provider, currency \
         ) VALUES ($1, $2, $3, $4::numeric, 'pending', $5, $6, 'aeiv', 'USD') \
         ON CONFLICT DO NOTHING RETURNING {}",
        cols()
    ))
    .bind(d.id)
    .bind(user)
    .bind(org)
    .bind(&d.amount_usd)
    .bind(&d.idempotency_key)
    .bind(&d.receipt)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// O. `donation_queries._fetch_donation` (`donation_id` is already a canonical uuid string).
pub async fn fetch(
    tx: &mut Tx,
    donation_id: &str,
    user_id: &str,
    org_id: &str,
) -> StoreResult<Option<DonationRow>> {
    let (id, user, org) = (uid(donation_id)?, uid(user_id)?, uid(org_id)?);
    let row = sqlx::query(&format!(
        "SELECT {} FROM support_donations WHERE id = $1 AND user_id = $2 AND org_id = $3",
        cols()
    ))
    .bind(id)
    .bind(user)
    .bind(org)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// O. `donation_queries._list_donations`: newest first, keyset-paged on `(created_at, id)`. A `before` cursor
/// that is not the caller's own row yields an empty page (the subselect is scoped to user and org).
pub async fn list(
    tx: &mut Tx,
    user_id: &str,
    org_id: &str,
    limit: i64,
    before: Option<&str>,
) -> StoreResult<Vec<DonationRow>> {
    let (user, org) = (uid(user_id)?, uid(org_id)?);
    let cursor = if before.is_some() {
        "AND (created_at, id) < (SELECT created_at, id FROM support_donations \
         WHERE id = $4 AND user_id = $1 AND org_id = $2) "
    } else {
        ""
    };
    let sql = format!(
        "SELECT {} FROM support_donations WHERE user_id = $1 AND org_id = $2 {cursor}\
         ORDER BY created_at DESC, id DESC LIMIT $3",
        cols()
    );
    let mut query = sqlx::query(&sql).bind(user).bind(org).bind(limit);
    if let Some(before) = before {
        query = query.bind(uid(before)?);
    }
    let rows = query.fetch_all(tx.conn()).await?;
    rows.iter().map(from_row).collect()
}

/// S. `razorpay_webhook.py`: ONLY donations of the earlier direct-Razorpay flow; an AEIV-owned donation is
/// settled solely by AEIV's events, so a Razorpay event naming its order id resolves to nothing here.
pub async fn lock_razorpay_by_gateway_order_id(
    tx: &mut Tx,
    gateway_order_id: &str,
) -> StoreResult<Option<DonationRow>> {
    let row = sqlx::query(&format!(
        "SELECT {} FROM support_donations WHERE gateway_order_id = $1 AND payment_provider = 'razorpay' \
         FOR UPDATE",
        cols()
    ))
    .bind(gateway_order_id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// I. `razorpay_webhook.py`: legacy-flow rows only (the caller locked one).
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

/// I. `razorpay_webhook.py`: unconditional (the caller already checked `status != 'completed'`).
pub async fn mark_failed(tx: &mut Tx, donation_id: &str) -> StoreResult<()> {
    let id = uid(donation_id)?;
    sqlx::query("UPDATE support_donations SET status = 'failed' WHERE id = $1")
        .bind(id)
        .execute(tx.conn())
        .await?;
    Ok(())
}

// ------------------------------------------------------------------------------------ internal (auth-svc)

/// `GET /internal/.../pending` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingRow {
    pub id: String,
    pub org_id: String,
    pub created_at: UtcTime,
}

/// S. `internal_donations.list_pending`.
pub async fn list_pending(
    tx: &mut Tx,
    min_age_minutes: i64,
    max_age_days: i64,
    limit: i64,
) -> StoreResult<Vec<PendingRow>> {
    let rows = sqlx::query(&format!(
        "SELECT id::text, org_id::text, {} FROM support_donations \
         WHERE status = 'pending' AND payment_provider = 'aeiv' \
         AND created_at <= now() - make_interval(mins => $1::int) \
         AND created_at > now() - make_interval(days => $2::int) \
         ORDER BY created_at LIMIT $3",
        ts("created_at")
    ))
    .bind(i32::try_from(min_age_minutes).unwrap_or(i32::MAX))
    .bind(i32::try_from(max_age_days).unwrap_or(i32::MAX))
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    rows.iter()
        .map(|r| {
            Ok(PendingRow {
                id: r.try_get(0)?,
                org_id: r.try_get(1)?,
                created_at: parse_ts(r.try_get(2)?)?.ok_or(bliss_db::DbError::Other(None))?,
            })
        })
        .collect()
}

/// S. `internal_donations.get_donation`: by id alone (auth-svc is the caller, not a member).
pub async fn fetch_by_id(tx: &mut Tx, donation_id: &str) -> StoreResult<Option<DonationRow>> {
    let id = uid(donation_id)?;
    let row = sqlx::query(&format!(
        "SELECT {} FROM support_donations WHERE id = $1",
        cols()
    ))
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// The row as `donation_sync._apply` reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyRow {
    pub status: String,
    pub payment_provider: String,
    pub amount_minor: i64,
    pub org_id: String,
    pub user_id: String,
    pub aeiv_order_id: Option<String>,
    pub aeiv_version: i32,
    pub amount_refunded_minor: i64,
}

/// S. `SELECT * FROM support_donations WHERE id = :id FOR UPDATE`: serialises concurrent appliers, so the
/// highest version wins however they interleave.
pub async fn lock_for_apply(tx: &mut Tx, donation_id: &str) -> StoreResult<Option<ApplyRow>> {
    let id = uid(donation_id)?;
    let row = sqlx::query(
        "SELECT status, payment_provider, amount_minor, org_id::text, user_id::text, aeiv_order_id, \
                aeiv_version, amount_refunded_minor \
         FROM support_donations WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.map(|r| {
        Ok(ApplyRow {
            status: r.try_get(0)?,
            payment_provider: r.try_get(1)?,
            amount_minor: r.try_get(2)?,
            org_id: r.try_get(3)?,
            user_id: r.try_get(4)?,
            aeiv_order_id: r.try_get(5)?,
            aeiv_version: r.try_get(6)?,
            amount_refunded_minor: r.try_get(7)?,
        })
    })
    .transpose()
}

/// S. A pending pull snapshot: remember the AEIV order, never move the status.
pub async fn remember_order(
    tx: &mut Tx,
    donation_id: &str,
    order: Option<&str>,
) -> StoreResult<()> {
    let id = uid(donation_id)?;
    sqlx::query(
        "UPDATE support_donations SET aeiv_order_id = COALESCE(aeiv_order_id, $2), last_synced_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(order)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// What an applied snapshot writes.
#[derive(Clone, Debug)]
pub struct AppliedSnapshot<'a> {
    pub donation_id: &'a str,
    pub status: &'a str,
    pub version: i64,
    pub order: Option<&'a str>,
    pub payment_reference: Option<&'a str>,
    pub amount_refunded_minor: i64,
    /// UTC `isoformat()` of AEIV's `paid_at`.
    pub paid_at: Option<&'a str>,
}

/// S. The `UPDATE` of `donation_sync._apply`. An out-of-range version fails the statement (asyncpg `DataError`
/// in legacy, also a 500).
pub async fn apply_update(tx: &mut Tx, s: &AppliedSnapshot<'_>) -> StoreResult<()> {
    let id = uid(s.donation_id)?;
    sqlx::query(
        "UPDATE support_donations SET \
            status = $2, aeiv_version = $3::bigint, aeiv_order_id = $4, \
            payment_reference = COALESCE($5, payment_reference), \
            amount_refunded_minor = $6, \
            completed_at = COALESCE(completed_at, $7::timestamptz, now()), \
            updated_at = now(), last_synced_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(s.status)
    .bind(s.version)
    .bind(s.order)
    .bind(s.payment_reference)
    .bind(s.amount_refunded_minor)
    .bind(s.paid_at)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// S. The audit row of `donation_sync._apply`.
pub async fn insert_transition(
    tx: &mut Tx,
    s: &AppliedSnapshot<'_>,
    from_status: &str,
    trigger: &str,
    event_id: Option<&str>,
) -> StoreResult<()> {
    let id = uid(s.donation_id)?;
    sqlx::query(
        "INSERT INTO support_donation_transitions \
         (donation_id, from_status, to_status, amount_refunded_minor, trigger, event_id, aeiv_version) \
         VALUES ($1, $2, $3, $4, $5, $6, $7::bigint)",
    )
    .bind(id)
    .bind(from_status)
    .bind(s.status)
    .bind(s.amount_refunded_minor)
    .bind(trigger)
    .bind(event_id)
    .bind(s.version)
    .execute(tx.conn())
    .await?;
    Ok(())
}
