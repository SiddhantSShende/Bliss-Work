//! Redaction of secrets from recorded exchanges.
//!
//! Golden files are committed to the repository, so credentials must never reach
//! them. Redaction is applied by `golden-capture` before writing and by the parity
//! runner to *both* sides before comparing, so a stored golden and a live response
//! are always judged on equal terms.

use serde_json::Value;

use crate::model::{Body, Exchange, Header};

pub const REDACTED: &str = "<redacted>";

#[derive(Clone, Debug)]
pub struct Redactor {
    header_names: Vec<String>,
    json_keys: Vec<String>,
}

impl Default for Redactor {
    fn default() -> Self {
        let lower = |xs: &[&str]| xs.iter().map(|s| s.to_ascii_lowercase()).collect();
        Self {
            header_names: lower(&[
                "authorization",
                "proxy-authorization",
                "cookie",
                "set-cookie",
                "x-api-key",
                "x-internal-token",
                "x-razorpay-signature",
            ]),
            json_keys: lower(&[
                "password",
                "new_password",
                "old_password",
                "token",
                "access_token",
                "refresh_token",
                "id_token",
                "secret",
                "client_secret",
                "api_key",
                "authorization",
                "totp_secret",
                "recovery_codes",
            ]),
        }
    }
}

impl Redactor {
    pub fn with_extra(mut self, headers: &[&str], json_keys: &[&str]) -> Self {
        self.header_names
            .extend(headers.iter().map(|s| s.to_ascii_lowercase()));
        self.json_keys
            .extend(json_keys.iter().map(|s| s.to_ascii_lowercase()));
        self
    }

    /// Redact in place. Bodies are only rewritten when they are JSON that actually
    /// contains a sensitive key, so every other body keeps its exact bytes.
    pub fn apply(&self, ex: &mut Exchange) {
        let mut notes = Vec::new();
        self.headers(&mut ex.request.headers, "request", &mut notes);
        self.headers(&mut ex.response.headers, "response", &mut notes);
        self.body(&mut ex.request.body, "request", &mut notes);
        self.body(&mut ex.response.body, "response", &mut notes);
        for n in notes {
            if !ex.redactions.contains(&n) {
                ex.redactions.push(n);
            }
        }
    }

    fn headers(&self, headers: &mut [Header], side: &str, notes: &mut Vec<String>) {
        for h in headers {
            if self.header_names.contains(&h.name) && h.value != REDACTED {
                h.value = REDACTED.to_owned();
                notes.push(format!("{side} header {}", h.name));
            }
        }
    }

    fn body(&self, body: &mut Body, side: &str, notes: &mut Vec<String>) {
        let Ok(Some(bytes)) = body.bytes() else {
            return;
        };
        let Ok(mut json) = serde_json::from_slice::<Value>(&bytes) else {
            return;
        };
        let mut hits = Vec::new();
        self.walk(&mut json, "$", &mut hits);
        if hits.is_empty() {
            return;
        }
        if let Ok(new_bytes) = serde_json::to_vec(&json) {
            *body = Body::from_bytes(&new_bytes);
            notes.extend(hits.into_iter().map(|p| format!("{side} body {p}")));
        }
    }

    fn walk(&self, v: &mut Value, path: &str, hits: &mut Vec<String>) {
        match v {
            Value::Object(map) => {
                for (k, child) in map.iter_mut() {
                    let here = format!("{path}.{k}");
                    if self.json_keys.contains(&k.to_ascii_lowercase()) {
                        if *child != Value::String(REDACTED.to_owned()) {
                            *child = Value::String(REDACTED.to_owned());
                            hits.push(here);
                        }
                    } else {
                        self.walk(child, &here, hits);
                    }
                }
            }
            Value::Array(items) => {
                for (i, child) in items.iter_mut().enumerate() {
                    self.walk(child, &format!("{path}[{i}]"), hits);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{RecordedRequest, RecordedResponse};

    fn ex(req_headers: &[(&str, &str)], resp_body: &[u8]) -> Exchange {
        Exchange {
            scenario: "s".into(),
            implementation: "t".into(),
            redactions: vec![],
            request: RecordedRequest {
                method: "POST".into(),
                target: "/x".into(),
                headers: req_headers.iter().map(|(n, v)| Header::new(n, v)).collect(),
                body: Body::from_bytes(b""),
            },
            response: RecordedResponse {
                status: 200,
                reason: "OK".into(),
                headers: vec![Header::new("Set-Cookie", "sid=abc; HttpOnly")],
                body: Body::from_bytes(resp_body),
            },
        }
    }

    #[test]
    fn secret_headers_are_redacted_and_noted() {
        let mut e = ex(
            &[("Authorization", "Bearer real-token"), ("Accept", "*/*")],
            b"",
        );
        Redactor::default().apply(&mut e);
        assert_eq!(e.request.headers[0].value, REDACTED);
        assert_eq!(e.request.headers[1].value, "*/*");
        assert_eq!(e.response.headers[0].value, REDACTED);
        assert!(
            e.redactions
                .contains(&"request header authorization".to_owned())
        );
        let dump = serde_json::to_string(&e).unwrap();
        assert!(!dump.contains("real-token") && !dump.contains("sid=abc"));
    }

    #[test]
    fn nested_json_secrets_are_redacted_and_other_fields_survive() {
        let mut e = ex(
            &[],
            br#"{"user":{"id":7,"password":"hunter2"},"items":[{"access_token":"t0k"}],"ok":true}"#,
        );
        Redactor::default().apply(&mut e);
        let body: Value =
            serde_json::from_slice(&e.response.body.bytes().unwrap().unwrap()).unwrap();
        assert_eq!(body["user"]["password"], REDACTED);
        assert_eq!(body["items"][0]["access_token"], REDACTED);
        assert_eq!(body["user"]["id"], 7);
        assert_eq!(body["ok"], true);
        assert!(
            e.redactions
                .iter()
                .any(|r| r == "response body $.user.password")
        );
    }

    #[test]
    fn bodies_without_secrets_keep_their_exact_bytes() {
        let raw = b"{ \"a\" :  1 }";
        let mut e = ex(&[], raw);
        Redactor::default().apply(&mut e);
        assert_eq!(e.response.body.bytes().unwrap().unwrap(), raw);
    }

    #[test]
    fn non_json_bodies_are_left_alone() {
        let mut e = ex(&[], b"%PDF-1.7 \x00\x01 password");
        Redactor::default().apply(&mut e);
        assert_eq!(
            e.response.body.bytes().unwrap().unwrap(),
            b"%PDF-1.7 \x00\x01 password"
        );
    }

    #[test]
    fn redaction_is_idempotent() {
        let mut e = ex(&[("cookie", "a=b")], br#"{"token":"x"}"#);
        let r = Redactor::default();
        r.apply(&mut e);
        let once = e.clone();
        r.apply(&mut e);
        assert_eq!(once, e);
    }
}
