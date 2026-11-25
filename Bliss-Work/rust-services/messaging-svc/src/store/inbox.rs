//! Task-driven inbox rows, consumer dedup for the task projector and the dead-letter table: ports of
//! `internal/store/inbox.go` (`InsertTaskInboxItem`, `UpdateTaskStatusBadge`, `HideTaskInboxItem`,
//! `DeleteTaskInboxItem`), `outbox_dedup.go` (`consumed_events_inbox_tasks`) and `consumer_dead_letters.go`
//! (`QuarantineConsumerEvent`, `CountUnresolvedDeadLetters`, `ResolveDeadLetter`).
//!
//! All of these run in the BYPASS scope (the projector is a cross-org consumer; the rows carry their own org).
//! Timestamps: Go parses `occurredAt` with `time.RFC3339Nano` and falls back to NOW on a parse failure. Without a
//! date-time crate (D-C1) the text is validated syntactically here (`rfc3339_or_none`) and cast by PostgreSQL;
//! a calendar-impossible date that passes the syntax check (e.g. Feb 30) is a PostgreSQL error (a handler failure)
//! where Go would have fallen back to now.
//!
//! NOT ported: `ListUnresolvedDeadLetters` (used only by `cmd/redrive-dead-letters`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use sqlx::Row;
use uuid::Uuid;

use super::star_history::{base64url_decode, base64url_encode};
use super::{Store, retry, truncate_preview};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{MailOwnerStateChanged, TYPE_MAIL_OWNER_STATE_CHANGED};
use crate::outbox::{insert_outbox, now_iso};
use serde::Serialize;

/// Syntactic RFC 3339 check (`YYYY-MM-DDTHH:MM:SS[.frac](Z|+HH:MM|-HH:MM)`, `T` or `t`); the original text is returned
/// when valid so PostgreSQL parses exactly what the producer wrote.
pub fn rfc3339_or_none(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| {
        b.get(range)
            .is_some_and(|s| s.iter().all(u8::is_ascii_digit))
    };
    if b.len() < 20
        || !digits(0..4)
        || b[4] != b'-'
        || !digits(5..7)
        || b[7] != b'-'
        || !digits(8..10)
        || !matches!(b[10], b'T' | b't')
        || !digits(11..13)
        || b[13] != b':'
        || !digits(14..16)
        || b[16] != b':'
        || !digits(17..19)
    {
        return None;
    }
    let num = |range: std::ops::Range<usize>| text[range].parse::<u32>().unwrap_or(99);
    if !(1..=12).contains(&num(5..7))
        || !(1..=31).contains(&num(8..10))
        || num(11..13) > 23
        || num(14..16) > 59
        || num(17..19) > 60
    {
        return None;
    }
    let mut index = 19;
    if b[index] == b'.' {
        index += 1;
        let start = index;
        while index < b.len() && b[index].is_ascii_digit() {
            index += 1;
        }
        if index == start {
            return None;
        }
    }
    let zone = &text[index..];
    let valid_zone = zone == "Z"
        || zone == "z"
        || (zone.len() == 6
            && matches!(zone.as_bytes()[0], b'+' | b'-')
            && zone.as_bytes()[3] == b':'
            && zone[1..3].bytes().all(|c| c.is_ascii_digit())
            && zone[4..6].bytes().all(|c| c.is_ascii_digit())
            && zone[1..3].parse::<u32>().unwrap_or(99) <= 23
            && zone[4..6].parse::<u32>().unwrap_or(99) <= 59);
    valid_zone.then(|| text.to_owned())
}

/// SHA-256 as lowercase hex (`payload_sha256`, an integrity label).
fn hex_sha256(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `DeadLetter`.
#[derive(Debug, Clone)]
pub struct DeadLetter {
    pub consumer: String,
    pub topic: String,
    pub partition: i32,
    pub offset: i64,
    /// `None` when the event was unparseable (no org to encrypt the payload under).
    pub org_id: Option<Uuid>,
    pub event_id: String,
    pub event_type: String,
    pub reason: String,
    pub error: String,
    pub attempts: i32,
    pub payload: Vec<u8>,
    /// RFC 3339 text captured at the first failure.
    pub first_failed_at: Option<String>,
}

/// `DeadLetterRecord` (the columns the re-drive CLI prints, plus the decrypted payload).
#[derive(Debug, Clone)]
pub struct DeadLetterRecord {
    pub id: String,
    pub topic: String,
    pub partition: i32,
    pub offset: i64,
    pub event_id: String,
    pub event_type: String,
    pub reason: String,
    pub attempts: i32,
    pub quarantined_at: String,
    pub payload: Vec<u8>,
}

impl Store {
    /// `InsertTaskInboxItem`: the assignee's TASK row (`unread 1`, badge `SENT`); a NEWER `task.assigned` on a
    /// `COMPLETED` row reopens it (reassignment), a redelivery of the original is a no-op.
    pub async fn insert_task_inbox_item(
        &self,
        org: Uuid,
        assignee: Uuid,
        task: Uuid,
        sender: Uuid,
        title: &str,
        description: &str,
        occurred_at: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut preview = truncate_preview(title);
        if !description.is_empty() && preview.is_empty() {
            preview = truncate_preview(description);
        }
        retry(|| async {
            let mut tx = self.begin_bypass().await?;
            let preview_enc = crypto_boundary::encrypt(&self.cryptor, &mut tx, &org.to_string(), &preview).await?;
            sqlx::query(
                "INSERT INTO inbox_items (org_id, owner_user_id, item_kind, ref_id, peer_user_id, preview, preview_enc, \
                    last_event_at, unread_count, status_badge, hidden_for_owner, deleted_for_owner, updated_at) \
                 VALUES ($1, $2, 'TASK', $3, $4, NULL, $5, COALESCE($6::text::timestamptz, now()), 1, 'SENT', false, false, now()) \
                 ON CONFLICT (owner_user_id, item_kind, ref_id) DO UPDATE SET \
                    unread_count  = CASE WHEN inbox_items.status_badge = 'COMPLETED' \
                                          AND EXCLUDED.last_event_at > inbox_items.last_event_at \
                                         THEN 1 ELSE inbox_items.unread_count END, \
                    status_badge  = CASE WHEN inbox_items.status_badge = 'COMPLETED' \
                                          AND EXCLUDED.last_event_at > inbox_items.last_event_at \
                                         THEN 'SENT' \
                                         ELSE COALESCE(inbox_items.status_badge, EXCLUDED.status_badge) END, \
                    last_event_at = GREATEST(inbox_items.last_event_at, EXCLUDED.last_event_at), \
                    updated_at    = now()",
            )
            .bind(org)
            .bind(assignee)
            .bind(task)
            .bind(sender)
            .bind(&preview_enc)
            .bind(occurred_at)
            .execute(tx.conn())
            .await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `UpdateTaskStatusBadge`: only when the badge actually changes (a replay of an old status cannot rewind `updated_at`).
    pub async fn update_task_status_badge(
        &self,
        assignee: Uuid,
        task: Uuid,
        badge: &str,
        occurred_at: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        sqlx::query(
            "UPDATE inbox_items SET status_badge = $3, \
                    last_event_at = GREATEST(last_event_at, COALESCE($4::text::timestamptz, now())), updated_at = now() \
              WHERE owner_user_id = $1 AND item_kind = 'TASK' AND ref_id = $2 \
                AND ($3 = '' OR status_badge IS DISTINCT FROM $3)",
        )
        .bind(assignee)
        .bind(task)
        .bind(badge)
        .bind(occurred_at)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `HideTaskInboxItem` (`task.ignored`).
    pub async fn hide_task_inbox_item(
        &self,
        assignee: Uuid,
        task: Uuid,
        occurred_at: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        sqlx::query(
            "UPDATE inbox_items SET hidden_for_owner = true, status_badge = 'IGNORED', \
                    last_event_at = GREATEST(last_event_at, COALESCE($3::text::timestamptz, now())), updated_at = now() \
              WHERE owner_user_id = $1 AND item_kind = 'TASK' AND ref_id = $2",
        )
        .bind(assignee)
        .bind(task)
        .bind(occurred_at)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `DeleteTaskInboxItem` (`task.withdrawn`, `task.deleted`).
    pub async fn delete_task_inbox_item(
        &self,
        assignee: Uuid,
        task: Uuid,
        occurred_at: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        sqlx::query(
            "UPDATE inbox_items SET deleted_for_owner = true, status_badge = 'DELETED', \
                    last_event_at = GREATEST(last_event_at, COALESCE($3::text::timestamptz, now())), updated_at = now() \
              WHERE owner_user_id = $1 AND item_kind = 'TASK' AND ref_id = $2",
        )
        .bind(assignee)
        .bind(task)
        .bind(occurred_at)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `IsConsumedInboxTasks` / `MarkConsumedInboxTasks`: the projector's own dedup table (separate group).
    pub async fn is_consumed_inbox_tasks(&self, event_id: Uuid) -> Result<bool, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM consumed_events_inbox_tasks WHERE event_id = $1)",
        )
        .bind(event_id)
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(exists)
    }

    pub async fn mark_consumed_inbox_tasks(&self, event_id: Uuid) -> Result<bool, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let done = sqlx::query(
            "INSERT INTO consumed_events_inbox_tasks (event_id) VALUES ($1) ON CONFLICT DO NOTHING",
        )
        .bind(event_id)
        .execute(tx.conn())
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(done > 0)
    }

    /// `QuarantineConsumerEvent`: park an event that could not be applied, so its offset can be committed without
    /// losing it. The payload is encrypted under the event's org DEK (never stored in the clear); one row per source
    /// offset however often it is re-parked.
    pub async fn quarantine_consumer_event(&self, letter: &DeadLetter) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        let payload_enc = match letter.org_id {
            Some(org) => Some(
                crypto_boundary::encrypt(
                    &self.cryptor,
                    &mut tx,
                    &org.to_string(),
                    &String::from_utf8_lossy(&letter.payload),
                )
                .await?,
            ),
            None => None,
        };
        let error: String = letter.error.chars().take(500).collect();
        sqlx::query(
            "INSERT INTO consumer_dead_letters \
               (id, consumer, topic, kafka_partition, kafka_offset, org_id, event_id, event_type, reason, error, attempts, \
                payload_enc, payload_sha256, first_failed_at) \
             VALUES ($1, $2, $3, $4, $5, $6, NULLIF($7, ''), NULLIF($8, ''), $9, $10, $11, $12, $13, \
                     COALESCE($14::text::timestamptz, now())) \
             ON CONFLICT (consumer, topic, kafka_partition, kafka_offset) DO UPDATE \
               SET org_id = EXCLUDED.org_id, event_id = EXCLUDED.event_id, event_type = EXCLUDED.event_type, \
                   reason = EXCLUDED.reason, error = EXCLUDED.error, attempts = EXCLUDED.attempts, \
                   payload_enc = EXCLUDED.payload_enc, payload_sha256 = EXCLUDED.payload_sha256, \
                   first_failed_at = EXCLUDED.first_failed_at, quarantined_at = now(), resolved_at = NULL, resolution = NULL",
        )
        .bind(Uuid::now_v7())
        .bind(&letter.consumer)
        .bind(&letter.topic)
        .bind(letter.partition)
        .bind(letter.offset)
        .bind(letter.org_id)
        .bind(&letter.event_id)
        .bind(&letter.event_type)
        .bind(&letter.reason)
        .bind(&error)
        .bind(letter.attempts)
        .bind(payload_enc)
        .bind(hex_sha256(&letter.payload))
        .bind(letter.first_failed_at.as_deref())
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `CountUnresolvedDeadLetters`.
    pub async fn count_unresolved_dead_letters(&self, consumer: &str) -> Result<i64, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let count = sqlx::query_scalar("SELECT count(*) FROM consumer_dead_letters WHERE consumer = $1 AND resolved_at IS NULL")
            .bind(consumer)
            .fetch_one(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(count)
    }

    /// `ListUnresolvedDeadLetters`: up to `limit` parked events, oldest first, payloads decrypted (an empty `payload` for a
    /// row whose payload was never stored: an unparseable event).
    pub async fn list_unresolved_dead_letters(
        &self,
        consumer: &str,
        limit: i64,
    ) -> Result<Vec<DeadLetterRecord>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let rows = sqlx::query(
            "SELECT id::text AS id, consumer, topic, kafka_partition, kafka_offset, org_id, COALESCE(event_id, '') AS event_id, \
                    COALESCE(event_type, '') AS event_type, reason, error, attempts, payload_enc, \
                    to_char(quarantined_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS quarantined \
               FROM consumer_dead_letters WHERE consumer = $1 AND resolved_at IS NULL \
              ORDER BY quarantined_at, kafka_partition, kafka_offset LIMIT $2",
        )
        .bind(consumer)
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let id: String = row.try_get("id")?;
            let org_id: Option<Uuid> = row.try_get("org_id")?;
            let enc: Option<Vec<u8>> = row.try_get("payload_enc")?;
            let payload = match (&enc, org_id) {
                (Some(blob), Some(org)) if !blob.is_empty() => {
                    let plain = crypto_boundary::decrypt_column(
                        &self.cryptor,
                        &mut tx,
                        &org.to_string(),
                        Some(blob.as_slice()),
                        None,
                    )
                    .await
                    .map_err(|error| {
                        StoreError::Internal(format!("decrypt dead letter {id}: {error}"))
                    })?;
                    plain.into_bytes()
                }
                _ => Vec::new(),
            };
            out.push(DeadLetterRecord {
                id,
                topic: row.try_get("topic")?,
                partition: row.try_get("kafka_partition")?,
                offset: row.try_get("kafka_offset")?,
                event_id: row.try_get("event_id")?,
                event_type: row.try_get("event_type")?,
                reason: row.try_get("reason")?,
                attempts: row.try_get("attempts")?,
                quarantined_at: rfc3339_nano_from_micros(&row.try_get::<String, _>("quarantined")?),
                payload,
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `ResolveDeadLetter`.
    pub async fn resolve_dead_letter(&self, id: Uuid, resolution: &str) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        sqlx::query("UPDATE consumer_dead_letters SET resolved_at = now(), resolution = $2 WHERE id = $1 AND resolved_at IS NULL")
            .bind(id)
            .bind(resolution)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

pub const MAX_INBOX_PEERS: i64 = 500;

/// `InboxItemDTO` (pointers are always present, as `null` when absent).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct InboxItemDto {
    #[serde(rename = "ownerUserId")]
    pub owner_user_id: String,
    #[serde(rename = "itemKind")]
    pub item_kind: String,
    #[serde(rename = "refId")]
    pub ref_id: String,
    #[serde(rename = "peerUserId")]
    pub peer_user_id: Option<String>,
    #[serde(rename = "peerUsername")]
    pub peer_username: Option<String>,
    pub preview: String,
    #[serde(rename = "lastEventAt")]
    pub last_event_at: String,
    #[serde(rename = "unreadCount")]
    pub unread_count: i64,
    #[serde(rename = "statusBadge")]
    pub status_badge: Option<String>,
    #[serde(rename = "hiddenForOwner")]
    pub hidden_for_owner: bool,
    #[serde(rename = "deletedForOwner")]
    pub deleted_for_owner: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct InboxPage {
    pub items: Vec<InboxItemDto>,
    #[serde(rename = "nextCursor")]
    pub next_cursor: Option<String>,
}

/// `InboxPeerDTO` (graph-gateway and the sidebar read this: keys are a contract).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct InboxPeerDto {
    #[serde(rename = "peerId")]
    pub peer_id: String,
    pub username: Option<String>,
    #[serde(rename = "displayName")]
    pub display_name: Option<String>,
    #[serde(rename = "lastEventAt")]
    pub last_event_at: String,
    #[serde(rename = "unreadCount")]
    pub unread_count: i64,
    #[serde(rename = "itemCount")]
    pub item_count: i64,
}

/// Go `time.RFC3339Nano` of a PostgreSQL `...SS.US` UTC text: the fraction loses trailing zeros and disappears when zero.
pub fn rfc3339_nano_from_micros(text: &str) -> String {
    let base = text.trim_end_matches('Z');
    match base.split_once('.') {
        Some((head, fraction)) => {
            let fraction = fraction.trim_end_matches('0');
            if fraction.is_empty() {
                format!("{head}Z")
            } else {
                format!("{head}.{fraction}Z")
            }
        }
        None => format!("{base}Z"),
    }
}

/// `encodeInboxCursor`: `base64url({"ts":..,"refId":..})`.
pub fn encode_inbox_cursor(ts: &str, ref_id: &str) -> String {
    base64url_encode(
        serde_json::json!({ "ts": ts, "refId": ref_id })
            .to_string()
            .as_bytes(),
    )
}

/// `decodeInboxCursor` for a non-empty cursor: `(ts text, ref id)`; any failure is the Go error (a 500, see `list_inbox`).
pub fn decode_inbox_cursor(cursor: &str) -> Result<(String, Uuid), StoreError> {
    let bad = || StoreError::Internal("bad cursor".to_owned());
    let raw = base64url_decode(cursor).ok_or_else(bad)?;
    let value: serde_json::Value = serde_json::from_slice(&raw).map_err(|_| bad())?;
    let ts = value.get("ts").and_then(|v| v.as_str()).unwrap_or_default();
    let ts = rfc3339_or_none(ts).ok_or_else(bad)?;
    let ref_text = value
        .get("refId")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    // An empty ref id is replaced by the zero UUID (Go); a malformed one is a PostgreSQL 22P02 (500).
    let ref_id = if ref_text.is_empty() {
        Uuid::nil()
    } else {
        Uuid::parse_str(ref_text).map_err(|_| bad())?
    };
    Ok((ts, ref_id))
}

impl Store {
    /// `upsertThreadInboxItem`: a THREAD row for one owner; a reply REVIVES a hidden row on both sides.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn upsert_thread_inbox_item(
        &self,
        tx: &mut bliss_db::Tx,
        org: Uuid,
        owner: Uuid,
        thread: Uuid,
        peer: Uuid,
        preview: &str,
        badge: Option<&str>,
        inc_unread: i32,
    ) -> Result<(), StoreError> {
        let preview_enc =
            crate::crypto_boundary::encrypt(&self.cryptor, tx, &org.to_string(), preview).await?;
        sqlx::query(
            "INSERT INTO inbox_items (org_id, owner_user_id, item_kind, ref_id, peer_user_id, preview, preview_enc, last_event_at, \
                unread_count, status_badge, hidden_for_owner, deleted_for_owner, updated_at) \
             VALUES ($1, $2, 'THREAD', $3, $4, NULL, $5, now(), $6, $7, false, false, now()) \
             ON CONFLICT (owner_user_id, item_kind, ref_id) DO UPDATE SET \
                last_event_at = GREATEST(inbox_items.last_event_at, EXCLUDED.last_event_at), preview = NULL, \
                preview_enc = EXCLUDED.preview_enc, unread_count = inbox_items.unread_count + $6, \
                status_badge = COALESCE(EXCLUDED.status_badge, inbox_items.status_badge), hidden_for_owner = false, updated_at = now()",
        )
        .bind(org)
        .bind(owner)
        .bind(thread)
        .bind(peer)
        .bind(&preview_enc)
        .bind(inc_unread)
        .bind(badge)
        .execute(tx.conn())
        .await?;
        Ok(())
    }

    /// `ListInbox`: the unified feed (THREAD / TASK / MAIL rows), newest first, keyset-paged by `(last_event_at, ref_id)`.
    /// `hidden = false` is the normal inbox, `true` the Deleted Items folder. A bad cursor is a 500 in Go (it is not
    /// mapped to a 400) and is reproduced as such.
    pub async fn list_inbox(
        &self,
        org: Uuid,
        owner: Uuid,
        peer: Option<Uuid>,
        cursor: &str,
        limit: i64,
        kinds: Option<Vec<String>>,
        hidden: bool,
    ) -> Result<InboxPage, StoreError> {
        let limit = if limit <= 0 || limit > 100 { 25 } else { limit };
        let (cursor_ts, cursor_ref) = if cursor.is_empty() {
            (None, Uuid::nil())
        } else {
            let (ts, id) = decode_inbox_cursor(cursor)?;
            (Some(ts), id)
        };
        let mut tx = self.begin_org(org).await?;
        let rows = sqlx::query(
            "SELECT i.owner_user_id, i.item_kind, i.ref_id, i.peer_user_id, up.username AS peer_username, i.preview, i.preview_enc,                     to_char(i.last_event_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS last_at,                     i.unread_count, i.status_badge, i.hidden_for_owner, i.deleted_for_owner                FROM inbox_items i LEFT JOIN user_projection up ON up.user_id = i.peer_user_id               WHERE i.owner_user_id = $1 AND i.org_id = $2 AND i.hidden_for_owner = $9 AND NOT i.deleted_for_owner                 AND ($7::uuid IS NULL OR i.peer_user_id = $7::uuid)                 AND ($8::text[] IS NULL OR i.item_kind = ANY($8::text[]))                 AND ($3 = '' OR i.last_event_at < $4::text::timestamptz OR (i.last_event_at = $4::text::timestamptz AND i.ref_id < $5))               ORDER BY i.last_event_at DESC, i.ref_id DESC LIMIT $6",
        )
        .bind(owner)
        .bind(org)
        .bind(cursor)
        .bind(cursor_ts.as_deref())
        .bind(cursor_ref)
        .bind(limit + 1)
        .bind(peer)
        .bind(kinds)
        .bind(hidden)
        .fetch_all(tx.conn())
        .await?;
        let mut items = Vec::with_capacity(rows.len());
        for row in &rows {
            use sqlx::Row;
            let enc: Option<Vec<u8>> = row.try_get("preview_enc")?;
            let plain: Option<String> = row.try_get("preview")?;
            let preview = match enc {
                Some(blob) => {
                    crate::crypto_boundary::decrypt_column(
                        &self.cryptor,
                        &mut tx,
                        &org.to_string(),
                        Some(blob.as_slice()),
                        None,
                    )
                    .await?
                }
                None => plain.unwrap_or_default(),
            };
            items.push(InboxItemDto {
                owner_user_id: row.try_get::<Uuid, _>("owner_user_id")?.to_string(),
                item_kind: row.try_get("item_kind")?,
                ref_id: row.try_get::<Uuid, _>("ref_id")?.to_string(),
                peer_user_id: row
                    .try_get::<Option<Uuid>, _>("peer_user_id")?
                    .map(|p| p.to_string()),
                peer_username: row.try_get("peer_username")?,
                preview,
                last_event_at: rfc3339_nano_from_micros(&row.try_get::<String, _>("last_at")?),
                unread_count: i64::from(row.try_get::<i32, _>("unread_count")?),
                status_badge: row.try_get("status_badge")?,
                hidden_for_owner: row.try_get("hidden_for_owner")?,
                deleted_for_owner: row.try_get("deleted_for_owner")?,
            });
        }
        tx.commit().await?;
        let mut next_cursor = None;
        if items.len() as i64 > limit {
            if let Some(last) = items.get(limit as usize - 1) {
                next_cursor = Some(encode_inbox_cursor(&last.last_event_at, &last.ref_id));
            }
            items.truncate(limit as usize);
        }
        Ok(InboxPage { items, next_cursor })
    }

    /// `ListInboxPeers` (`GET /inbox/peers`): one row per person the caller has inbox activity with, newest first, at most 500.
    pub async fn list_inbox_peers(
        &self,
        org: Uuid,
        owner: Uuid,
        kinds: Option<Vec<String>>,
    ) -> Result<Vec<InboxPeerDto>, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let rows = sqlx::query(
            "SELECT i.peer_user_id, up.username, up.display_name,                     to_char(MAX(i.last_event_at) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS last_at,                     COALESCE(SUM(i.unread_count), 0)::bigint AS unread, COUNT(*) AS items                FROM inbox_items i LEFT JOIN user_projection up ON up.user_id = i.peer_user_id               WHERE i.owner_user_id = $1 AND i.org_id = $2 AND NOT i.hidden_for_owner AND NOT i.deleted_for_owner                 AND i.peer_user_id IS NOT NULL AND ($3::text[] IS NULL OR i.item_kind = ANY($3::text[]))               GROUP BY i.peer_user_id, up.username, up.display_name ORDER BY MAX(i.last_event_at) DESC LIMIT $4",
        )
        .bind(owner)
        .bind(org)
        .bind(kinds)
        .bind(MAX_INBOX_PEERS)
        .fetch_all(tx.conn())
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            use sqlx::Row;
            out.push(InboxPeerDto {
                peer_id: row.try_get::<Uuid, _>("peer_user_id")?.to_string(),
                username: row.try_get("username")?,
                display_name: row.try_get("display_name")?,
                last_event_at: row.try_get("last_at")?,
                unread_count: row.try_get("unread")?,
                item_count: row.try_get("items")?,
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `SetInboxItemHidden` (`MarkInboxItemHidden` = hidden true): hide / restore one row; hiding a MAIL row also tells
    /// integrations-svc to mirror the delete into the owner's own mailbox.
    pub async fn set_inbox_item_hidden(
        &self,
        org: Uuid,
        owner: Uuid,
        kind: &str,
        ref_id: Uuid,
        hidden: bool,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        let updated = sqlx::query(
            "UPDATE inbox_items SET hidden_for_owner = $4, updated_at = now() WHERE owner_user_id = $1 AND item_kind = $2 AND ref_id = $3",
        )
        .bind(owner)
        .bind(kind)
        .bind(ref_id)
        .bind(hidden)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(StoreError::Forbidden);
        }
        if kind == "MAIL" && hidden {
            let event = MailOwnerStateChanged {
                kind_type: TYPE_MAIL_OWNER_STATE_CHANGED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                mail_id: ref_id.to_string(),
                owner_user_id: owner.to_string(),
                is_read: None,
                hidden: Some(true),
            };
            insert_outbox(&mut tx, &ref_id.to_string(), &event).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// `MarkInboxItemRead` (TASK rows; THREAD rows go through `mark_read_thread`, MAIL rows through the mail read state).
    pub async fn mark_inbox_item_read(
        &self,
        org: Uuid,
        owner: Uuid,
        kind: &str,
        ref_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        let updated = sqlx::query(
            "UPDATE inbox_items SET unread_count = 0, updated_at = now() WHERE owner_user_id = $1 AND item_kind = $2 AND ref_id = $3",
        )
        .bind(owner)
        .bind(kind)
        .bind(ref_id)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(StoreError::Forbidden);
        }
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_syntax_check() {
        assert!(rfc3339_or_none("2026-11-23T10:00:00Z").is_some());
        assert!(rfc3339_or_none("2026-11-23T10:00:00.123456789+05:30").is_some());
        assert!(rfc3339_or_none("2026-11-23 10:00:00Z").is_none());
        assert!(rfc3339_or_none("2026-13-23T10:00:00Z").is_none());
        assert!(
            rfc3339_or_none("2026-11-23T10:00:00").is_none(),
            "a zone is required"
        );
        assert!(rfc3339_or_none("").is_none());
    }

    #[test]
    fn inbox_cursor_round_trips_and_nano_trims() {
        assert_eq!(
            rfc3339_nano_from_micros("2026-11-23T10:00:00.120000Z"),
            "2026-11-23T10:00:00.12Z"
        );
        assert_eq!(
            rfc3339_nano_from_micros("2026-11-23T10:00:00.000000Z"),
            "2026-11-23T10:00:00Z"
        );
        let id = "018f0000-0000-7000-8000-000000000000";
        let cursor = encode_inbox_cursor("2026-11-23T10:00:00.12Z", id);
        let raw = String::from_utf8(base64url_decode(&cursor).unwrap()).unwrap();
        assert_eq!(
            raw,
            format!("{{\"ts\":\"2026-11-23T10:00:00.12Z\",\"refId\":\"{id}\"}}")
        );
        let (ts, parsed) = decode_inbox_cursor(&cursor).unwrap();
        assert_eq!(
            (ts.as_str(), parsed.to_string().as_str()),
            ("2026-11-23T10:00:00.12Z", id)
        );
        assert!(decode_inbox_cursor("%%%").is_err());
    }

    #[test]
    fn peer_json_is_the_graph_gateway_contract() {
        let peer = InboxPeerDto {
            peer_id: "p".into(),
            username: None,
            display_name: Some("D".into()),
            last_event_at: "t".into(),
            unread_count: 2,
            item_count: 3,
        };
        assert_eq!(
            serde_json::to_string(&peer).unwrap(),
            r#"{"peerId":"p","username":null,"displayName":"D","lastEventAt":"t","unreadCount":2,"itemCount":3}"#
        );
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            hex_sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
