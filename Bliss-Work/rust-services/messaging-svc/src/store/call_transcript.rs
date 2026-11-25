//! Calls, slice (e) part 1: in-call chat and notes (`store/call_transcript.go`). Both are append-only, idempotent on
//! `(call, author, client entry id)`, encrypted under the HOST org's DEK (a federated participant writes into the host's call), and
//! keyset-paged by `(time, id)` with the shared transcript cursor. Writers must hold a seat; readers need the call to be visible to them.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::Store;
use super::calls::{decode_transcript_cursor, encode_transcript_cursor, ts_sql};
use super::inbox::rfc3339_nano_from_micros;
use crate::apierror::StoreError;
use crate::crypto_boundary;

pub const CALL_TRANSCRIPT_TEXT_MAX: usize = 500;
pub const DEFAULT_TRANSCRIPT_PAGE: i64 = 100;
pub const MAX_TRANSCRIPT_PAGE: i64 = 200;

fn text_invalid() -> StoreError {
    StoreError::Unprocessable(format!(
        "text must be 1 to {CALL_TRANSCRIPT_TEXT_MAX} bytes"
    ))
}

/// `normalizeTranscriptText`.
pub fn normalize_transcript_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty() && trimmed.len() <= CALL_TRANSCRIPT_TEXT_MAX).then(|| trimmed.to_owned())
}

/// `clientEntryKey`: empty = a fresh key (no idempotency), at most 64 bytes.
pub fn client_entry_key(id: &str) -> Option<String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Some(Uuid::now_v7().to_string());
    }
    (trimmed.len() <= 64).then(|| trimmed.to_owned())
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CallChatDto {
    pub id: String,
    #[serde(rename = "callId")]
    pub call_id: String,
    #[serde(rename = "senderId")]
    pub sender_id: String,
    pub text: String,
    #[serde(rename = "sentAt")]
    pub sent_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CallNoteDto {
    pub id: String,
    #[serde(rename = "callId")]
    pub call_id: String,
    #[serde(rename = "authorId")]
    pub author_id: String,
    pub text: String,
    #[serde(rename = "writtenAt")]
    pub written_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CallChatPageDto {
    pub items: Vec<CallChatDto>,
    #[serde(rename = "nextCursor")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CallNotePageDto {
    pub items: Vec<CallNoteDto>,
    #[serde(rename = "nextCursor")]
    pub next_cursor: Option<String>,
}

/// The two tables share a shape; only the who/when column names differ.
#[derive(Clone, Copy)]
enum Table {
    Chat,
    Notes,
}

impl Table {
    fn name(self) -> &'static str {
        match self {
            Table::Chat => "call_chat_messages",
            Table::Notes => "call_notes",
        }
    }
    fn who(self) -> &'static str {
        match self {
            Table::Chat => "sender_id",
            Table::Notes => "author_id",
        }
    }
    fn at(self) -> &'static str {
        match self {
            Table::Chat => "sent_at",
            Table::Notes => "written_at",
        }
    }
}

struct Entry {
    id: Uuid,
    who: Uuid,
    at_ms: String,
    at_micros: String,
    text: String,
}

impl Store {
    /// `callHostOrgForRead`: any call the caller can see.
    async fn call_host_org_for_read(
        &self,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
    ) -> Result<Uuid, StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let host: Option<Uuid> = sqlx::query_scalar("SELECT org_id FROM calls WHERE id = $1")
            .bind(call)
            .fetch_optional(tx.conn())
            .await?;
        tx.commit().await?;
        host.ok_or(StoreError::Forbidden)
    }

    /// `callHostOrgForWrite`: the caller must hold a seat.
    async fn call_host_org_for_write(
        &self,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
    ) -> Result<Uuid, StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let host: Option<Uuid> = sqlx::query_scalar(
            "SELECT c.org_id FROM calls c JOIN call_participants p ON p.call_id = c.id AND p.user_id = $2 WHERE c.id = $1",
        )
        .bind(call)
        .bind(caller)
        .fetch_optional(tx.conn())
        .await?;
        tx.commit().await?;
        host.ok_or(StoreError::Forbidden)
    }

    #[allow(clippy::too_many_arguments)]
    async fn append_entry(
        &self,
        table: Table,
        org: Uuid,
        author: Uuid,
        call: Uuid,
        entry_id: &str,
        text: &str,
        at_ms: i64,
    ) -> Result<Entry, StoreError> {
        let body = normalize_transcript_text(text).ok_or_else(text_invalid)?;
        let key = client_entry_key(entry_id)
            .ok_or_else(|| StoreError::Unprocessable("entry id is too long".to_owned()))?;
        let host_org = self.call_host_org_for_write(org, author, call).await?;
        let mut tx = self.begin_bypass().await?;
        let enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &host_org.to_string(), &body).await?;
        // `entryTime`: the client's clock when it is within a day of ours, else the server's.
        let us_sql = format!(
            "to_char({} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US')",
            table.at()
        );
        let sql = format!(
            "INSERT INTO {t} (id, call_id, org_id, {who}, client_entry_id, body_enc, {at}) \
             VALUES ($1, $2, $3, $4, $5, $6, \
                CASE WHEN $7::bigint <= 0 OR to_timestamp($7::float8 / 1000.0) < now() - interval '24 hours' \
                       OR to_timestamp($7::float8 / 1000.0) > now() + interval '24 hours' \
                     THEN now() ELSE to_timestamp($7::float8 / 1000.0) END) \
             ON CONFLICT (call_id, {who}, client_entry_id) DO UPDATE SET id = {t}.id \
             RETURNING id, body_enc, {ms} AS at_ms, {us} AS at_micros",
            t = table.name(),
            who = table.who(),
            at = table.at(),
            ms = ts_sql(table.at()),
            us = us_sql,
        );
        let row = sqlx::query(&sql)
            .bind(Uuid::now_v7())
            .bind(call)
            .bind(host_org)
            .bind(author)
            .bind(&key)
            .bind(&enc)
            .bind(at_ms)
            .fetch_one(tx.conn())
            .await?;
        let cipher: Vec<u8> = row.try_get("body_enc")?;
        let stored = crypto_boundary::decrypt_column(
            &self.cryptor,
            &mut tx,
            &host_org.to_string(),
            Some(cipher.as_slice()),
            None,
        )
        .await?;
        let entry = Entry {
            id: row.try_get("id")?,
            who: author,
            at_ms: row.try_get("at_ms")?,
            at_micros: row.try_get("at_micros")?,
            text: stored,
        };
        tx.commit().await?;
        Ok(entry)
    }

    /// `AppendCallChat`.
    pub async fn append_call_chat(
        &self,
        org: Uuid,
        sender: Uuid,
        call: Uuid,
        entry_id: &str,
        text: &str,
        sent_at_ms: i64,
    ) -> Result<CallChatDto, StoreError> {
        let entry = self
            .append_entry(Table::Chat, org, sender, call, entry_id, text, sent_at_ms)
            .await?;
        Ok(CallChatDto {
            id: entry.id.to_string(),
            call_id: call.to_string(),
            sender_id: sender.to_string(),
            text: entry.text,
            sent_at: entry.at_ms,
        })
    }

    /// `AppendCallNote`.
    pub async fn append_call_note(
        &self,
        org: Uuid,
        author: Uuid,
        call: Uuid,
        entry_id: &str,
        text: &str,
        at_ms: i64,
    ) -> Result<CallNoteDto, StoreError> {
        let entry = self
            .append_entry(Table::Notes, org, author, call, entry_id, text, at_ms)
            .await?;
        Ok(CallNoteDto {
            id: entry.id.to_string(),
            call_id: call.to_string(),
            author_id: author.to_string(),
            text: entry.text,
            written_at: entry.at_ms,
        })
    }

    /// `readTranscript`: oldest first, `limit` entries plus a cursor when more remain; texts decrypted under the host org.
    async fn read_entries(
        &self,
        table: Table,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
        cursor: &str,
        limit: i64,
    ) -> Result<(Vec<Entry>, Option<String>), StoreError> {
        let limit = if limit <= 0 {
            DEFAULT_TRANSCRIPT_PAGE
        } else {
            limit.min(MAX_TRANSCRIPT_PAGE)
        };
        let host_org = self.call_host_org_for_read(org, caller, call).await?;
        let (cursor_at, cursor_id) = if cursor.is_empty() {
            ("1970-01-01T00:00:00Z".to_owned(), Uuid::nil())
        } else {
            decode_transcript_cursor(cursor)
                .ok_or_else(|| StoreError::Unprocessable("invalid pagination cursor".to_owned()))?
        };
        let mut tx = self.begin_bypass().await?;
        let sql = format!(
            "SELECT id, {who} AS who, {ms} AS at_ms, to_char({at} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') AS at_micros, body_enc \
               FROM {t} WHERE call_id = $1 AND ($2 = '' OR {at} > $3::text::timestamptz OR ({at} = $3::text::timestamptz AND id > $4)) \
              ORDER BY {at} ASC, id ASC LIMIT $5",
            who = table.who(),
            at = table.at(),
            t = table.name(),
            ms = ts_sql(table.at()),
        );
        let rows = sqlx::query(&sql)
            .bind(call)
            .bind(cursor)
            .bind(&cursor_at)
            .bind(cursor_id)
            .bind(limit + 1)
            .fetch_all(tx.conn())
            .await?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows.iter().take(limit as usize) {
            let cipher: Vec<u8> = row.try_get("body_enc")?;
            let text = crypto_boundary::decrypt_column(
                &self.cryptor,
                &mut tx,
                &host_org.to_string(),
                Some(cipher.as_slice()),
                None,
            )
            .await?;
            entries.push(Entry {
                id: row.try_get("id")?,
                who: row.try_get("who")?,
                at_ms: row.try_get("at_ms")?,
                at_micros: row.try_get("at_micros")?,
                text,
            });
        }
        tx.commit().await?;
        let next = if rows.len() as i64 > limit {
            entries.last().map(|last| {
                encode_transcript_cursor(
                    &rfc3339_nano_from_micros(&format!("{}Z", last.at_micros)),
                    &last.id.to_string(),
                )
            })
        } else {
            None
        };
        Ok((entries, next))
    }

    /// `ListCallChat`.
    pub async fn list_call_chat(
        &self,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
        cursor: &str,
        limit: i64,
    ) -> Result<CallChatPageDto, StoreError> {
        let (entries, next_cursor) = self
            .read_entries(Table::Chat, org, caller, call, cursor, limit)
            .await?;
        Ok(CallChatPageDto {
            items: entries
                .into_iter()
                .map(|e| CallChatDto {
                    id: e.id.to_string(),
                    call_id: call.to_string(),
                    sender_id: e.who.to_string(),
                    text: e.text,
                    sent_at: e.at_ms,
                })
                .collect(),
            next_cursor,
        })
    }

    /// `ListCallNotes`.
    pub async fn list_call_notes(
        &self,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
        cursor: &str,
        limit: i64,
    ) -> Result<CallNotePageDto, StoreError> {
        let (entries, next_cursor) = self
            .read_entries(Table::Notes, org, caller, call, cursor, limit)
            .await?;
        Ok(CallNotePageDto {
            items: entries
                .into_iter()
                .map(|e| CallNoteDto {
                    id: e.id.to_string(),
                    call_id: call.to_string(),
                    author_id: e.who.to_string(),
                    text: e.text,
                    written_at: e.at_ms,
                })
                .collect(),
            next_cursor,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_rules() {
        assert_eq!(normalize_transcript_text("  hi  ").as_deref(), Some("hi"));
        assert!(normalize_transcript_text("   ").is_none());
        assert!(normalize_transcript_text(&"x".repeat(501)).is_none());
        assert!(normalize_transcript_text(&"x".repeat(500)).is_some());
    }

    #[test]
    fn entry_keys() {
        assert_eq!(client_entry_key(" abc ").as_deref(), Some("abc"));
        assert!(client_entry_key(&"k".repeat(65)).is_none());
        assert!(Uuid::parse_str(&client_entry_key("").unwrap()).is_ok());
    }
}
