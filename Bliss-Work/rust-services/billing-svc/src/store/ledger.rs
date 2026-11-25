//! `billing_accounts`, `credit_ledger`, `org_low_balance_alert_state` (ports the SQL of `app/ledger.py` and
//! `routes/balance.py`). All statements are D-01 class O (filtered by `org_id`) except the `before` cursor
//! subselect, which is legacy-unscoped (see [`list_ledger`]).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use sqlx::Row;

use super::{StoreResult, parse_ts, ts, uid};
use crate::timeutil::UtcTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerEntry {
    pub id: String,
    pub org_id: String,
    pub delta: i64,
    pub balance_after: i64,
    pub reason: String,
    pub reference_type: Option<String>,
    pub reference_id: Option<String>,
    pub idempotency_key: Option<String>,
}

/// O. `ledger.py:_existing_entry` (`:75`).
pub async fn existing_entry(
    tx: &mut Tx,
    org_id: &str,
    key: &str,
) -> StoreResult<Option<LedgerEntry>> {
    let org = uid(org_id)?;
    let row = sqlx::query(
        "SELECT id::text, org_id::text, delta, balance_after, reason, reference_type, reference_id, \
         idempotency_key FROM credit_ledger WHERE org_id = $1 AND idempotency_key = $2",
    )
    .bind(org)
    .bind(key)
    .fetch_optional(tx.conn())
    .await?;
    match row {
        None => Ok(None),
        Some(r) => Ok(Some(LedgerEntry {
            id: r.try_get(0)?,
            org_id: r.try_get(1)?,
            delta: r.try_get(2)?,
            balance_after: r.try_get(3)?,
            reason: r.try_get(4)?,
            reference_type: r.try_get(5)?,
            reference_id: r.try_get(6)?,
            idempotency_key: r.try_get(7)?,
        })),
    }
}

/// O. `pg_advisory_xact_lock(hashtext('credit-debit:{org}:{key}'))` (`ledger.py:_lock_debit_idempotency`).
pub async fn lock_debit_idempotency(tx: &mut Tx, org_id: &str, key: &str) -> StoreResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("credit-debit:{org_id}:{key}"))
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// O. `SELECT balance ... FOR UPDATE` (`ledger.py:116,135`).
pub async fn lock_account(tx: &mut Tx, org_id: &str) -> StoreResult<Option<i64>> {
    let org = uid(org_id)?;
    let balance: Option<i64> =
        sqlx::query_scalar("SELECT balance FROM billing_accounts WHERE org_id = $1 FOR UPDATE")
            .bind(org)
            .fetch_optional(tx.conn())
            .await?;
    Ok(balance)
}

/// O. `INSERT ... ON CONFLICT (org_id) DO NOTHING` (`ledger.py:128`, `membership_commitment.py:73`).
pub async fn create_account_if_absent(tx: &mut Tx, org_id: &str) -> StoreResult<()> {
    let org = uid(org_id)?;
    sqlx::query("INSERT INTO billing_accounts (org_id, balance) VALUES ($1, 0) ON CONFLICT (org_id) DO NOTHING")
        .bind(org)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// O. `ledger.py:163`.
pub async fn set_balance(tx: &mut Tx, org_id: &str, balance: i64) -> StoreResult<()> {
    let org = uid(org_id)?;
    sqlx::query("UPDATE billing_accounts SET balance = $1, updated_at = now() WHERE org_id = $2")
        .bind(balance)
        .bind(org)
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// O. `ledger.py:169`.
pub async fn insert_entry(tx: &mut Tx, id: uuid::Uuid, entry: &LedgerEntry) -> StoreResult<()> {
    let org = uid(&entry.org_id)?;
    sqlx::query(
        "INSERT INTO credit_ledger (id, org_id, delta, balance_after, reason, reference_type, reference_id, \
         idempotency_key) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(org)
    .bind(entry.delta)
    .bind(entry.balance_after)
    .bind(&entry.reason)
    .bind(&entry.reference_type)
    .bind(&entry.reference_id)
    .bind(&entry.idempotency_key)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. Re-arm: `ledger.py:226`. `INSERT ... ON CONFLICT DO UPDATE ... WHERE armed = false`.
pub async fn rearm_low_balance(tx: &mut Tx, org_id: &str) -> StoreResult<()> {
    let org = uid(org_id)?;
    sqlx::query(
        "INSERT INTO org_low_balance_alert_state (org_id, armed, last_alerted_on, updated_at) \
         VALUES ($1, true, NULL, now()) \
         ON CONFLICT (org_id) DO UPDATE SET armed = true, updated_at = now() \
         WHERE org_low_balance_alert_state.armed = false",
    )
    .bind(org)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `ledger.py:242` then `:250`: upsert the row into existence, then read it `FOR UPDATE`.
/// Returns `(armed, last_alerted_on as YYYY-MM-DD)`.
pub async fn lock_low_balance_state(
    tx: &mut Tx,
    org_id: &str,
) -> StoreResult<(bool, Option<String>)> {
    let org = uid(org_id)?;
    sqlx::query(
        "INSERT INTO org_low_balance_alert_state (org_id, armed, last_alerted_on) \
         VALUES ($1, true, NULL) ON CONFLICT (org_id) DO NOTHING",
    )
    .bind(org)
    .execute(tx.conn())
    .await?;
    let row = sqlx::query(
        "SELECT armed, last_alerted_on::text FROM org_low_balance_alert_state WHERE org_id = $1 FOR UPDATE",
    )
    .bind(org)
    .fetch_one(tx.conn())
    .await?;
    Ok((row.try_get(0)?, row.try_get(1)?))
}

/// O. `ledger.py:263`. `today` is `YYYY-MM-DD` from the PROCESS clock (legacy uses Python's UTC date).
pub async fn mark_low_balance_alerted(tx: &mut Tx, org_id: &str, today: &str) -> StoreResult<()> {
    let org = uid(org_id)?;
    sqlx::query(
        "UPDATE org_low_balance_alert_state SET armed = false, last_alerted_on = $1::date, updated_at = now() \
         WHERE org_id = $2",
    )
    .bind(today)
    .bind(org)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// O. `ledger.get_balance` (`ledger.py:365`): 0 when the account does not exist.
pub async fn get_balance(tx: &mut Tx, org_id: &str) -> StoreResult<i64> {
    let org = uid(org_id)?;
    let balance: Option<i64> =
        sqlx::query_scalar("SELECT balance FROM billing_accounts WHERE org_id = $1")
            .bind(org)
            .fetch_optional(tx.conn())
            .await?;
    Ok(balance.unwrap_or(0))
}

/// O. `ledger.reconcile_balance` (`ledger.py:378,385`): the ledger sum.
pub async fn ledger_sum(tx: &mut Tx, org_id: &str) -> StoreResult<i64> {
    let org = uid(org_id)?;
    let sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(delta), 0)::bigint FROM credit_ledger WHERE org_id = $1",
    )
    .bind(org)
    .fetch_one(tx.conn())
    .await?;
    Ok(sum)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerListRow {
    pub id: String,
    pub delta: i64,
    pub balance_after: i64,
    pub reason: String,
    pub reference_type: Option<String>,
    pub reference_id: Option<String>,
    pub created_at: UtcTime,
}

/// O (outer query). `routes/balance.py:41`. The `before` cursor is a client-supplied id used in a subselect
/// WITHOUT an org predicate (`balance.py:35`): D-01 flagged, preserved exactly (the outer `org_id = $1` still
/// bounds what is returned). A malformed `before` is a driver error (500) in legacy; `uid` reproduces it.
pub async fn list_ledger(
    tx: &mut Tx,
    org_id: &str,
    limit: i64,
    before: Option<&str>,
) -> StoreResult<Vec<LedgerListRow>> {
    let org = uid(org_id)?;
    let created = ts("created_at");
    let rows = match before {
        Some(before) => {
            let before = uid(before)?;
            sqlx::query(&format!(
                "SELECT id::text, delta, balance_after, reason, reference_type, reference_id, {created} \
                 FROM credit_ledger WHERE org_id = $1 \
                 AND created_at < (SELECT created_at FROM credit_ledger WHERE id = $3) \
                 ORDER BY created_at DESC LIMIT $2"
            ))
            .bind(org)
            .bind(limit)
            .bind(before)
            .fetch_all(tx.conn())
            .await?
        }
        None => {
            sqlx::query(&format!(
                "SELECT id::text, delta, balance_after, reason, reference_type, reference_id, {created} \
                 FROM credit_ledger WHERE org_id = $1 ORDER BY created_at DESC LIMIT $2"
            ))
            .bind(org)
            .bind(limit)
            .fetch_all(tx.conn())
            .await?
        }
    };
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        out.push(LedgerListRow {
            id: r.try_get(0)?,
            delta: r.try_get(1)?,
            balance_after: r.try_get(2)?,
            reason: r.try_get(3)?,
            reference_type: r.try_get(4)?,
            reference_id: r.try_get(5)?,
            created_at: parse_ts(Some(r.try_get::<String, _>(6)?))?
                .ok_or(bliss_db::DbError::Other(None))?,
        });
    }
    Ok(out)
}
