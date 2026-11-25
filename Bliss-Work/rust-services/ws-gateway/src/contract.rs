//! Event routing contract, the port of `services/ws-gateway/internal/contract/{contract,compact,payload}.go`.
//!
//! * [`Event`] is the PARTIAL envelope used for routing: only the fields needed to compute recipients are
//!   extracted; the raw JSON bytes are forwarded verbatim.
//! * [`Event::recipients_of`] is the live routing table (the Go `RecipientsOf`). It must stay in lockstep with
//!   `packages/shared/src/types/event-routing-spec.ts`.
//! * [`delivery_payload`] strips the routing-only `members` field before an event is stored or pushed.
//! * [`try_compact`] / [`is_compact_ref`] / [`decode_compact_ref`]: the 33-byte compact replay record for
//!   `message.created` (marker 0x01 + two raw UUIDs).
//!
//! Replaces the hand-rolled `recipients()` that `delivery.rs` carried, which had drifted from Go:
//! `message.created` omitted the sender (their other devices never saw it), `message.forwarded` /
//! `message.deleted` / `message.reaction` / `mail.delivered` / `call.waiting` used the wrong fields, a
//! withdrawn task with a roster ignored it, and `user.theme_prefs_changed` was not routed at all.
//!
//! Byte parity of the stripped payload: Go's `json.Marshal` of the stripped map sorts the keys, compacts every
//! value (insignificant whitespace removed) and escapes `<`, `>`, `&`, U+2028 and U+2029 inside strings as
//! `\u003c` etc. The outbox member IS the ZSET identity, so a Rust writer that emitted different bytes for the
//! same event would create a second entry beside Go's during a dual run. [`delivery_payload`] therefore
//! reproduces that encoding exactly (audit finding 4).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use uuid::Uuid;

/// Topics consumed by the gateway for fan-out.
pub const FANOUT_TOPICS: [&str; 5] = [
    "messaging.events.v1",
    "task.events.v1",
    "notification.events.v1",
    "integration.events.v1",
    "auth.events",
];

/// Event fields that exist only so the gateway can route; never forwarded.
const ROUTING_ONLY_FIELDS: [&str; 1] = ["members"];

/// Go decodes JSON `null` into the zero value; serde would reject it for a `String`/`Vec`.
pub(crate) fn nullable<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Go decodes a JSON `null` element of a `[]string` as `""` (which `dedupe` then drops); serde would reject it.
pub(crate) fn nullable_strings<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let items = Option::<Vec<Option<String>>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(items.into_iter().map(Option::unwrap_or_default).collect())
}

#[derive(Debug, Default, Clone, Deserialize, PartialEq, Eq)]
pub struct Event {
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    pub kind: String,
    #[serde(rename = "eventId", default, deserialize_with = "nullable")]
    pub event_id: String,
    #[serde(rename = "occurredAt", default, deserialize_with = "nullable")]
    pub occurred_at: String,
    #[serde(rename = "conversationId", default, deserialize_with = "nullable")]
    pub conversation_id: String,
    #[serde(rename = "channelId", default, deserialize_with = "nullable")]
    pub channel_id: String,
    #[serde(rename = "recipientId", default, deserialize_with = "nullable")]
    pub recipient_id: String,
    #[serde(rename = "senderId", default, deserialize_with = "nullable")]
    pub sender_id: String,
    #[serde(default, deserialize_with = "nullable_strings")]
    pub members: Vec<String>,
    #[serde(rename = "messageId", default, deserialize_with = "nullable")]
    pub message_id: String,
    #[serde(rename = "threadId", default, deserialize_with = "nullable")]
    pub thread_id: String,
    #[serde(rename = "parentMessageId", default, deserialize_with = "nullable")]
    pub parent_message_id: String,
    #[serde(rename = "dismissedBy", default, deserialize_with = "nullable")]
    pub dismissed_by: String,
    /// `message.forwarded` only.
    #[serde(rename = "forwardedBy", default, deserialize_with = "nullable")]
    pub forwarded_by: String,
    #[serde(rename = "rootAuthorId", default, deserialize_with = "nullable")]
    pub root_author_id: String,
    /// The person a channel moderation event was ABOUT (usually no longer in `members`).
    #[serde(rename = "userId", default, deserialize_with = "nullable")]
    pub user_id: String,
    #[serde(rename = "assigneeId", default, deserialize_with = "nullable")]
    pub assignee_id: String,
    #[serde(rename = "mailId", default, deserialize_with = "nullable")]
    pub mail_id: String,
}

/// First-seen-order de-duplication that drops empty ids.
pub fn dedupe<I, S>(items: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let item = item.as_ref();
        if item.is_empty() || !seen.insert(item.to_owned()) {
            continue;
        }
        out.push(item.to_owned());
    }
    out
}

impl Event {
    /// Parse the routing envelope from raw bytes.
    pub fn parse(raw: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(raw)
    }

    /// Who the event is delivered to. Empty for internal-only and unknown types.
    pub fn recipients_of(&self) -> Vec<String> {
        let members = || dedupe(&self.members);
        match self.kind.as_str() {
            "message.created" => dedupe([&self.recipient_id, &self.sender_id]),
            "conversation.ignored"
            | "conversation.blocked"
            | "conversation.unblocked"
            | "channel.message.created"
            | "channel.renamed"
            | "channel.message.deleted"
            | "channel.message.reaction"
            | "channel.message.pinned" => members(),
            // Only the added person: emitted once per added member, so a roster fan-out would be
            // added x roster pushes.
            "channel.member.joined" => dedupe([&self.user_id]),
            // Survivors plus the affected user, who is no longer in the roster.
            "channel.member.removed"
            | "channel.member.role_changed"
            | "channel.blocked"
            | "channel.unblocked" => {
                dedupe(self.members.iter().chain(std::iter::once(&self.user_id)))
            }
            "message.read" => dedupe([&self.recipient_id]),
            "message.delivered" => dedupe([&self.sender_id]),
            "message.dismissed" => dedupe([&self.dismissed_by]),
            "message.deleted" | "message.reaction" => members(),
            // The forwarder and the ORIGINAL author, deliberately not the roster.
            "message.forwarded" => dedupe([&self.forwarded_by, &self.root_author_id]),
            "task.assigned" => {
                if self.members.is_empty() {
                    dedupe([&self.sender_id, &self.assignee_id])
                } else {
                    members()
                }
            }
            "sticky.refresh" | "sticky.pin.changed" => dedupe([&self.assignee_id]),
            "task.acknowledged" | "task.completed" | "task.ignored" | "task.left"
            | "task.missed" | "task.withdrawn" | "task.reviewed" => {
                if self.kind == "task.withdrawn" && !self.members.is_empty() {
                    members()
                } else {
                    dedupe([&self.sender_id, &self.assignee_id])
                }
            }
            "task.comment_created" => members(),
            "notification.created" | "notification.read" | "integration.activity.created" => {
                dedupe([&self.recipient_id])
            }
            // Whoever messaging-svc addressed it to; may span orgs (meeting joined by link).
            "call.scheduled"
            | "call.ring"
            | "call.participant_added"
            | "call.ended"
            | "call.started"
            | "call.waiting"
            | "call.participant_left"
            | "call.screenshare_started"
            | "call.screenshare_stopped"
            | "call.ending_soon" => members(),
            "mail.delivered" => members(),
            "user.theme_prefs_changed" => dedupe([&self.user_id]),
            // NEVER to a client: carries the mail's subject and body in plaintext. Explicit so it stays
            // true if the default ever changes.
            "mail.outbound" => Vec::new(),
            // user.created / invite.created and anything unknown are internal-only.
            _ => Vec::new(),
        }
    }
}

/// Go's `json.Compact(escape=true)` applied to one JSON value: whitespace outside strings is dropped and
/// `<`, `>`, `&`, U+2028, U+2029 are written as lowercase `\uXXXX`. The input is already valid JSON (it came
/// from a `RawValue`), so only string state needs tracking.
pub(crate) fn go_compact(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_string = false;
    let mut escaped = false;
    for ch in value.chars() {
        if in_string {
            if escaped {
                escaped = false;
                out.push(ch);
                continue;
            }
            match ch {
                '\\' => {
                    escaped = true;
                    out.push(ch);
                }
                '"' => {
                    in_string = false;
                    out.push(ch);
                }
                '<' => out.push_str("\\u003c"),
                '>' => out.push_str("\\u003e"),
                '&' => out.push_str("\\u0026"),
                '\u{2028}' => out.push_str("\\u2028"),
                '\u{2029}' => out.push_str("\\u2029"),
                _ => out.push(ch),
            }
        } else {
            match ch {
                ' ' | '\t' | '\r' | '\n' => {}
                '"' => {
                    in_string = true;
                    out.push(ch);
                }
                _ => out.push(ch),
            }
        }
    }
    out
}

/// The bytes stored in a replay outbox and pushed to a socket: the event minus its routing-only fields.
///
/// A payload that does not parse as an object is returned unchanged (delivering it intact beats dropping
/// it; the client validates). With nothing to strip the ORIGINAL bytes are returned untouched. Otherwise the
/// object is re-encoded exactly as Go's `json.Marshal(map[string]json.RawMessage)`: keys sorted bytewise,
/// each value compacted with HTML escaping ([`go_compact`]); every value is forwarded verbatim otherwise
/// (`RawValue`), so fields this binary has never been taught about survive.
pub fn delivery_payload(raw: &[u8]) -> Vec<u8> {
    let Ok(mut fields) = serde_json::from_slice::<BTreeMap<String, Box<RawValue>>>(raw) else {
        return raw.to_vec();
    };
    let mut stripped = false;
    for field in ROUTING_ONLY_FIELDS {
        if fields.remove(field).is_some() {
            stripped = true;
        }
    }
    if !stripped {
        return raw.to_vec();
    }
    let mut out = String::with_capacity(raw.len());
    out.push('{');
    for (index, (key, value)) in fields.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        match serde_json::to_string(key) {
            Ok(quoted) => out.push_str(&go_compact(&quoted)),
            Err(_) => return raw.to_vec(),
        }
        out.push(':');
        out.push_str(&go_compact(value.get()));
    }
    out.push('}');
    out.into_bytes()
}

/// Days since 1970-01-01 of a proleptic Gregorian civil date (Howard Hinnant's algorithm). No date-time
/// crate is used (owner decision D-C1 is open).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// Parse `time.Parse(time.RFC3339Nano, ..)` and return epoch milliseconds (truncated, not rounded, as
/// `UnixMilli` is). Accepts `YYYY-MM-DDTHH:MM:SS[.f{1,9}](Z|+HH:MM|-HH:MM)`; rejects out-of-range fields.
pub fn parse_rfc3339_ms(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let digits = |from: usize, len: usize| -> Option<i64> {
        let part = bytes.get(from..from + len)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(part).ok()?.parse().ok()
    };
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let (year, month, day) = (digits(0, 4)?, digits(5, 2)?, digits(8, 2)?);
    let (hour, minute, second) = (digits(11, 2)?, digits(14, 2)?, digits(17, 2)?);
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut at = 19;
    let mut frac_ms = 0i64;
    if bytes[at] == b'.' {
        let start = at + 1;
        let mut end = start;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        let count = end - start;
        if count == 0 || count > 9 {
            return None;
        }
        let mut padded = String::from(&text[start..end]);
        while padded.len() < 3 {
            padded.push('0');
        }
        frac_ms = padded[..3].parse().ok()?;
        at = end;
    }
    let offset_seconds = match bytes.get(at)? {
        b'Z' if at + 1 == bytes.len() => 0,
        sign @ (b'+' | b'-') if at + 6 == bytes.len() && bytes[at + 3] == b':' => {
            let (oh, om) = (digits(at + 1, 2)?, digits(at + 4, 2)?);
            if oh > 23 || om > 59 {
                return None;
            }
            let total = oh * 3600 + om * 60;
            if *sign == b'-' { -total } else { total }
        }
        _ => return None,
    };
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
        - offset_seconds;
    Some(seconds * 1000 + frac_ms)
}

/// The replay-outbox score of an event: its `occurredAt` as epoch milliseconds, or `now_ms` when absent
/// or unparsable (so the event still gets a sane position). Both fan-out paths must score identically, or
/// replay order would depend on which one wrote the entry. The earlier Rust delivery scored with the wall
/// clock, which disagrees with the client's cursor (`Date.parse(occurredAt)`) whenever delivery lags.
pub fn epoch_ms(occurred_at: &str, now_ms: i64) -> i64 {
    if occurred_at.is_empty() {
        return now_ms;
    }
    parse_rfc3339_ms(occurred_at).unwrap_or(now_ms)
}

/// `2026-11-23T10:00:00.123Z` for epoch milliseconds (UTC, millisecond precision).
pub fn format_rfc3339_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// First byte of a compact outbox record; a JSON payload always starts with `{` (0x7B).
pub const COMPACT_REF_MARKER: u8 = 0x01;
/// Marker + two raw 16-byte UUIDs.
pub const COMPACT_REF_LEN: usize = 1 + 16 + 16;

/// A minimal reference for OUTBOX STORAGE in place of the full event: only `message.created` with
/// well-formed `eventId` and `messageId` UUIDs; otherwise `stripped` is returned unchanged. NEVER use for
/// live socket delivery; replay hydration reconstructs the full event before a client sees it.
pub fn try_compact(event: &Event, stripped: &[u8]) -> Vec<u8> {
    if event.kind != "message.created" {
        return stripped.to_vec();
    }
    let (Ok(event_id), Ok(message_id)) = (
        Uuid::parse_str(&event.event_id),
        Uuid::parse_str(&event.message_id),
    ) else {
        return stripped.to_vec();
    };
    let mut out = Vec::with_capacity(COMPACT_REF_LEN);
    out.push(COMPACT_REF_MARKER);
    out.extend_from_slice(event_id.as_bytes());
    out.extend_from_slice(message_id.as_bytes());
    out
}

pub fn is_compact_ref(member: &[u8]) -> bool {
    member.len() == COMPACT_REF_LEN && member[0] == COMPACT_REF_MARKER
}

/// `(eventId, messageId)` of a compact reference, hyphenated lowercase like Go's `uuid.String()`.
pub fn decode_compact_ref(member: &[u8]) -> Option<(String, String)> {
    if !is_compact_ref(member) {
        return None;
    }
    let event_id = Uuid::from_slice(&member[1..17]).ok()?;
    let message_id = Uuid::from_slice(&member[17..33]).ok()?;
    Some((event_id.to_string(), message_id.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(json: &str) -> Vec<String> {
        Event::parse(json.as_bytes()).unwrap().recipients_of()
    }

    #[test]
    fn a_direct_message_reaches_the_recipient_and_the_senders_other_devices() {
        assert_eq!(
            route(r#"{"type":"message.created","recipientId":"r","senderId":"s"}"#),
            ["r", "s"]
        );
        assert_eq!(
            route(r#"{"type":"message.created","recipientId":"x","senderId":"x"}"#),
            ["x"]
        );
    }

    #[test]
    fn channel_events_go_to_the_roster_and_moderation_also_to_the_affected_user() {
        assert_eq!(
            route(r#"{"type":"channel.message.created","members":["a","b","a",""]}"#),
            ["a", "b"]
        );
        assert_eq!(
            route(r#"{"type":"channel.member.removed","members":["a"],"userId":"gone"}"#),
            ["a", "gone"]
        );
        // joined: ONLY the added person, never the roster.
        assert_eq!(
            route(r#"{"type":"channel.member.joined","members":["a","b"],"userId":"new"}"#),
            ["new"]
        );
        // a producer that omits userId must not yield an empty recipient
        assert_eq!(
            route(r#"{"type":"channel.blocked","members":["a"]}"#),
            ["a"]
        );
    }

    #[test]
    fn forwarded_goes_to_forwarder_and_original_author_not_the_roster() {
        assert_eq!(
            route(
                r#"{"type":"message.forwarded","forwardedBy":"f","rootAuthorId":"o","members":["x","y"]}"#
            ),
            ["f", "o"]
        );
    }

    #[test]
    fn deleted_and_reactions_go_to_both_parties() {
        for kind in ["message.deleted", "message.reaction"] {
            assert_eq!(
                route(&format!(
                    r#"{{"type":"{kind}","members":["a","b"],"recipientId":"z"}}"#
                )),
                ["a", "b"]
            );
        }
    }

    #[test]
    fn task_routing_uses_roster_only_when_the_rule_says_so() {
        assert_eq!(
            route(r#"{"type":"task.assigned","senderId":"s","assigneeId":"a"}"#),
            ["s", "a"]
        );
        assert_eq!(
            route(r#"{"type":"task.assigned","members":["m"],"senderId":"s"}"#),
            ["m"]
        );
        assert_eq!(
            route(r#"{"type":"task.withdrawn","members":["m"],"senderId":"s","assigneeId":"a"}"#),
            ["m"]
        );
        // other outcomes ignore members
        assert_eq!(
            route(r#"{"type":"task.completed","members":["m"],"senderId":"s","assigneeId":"a"}"#),
            ["s", "a"]
        );
        assert_eq!(
            route(r#"{"type":"task.comment_created","members":["p","q"]}"#),
            ["p", "q"]
        );
    }

    #[test]
    fn single_user_events() {
        assert_eq!(
            route(r#"{"type":"sticky.pin.changed","assigneeId":"u"}"#),
            ["u"]
        );
        assert_eq!(
            route(r#"{"type":"sticky.refresh","assigneeId":"u"}"#),
            ["u"]
        );
        assert_eq!(
            route(r#"{"type":"user.theme_prefs_changed","userId":"u"}"#),
            ["u"]
        );
        assert_eq!(route(r#"{"type":"message.read","recipientId":"u"}"#), ["u"]);
        assert_eq!(
            route(r#"{"type":"message.delivered","senderId":"u"}"#),
            ["u"]
        );
        assert_eq!(
            route(r#"{"type":"message.dismissed","dismissedBy":"u"}"#),
            ["u"]
        );
        assert_eq!(
            route(r#"{"type":"notification.created","recipientId":"u"}"#),
            ["u"]
        );
        assert_eq!(
            route(r#"{"type":"integration.activity.created","recipientId":"u"}"#),
            ["u"]
        );
    }

    #[test]
    fn calls_go_to_the_producer_chosen_members_and_waiting_is_not_special() {
        for kind in [
            "call.scheduled",
            "call.ring",
            "call.participant_added",
            "call.ended",
            "call.started",
            "call.waiting",
            "call.participant_left",
            "call.screenshare_started",
            "call.screenshare_stopped",
            "call.ending_soon",
        ] {
            assert_eq!(
                route(&format!(
                    r#"{{"type":"{kind}","members":["a","b"],"recipientId":"z"}}"#
                )),
                ["a", "b"],
                "{kind}"
            );
        }
        // An unlisted call.* type is NOT routed (the earlier port routed any `call.` prefix).
        assert!(route(r#"{"type":"call.unknown","members":["a"]}"#).is_empty());
    }

    #[test]
    fn internal_only_and_unknown_events_reach_no_client() {
        assert!(route(r#"{"type":"mail.outbound","members":["a"],"recipientId":"a"}"#).is_empty());
        assert!(route(r#"{"type":"user.created","userId":"a"}"#).is_empty());
        assert!(route(r#"{"type":"nonsense"}"#).is_empty());
        assert!(route(r#"{}"#).is_empty());
        assert_eq!(
            route(r#"{"type":"mail.delivered","members":["a","b"]}"#),
            ["a", "b"]
        );
    }

    #[test]
    fn null_fields_decode_to_zero_values_like_go() {
        assert_eq!(
            route(r#"{"type":"message.created","recipientId":null,"senderId":"s","members":null}"#),
            ["s"]
        );
    }

    #[test]
    fn wrong_typed_fields_fail_to_parse_like_go() {
        assert!(Event::parse(br#"{"type":"message.created","members":"x"}"#).is_err());
        assert!(Event::parse(b"not json").is_err());
    }

    #[test]
    fn delivery_payload_strips_members_and_keeps_every_other_field() {
        let raw = br#"{"type":"channel.message.created","members":["a","b"],"body":"x","n":1.50,"extra":{"k": [1, 2]}}"#;
        let out = delivery_payload(raw);
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("members"));
        assert_eq!(
            text,
            r#"{"body":"x","extra":{"k":[1,2]},"n":1.50,"type":"channel.message.created"}"#
        );
    }

    #[test]
    fn delivery_payload_compacts_and_html_escapes_like_go_marshal() {
        let raw = "{\"type\":\"x\",\"members\":[\"a\"],\"body\":\"a<b>&c \\\" d\u{2028}\",\"o\": { \"k\" : [ 1 , 2 ] }}";
        let text = String::from_utf8(delivery_payload(raw.as_bytes())).unwrap();
        assert_eq!(
            text,
            "{\"body\":\"a\\u003cb\\u003e\\u0026c \\\" d\\u2028\",\"o\":{\"k\":[1,2]},\"type\":\"x\"}"
        );
    }

    #[test]
    fn null_elements_of_members_decode_to_empty_strings_which_dedupe_drops() {
        assert_eq!(
            route(r#"{"type":"channel.message.created","members":[null,"a"]}"#),
            ["a"]
        );
    }

    #[test]
    fn delivery_payload_returns_the_original_bytes_when_nothing_is_stripped_or_unparsable() {
        let raw = br#"{ "type": "message.read" }"#;
        assert_eq!(delivery_payload(raw), raw);
        assert_eq!(delivery_payload(b"garbage"), b"garbage");
        assert_eq!(delivery_payload(b"[1]"), b"[1]");
    }

    #[test]
    fn compact_records_round_trip_only_for_well_formed_message_created() {
        let ev = Event {
            kind: "message.created".into(),
            event_id: "11111111-1111-4111-8111-111111111111".into(),
            message_id: "22222222-2222-4222-8222-222222222222".into(),
            ..Event::default()
        };
        let stripped = b"{\"type\":\"message.created\"}";
        let compact = try_compact(&ev, stripped);
        assert_eq!(compact.len(), COMPACT_REF_LEN);
        assert_eq!(compact[0], 0x01);
        assert!(is_compact_ref(&compact));
        assert_eq!(
            decode_compact_ref(&compact),
            Some((ev.event_id.clone(), ev.message_id.clone()))
        );

        let bad = Event {
            message_id: "nope".into(),
            ..ev.clone()
        };
        assert_eq!(try_compact(&bad, stripped), stripped);
        let other = Event {
            kind: "message.read".into(),
            ..ev
        };
        assert_eq!(try_compact(&other, stripped), stripped);
        assert!(!is_compact_ref(stripped));
        assert_eq!(decode_compact_ref(stripped), None);
    }

    #[test]
    fn rfc3339_parses_like_go_and_truncates_to_milliseconds() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339_ms("2026-11-23T10:00:00.123456789Z"),
            Some(1_795_428_000_123)
        );
        assert_eq!(
            parse_rfc3339_ms("2026-11-23T10:00:00.9Z"),
            Some(1_795_428_000_900)
        );
        assert_eq!(
            parse_rfc3339_ms("2026-11-23T12:00:00+02:00"),
            parse_rfc3339_ms("2026-11-23T10:00:00Z")
        );
        assert_eq!(
            parse_rfc3339_ms("2026-11-23T05:30:00-04:30"),
            parse_rfc3339_ms("2026-11-23T10:00:00Z")
        );
        // leap day valid only in a leap year
        assert!(parse_rfc3339_ms("2028-02-29T00:00:00Z").is_some());
        assert!(parse_rfc3339_ms("2027-02-29T00:00:00Z").is_none());
        for bad in [
            "",
            "2026-11-23",
            "2026-11-23 10:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-11-31T00:00:00Z",
            "2026-11-23T24:00:00Z",
            "2026-11-23T10:60:00Z",
            "2026-11-23T10:00:60Z",
            "2026-11-23T10:00:00",
            "2026-11-23T10:00:00.Z",
            "2026-11-23T10:00:00.1234567890Z",
            "2026-11-23T10:00:00+0200",
            "2026-11-23T10:00:00Zjunk",
        ] {
            assert_eq!(parse_rfc3339_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn score_falls_back_to_now_when_absent_or_unparsable() {
        assert_eq!(epoch_ms("", 42), 42);
        assert_eq!(epoch_ms("garbage", 42), 42);
        assert_eq!(epoch_ms("1970-01-01T00:00:01Z", 42), 1000);
    }

    #[test]
    fn formatting_round_trips() {
        for ms in [0, 1, 999, 1_795_428_000_123, 951_782_400_000, -1] {
            assert_eq!(parse_rfc3339_ms(&format_rfc3339_ms(ms)), Some(ms), "{ms}");
        }
        assert_eq!(
            format_rfc3339_ms(1_795_428_000_123),
            "2026-11-23T10:00:00.123Z"
        );
    }
}
