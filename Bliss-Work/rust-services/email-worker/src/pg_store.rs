//! `emaildb` access: the PostgreSQL implementation of [`EmailStore`] and [`TimeOps`].
//!
//! D-02 (OPEN): this is the legacy data access ported statement for statement. It adds NO RLS policy, NO org
//! column, NO schema change and NO tenant scope: `email_consumed` / `mail_transport` carry no organisation
//! (`recipient_id` is overloaded across invite / user / owner / event ids; historical rows cannot be
//! attributed), so every statement is a GLOBAL coordination-key query. `bliss-db` has no unscoped transaction,
//! so each statement runs in `begin_system(SystemPurpose::CrossOrgWorker)`; on these tables that sets a GUC no
//! policy reads, i.e. it changes nothing. If the owner picks a redesign (trusted `org_id` for new rows), THIS is
//! the only module that changes; `ports::EmailStore` stays.
//!
//! UUID binding: the legacy code passed Python strings to asyncpg `uuid` parameters, so a non-UUID event id made
//! the statement fail and the event was retried (`ClaimOutcome::Error`). To keep that exact behaviour ids are
//! bound as text and cast in SQL (`$1::text::uuid`): the server raises the same class of error.
//!
//! Errors are rendered through `bliss_db::DbError` (value-free: a SQLSTATE, never a bound value).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbError, Tx};

use crate::ports::{BoxFuture, ClaimOutcome, EmailStore, StoreError, TimeOps, TransportRecord};

pub struct PgStore {
    db: Db,
}

impl PgStore {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    async fn begin(&self) -> Result<Tx, StoreError> {
        self.db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| StoreError(e.to_string()))
    }
}

fn dbe(e: sqlx::Error) -> StoreError {
    StoreError(DbError::from(e).to_string())
}

fn commit_err(e: DbError) -> StoreError {
    StoreError(e.to_string())
}

/// True when the ISO string carries a UTC offset (`Z`, `+05:30`, `-0800`, `+05`) after its time part.
pub fn has_utc_offset(s: &str) -> bool {
    let Some(t) = s.find(['T', 't', ' ']) else {
        return false;
    };
    let time = &s[t + 1..];
    if time.ends_with('Z') || time.ends_with('z') {
        return true;
    }
    let Some(sign) = time.rfind(['+', '-']) else {
        return false;
    };
    let tail = &time[sign + 1..];
    let b = tail.as_bytes();
    match b.len() {
        2 => b.iter().all(u8::is_ascii_digit),
        4 => b.iter().all(u8::is_ascii_digit),
        5 => {
            b[2] == b':'
                && b[..2].iter().all(u8::is_ascii_digit)
                && b[3..].iter().all(u8::is_ascii_digit)
        }
        _ => false,
    }
}

/// SQL expression for "this ISO string as a timestamptz": a string without an offset is UTC (Python's naive
/// handling in the legacy code), not the session time zone.
fn tstz_expr(iso: &str) -> &'static str {
    if has_utc_offset(iso) {
        "($1::text::timestamptz)"
    } else {
        "($1::text::timestamp AT TIME ZONE 'UTC')"
    }
}

/// SQLSTATE class 22 (data exception: invalid datetime format, out of range) = "not a parseable timestamp".
fn is_unparseable(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.code().is_some_and(|c| c.starts_with("22")))
}

impl PgStore {
    async fn claim_inner(&self, event_id: &str, recipient_id: &str) -> Result<bool, StoreError> {
        let mut tx = self.begin().await?;
        // owner='email_worker' keeps RelayConsumer's reaper (which flips 'relay' rows) away from these rows
        // (migration 0004). A 'sent' row makes the ON CONFLICT ... WHERE false, so nothing is returned.
        let row = sqlx::query(
            "INSERT INTO email_consumed (event_id, recipient_id, state, owner) \
             VALUES ($1::text::uuid, $2::text::uuid, 'pending', 'email_worker') \
             ON CONFLICT (event_id, recipient_id) DO UPDATE \
                 SET consumed_at = now(), state = 'pending' \
                 WHERE email_consumed.state IN ('pending', 'failed') \
             RETURNING 1",
        )
        .bind(event_id)
        .bind(recipient_id)
        .fetch_optional(tx.conn())
        .await
        .map_err(dbe)?;
        tx.commit().await.map_err(commit_err)?;
        Ok(row.is_some())
    }

    async fn exec2(&self, sql: &str, a: &str, b: &str) -> Result<u64, StoreError> {
        let mut tx = self.begin().await?;
        let done = sqlx::query(sql)
            .bind(a)
            .bind(b)
            .execute(tx.conn())
            .await
            .map_err(dbe)?;
        tx.commit().await.map_err(commit_err)?;
        Ok(done.rows_affected())
    }
}

impl EmailStore for PgStore {
    fn worker_claim(&self, event_id: String, recipient_id: String) -> BoxFuture<'_, ClaimOutcome> {
        Box::pin(async move {
            match self.claim_inner(&event_id, &recipient_id).await {
                Ok(true) => ClaimOutcome::Claimed,
                Ok(false) => ClaimOutcome::Duplicate,
                Err(error) => {
                    // A DB hiccup must cost this event (reported as Error: nothing is sent and the offset is
                    // left uncommitted for retry), not the whole process.
                    tracing::error!(event_id = %event_id, error = %error, "claim_failed");
                    ClaimOutcome::Error
                }
            }
        })
    }

    fn worker_mark_sent(
        &self,
        event_id: String,
        recipient_id: String,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            self.exec2(
                "INSERT INTO email_consumed (event_id, recipient_id, state, sent_at) \
                 VALUES ($1::text::uuid, $2::text::uuid, 'sent', now()) \
                 ON CONFLICT (event_id, recipient_id) DO UPDATE SET state = 'sent', sent_at = now()",
                &event_id,
                &recipient_id,
            )
            .await
            .map(|_| ())
        })
    }

    fn record_notice_outcome(
        &self,
        event_id: String,
        recipient_id: String,
        failed: bool,
        error: Option<String>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            let mut tx = self.begin().await?;
            sqlx::query(
                "INSERT INTO email_consumed (event_id, recipient_id, state, owner, attempts, last_error) \
                 VALUES ($1::text::uuid, $2::text::uuid, $3, 'email_worker', 1, $4) \
                 ON CONFLICT (event_id, recipient_id) DO UPDATE \
                     SET attempts = email_consumed.attempts + 1, \
                         last_error = EXCLUDED.last_error, \
                         state = CASE WHEN EXCLUDED.state = 'failed' THEN 'failed' ELSE email_consumed.state END \
                     WHERE email_consumed.state <> 'sent'",
            )
            .bind(&event_id)
            .bind(&recipient_id)
            .bind(if failed { "failed" } else { "pending" })
            .bind(error)
            .execute(tx.conn())
            .await
            .map_err(dbe)?;
            tx.commit().await.map_err(commit_err)
        })
    }

    fn relay_claim(&self, event_id: String, recipient_id: String) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            // owner='relay' lets the reaper touch only this consumer's rows (migration 0004).
            let r = self
                .exec2(
                    "INSERT INTO email_consumed (event_id, recipient_id, state, owner) \
                     VALUES ($1::text::uuid, $2::text::uuid, 'pending', 'relay') \
                     ON CONFLICT (event_id, recipient_id) DO NOTHING",
                    &event_id,
                    &recipient_id,
                )
                .await;
            match r {
                Ok(n) => n == 1,
                Err(error) => {
                    tracing::error!(event_id = %event_id, error = %error, "relay_claim_failed");
                    false
                }
            }
        })
    }

    fn is_sent(&self, event_id: String, recipient_id: String) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let run = async {
                let mut tx = self.begin().await?;
                let row = sqlx::query(
                    "SELECT 1 FROM email_consumed \
                     WHERE event_id = $1::text::uuid AND recipient_id = $2::text::uuid AND state = 'sent'",
                )
                .bind(&event_id)
                .bind(&recipient_id)
                .fetch_optional(tx.conn())
                .await
                .map_err(dbe)?;
                tx.commit().await.map_err(commit_err)?;
                Ok::<bool, StoreError>(row.is_some())
            };
            match run.await {
                Ok(v) => v,
                Err(error) => {
                    tracing::error!(event_id = %event_id, error = %error, "relay_is_sent_failed");
                    false
                }
            }
        })
    }

    fn relay_mark_sent(
        &self,
        event_id: String,
        recipient_id: String,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            self.exec2(
                "UPDATE email_consumed SET state = 'sent', sent_at = now() \
                 WHERE event_id = $1::text::uuid AND recipient_id = $2::text::uuid",
                &event_id,
                &recipient_id,
            )
            .await
            .map(|_| ())
        })
    }

    fn release_claim(
        &self,
        event_id: String,
        recipient_id: String,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            self.exec2(
                "DELETE FROM email_consumed \
                 WHERE event_id = $1::text::uuid AND recipient_id = $2::text::uuid \
                       AND state = 'pending' AND owner = 'relay'",
                &event_id,
                &recipient_id,
            )
            .await
            .map(|_| ())
        })
    }

    fn touch_claim(
        &self,
        event_id: String,
        recipient_id: String,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            self.exec2(
                "UPDATE email_consumed SET consumed_at = now() \
                 WHERE event_id = $1::text::uuid AND recipient_id = $2::text::uuid \
                       AND state = 'pending' AND owner = 'relay'",
                &event_id,
                &recipient_id,
            )
            .await
            .map(|_| ())
        })
    }

    fn reap_candidates(
        &self,
        window_seconds: f64,
    ) -> BoxFuture<'_, Result<Vec<(String, String)>, StoreError>> {
        Box::pin(async move {
            use sqlx::Row as _;
            let mut tx = self.begin().await?;
            // owner = 'relay': never touch EmailWorker's claim rows (invite / reset / verify have no in-app
            // fallback). The cutoff is computed by the database clock that wrote consumed_at.
            let rows = sqlx::query(
                "SELECT event_id::text AS event_id, recipient_id::text AS recipient_id FROM email_consumed \
                 WHERE state = 'pending' AND owner = 'relay' \
                       AND consumed_at < now() - ($1::float8 * interval '1 second')",
            )
            .bind(window_seconds)
            .fetch_all(tx.conn())
            .await
            .map_err(dbe)?;
            tx.commit().await.map_err(commit_err)?;
            rows.iter()
                .map(|r| {
                    Ok((
                        r.try_get::<String, _>("event_id").map_err(dbe)?,
                        r.try_get::<String, _>("recipient_id").map_err(dbe)?,
                    ))
                })
                .collect()
        })
    }

    fn reap_delete(&self, pairs: Vec<(String, String)>) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            let mut tx = self.begin().await?;
            for (event_id, recipient_id) in &pairs {
                sqlx::query(
                    "DELETE FROM email_consumed \
                     WHERE event_id = $1::text::uuid AND recipient_id = $2::text::uuid AND state = 'pending' \
                           AND owner = 'relay'",
                )
                .bind(event_id)
                .bind(recipient_id)
                .execute(tx.conn())
                .await
                .map_err(dbe)?;
            }
            tx.commit().await.map_err(commit_err)
        })
    }

    fn read_transport(
        &self,
        mail_id: String,
    ) -> BoxFuture<'_, Result<Option<TransportRecord>, StoreError>> {
        Box::pin(async move {
            use sqlx::Row as _;
            let mut tx = self.begin().await?;
            let row = sqlx::query(
                "SELECT transport, covered_envelopes FROM mail_transport WHERE mail_id = $1::text::uuid",
            )
            .bind(&mail_id)
            .fetch_optional(tx.conn())
            .await
            .map_err(dbe)?;
            tx.commit().await.map_err(commit_err)?;
            let Some(row) = row else { return Ok(None) };
            let transport: String = row.try_get("transport").map_err(dbe)?;
            let covered: Option<Vec<String>> = row.try_get("covered_envelopes").map_err(dbe)?;
            Ok(Some(TransportRecord {
                transport,
                covered: covered.map(|v| v.into_iter().map(|a| a.to_lowercase()).collect()),
            }))
        })
    }

    fn record_transport(
        &self,
        mail_id: String,
        transport: String,
        covered: Vec<String>,
    ) -> BoxFuture<'_, Result<(), StoreError>> {
        Box::pin(async move {
            let mut tx = self.begin().await?;
            sqlx::query(
                "INSERT INTO mail_transport (mail_id, transport, covered_envelopes) \
                 VALUES ($1::text::uuid, $2, $3) ON CONFLICT (mail_id) DO NOTHING",
            )
            .bind(&mail_id)
            .bind(&transport)
            .bind(&covered)
            .execute(tx.conn())
            .await
            .map_err(dbe)?;
            tx.commit().await.map_err(commit_err)
        })
    }
}

impl PgStore {
    async fn scalar_text(&self, sql: &str, iso: &str) -> Result<Option<String>, StoreError> {
        use sqlx::Row as _;
        let mut tx = self.begin().await?;
        match sqlx::query(sql).bind(iso).fetch_one(tx.conn()).await {
            Ok(row) => {
                let v: String = row.try_get(0).map_err(dbe)?;
                tx.commit().await.map_err(commit_err)?;
                Ok(Some(v))
            }
            Err(e) if is_unparseable(&e) => Ok(None), // `tx` drops: rolled back
            Err(e) => Err(dbe(e)),
        }
    }
}

impl TimeOps for PgStore {
    fn age_seconds(&self, iso: String) -> BoxFuture<'_, Result<Option<f64>, StoreError>> {
        Box::pin(async move {
            use sqlx::Row as _;
            let sql = format!(
                "SELECT EXTRACT(EPOCH FROM (now() - {}))::float8",
                tstz_expr(&iso)
            );
            let mut tx = self.begin().await?;
            match sqlx::query(&sql).bind(&iso).fetch_one(tx.conn()).await {
                Ok(row) => {
                    let v: f64 = row.try_get(0).map_err(dbe)?;
                    tx.commit().await.map_err(commit_err)?;
                    Ok(Some(v))
                }
                Err(e) if is_unparseable(&e) => Ok(None),
                Err(e) => Err(dbe(e)),
            }
        })
    }

    fn format_when(&self, iso: String) -> BoxFuture<'_, Result<Option<String>, StoreError>> {
        Box::pin(async move {
            let sql = format!(
                "SELECT to_char({} AT TIME ZONE 'UTC', 'FMDD FMMonth YYYY \"at\" HH24:MI \"UTC\"')",
                tstz_expr(&iso)
            );
            self.scalar_text(&sql, &iso).await
        })
    }

    fn format_assigned_at(&self, iso: String) -> BoxFuture<'_, Result<Option<String>, StoreError>> {
        Box::pin(async move {
            // A value with no UTC offset is "malformed" for the assignment mail (`tzinfo is None` -> "").
            if !has_utc_offset(&iso) {
                return Ok(None);
            }
            let sql = format!(
                "SELECT to_char({} AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI \"UTC\"')",
                tstz_expr(&iso)
            );
            self.scalar_text(&sql, &iso).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_detection() {
        for yes in [
            "2026-11-12T05:00:00Z",
            "2026-11-12T05:00:00.123+05:30",
            "2026-11-12T05:00:00-0800",
            "2026-11-12 05:00:00+05",
        ] {
            assert!(has_utc_offset(yes), "{yes}");
        }
        for no in [
            "2026-11-12T05:00:00",
            "2026-11-12",
            "2026-11-12T05:00:00.123",
            "garbage",
            "",
        ] {
            assert!(!has_utc_offset(no), "{no}");
        }
    }
}
