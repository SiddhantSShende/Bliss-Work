//! Global tables: `credit_packages`, `billing_pricing`, `platform_operators`, `fx_rate_cache`
//! (D-01 class G: no tenant column; every statement is the legacy one).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::Value;
use sqlx::Row;

use super::{StoreResult, parse_ts, ts, uid};
use crate::timeutil::UtcTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageRow {
    pub id: String,
    pub name: String,
    pub credits: i64,
    pub price_cents: i64,
    pub currency: String,
    pub active: bool,
}

fn package_from(row: &sqlx::postgres::PgRow) -> StoreResult<PackageRow> {
    Ok(PackageRow {
        id: row.try_get(0)?,
        name: row.try_get(1)?,
        credits: row.try_get(2)?,
        price_cents: row.try_get(3)?,
        currency: row.try_get(4)?,
        active: row.try_get(5)?,
    })
}

const PACKAGE_COLS: &str = "id::text, name, credits, price_cents, currency, active";

/// G. `routes/packages.py:36`.
pub async fn list_active_packages(tx: &mut Tx) -> StoreResult<Vec<PackageRow>> {
    let rows = sqlx::query(&format!(
        "SELECT {PACKAGE_COLS} FROM credit_packages WHERE active = true ORDER BY credits ASC"
    ))
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(package_from).collect()
}

/// G. `routes/packages.py:53` (deliberately not filtered on `active`).
pub async fn get_package(tx: &mut Tx, id: &str) -> StoreResult<Option<PackageRow>> {
    let id = uid(id)?;
    let row = sqlx::query(&format!(
        "SELECT {PACKAGE_COLS} FROM credit_packages WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(package_from).transpose()
}

/// G. `routes/packages.py:76`.
pub async fn insert_package(
    tx: &mut Tx,
    id: uuid::Uuid,
    name: &str,
    credits: i64,
    price_cents: i64,
    currency: &str,
) -> StoreResult<()> {
    sqlx::query(
        "INSERT INTO credit_packages (id, name, credits, price_cents, currency, active) \
         VALUES ($1, $2, $3, $4, $5, true)",
    )
    .bind(id)
    .bind(name)
    .bind(credits)
    .bind(price_cents)
    .bind(currency)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// G. `routes/packages.py:118`: only the fields that are `Some` change (legacy builds the SET list from
/// the non-None fields).
pub async fn update_package(
    tx: &mut Tx,
    id: &str,
    name: Option<&str>,
    credits: Option<i64>,
    price_cents: Option<i64>,
    active: Option<bool>,
) -> StoreResult<Option<PackageRow>> {
    let id = uid(id)?;
    let row = sqlx::query(&format!(
        "UPDATE credit_packages SET name = COALESCE($2, name), credits = COALESCE($3, credits), \
         price_cents = COALESCE($4, price_cents), active = COALESCE($5, active) \
         WHERE id = $1 RETURNING {PACKAGE_COLS}"
    ))
    .bind(id)
    .bind(name)
    .bind(credits)
    .bind(price_cents)
    .bind(active)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(package_from).transpose()
}

#[derive(Clone, Debug, PartialEq)]
pub struct PricingRow {
    pub key: String,
    pub value: Value,
    pub updated_at: UtcTime,
    pub updated_by: Option<String>,
}

fn pricing_from(row: &sqlx::postgres::PgRow) -> StoreResult<PricingRow> {
    let value_text: String = row.try_get(1)?;
    let value = serde_json::from_str(&value_text).map_err(|_| bliss_db::DbError::Other(None))?;
    let updated_at =
        parse_ts(Some(row.try_get::<String, _>(2)?))?.ok_or(bliss_db::DbError::Other(None))?;
    Ok(PricingRow {
        key: row.try_get(0)?,
        value,
        updated_at,
        updated_by: row.try_get(3)?,
    })
}

/// G. `routes/pricing.py:40`.
pub async fn list_pricing(tx: &mut Tx) -> StoreResult<Vec<PricingRow>> {
    let rows = sqlx::query(&format!(
        "SELECT key, value::text, {}, updated_by::text FROM billing_pricing",
        ts("updated_at")
    ))
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(pricing_from).collect()
}

/// G. One config value (`ledger.py:198`, `renewal.py:95`, `membership_commitment.py:48`, `fx.py:53`,
/// `pricing_quote.py:48,60`, `routes/pricing.py:59`). `None` when the key has no row.
pub async fn pricing_value(tx: &mut Tx, key: &str) -> StoreResult<Option<Value>> {
    let text: Option<String> =
        sqlx::query_scalar("SELECT value::text FROM billing_pricing WHERE key = $1")
            .bind(key)
            .fetch_optional(tx.conn())
            .await?;
    match text {
        None => Ok(None),
        Some(t) => serde_json::from_str(&t)
            .map(Some)
            .map_err(|_| bliss_db::DbError::Other(None)),
    }
}

/// G. `routes/pricing.py:65`: returns `None` for an unknown key.
pub async fn update_pricing(
    tx: &mut Tx,
    key: &str,
    value_json: &str,
    updated_by: &str,
) -> StoreResult<Option<PricingRow>> {
    let by = uid(updated_by)?;
    let row = sqlx::query(&format!(
        "UPDATE billing_pricing SET value = CAST($1 AS jsonb), updated_at = now(), updated_by = $2 \
         WHERE key = $3 RETURNING key, value::text, {}, updated_by::text",
        ts("updated_at")
    ))
    .bind(value_json)
    .bind(by)
    .bind(key)
    .fetch_optional(tx.conn())
    .await?;
    row.as_ref().map(pricing_from).transpose()
}

/// G. `platform_authz.py:19`.
pub async fn is_platform_operator(tx: &mut Tx, user_id: &str) -> StoreResult<bool> {
    let user = uid(user_id)?;
    let row = sqlx::query("SELECT 1 FROM platform_operators WHERE user_id = $1")
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
    Ok(row.is_some())
}

/// G. `fx.py:97`: the cached (rate, fetched_at) for a pair/source.
pub async fn fx_cache_get(
    tx: &mut Tx,
    pair: &str,
    source: &str,
) -> StoreResult<Option<(String, UtcTime)>> {
    let row = sqlx::query(&format!(
        "SELECT rate::text, {} FROM fx_rate_cache WHERE currency_pair = $1 AND source = $2",
        ts("fetched_at")
    ))
    .bind(pair)
    .bind(source)
    .fetch_optional(tx.conn())
    .await?;
    match row {
        None => Ok(None),
        Some(r) => {
            let rate: String = r.try_get(0)?;
            let at = parse_ts(Some(r.try_get::<String, _>(1)?))?
                .ok_or(bliss_db::DbError::Other(None))?;
            Ok(Some((rate, at)))
        }
    }
}

/// G. `fx.py:119`. `rate_text` is Python's `repr(float)`.
pub async fn fx_cache_put(
    tx: &mut Tx,
    pair: &str,
    source: &str,
    rate_text: &str,
    fetched_at: UtcTime,
) -> StoreResult<()> {
    sqlx::query(
        "INSERT INTO fx_rate_cache (currency_pair, source, rate, fetched_at) \
         VALUES ($1, $2, $3::numeric, $4::timestamptz) \
         ON CONFLICT (currency_pair, source) DO UPDATE SET rate = $3::numeric, fetched_at = $4::timestamptz",
    )
    .bind(pair)
    .bind(source)
    .bind(rate_text)
    .bind(fetched_at.isoformat())
    .execute(tx.conn())
    .await?;
    Ok(())
}
