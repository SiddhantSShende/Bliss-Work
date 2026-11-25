//! Outbox event emission for the live hub (`app/events.py`): `integration.activity.created`,
//! signal-only (no PII), keyed by recipient so per-user ordering holds.

use bliss_db::Tx;
use bliss_error::ApiError;
use bliss_outbox::OutboxTx;
use serde_json::json;
use uuid::Uuid;

pub const TOPIC: &str = "integration.events.v1";

/// Python's `datetime.now(utc).isoformat().replace("+00:00", "Z")`: microseconds omitted when
/// they are zero.
pub fn now_iso() -> String {
    iso_of(chrono::Utc::now())
}

pub fn iso_of(now: chrono::DateTime<chrono::Utc>) -> String {
    use chrono::Timelike as _;
    let base = now.format("%Y-%m-%dT%H:%M:%S").to_string();
    let micros = now.nanosecond() / 1000;
    if micros == 0 {
        format!("{base}Z")
    } else {
        format!("{base}.{micros:06}Z")
    }
}

pub struct ActivityCreated<'a> {
    pub org_id: Uuid,
    pub recipient_id: Option<&'a str>,
    pub activity_id: Uuid,
    pub connection_id: Uuid,
    pub provider: &'a str,
    pub kind: &'a str,
    pub direction: &'a str,
}

/// Enqueue `integration.activity.created` in the same transaction as the activity write.
/// A no-op when there is no user to notify.
pub async fn emit_activity_created(
    tx: &mut Tx,
    event: ActivityCreated<'_>,
) -> Result<(), ApiError> {
    let Some(recipient) = event.recipient_id else {
        return Ok(());
    };
    let payload = json!({
        "type": "integration.activity.created",
        "eventId": Uuid::now_v7().to_string(),
        "orgId": event.org_id.to_string(),
        "occurredAt": now_iso(),
        "recipientId": recipient,
        "activityId": event.activity_id.to_string(),
        "connectionId": event.connection_id.to_string(),
        "provider": event.provider,
        "kind": event.kind,
        "direction": event.direction,
    });
    OutboxTx::insert(tx.conn(), Uuid::now_v7(), TOPIC, Some(recipient), &payload)
        .await
        .map_err(|e| crate::app::internal("outbox insert", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn timestamps_match_python_isoformat_with_a_z_suffix() {
        let t = chrono::Utc.with_ymd_and_hms(2026, 11, 20, 1, 2, 3).unwrap();
        assert_eq!(iso_of(t), "2026-11-20T01:02:03Z");
        let t = t + chrono::Duration::microseconds(45);
        assert_eq!(iso_of(t), "2026-11-20T01:02:03.000045Z");
    }
}
