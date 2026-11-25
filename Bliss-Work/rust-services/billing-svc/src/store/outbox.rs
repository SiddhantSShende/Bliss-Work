//! Transactional-outbox write (`app/outbox_helpers.py::enqueue_outbox`). The row commits in the SAME
//! transaction as the state change that caused it. `outbox` has no `org_id` column; whether each event type is
//! tenant-owned or global is D-01 question 3 and is not decided here.
//!
//! Publishing is `bliss_outbox_worker` (advisory lock `taskboard:billing:outbox-drain`, legacy
//! `outbox_poller.py:504`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::Value;
use uuid::Uuid;

use super::StoreResult;

pub const BILLING_EVENTS_TOPIC: &str = "billing.events.v1";
pub const PRICING_CHANGED_TOPIC: &str = "billing.pricing_changed.v1";
/// Advisory-lock key of the legacy poller (`app/outbox_poller.py`).
pub const DRAIN_LOCK_KEY: &str = "taskboard:billing:outbox-drain";

/// `INSERT INTO outbox (id, topic, kafka_key, payload) VALUES (uuid7, topic, key, CAST(payload AS jsonb))`.
pub async fn enqueue(tx: &mut Tx, topic: &str, key: &str, payload: &Value) -> StoreResult<()> {
    sqlx::query(
        "INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, $2, $3, CAST($4 AS jsonb))",
    )
    .bind(Uuid::now_v7())
    .bind(topic)
    .bind(key)
    .bind(payload.to_string())
    .execute(tx.conn())
    .await?;
    Ok(())
}
