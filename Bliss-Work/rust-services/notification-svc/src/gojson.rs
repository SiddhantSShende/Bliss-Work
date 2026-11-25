//! Go `encoding/json` behaviours the legacy service's wire contracts depend on.
//!
//! * Output: `json.NewEncoder(w).Encode` escapes `<`, `>`, `&` (HTML escaping is ON), U+2028 and
//!   U+2029, writes `\b` / `\f` short escapes (Go >= 1.22) and `\u00xx` (lower-case hex) for other
//!   control characters, and appends a newline.
//! * Input: `json.Unmarshal` into a struct matches keys case-insensitively, treats `null` as "leave the
//!   zero value", fails on a value of the wrong type, and a top-level `null` is accepted as an empty
//!   struct. [`GoObject`] reproduces those rules for the handful of event/request shapes used here.
//!   Known difference: serde_json rejects invalid UTF-8 inside strings where Go substitutes U+FFFD.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::fmt::Write as _;

use serde_json::{Map, Value};

/// Append `s` as a JSON string exactly as Go's `encoding/json` (HTML escaping on) writes it.
pub fn push_string(out: &mut String, s: &str) {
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
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    push_string(&mut out, s);
    out
}

/// `*string` field: `null` or the string.
pub fn opt_string(s: Option<&str>) -> String {
    s.map_or_else(|| "null".to_owned(), string)
}

/// The value did not fit the target struct (syntax error or a wrong-typed field).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mismatch;

/// A decoded JSON object (or the "null" zero struct).
#[derive(Clone, Debug, Default)]
pub struct GoObject {
    map: Map<String, Value>,
}

impl GoObject {
    /// `json.Unmarshal(bytes, &struct)`: exactly one JSON value, an object or `null`.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Mismatch> {
        match serde_json::from_slice::<Value>(bytes) {
            Ok(value) => Self::from_value(value),
            Err(_) => Err(Mismatch),
        }
    }

    /// `json.NewDecoder(r).Decode(&struct)`: the FIRST JSON value only; anything after it is ignored.
    /// An empty body is `io.EOF`, an error.
    pub fn from_first_value(bytes: &[u8]) -> Result<Self, Mismatch> {
        let mut stream = serde_json::Deserializer::from_slice(bytes).into_iter::<Value>();
        match stream.next() {
            Some(Ok(value)) => Self::from_value(value),
            _ => Err(Mismatch),
        }
    }

    fn from_value(value: Value) -> Result<Self, Mismatch> {
        match value {
            Value::Null => Ok(Self::default()),
            Value::Object(map) => Ok(Self { map }),
            _ => Err(Mismatch),
        }
    }

    /// Go matches the exact key or any case-folded key; a later key overwrites an earlier one.
    fn field(&self, name: &str) -> Option<&Value> {
        self.map
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
            .next_back()
    }

    /// `string` field: absent or `null` is "".
    pub fn string(&self, name: &str) -> Result<String, Mismatch> {
        match self.field(name) {
            None | Some(Value::Null) => Ok(String::new()),
            Some(Value::String(s)) => Ok(s.clone()),
            Some(_) => Err(Mismatch),
        }
    }

    /// `*string` field: absent or `null` is `None`.
    pub fn opt_string(&self, name: &str) -> Result<Option<String>, Mismatch> {
        match self.field(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(Mismatch),
        }
    }

    /// `int` / `int64` field: only an integer literal fits (`1.5` and `1e2` are errors in Go).
    pub fn int(&self, name: &str) -> Result<i64, Mismatch> {
        match self.field(name) {
            None | Some(Value::Null) => Ok(0),
            Some(Value::Number(n)) => n.as_i64().ok_or(Mismatch),
            Some(_) => Err(Mismatch),
        }
    }

    /// `*int` field.
    pub fn opt_int(&self, name: &str) -> Result<Option<i64>, Mismatch> {
        match self.field(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(n)) => n.as_i64().map(Some).ok_or(Mismatch),
            Some(_) => Err(Mismatch),
        }
    }

    pub fn boolean(&self, name: &str) -> Result<bool, Mismatch> {
        match self.field(name) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(Mismatch),
        }
    }

    /// `[]string` field: absent or `null` is empty; a `null` element is "".
    pub fn string_list(&self, name: &str) -> Result<Vec<String>, Mismatch> {
        match self.field(name) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| match item {
                    Value::Null => Ok(String::new()),
                    Value::String(s) => Ok(s.clone()),
                    _ => Err(Mismatch),
                })
                .collect(),
            Some(_) => Err(Mismatch),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_escaped_like_go_with_html_escaping() {
        assert_eq!(
            string("a<b>&\"\\\n\u{8}\u{c}\u{1f}\u{2028}é"),
            "\"a\\u003cb\\u003e\\u0026\\\"\\\\\\n\\b\\f\\u001f\\u2028é\""
        );
        assert_eq!(opt_string(None), "null");
    }

    #[test]
    fn keys_match_case_insensitively_and_null_is_the_zero_value() {
        let o = GoObject::from_bytes(br#"{"ORGID":"x","taskId":null,"n":3}"#).unwrap();
        assert_eq!(o.string("orgId").unwrap(), "x");
        assert_eq!(o.string("taskId").unwrap(), "");
        assert_eq!(o.int("n").unwrap(), 3);
        assert!(GoObject::from_bytes(b"null").is_ok());
    }

    #[test]
    fn a_wrong_type_or_shape_is_a_mismatch() {
        assert!(GoObject::from_bytes(b"[]").is_err());
        assert!(GoObject::from_bytes(b"nope").is_err());
        assert!(GoObject::from_bytes(b"").is_err());
        let o = GoObject::from_bytes(br#"{"a":1,"n":1.5,"l":["x",2]}"#).unwrap();
        assert!(o.string("a").is_err());
        assert!(o.int("n").is_err());
        assert!(o.string_list("l").is_err());
    }

    #[test]
    fn a_decoder_reads_only_the_first_value() {
        assert!(GoObject::from_first_value(br#"{"a":"b"} trailing"#).is_ok());
        assert!(GoObject::from_first_value(b"").is_err());
    }
}
