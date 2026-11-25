//! Publishing `sticky.refresh` events: the wire shape, and the Kafka write.
//!
//! The event goes on `task.events.v1`, the topic ws-gateway and delivery-svc already consume and
//! fan out from. `EventType` must stay in lockstep with ws-gateway's contract and the TypeScript
//! mirrors, or the client silently drops the frame. Port of `internal/emit/producer.go`; the JSON
//! bytes and the partition of every key are checked against the real Go code and the real
//! kafka-go `Hash` balancer in `tests/legacy_parity.rs`.

use std::fmt::Write as _;

use bliss_kafka::producer::{Message, Producer};
use bliss_kafka::security::SecurityConfig;
use bliss_observability::time::UtcTime;

use crate::sweep::Refresh;

/// The topic ws-gateway already consumes and fans out from.
pub const TOPIC: &str = "task.events.v1";
/// The discriminant clients switch on.
pub const EVENT_TYPE: &str = "sticky.refresh";

/// A string as Go's `json.Marshal` writes it (HTML escaping ON, the default): `<`, `>`, `&`,
/// U+2028 and U+2029 are `\u00XX`-style escapes, `\b` and `\f` have short forms, other control
/// characters are `\u00xx`. DEL and all other non-ASCII are written raw.
fn go_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The event body: `type`, `eventId`, `orgId`, `occurredAt`, `assigneeId`, `pinCount`, in that
/// order. Deliberately minimal: a recipient and a count, no task ids or titles.
pub fn build_event(r: &Refresh, now: UtcTime, event_id: &str) -> String {
    let mut out = String::with_capacity(192);
    out.push_str("{\"type\":");
    go_json_string(&mut out, EVENT_TYPE);
    out.push_str(",\"eventId\":");
    go_json_string(&mut out, event_id);
    out.push_str(",\"orgId\":");
    go_json_string(&mut out, &r.org_id);
    out.push_str(",\"occurredAt\":");
    go_json_string(&mut out, &now.rfc3339_millis());
    out.push_str(",\"assigneeId\":");
    go_json_string(&mut out, &r.assignee_id);
    let _ = write!(out, ",\"pinCount\":{}}}", r.pin_count);
    out
}

/// A batch of refreshes as Kafka messages. The key is the ASSIGNEE id, so one person's nudges
/// always land on one partition and stay in order.
pub fn messages(refreshes: &[Refresh], now: UtcTime) -> Vec<Message> {
    refreshes
        .iter()
        .map(|r| Message {
            key: r.assignee_id.clone().into_bytes(),
            value: build_event(r, now, &uuid::Uuid::new_v4().to_string()).into_bytes(),
        })
        .collect()
}

/// The Kafka side of a sweep. `dry_run` publishes nothing: it is how this service is meant to be
/// rolled out, so the first deploy logs the plan for a cycle before a single nudge is sent.
pub struct Emitter {
    producer: Producer,
    dry_run: bool,
}

impl Emitter {
    pub fn new(brokers: Vec<String>, security: SecurityConfig, dry_run: bool) -> Self {
        Self {
            producer: Producer::new(brokers, TOPIC, security).client_id("sticky-relay"),
            dry_run,
        }
    }

    pub fn dry_run(&self) -> bool {
        self.dry_run
    }

    pub async fn publish(&self, refreshes: &[Refresh], now: UtcTime) -> Result<(), String> {
        if refreshes.is_empty() {
            return Ok(());
        }
        let msgs = messages(refreshes, now);
        if self.dry_run {
            return Ok(());
        }
        self.producer
            .publish(&msgs)
            .await
            .map_err(|e| e.to_string())
    }
}
