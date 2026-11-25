//! The repository layer: every SQL statement of the service, ported from the legacy Go
//! (`internal/httpapi/httpapi.go`, `internal/push/store.go`, `internal/outbox/outbox.go`,
//! `internal/consumer/consumer.go`). Transactions are opened through [`crate::access::Access`] (the D-02
//! boundary); statements run on a caller-owned [`bliss_db::Tx`].
//!
//! Timestamps are formatted by PostgreSQL (`to_char`), never by a Rust date-time crate.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::{Db, Tx};
use sqlx::Row;
use uuid::Uuid;

use crate::access::Access;

/// A database failure with its SQLSTATE, so the consumer can tell permanent from transient.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct RepoError {
    pub message: String,
    pub sqlstate: Option<String>,
}

impl RepoError {
    /// A value PostgreSQL would reject as `22P02` (invalid input syntax for type uuid).
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            sqlstate: Some("22P02".to_owned()),
        }
    }
}

impl From<sqlx::Error> for RepoError {
    fn from(e: sqlx::Error) -> Self {
        let sqlstate = match &e {
            sqlx::Error::Database(d) => d.code().map(|c| c.into_owned()),
            _ => None,
        };
        Self {
            message: e.to_string(),
            sqlstate,
        }
    }
}

impl From<bliss_db::DbError> for RepoError {
    fn from(e: bliss_db::DbError) -> Self {
        use bliss_db::DbError as E;
        let sqlstate = match &e {
            E::Other(code) => code.clone(),
            E::ForeignKeyViolation(_) => Some("23503".to_owned()),
            E::CheckViolation(_) => Some("23514".to_owned()),
            E::UniqueViolation(_) => Some("23505".to_owned()),
            _ => None,
        };
        Self {
            message: e.to_string(),
            sqlstate,
        }
    }
}

/// Legacy `isPermanentDBError`: re-running the same event can never cure it. Class 22 (data exception) and
/// 23502 / 23503 / 23514. NOT 23505 (a unique violation can be a concurrent-writer race).
pub fn is_permanent(error: &RepoError) -> bool {
    match error.sqlstate.as_deref() {
        Some(code) if code.starts_with("22") => true,
        Some("23502" | "23503" | "23514") => true,
        _ => false,
    }
}

pub const LIST_SQL: &str = r#"SELECT id, kind, text, task_id, channel_id, conversation_id, message_id, call_id,
        (read_at IS NOT NULL) AS is_read,
        to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS created_ms,
        to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US') AS created_us
   FROM notifications
  WHERE recipient_id = $1
    AND ($2::timestamptz IS NULL OR (created_at, id) < ($2::timestamptz, $3::uuid))
    AND ($5::boolean IS NULL OR (read_at IS NOT NULL) = $5::boolean)
  ORDER BY created_at DESC, id DESC
  LIMIT $4"#;

#[derive(Clone, Debug)]
pub struct NotificationRow {
    pub id: Uuid,
    pub kind: String,
    pub text: String,
    pub task_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub conversation_id: Option<Uuid>,
    pub message_id: Option<Uuid>,
    pub call_id: Option<Uuid>,
    pub read: bool,
    /// `2006-01-02T15:04:05.000Z` (milliseconds, truncated).
    pub created_ms: String,
    /// `YYYY-MM-DDTHH:MM:SS.ffffff` (UTC, microseconds) for the keyset cursor.
    pub created_us: String,
}

/// The four scoped mark-read statements. Each names its column literally: the scope is chosen from this
/// closed set, never assembled from input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadScope {
    Tasks,
    Conversation,
    Channel,
    Call,
}

pub struct Device<'a> {
    pub org_id: Uuid,
    pub user_id: Uuid,
    pub device_id: &'a str,
    pub token: &'a str,
    pub platform: &'a str,
    pub app_version: &'a str,
}

#[derive(Clone)]
pub struct Repository {
    db: Db,
}

impl Repository {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    pub async fn begin(&self, access: &Access<'_>) -> Result<Tx, RepoError> {
        access.begin(&self.db).await
    }

    /// Readiness: a trivial statement on a pooled connection (legacy `pool.Ping`).
    pub async fn ping(&self) -> Result<(), RepoError> {
        let mut tx = Access::System.begin(&self.db).await?;
        sqlx::query("SELECT 1").execute(tx.conn()).await?;
        tx.commit().await?;
        Ok(())
    }

    // ---- notifications: reads ------------------------------------------------------------------

    pub async fn list(
        &self,
        tx: &mut Tx,
        recipient: Uuid,
        cursor: Option<(&str, Uuid)>,
        fetch: i64,
        read: Option<bool>,
    ) -> Result<Vec<NotificationRow>, RepoError> {
        let rows = sqlx::query(LIST_SQL)
            .bind(recipient)
            .bind(cursor.map(|(ts, _)| ts.to_owned()))
            .bind(cursor.map(|(_, id)| id))
            .bind(fetch)
            .bind(read)
            .fetch_all(tx.conn())
            .await?;
        rows.iter()
            .map(|r| {
                Ok(NotificationRow {
                    id: r.try_get("id")?,
                    kind: r.try_get("kind")?,
                    text: r.try_get("text")?,
                    task_id: r.try_get("task_id")?,
                    channel_id: r.try_get("channel_id")?,
                    conversation_id: r.try_get("conversation_id")?,
                    message_id: r.try_get("message_id")?,
                    call_id: r.try_get("call_id")?,
                    read: r.try_get("is_read")?,
                    created_ms: r.try_get("created_ms")?,
                    created_us: r.try_get("created_us")?,
                })
            })
            .collect::<Result<Vec<_>, sqlx::Error>>()
            .map_err(Into::into)
    }

    /// (all unread, unread whose kind starts with `TASK_`).
    pub async fn unread_counts(
        &self,
        tx: &mut Tx,
        recipient: Uuid,
    ) -> Result<(i64, i64), RepoError> {
        let row = sqlx::query(
            r#"SELECT count(*) AS total, count(*) FILTER (WHERE kind LIKE $2 ESCAPE '\') AS tasks
                 FROM notifications
                WHERE recipient_id = $1 AND read_at IS NULL"#,
        )
        .bind(recipient)
        .bind(r"TASK\_%")
        .fetch_one(tx.conn())
        .await?;
        Ok((row.try_get("total")?, row.try_get("tasks")?))
    }

    // ---- notifications: read state -------------------------------------------------------------

    /// `Some(true)`: flipped unread -> read (an event must follow); `Some(false)`: exists, already read;
    /// `None`: not found or not owned.
    pub async fn mark_read(
        &self,
        tx: &mut Tx,
        id: Uuid,
        recipient: Uuid,
    ) -> Result<Option<bool>, RepoError> {
        let done = sqlx::query(
            "UPDATE notifications SET read_at = now() WHERE id = $1 AND recipient_id = $2 AND read_at IS NULL",
        )
        .bind(id)
        .bind(recipient)
        .execute(tx.conn())
        .await?;
        if done.rows_affected() > 0 {
            return Ok(Some(true));
        }
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM notifications WHERE id=$1 AND recipient_id=$2)",
        )
        .bind(id)
        .bind(recipient)
        .fetch_one(tx.conn())
        .await?;
        Ok(exists.then_some(false))
    }

    pub async fn mark_all_read(&self, tx: &mut Tx, recipient: Uuid) -> Result<u64, RepoError> {
        let done = sqlx::query(
            "UPDATE notifications SET read_at = now() WHERE recipient_id = $1 AND read_at IS NULL",
        )
        .bind(recipient)
        .execute(tx.conn())
        .await?;
        Ok(done.rows_affected())
    }

    /// The ids flipped by a scoped mark-read. `Tasks` takes many ids, the others exactly one.
    pub async fn mark_read_scoped(
        &self,
        tx: &mut Tx,
        scope: ReadScope,
        recipient: Uuid,
        targets: &[Uuid],
    ) -> Result<Vec<Uuid>, RepoError> {
        let (sql, many) = match scope {
            ReadScope::Tasks => (
                "UPDATE notifications SET read_at = now() WHERE recipient_id = $1 AND read_at IS NULL AND task_id = ANY($2::uuid[]) RETURNING id",
                true,
            ),
            ReadScope::Conversation => (
                "UPDATE notifications SET read_at = now() WHERE recipient_id = $1 AND read_at IS NULL AND conversation_id = $2::uuid RETURNING id",
                false,
            ),
            ReadScope::Channel => (
                "UPDATE notifications SET read_at = now() WHERE recipient_id = $1 AND read_at IS NULL AND channel_id = $2::uuid RETURNING id",
                false,
            ),
            ReadScope::Call => (
                "UPDATE notifications SET read_at = now() WHERE recipient_id = $1 AND read_at IS NULL AND call_id = $2::uuid RETURNING id",
                false,
            ),
        };
        let query = sqlx::query_scalar::<_, Uuid>(sql).bind(recipient);
        let query = if many {
            query.bind(targets.to_vec())
        } else {
            query.bind(targets.first().copied())
        };
        Ok(query.fetch_all(tx.conn()).await?)
    }

    // ---- outbox and consumer plumbing ----------------------------------------------------------

    /// `outbox.Enqueue`: the org id is stored beside the payload so an org purge can reach unpublished rows.
    pub async fn enqueue_outbox(
        &self,
        tx: &mut Tx,
        id: Uuid,
        topic: &str,
        key: &str,
        org_id: Uuid,
        payload: &str,
    ) -> Result<(), RepoError> {
        sqlx::query("INSERT INTO outbox (id, topic, kafka_key, org_id, payload) VALUES ($1, $2, $3, $4, $5::text::jsonb)")
            .bind(id)
            .bind(topic)
            .bind(key)
            .bind(org_id)
            .bind(payload)
            .execute(tx.conn())
            .await?;
        Ok(())
    }

    /// Claim an event id; `false` when it was already consumed.
    pub async fn claim_event(&self, tx: &mut Tx, id: Uuid) -> Result<bool, RepoError> {
        let done = sqlx::query(
            "INSERT INTO consumed_events (event_id) VALUES ($1) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .execute(tx.conn())
        .await?;
        Ok(done.rows_affected() > 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_notification(
        &self,
        tx: &mut Tx,
        id: Uuid,
        org_id: Uuid,
        recipient_id: Uuid,
        kind: &str,
        text: &str,
        task_id: Option<Uuid>,
        channel_id: Option<Uuid>,
        conversation_id: Option<Uuid>,
        message_id: Option<Uuid>,
        call_id: Option<Uuid>,
    ) -> Result<(), RepoError> {
        sqlx::query(
            "INSERT INTO notifications (id, org_id, recipient_id, kind, text, task_id, channel_id, conversation_id, message_id, call_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(id)
        .bind(org_id)
        .bind(recipient_id)
        .bind(kind)
        .bind(text)
        .bind(task_id)
        .bind(channel_id)
        .bind(conversation_id)
        .bind(message_id)
        .bind(call_id)
        .execute(tx.conn())
        .await?;
        Ok(())
    }

    /// `purgeOrg`: (notifications, unpublished outbox rows) deleted; device tokens go too. Idempotent.
    pub async fn purge_org(&self, tx: &mut Tx, org: Uuid) -> Result<(u64, u64), RepoError> {
        let notifications = sqlx::query("DELETE FROM notifications WHERE org_id = $1")
            .bind(org)
            .execute(tx.conn())
            .await?
            .rows_affected();
        let outbox = sqlx::query("DELETE FROM outbox WHERE org_id = $1 AND published_at IS NULL")
            .bind(org)
            .execute(tx.conn())
            .await?
            .rows_affected();
        sqlx::query("DELETE FROM device_tokens WHERE org_id = $1")
            .bind(org)
            .execute(tx.conn())
            .await?;
        Ok((notifications, outbox))
    }

    // ---- device tokens (D-02: global token key, cross-user reassignment kept as legacy) --------

    /// `Store.Register`, one transaction: drop the caller's other token for this install (rotation replaces),
    /// then upsert on the globally unique `token`, moving the row to the caller if another user held it.
    pub async fn register_device(&self, tx: &mut Tx, d: &Device<'_>) -> Result<(), RepoError> {
        sqlx::query(
            "DELETE FROM device_tokens WHERE user_id = $1 AND device_id = $2 AND token <> $3",
        )
        .bind(d.user_id)
        .bind(d.device_id)
        .bind(d.token)
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "INSERT INTO device_tokens (id, org_id, user_id, device_id, token, platform, app_version, is_active) \
             VALUES ($1, $2, $3, $4, $5, $6, NULLIF($7, ''), true) \
             ON CONFLICT (token) DO UPDATE \
                SET org_id = EXCLUDED.org_id, user_id = EXCLUDED.user_id, device_id = EXCLUDED.device_id, \
                    platform = EXCLUDED.platform, app_version = EXCLUDED.app_version, \
                    is_active = true, last_seen_at = now()",
        )
        .bind(Uuid::now_v7())
        .bind(d.org_id)
        .bind(d.user_id)
        .bind(d.device_id)
        .bind(d.token)
        .bind(d.platform)
        .bind(d.app_version)
        .execute(tx.conn())
        .await?;
        Ok(())
    }

    /// `Store.Unregister`: only ever the caller's own rows.
    pub async fn unregister_device(
        &self,
        tx: &mut Tx,
        user: Uuid,
        device_id: &str,
        token: &str,
    ) -> Result<u64, RepoError> {
        let done = sqlx::query(
            "DELETE FROM device_tokens WHERE user_id = $1 AND (($2 <> '' AND device_id = $2) OR ($3 <> '' AND token = $3))",
        )
        .bind(user)
        .bind(device_id)
        .bind(token)
        .execute(tx.conn())
        .await?;
        Ok(done.rows_affected())
    }

    /// `Store.TokensFor`: every active Android token of one user, whatever org registered it.
    pub async fn tokens_for(&self, tx: &mut Tx, user: Uuid) -> Result<Vec<String>, RepoError> {
        Ok(sqlx::query_scalar("SELECT token FROM device_tokens WHERE user_id = $1 AND is_active AND platform = 'android'")
            .bind(user)
            .fetch_all(tx.conn())
            .await?)
    }

    /// `Store.DeleteToken`: a token FCM reported permanently invalid.
    pub async fn delete_token(&self, tx: &mut Tx, token: &str) -> Result<(), RepoError> {
        sqlx::query("DELETE FROM device_tokens WHERE token = $1")
            .bind(token)
            .execute(tx.conn())
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permanent_errors_are_data_exceptions_and_three_constraint_classes() {
        let err = |c: &str| RepoError {
            message: String::new(),
            sqlstate: Some(c.to_owned()),
        };
        for code in ["22021", "22P02", "22001", "23502", "23503", "23514"] {
            assert!(is_permanent(&err(code)), "{code}");
        }
        for code in ["23505", "40001", "40P01", "53300", "57P01", "08006"] {
            assert!(!is_permanent(&err(code)), "{code}");
        }
        assert!(!is_permanent(&RepoError {
            message: String::new(),
            sqlstate: None
        }));
    }
}
