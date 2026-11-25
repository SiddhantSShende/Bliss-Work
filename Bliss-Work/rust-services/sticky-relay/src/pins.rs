//! sticky-svc's internal API, as the relay uses it: one call, "give me open pins nobody has
//! confirmed receiving". That endpoint CLAIMS the rows it returns (it increments
//! `delivery_attempts` in the same statement), which is what stops two replicas nudging the same
//! person twice, so this client treats a successful response as work it now owns and never
//! retries a request whose response it merely failed to read.
//!
//! Port of `internal/pins/client.go`. The response is decoded with Go `encoding/json` semantics
//! (keys matched case-insensitively, `null` and missing fields are zero values, a wrongly typed
//! field fails the whole page, text after the first JSON value is ignored); checked against the
//! real Go client over 40 scripted responses in `tests/legacy_parity.rs`.

use std::time::Duration;

use serde_json::Value;

use crate::gotime::parses_as_rfc3339;
use crate::sweep::Pin;

/// Every call is bounded: an unbounded request to a dependency is how a sweep loop stops
/// sweeping without anyone noticing.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Cap on the response body read, so a misbehaving upstream cannot exhaust this process's memory.
const MAX_BODY_BYTES: usize = 8 << 20;
/// How much of an error body is kept for the log.
const SNIPPET_BYTES: usize = 512;

pub struct Client {
    base_url: String,
    token: String,
    http: reqwest::Client,
}

impl Client {
    pub fn new(base_url: &str, token: &str) -> Self {
        // No redirects: the internal token must not follow a redirect to another host. (Go's
        // client would follow; sticky-svc never redirects this route.)
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            base_url: base_url.to_owned(),
            token: token.to_owned(),
            http,
        }
    }

    /// One page of open, never-confirmed pins older than `older_than`. The rows returned are
    /// already claimed upstream.
    pub async fn undelivered(&self, older_than: Duration, limit: i64) -> Result<Vec<Pin>, String> {
        let url = format!(
            "{}/internal/pins/undelivered?limit={}&older_than_s={}",
            self.base_url,
            limit,
            older_than.as_secs()
        );
        let request = self
            .http
            .get(&url)
            .header("X-Internal-Token", &self.token)
            .build()
            .map_err(|e| format!("build request: {e}"))?;
        let mut resp = self
            .http
            .execute(request)
            .await
            .map_err(|e| format!("fetch undelivered pins: {}", describe(&e)))?;

        if resp.status().as_u16() != 200 {
            // A little of the body for the log, then discard: an error body is not a place to
            // trust a length.
            let snippet = read_up_to(&mut resp, SNIPPET_BYTES)
                .await
                .unwrap_or_default();
            return Err(format!(
                "sticky-svc returned {}: {}",
                resp.status().as_u16(),
                lossy_per_byte(&snippet)
            ));
        }
        let body = read_up_to(&mut resp, MAX_BODY_BYTES)
            .await
            .map_err(|e| format!("decode undelivered pins: {}", describe(&e)))?;
        decode(&body)
    }
}

fn describe(e: &reqwest::Error) -> String {
    use std::error::Error as _;
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(inner) = src {
        s.push_str(": ");
        s.push_str(&inner.to_string());
        src = inner.source();
    }
    s
}

async fn read_up_to(resp: &mut reqwest::Response, cap: usize) -> Result<Vec<u8>, reqwest::Error> {
    let mut buf = Vec::new();
    while buf.len() < cap {
        match resp.chunk().await? {
            Some(chunk) => buf.extend_from_slice(&chunk),
            None => break,
        }
    }
    buf.truncate(cap);
    Ok(buf)
}

/// Go prints `%s` of a byte slice as is, and slog then writes every invalid UTF-8 byte as its
/// own U+FFFD. Do the same, so a snippet cut in the middle of a character matches.
fn lossy_per_byte(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.push_str(s);
                break;
            }
            Err(e) => {
                let (valid, after) = rest.split_at(e.valid_up_to());
                out.push_str(&String::from_utf8_lossy(valid));
                let bad = e.error_len().unwrap_or(after.len());
                out.extend(std::iter::repeat_n('\u{fffd}', bad));
                rest = &after[bad..];
            }
        }
    }
    out
}

/// Go folds JSON key case with simple case folding; for the ASCII field names used here that is
/// ASCII lower-casing plus two non-ASCII letters that fold into `s` and `k`.
fn fold(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{17f}' => 's',
            '\u{212a}' => 'k',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

const FIELDS: [&str; 5] = [
    "taskId",
    "orgId",
    "assigneeId",
    "openedAt",
    "deliveryAttempts",
];

fn field_for(key: &str) -> Option<&'static str> {
    // Go prefers an exact match and otherwise accepts a case-insensitive one.
    FIELDS.iter().copied().find(|f| *f == key).or_else(|| {
        let folded = fold(key);
        FIELDS.iter().copied().find(|f| fold(f) == folded)
    })
}

fn kind(v: &Value) -> String {
    match v {
        Value::Null => "null".to_owned(),
        Value::Bool(_) => "bool".to_owned(),
        Value::Number(n) => format!("number {n}"),
        Value::String(_) => "string".to_owned(),
        Value::Array(_) => "array".to_owned(),
        Value::Object(_) => "object".to_owned(),
    }
}

#[derive(Default)]
struct Wire {
    task_id: String,
    org_id: String,
    assignee_id: String,
    opened_at: String,
    delivery_attempts: i64,
}

fn decode_wire(obj: &serde_json::Map<String, Value>) -> Result<Wire, String> {
    let mut w = Wire::default();
    for (key, value) in obj {
        let Some(field) = field_for(key) else {
            continue;
        };
        let type_err = |t: &str| {
            format!(
                "json: cannot unmarshal {} into Go struct field wirePin.{field} of type {t}",
                kind(value)
            )
        };
        match (field, value) {
            (_, Value::Null) => {} // null leaves the field as it was
            ("deliveryAttempts", Value::Number(n)) => {
                w.delivery_attempts = n.as_i64().ok_or_else(|| type_err("int"))?
            }
            ("deliveryAttempts", _) => return Err(type_err("int")),
            (f, Value::String(s)) => match f {
                "taskId" => w.task_id = s.clone(),
                "orgId" => w.org_id = s.clone(),
                "assigneeId" => w.assignee_id = s.clone(),
                _ => w.opened_at = s.clone(),
            },
            _ => return Err(type_err("string")),
        }
    }
    Ok(w)
}

/// Decode one page. Only the first JSON value in the body is read; what follows is ignored.
pub fn decode(body: &[u8]) -> Result<Vec<Pin>, String> {
    let fail = |m: String| format!("decode undelivered pins: {m}");
    let first = serde_json::Deserializer::from_slice(body)
        .into_iter::<Value>()
        .next();
    let value = match first {
        None => return Err(fail("EOF".to_owned())),
        Some(Err(e)) if e.is_eof() => return Err(fail("unexpected EOF".to_owned())),
        Some(Err(e)) => return Err(fail(format!("invalid JSON: {e}"))),
        Some(Ok(v)) => v,
    };
    let items = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Array(items) => items,
        other => {
            return Err(fail(format!(
                "json: cannot unmarshal {} into Go value of type []pins.wirePin",
                kind(&other)
            )));
        }
    };
    let mut wires = Vec::with_capacity(items.len());
    for item in &items {
        match item {
            Value::Null => wires.push(Wire::default()),
            Value::Object(o) => wires.push(decode_wire(o).map_err(&fail)?),
            other => {
                return Err(fail(format!(
                    "json: cannot unmarshal {} into Go value of type pins.wirePin",
                    kind(other)
                )));
            }
        }
    }
    // One unparseable row must not discard the whole page: the rows are already claimed, so
    // dropping the page would silently spend an attempt for every pin in it.
    Ok(wires
        .into_iter()
        .filter(|w| parses_as_rfc3339(&w.opened_at))
        .map(|w| Pin {
            task_id: w.task_id,
            org_id: w.org_id,
            assignee_id: w.assignee_id,
            delivery_attempts: w.delivery_attempts,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mid_character_snippet_becomes_one_replacement_per_invalid_byte() {
        let euro = "\u{20ac}".as_bytes(); // E2 82 AC
        assert_eq!(lossy_per_byte(&euro[..2]), "\u{fffd}\u{fffd}");
        assert_eq!(lossy_per_byte(b"ok"), "ok");
        assert_eq!(lossy_per_byte(b"a\xffb"), "a\u{fffd}b");
    }

    #[test]
    fn keys_fold_like_go() {
        assert_eq!(field_for("TASKID"), Some("taskId"));
        assert_eq!(field_for("ta\u{17f}kId"), Some("taskId"));
        assert_eq!(field_for("tas\u{212a}Id"), Some("taskId"));
        assert_eq!(field_for("task_id"), None);
    }
}
