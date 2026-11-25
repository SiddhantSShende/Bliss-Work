//! Go `encoding/json` behaviours the wire contract depends on.
//!
//! * ENCODE (`json.NewEncoder(w).Encode(v)`): HTML escaping is ON (`<`, `>`, `&` become `<`, `>`,
//!   `&`), U+2028/U+2029 are escaped, and a trailing newline is appended. serde_json writes the compact
//!   form with struct fields in declaration order, so structs below declare fields in the legacy order.
//! * DECODE (`json.NewDecoder(r.Body).Decode(&req)`): only the FIRST JSON value is read (trailing bytes are
//!   ignored), `null` leaves the struct at its zero value, a non-object is an error for a struct, object keys
//!   match struct fields CASE-INSENSITIVELY, unknown keys are ignored, a wrong-typed value is an error, and an
//!   empty body is an error (EOF). Every error is answered `400 invalid body` by the handlers.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// `json.Marshal` text with Go's HTML escaping and U+2028/9 escaping applied (no trailing newline).
pub fn marshal<T: Serialize>(value: &T) -> Vec<u8> {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned());
    escape_like_go(&text).into_bytes()
}

fn escape_like_go(text: &str) -> String {
    // `<`, `>`, `&`, U+2028 and U+2029 never occur outside a JSON string in compact output, so a
    // global replace only ever rewrites string content.
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            other => out.push(other),
        }
    }
    out
}

/// `writeJSON`: `Content-Type: application/json`, status, `json.Encoder` body (trailing newline).
pub fn json_response<T: Serialize>(status: u16, value: &T) -> Response {
    let mut body = marshal(value);
    body.push(b'\n');
    let mut response = Response::new(axum::body::Body::from(body));
    *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// An empty response with just a status (`w.WriteHeader(204)`).
pub fn empty_response(status: u16) -> Response {
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::NO_CONTENT);
    response
}

/// `http.Error(w, body, status)`: `text/plain; charset=utf-8`, `X-Content-Type-Options: nosniff`, and the body
/// followed by a newline. The Go JWT middleware answers its `{"error":"..."}` literals this way.
pub fn http_error(status: u16, body: &str) -> Response {
    let mut response = Response::new(axum::body::Body::from(format!("{body}\n")));
    *response.status_mut() =
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Why a body did not decode. The handlers answer every variant `400 invalid body`.
#[derive(Debug, PartialEq, Eq)]
pub struct DecodeError;

/// `json.NewDecoder(body).Decode(&req)` into a struct whose JSON field names are `fields` (the canonical
/// spelling used by `#[serde(rename = ...)]`). `T` must tolerate missing fields (`#[serde(default)]`).
pub fn decode_struct<T: DeserializeOwned>(raw: &[u8], fields: &[&str]) -> Result<T, DecodeError> {
    let mut stream = serde_json::Deserializer::from_slice(raw).into_iter::<Value>();
    let value = match stream.next() {
        Some(Ok(value)) => value,
        _ => return Err(DecodeError),
    };
    let object = match value {
        // `null` decodes into a struct without touching it.
        Value::Null => Map::new(),
        Value::Object(object) => object,
        _ => return Err(DecodeError),
    };
    // Go assigns key by key, so a later duplicate (in any case) overwrites an earlier one.
    let mut canonical = Map::new();
    for (key, value) in object {
        let lowered = key.to_lowercase();
        let name = fields
            .iter()
            .find(|field| **field == key || field.to_lowercase() == lowered)
            .map_or(key, |field| (*field).to_owned());
        canonical.insert(name, value);
    }
    serde_json::from_value(Value::Object(canonical)).map_err(|_| DecodeError)
}

/// Go `[]string` field: `null` is an empty slice, an array of non-strings is an error. serde's `Vec<String>`
/// already rejects non-strings; `null` needs this adapter (`#[serde(default, deserialize_with = ...)]`).
pub fn null_as_empty<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// Go string/bool/int fields accept `null` as the zero value.
pub fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

impl IntoResponse for DecodeError {
    fn into_response(self) -> Response {
        crate::apierror::ApiError::bad_request("invalid body").into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Default, Deserialize, PartialEq)]
    #[serde(default)]
    struct Req {
        #[serde(rename = "recipientId", deserialize_with = "null_as_default")]
        recipient_id: String,
        #[serde(deserialize_with = "null_as_default")]
        body: String,
        #[serde(rename = "upToSeq", deserialize_with = "null_as_default")]
        up_to_seq: i64,
    }
    const FIELDS: [&str; 3] = ["recipientId", "body", "upToSeq"];

    #[test]
    fn keys_match_case_insensitively_and_unknown_keys_are_ignored() {
        let req: Req =
            decode_struct(br#"{"RECIPIENTID":"a","Body":"b","extra":1}"#, &FIELDS).unwrap();
        assert_eq!((req.recipient_id.as_str(), req.body.as_str()), ("a", "b"));
    }

    #[test]
    fn only_the_first_value_is_read_and_null_is_the_zero_value() {
        let req: Req = decode_struct(br#"{"body":"x"} trailing garbage"#, &FIELDS).unwrap();
        assert_eq!(req.body, "x");
        let req: Req = decode_struct(b"null", &FIELDS).unwrap();
        assert_eq!(req, Req::default());
        let req: Req = decode_struct(br#"{"body":null,"upToSeq":null}"#, &FIELDS).unwrap();
        assert_eq!(req, Req::default());
    }

    #[test]
    fn empty_arrays_scalars_and_wrong_types_are_errors() {
        assert!(decode_struct::<Req>(b"", &FIELDS).is_err());
        assert!(decode_struct::<Req>(b"[1]", &FIELDS).is_err());
        assert!(decode_struct::<Req>(b"\"x\"", &FIELDS).is_err());
        assert!(decode_struct::<Req>(br#"{"body":5}"#, &FIELDS).is_err());
        assert!(decode_struct::<Req>(br#"{"upToSeq":1.5}"#, &FIELDS).is_err());
        assert!(decode_struct::<Req>(b"{not json", &FIELDS).is_err());
    }

    #[test]
    fn marshal_escapes_like_go() {
        let value = serde_json::json!({"m": "a<b>&c\u{2028}"});
        assert_eq!(
            String::from_utf8(marshal(&value)).unwrap(),
            "{\"m\":\"a\\u003cb\\u003e\\u0026c\\u2028\"}"
        );
    }

    /// Go 1.26 `encoding/json` string escaping: `\b`/`\f`/`\n`/`\r`/`\t` short forms, other C0 controls as lowercase
    /// `\u00xx`, DEL and non-ASCII literal (UTF-8), `<>&` and U+2028/2029 as `\uXXXX`.
    #[test]
    fn marshal_matches_go_on_controls_separators_and_unicode() {
        let value = serde_json::json!({"m": "\u{8}\u{c}\n\r\t\u{1}\u{1f}\u{7f}é😀\u{2029}&/\"\\"});
        assert_eq!(
            String::from_utf8(marshal(&value)).unwrap(),
            "{\"m\":\"\\b\\f\\n\\r\\t\\u0001\\u001f\u{7f}é😀\\u2029\\u0026/\\\"\\\\\"}"
        );
    }
}
