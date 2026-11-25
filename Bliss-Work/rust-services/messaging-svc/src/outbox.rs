//! Outbox writes, a port of `internal/store/outbox_write.go`.
//!
//! The row is inserted on the CALLER's transaction (so the event is committed atomically with the business
//! write). The table has no `org_id` and no RLS policy (0007), so any scope may write it. Payloads over
//! `MAX_PAYLOAD_BYTES` are refused BEFORE the transaction commits (the Go `marshalOutboxPayload` error), which
//! makes an unpublishable event impossible to accept.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde::Serialize;
use uuid::Uuid;

use crate::apierror::StoreError;
use crate::events::{MAX_PAYLOAD_BYTES, TOPIC_MESSAGING};

/// `json.Marshal` + the size cap. Go-style escaping is irrelevant here (the column is `jsonb`).
pub fn marshal_payload<T: Serialize>(payload: &T) -> Result<String, StoreError> {
    let raw = serde_json::to_string(payload)
        .map_err(|error| StoreError::Internal(format!("marshal outbox event: {error}")))?;
    if raw.len() > MAX_PAYLOAD_BYTES {
        return Err(StoreError::Internal(format!(
            "outbox event payload is {} bytes; maximum is {MAX_PAYLOAD_BYTES}",
            raw.len()
        )));
    }
    Ok(raw)
}

/// `insertOutbox`: one event, key = conversation/channel/call id.
pub async fn insert_outbox<T: Serialize>(
    tx: &mut Tx,
    key: &str,
    payload: &T,
) -> Result<(), StoreError> {
    let raw = marshal_payload(payload)?;
    sqlx::query(
        "INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, $2, $3, $4::text::jsonb)",
    )
    .bind(Uuid::now_v7())
    .bind(TOPIC_MESSAGING)
    .bind(key)
    .bind(raw)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// `insertOutboxBatch`: many events, one statement, one shared key (per-key ordering on the topic is preserved).
pub async fn insert_outbox_batch<T: Serialize>(
    tx: &mut Tx,
    key: &str,
    payloads: &[T],
) -> Result<(), StoreError> {
    if payloads.is_empty() {
        return Ok(());
    }
    let mut ids = Vec::with_capacity(payloads.len());
    let mut raws = Vec::with_capacity(payloads.len());
    for payload in payloads {
        ids.push(Uuid::now_v7());
        raws.push(marshal_payload(payload)?);
    }
    sqlx::query(
        "INSERT INTO outbox (id, topic, kafka_key, payload) \
         SELECT u.id, $2, $3, u.payload::jsonb FROM unnest($1::uuid[], $4::text[]) AS u(id, payload)",
    )
    .bind(ids)
    .bind(TOPIC_MESSAGING)
    .bind(key)
    .bind(raws)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Millisecond UTC timestamp, `2006-01-02T15:04:05.000Z` (`nowISO`).
pub fn now_iso() -> String {
    bliss_observability::time::UtcTime::now().rfc3339_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_payloads_are_refused() {
        let big = "x".repeat(MAX_PAYLOAD_BYTES);
        assert!(marshal_payload(&serde_json::json!({ "b": big })).is_err());
        assert!(marshal_payload(&serde_json::json!({ "b": "ok" })).is_ok());
    }

    #[test]
    fn now_iso_has_the_go_layout() {
        let text = now_iso();
        assert_eq!(text.len(), 24);
        assert!(text.ends_with('Z') && text.as_bytes()[10] == b'T' && text.as_bytes()[19] == b'.');
    }
}
