//! Star history (`GET /stars`), a port of `message_stars_history.go` (`StarredMessages`): everything the caller has
//! starred, across DMs and channels, newest star first, keyset-paged by `(starred_at, message_id)`.
//!
//! The cursor is `base64url-no-padding(RFC3339Nano(UTC) + "|" + message_id)`, byte-compatible with the Go encoder so a cursor
//! minted by either implementation is accepted by the other. A message the caller can no longer see (left the channel,
//! deleted for everyone, hidden by them, dismissed by them as sender) drops out of the history.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::dm_reads::{message_select, read_message};
use super::inbox::rfc3339_or_none;
use super::{KIND_TEXT, Store};
use crate::apierror::StoreError;
use crate::crypto_boundary;

pub const DEFAULT_STAR_HISTORY_PAGE: i64 = 30;
pub const MAX_STAR_HISTORY_PAGE: i64 = 100;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// `base64.RawURLEncoding.EncodeToString`.
pub fn base64url_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[n as usize & 63] as char);
        }
    }
    out
}

/// `base64.RawURLEncoding.DecodeString` (strict: no padding, no other alphabet).
pub fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for byte in text.bytes() {
        let value = ALPHABET.iter().position(|c| *c == byte)? as u32;
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    // Go rejects non-zero trailing bits.
    (acc == 0).then_some(out)
}

/// `encodeStarCursor`: `at` is a UTC `YYYY-MM-DDTHH:MM:SS.ffffffZ` text from PostgreSQL; Go's `RFC3339Nano` trims trailing
/// zeros of the fraction and drops it when zero.
pub fn encode_cursor(at_micros_text: &str, id: &str) -> String {
    let (head, fraction) = match at_micros_text.trim_end_matches('Z').split_once('.') {
        Some((head, fraction)) => (head.to_owned(), fraction.trim_end_matches('0').to_owned()),
        None => (
            at_micros_text.trim_end_matches('Z').to_owned(),
            String::new(),
        ),
    };
    let stamp = if fraction.is_empty() {
        format!("{head}Z")
    } else {
        format!("{head}.{fraction}Z")
    };
    base64url_encode(format!("{stamp}|{id}").as_bytes())
}

/// `decodeStarCursor`: the timestamp text (validated) and the message id.
pub fn decode_cursor(cursor: &str) -> Result<(String, Uuid), StoreError> {
    let raw = base64url_decode(cursor).ok_or(StoreError::BadStarCursor)?;
    let text = String::from_utf8(raw).map_err(|_| StoreError::BadStarCursor)?;
    let (stamp, id) = text.split_once('|').ok_or(StoreError::BadStarCursor)?;
    let stamp = rfc3339_or_none(stamp).ok_or(StoreError::BadStarCursor)?;
    let id = Uuid::parse_str(id).map_err(|_| StoreError::BadStarCursor)?;
    Ok((stamp, id))
}

/// `StarredMessageDTO`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StarredMessageDto {
    #[serde(rename = "messageId")]
    pub message_id: String,
    pub kind: String,
    #[serde(rename = "starredAt")]
    pub starred_at: String,
    #[serde(rename = "conversationId", skip_serializing_if = "String::is_empty")]
    pub conversation_id: String,
    #[serde(rename = "peerId", skip_serializing_if = "String::is_empty")]
    pub peer_id: String,
    #[serde(rename = "channelId", skip_serializing_if = "String::is_empty")]
    pub channel_id: String,
    #[serde(rename = "scopeName")]
    pub scope_name: String,
    pub seq: i64,
    #[serde(rename = "senderId")]
    pub sender_id: String,
    #[serde(rename = "senderUsername")]
    pub sender_username: String,
    #[serde(rename = "senderDisplayName")]
    pub sender_display_name: String,
    pub body: String,
    #[serde(rename = "messageKind", skip_serializing_if = "String::is_empty")]
    pub message_kind: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "replyToId", skip_serializing_if = "String::is_empty")]
    pub reply_to_id: String,
    #[serde(rename = "isForward", skip_serializing_if = "std::ops::Not::not")]
    pub is_forward: bool,
}

/// `StarHistoryPage` (`items` is always an array, `nextCursor` omitted on the last page).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StarHistoryPage {
    pub items: Vec<StarredMessageDto>,
    #[serde(rename = "nextCursor", skip_serializing_if = "String::is_empty")]
    pub next_cursor: String,
}

impl Store {
    pub async fn starred_messages(
        &self,
        org: Uuid,
        caller: Uuid,
        limit: i64,
        cursor: &str,
    ) -> Result<StarHistoryPage, StoreError> {
        let limit = if limit <= 0 {
            DEFAULT_STAR_HISTORY_PAGE
        } else {
            limit.min(MAX_STAR_HISTORY_PAGE)
        };
        let (after, after_id) = if cursor.is_empty() {
            (None, None)
        } else {
            let (stamp, id) = decode_cursor(cursor)?;
            (Some(stamp), Some(id))
        };
        let mut tx = self.begin_org(org).await?;
        let rows = sqlx::query(
            "SELECT st.message_id, \
                    to_char(st.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS at_us, \
                    to_char(st.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS at_ms, \
                    (cmsg.id IS NOT NULL) AS is_channel \
               FROM message_stars st \
               LEFT JOIN channel_messages cmsg ON cmsg.id = st.message_id AND cmsg.org_id = $2 \
               LEFT JOIN channel_members chm ON chm.channel_id = cmsg.channel_id AND chm.user_id = $1 \
               LEFT JOIN messages dmsg ON dmsg.id = st.message_id AND dmsg.org_id = $2 \
               LEFT JOIN conversation_members dcm ON dcm.conversation_id = dmsg.conversation_id AND dcm.user_id = $1 \
              WHERE st.user_id = $1 \
                AND ((cmsg.id IS NOT NULL AND chm.user_id IS NOT NULL AND cmsg.deleted_for_all_at IS NULL) \
                  OR (dmsg.id IS NOT NULL AND dcm.user_id IS NOT NULL AND dmsg.deleted_for_all_at IS NULL \
                      AND (dmsg.sender_id <> $1 OR dmsg.sender_dismissed_at IS NULL))) \
                AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = st.message_id AND h.user_id = $1) \
                AND ($3::text::timestamptz IS NULL OR (st.created_at, st.message_id) < ($3::text::timestamptz, $4::uuid)) \
              ORDER BY st.created_at DESC, st.message_id DESC LIMIT $5",
        )
        .bind(caller)
        .bind(org)
        .bind(after.as_deref())
        .bind(after_id)
        .bind(limit + 1)
        .fetch_all(tx.conn())
        .await?;
        let mut keys: Vec<(Uuid, String, String, bool)> = Vec::with_capacity(rows.len());
        for row in &rows {
            keys.push((
                row.try_get("message_id")?,
                row.try_get("at_us")?,
                row.try_get("at_ms")?,
                row.try_get("is_channel")?,
            ));
        }
        let mut page = StarHistoryPage {
            items: Vec::new(),
            next_cursor: String::new(),
        };
        if keys.len() as i64 > limit {
            keys.truncate(limit as usize);
            if let Some((id, at_us, _, _)) = keys.last() {
                page.next_cursor = encode_cursor(at_us, &id.to_string());
            }
        }
        if keys.is_empty() {
            tx.commit().await?;
            return Ok(page);
        }
        let channel_ids: Vec<Uuid> = keys.iter().filter(|k| k.3).map(|k| k.0).collect();
        let dm_ids: Vec<Uuid> = keys.iter().filter(|k| !k.3).map(|k| k.0).collect();
        let org_text = org.to_string();
        let mut by_id: HashMap<Uuid, StarredMessageDto> = HashMap::new();
        let mut people: Vec<Uuid> = Vec::new();
        let remember = |id: Uuid, people: &mut Vec<Uuid>| {
            if !people.contains(&id) {
                people.push(id);
            }
        };

        if !channel_ids.is_empty() {
            let rows = sqlx::query(
                "SELECT m.id, m.channel_id, c.name, m.seq, m.sender_id, m.body, m.body_enc, \
                        to_char(m.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created, m.kind, m.is_forward, m.reply_to_id \
                   FROM channel_messages m JOIN channels c ON c.id = m.channel_id WHERE m.id = ANY($1)",
            )
            .bind(&channel_ids)
            .fetch_all(tx.conn())
            .await?;
            for row in &rows {
                let id: Uuid = row.try_get("id")?;
                let sender: Uuid = row.try_get("sender_id")?;
                let enc: Option<Vec<u8>> = row.try_get("body_enc")?;
                let plain: Option<String> = row.try_get("body")?;
                let body = crypto_boundary::decrypt_column(
                    &self.cryptor,
                    &mut tx,
                    &org_text,
                    enc.as_deref(),
                    plain,
                )
                .await?;
                let kind: String = row.try_get("kind")?;
                by_id.insert(
                    id,
                    StarredMessageDto {
                        message_id: id.to_string(),
                        kind: "channel".to_owned(),
                        starred_at: String::new(),
                        conversation_id: String::new(),
                        peer_id: String::new(),
                        channel_id: row.try_get::<Uuid, _>("channel_id")?.to_string(),
                        scope_name: row.try_get("name")?,
                        seq: row.try_get("seq")?,
                        sender_id: sender.to_string(),
                        sender_username: String::new(),
                        sender_display_name: String::new(),
                        body,
                        message_kind: if kind == KIND_TEXT {
                            String::new()
                        } else {
                            kind
                        },
                        created_at: row.try_get("created")?,
                        reply_to_id: row
                            .try_get::<Option<Uuid>, _>("reply_to_id")?
                            .map(|r| r.to_string())
                            .unwrap_or_default(),
                        is_forward: row.try_get("is_forward")?,
                    },
                );
                remember(sender, &mut people);
            }
        }

        if !dm_ids.is_empty() {
            let sql = format!("{} WHERE m.id = ANY($1)", message_select());
            let rows = sqlx::query(&sql).bind(&dm_ids).fetch_all(tx.conn()).await?;
            let mut conversations: Vec<Uuid> = Vec::new();
            for row in &rows {
                let message = read_message(self, &mut tx, org, row).await?;
                let id = Uuid::parse_str(&message.id)
                    .map_err(|e| StoreError::Internal(e.to_string()))?;
                let sender = Uuid::parse_str(&message.sender_id)
                    .map_err(|e| StoreError::Internal(e.to_string()))?;
                if let Ok(conversation) = Uuid::parse_str(&message.conversation_id) {
                    conversations.push(conversation);
                }
                by_id.insert(
                    id,
                    StarredMessageDto {
                        message_id: message.id,
                        kind: "dm".to_owned(),
                        starred_at: String::new(),
                        conversation_id: message.conversation_id,
                        peer_id: String::new(),
                        channel_id: String::new(),
                        scope_name: String::new(),
                        seq: message.seq,
                        sender_id: message.sender_id,
                        sender_username: String::new(),
                        sender_display_name: String::new(),
                        body: message.body,
                        message_kind: message.kind,
                        created_at: message.created_at,
                        reply_to_id: message.reply_to_id,
                        is_forward: message.is_forward,
                    },
                );
                remember(sender, &mut people);
            }
            let mut peer_of: HashMap<Uuid, Uuid> = HashMap::new();
            for row in sqlx::query("SELECT conversation_id, user_id FROM conversation_members WHERE conversation_id = ANY($1) AND user_id <> $2")
                .bind(&conversations)
                .bind(caller)
                .fetch_all(tx.conn())
                .await?
            {
                let (conversation, user): (Uuid, Uuid) = (row.try_get("conversation_id")?, row.try_get("user_id")?);
                peer_of.insert(conversation, user);
                remember(user, &mut people);
            }
            for dto in by_id.values_mut().filter(|d| d.kind == "dm") {
                if let Some(peer) = Uuid::parse_str(&dto.conversation_id)
                    .ok()
                    .and_then(|c| peer_of.get(&c))
                {
                    dto.peer_id = peer.to_string();
                }
            }
        }

        let names = super::users::usernames(&mut tx, &people).await?;
        for (id, at_us_unused, at_ms, _) in &keys {
            let _ = at_us_unused;
            let Some(mut dto) = by_id.remove(id) else {
                continue;
            };
            dto.starred_at = at_ms.clone();
            let sender = Uuid::parse_str(&dto.sender_id)
                .ok()
                .and_then(|s| names.get(&s))
                .cloned()
                .unwrap_or_default();
            dto.sender_username = sender.username;
            dto.sender_display_name = sender.display_name;
            if dto.kind == "dm" {
                let peer = Uuid::parse_str(&dto.peer_id)
                    .ok()
                    .and_then(|p| names.get(&p))
                    .cloned()
                    .unwrap_or_default();
                dto.scope_name = if peer.display_name.is_empty() {
                    peer.username
                } else {
                    peer.display_name
                };
            }
            page.items.push(dto);
        }
        tx.commit().await?;
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_round_trips_and_matches_known_values() {
        assert_eq!(base64url_encode(b""), "");
        assert_eq!(base64url_encode(b"f"), "Zg");
        assert_eq!(base64url_encode(b"fo"), "Zm8");
        assert_eq!(base64url_encode(b"foo"), "Zm9v");
        assert_eq!(base64url_encode(&[0xfb, 0xff]), "-_8");
        for sample in [
            &b""[..],
            b"a",
            b"ab",
            b"abc",
            b"abcd",
            b"2026-11-23T10:00:00.5Z|x",
        ] {
            assert_eq!(
                base64url_decode(&base64url_encode(sample)).as_deref(),
                Some(sample)
            );
        }
        assert!(base64url_decode("Z").is_none());
        assert!(base64url_decode("Zh").is_none(), "non-zero trailing bits");
        assert!(base64url_decode("Zg==").is_none(), "padding is not RawURL");
    }

    #[test]
    fn cursor_matches_go_rfc3339nano_trimming() {
        let id = "018f0000-0000-7000-8000-000000000000";
        let cursor = encode_cursor("2026-11-23T10:00:00.120000Z", id);
        let raw = String::from_utf8(base64url_decode(&cursor).unwrap()).unwrap();
        assert_eq!(raw, format!("2026-11-23T10:00:00.12Z|{id}"));
        let whole = String::from_utf8(
            base64url_decode(&encode_cursor("2026-11-23T10:00:00.000000Z", id)).unwrap(),
        )
        .unwrap();
        assert_eq!(whole, format!("2026-11-23T10:00:00Z|{id}"));
        let (stamp, parsed) = decode_cursor(&cursor).unwrap();
        assert_eq!(
            (stamp.as_str(), parsed.to_string().as_str()),
            ("2026-11-23T10:00:00.12Z", id)
        );
        assert!(decode_cursor("!!!").is_err());
    }

    #[test]
    fn page_omits_an_empty_cursor() {
        let page = StarHistoryPage {
            items: vec![],
            next_cursor: String::new(),
        };
        assert_eq!(serde_json::to_string(&page).unwrap(), r#"{"items":[]}"#);
    }
}
