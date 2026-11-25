//! Gmail adapter (`app/providers/gmail.py`): error classification, MIME building and send.
//!
//! * 401              -> `Auth` (the access token expired: NOT a broken connection)
//! * 429, or 403 with a rate-limit `reason` -> `RateLimited` (back off, do not drop the work)
//! * >= 500           -> plain HTTP-status error (retryable, feeds the breaker)
//! * anything else    -> `Definitive`

use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use reqwest::Method;
use serde_json::{Value, json};

use super::http::{
    HttpFailure, ProviderError, ProviderHttp, Timeout, json_body, retry_after_seconds,
};

pub fn classify_error(
    status: u16,
    headers: &reqwest::header::HeaderMap,
    body: &[u8],
) -> Option<ProviderError> {
    if status < 400 {
        return None;
    }
    let text = String::from_utf8_lossy(body).to_string();
    let (message, reasons): (String, BTreeSet<String>) = match serde_json::from_slice::<Value>(body)
    {
        Ok(Value::Object(map)) => {
            // `body.get("error", {})` then `.get("message")`: a present-but-not-an-object `error`
            // (string, null, list) raises AttributeError in the legacy BEFORE any status mapping, so
            // the call is unclassified and the send outcome is unknown.
            if matches!(map.get("error"), Some(v) if !v.is_object()) {
                return Some(ProviderError::Decode(
                    "provider error body has a non-object `error`".to_owned(),
                ));
            }
            let err = match map.get("error") {
                Some(Value::Object(e)) => Some(e),
                _ => None,
            };
            let message = err
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| text.clone());
            let reasons = err
                .and_then(|e| e.get("errors"))
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|d| {
                            d.get("reason")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned()
                        })
                        .collect()
                })
                .unwrap_or_default();
            (message, reasons)
        }
        Ok(_) => (text.clone(), BTreeSet::new()),
        Err(_) => (text, BTreeSet::new()),
    };
    if status == 401 {
        return Some(ProviderError::Auth(message));
    }
    let delay = retry_after_seconds(headers);
    if status == 429 {
        return Some(ProviderError::RateLimited {
            message,
            retry_after: delay,
        });
    }
    if status == 403
        && [
            "rateLimitExceeded",
            "userRateLimitExceeded",
            "quotaExceeded",
        ]
        .iter()
        .any(|reason| reasons.contains(*reason))
    {
        return Some(ProviderError::RateLimited {
            message,
            retry_after: delay,
        });
    }
    if status >= 500 {
        return Some(ProviderError::Http(HttpFailure::Status(status)));
    }
    Some(ProviderError::Definitive(format!("{status}: {message}")))
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct MimeError(pub String);

fn has_line_break(value: &str) -> bool {
    value.contains('\r') || value.contains('\n')
}

/// Header value as `email.policy.default` writes it: ASCII verbatim (folded when long),
/// otherwise one RFC 2047 encoded word (`q` or `b`, whichever is shorter).
fn header_value(value: &str, subject: bool) -> String {
    if value.is_ascii() {
        return value.to_owned();
    }
    let _ = subject;
    let bytes = value.as_bytes();
    let mut q = String::new();
    for &byte in bytes {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'!' | b'*' | b'+' | b'/' => {
                q.push(char::from(byte));
            }
            b' ' => q.push('_'),
            other => q.push_str(&format!("={other:02X}")),
        }
    }
    let b = STANDARD.encode(bytes);
    if q.len() <= b.len() {
        format!("=?utf-8?q?{q}?=")
    } else {
        format!("=?utf-8?b?{b}?=")
    }
}

/// Fold `Name: value` at whitespace so no line exceeds 78 characters (only when it is longer).
fn fold_header(name: &str, value: &str) -> String {
    let first = format!("{name}: {value}");
    if first.chars().count() <= 78 || !value.contains(' ') {
        return first;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut current = format!("{name}:");
    for word in value.split(' ') {
        let candidate_len = current.chars().count() + 1 + word.chars().count();
        if candidate_len > 78 && current.chars().count() > name.len() + 1 {
            lines.push(current);
            current = format!(" {word}");
        } else {
            current.push(' ');
            current.push_str(word);
        }
    }
    lines.push(current);
    lines.join("\n")
}

fn splitlines(data: &[u8]) -> Vec<&[u8]> {
    // bytes.splitlines(): \n, \r and \r\n only; a trailing terminator yields no empty element.
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < data.len() {
        match data[i] {
            b'\n' => {
                lines.push(&data[start..i]);
                i += 1;
                start = i;
            }
            b'\r' => {
                lines.push(&data[start..i]);
                i += if data.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < data.len() {
        lines.push(&data[start..]);
    }
    lines
}

fn normal_body(lines: &[&[u8]]) -> Vec<u8> {
    let mut out = lines.join(&b'\n');
    out.push(b'\n');
    out
}

/// `quoprimime.body_encode(text, 78, "\n")` over latin-1-decoded bytes.
fn qp_body_encode(data: &[u8]) -> Vec<u8> {
    const MAXLEN: usize = 78;
    if data.is_empty() {
        return Vec::new();
    }
    let safe = |b: u8| matches!(b, b' '..=b'~' if b != b'=') || matches!(b, b'\t' | b'\r' | b'\n');
    let mut translated: Vec<u8> = Vec::with_capacity(data.len() * 2);
    for &b in data {
        if safe(b) {
            translated.push(b);
        } else {
            translated.extend_from_slice(format!("={b:02X}").as_bytes());
        }
    }
    let quote = |b: u8| format!("={b:02X}").into_bytes();
    let maxlinelen1 = MAXLEN - 1;
    let mut encoded: Vec<Vec<u8>> = Vec::new();
    for line in splitlines(&translated) {
        let mut start = 0usize;
        let laststart = line.len() as isize - 1 - MAXLEN as isize;
        while (start as isize) <= laststart {
            let stop = start + maxlinelen1;
            if line[stop - 2] == b'=' {
                encoded.push(line[start..stop - 1].to_vec());
                start = stop - 2;
            } else if line[stop - 1] == b'=' {
                encoded.push(line[start..stop].to_vec());
                start = stop - 1;
            } else {
                let mut piece = line[start..stop].to_vec();
                piece.push(b'=');
                encoded.push(piece);
                start = stop;
            }
        }
        if let Some(&last) = line.last().filter(|b| matches!(**b, b' ' | b'\t')) {
            let room = start as isize - laststart;
            let q: Vec<u8> = if room >= 3 {
                quote(last)
            } else if room == 2 {
                vec![last, b'=', b'\n']
            } else {
                let mut v = vec![b'=', b'\n'];
                v.extend(quote(last));
                v
            };
            let mut piece = line[start..line.len() - 1].to_vec();
            piece.extend(q);
            encoded.push(piece);
        } else {
            encoded.push(line[start..].to_vec());
        }
    }
    if translated
        .last()
        .is_some_and(|b| matches!(*b, b'\r' | b'\n'))
    {
        encoded.push(Vec::new());
    }
    encoded.join(&b'\n')
}

fn base64_lines(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in data.chunks(57) {
        out.extend(STANDARD.encode(chunk).as_bytes());
        out.push(b'\n');
    }
    out
}

/// `email.contentmanager._encode_text` with `email.policy.default` (78 columns, 8bit allowed).
fn encode_text(text: &str) -> (&'static str, Vec<u8>) {
    let bytes = text.as_bytes();
    let lines = splitlines(bytes);
    if lines.iter().map(|l| l.len()).max().unwrap_or(0) <= 78 {
        let body = normal_body(&lines);
        return (if body.is_ascii() { "7bit" } else { "8bit" }, body);
    }
    let sniff_lines: Vec<&[u8]> = lines.iter().take(10).copied().collect();
    let mut sniff = sniff_lines.join(&b'\n');
    sniff.push(b'\n');
    // `embedded_body` uses the policy line separator, which is "\n" for the default policy.
    let sniff_qp = qp_body_encode(&sniff);
    let sniff_b64 = {
        let mut v = STANDARD.encode(&sniff).into_bytes();
        v.push(b'\n');
        v
    };
    let data = normal_body(&lines);
    if sniff_qp.len() > sniff_b64.len() {
        ("base64", base64_lines(&data))
    } else {
        ("quoted-printable", qp_body_encode(&data))
    }
}

/// Build an RFC 2822 message base64url-encoded WITHOUT padding (Gmail rejects padded `raw`).
pub fn build_mime(to: &str, subject: &str, body: &str) -> Result<String, MimeError> {
    for value in [to, subject] {
        if has_line_break(value) {
            return Err(MimeError(
                "Header values may not contain linefeed or carriage return characters".into(),
            ));
        }
    }
    let (cte, payload) = encode_text(body);
    let mut message: Vec<u8> = Vec::new();
    message.extend(fold_header("To", &header_value(to, false)).as_bytes());
    message.push(b'\n');
    message.extend(fold_header("Subject", &header_value(subject, true)).as_bytes());
    message.push(b'\n');
    message.extend(b"Content-Type: text/plain; charset=\"utf-8\"\n");
    message.extend(format!("Content-Transfer-Encoding: {cte}\n").as_bytes());
    message.extend(b"MIME-Version: 1.0\n\n");
    message.extend(payload);
    Ok(URL_SAFE_NO_PAD.encode(message))
}

/// Send a message built by [`build_mime`]. Not idempotent. Returns `{id, threadId, labelIds}`.
pub async fn send_message(
    http: &ProviderHttp,
    token: &str,
    raw: &str,
    thread_id: Option<&str>,
) -> Result<Value, ProviderError> {
    let mut payload = json!({"raw": raw});
    if let (Some(thread), Some(object)) = (thread_id, payload.as_object_mut()) {
        object.insert("threadId".into(), json!(thread));
    }
    let url = format!("{}/users/me/messages/send", http.endpoints.gmail_api);
    http.retry(&http.breakers.gmail, false, || async {
        let builder = http
            .request(Timeout::Long, Method::POST, &url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(payload.to_string());
        let (status, headers, body) = http.send(builder).await?;
        if let Some(error) = classify_error(status, &headers, &body) {
            return Err(error);
        }
        if body.is_empty() {
            Ok(json!({}))
        } else {
            json_body(&body)
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(raw: &str) -> String {
        String::from_utf8(URL_SAFE_NO_PAD.decode(raw).unwrap()).unwrap()
    }

    #[test]
    fn ascii_message_is_python_email_message_bytes_without_padding() {
        let raw = build_mime("a@b.example", "Hi", "hello\nworld").unwrap();
        assert!(!raw.contains('='), "padding must be stripped");
        assert_eq!(
            decode(&raw),
            "To: a@b.example\nSubject: Hi\nContent-Type: text/plain; charset=\"utf-8\"\n\
             Content-Transfer-Encoding: 7bit\nMIME-Version: 1.0\n\nhello\nworld\n"
        );
    }

    #[test]
    fn header_injection_is_refused_before_any_network_io() {
        assert!(build_mime("a@b.example", "x\r\nBcc: evil@e.example", "b").is_err());
        assert!(build_mime("a@b.example\nBcc: evil@e.example", "x", "b").is_err());
    }

    #[test]
    fn non_ascii_short_body_uses_8bit_and_long_lines_use_quoted_printable_or_base64() {
        let raw = decode(&build_mime("a@b.example", "s", "héllo").unwrap());
        assert!(raw.contains("Content-Transfer-Encoding: 8bit\n"));
        assert!(raw.ends_with("\n\nhéllo\n"));
        let long_ascii = "x".repeat(200);
        let raw = decode(&build_mime("a@b.example", "s", &long_ascii).unwrap());
        assert!(raw.contains("Content-Transfer-Encoding: quoted-printable\n"));
        assert!(raw.lines().all(|l| l.chars().count() <= 78));
    }

    #[test]
    fn classification_matches_the_legacy_error_mapping() {
        let h = reqwest::header::HeaderMap::new();
        assert!(matches!(
            classify_error(401, &h, br#"{"error":{"message":"expired"}}"#),
            Some(ProviderError::Auth(m)) if m == "expired"
        ));
        assert!(matches!(
            classify_error(429, &h, b"{}"),
            Some(ProviderError::RateLimited { .. })
        ));
        let quota = br#"{"error":{"message":"q","errors":[{"reason":"userRateLimitExceeded"}]}}"#;
        assert!(matches!(
            classify_error(403, &h, quota),
            Some(ProviderError::RateLimited { .. })
        ));
        assert!(matches!(
            classify_error(403, &h, br#"{"error":{"message":"no","errors":[{"reason":"forbidden"}]}}"#),
            Some(ProviderError::Definitive(m)) if m == "403: no"
        ));
        assert!(matches!(
            classify_error(503, &h, b"x"),
            Some(ProviderError::Http(HttpFailure::Status(503)))
        ));
        assert!(matches!(
            classify_error(400, &h, b"not json"),
            Some(ProviderError::Definitive(m)) if m == "400: not json"
        ));
        assert!(classify_error(200, &h, b"").is_none());
    }

    #[test]
    fn a_non_object_error_field_is_unclassified_like_the_legacy_attribute_error() {
        let h = reqwest::header::HeaderMap::new();
        for body in [
            &br#"{"error":"boom"}"#[..],
            br#"{"error":null}"#,
            br#"{"error":["x"]}"#,
        ] {
            assert!(
                matches!(
                    classify_error(401, &h, body),
                    Some(ProviderError::Decode(_))
                ),
                "{body:?}: even a 401 is unclassified, because the legacy crashes before the status mapping"
            );
        }
        // an absent `error` is fine
        assert!(matches!(
            classify_error(401, &h, b"{}"),
            Some(ProviderError::Auth(_))
        ));
    }
}
