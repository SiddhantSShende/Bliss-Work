//! Python-truthiness and `str()` helpers over `serde_json::Value`.
//!
//! The legacy worker reads untyped Kafka events with `dict.get(...)`, `x or y` and `str(x)`. Reproducing those
//! forms (rather than strict typed structs) is what keeps a malformed or oddly-typed event handled the way the
//! Python worker handled it.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::{Map, Value};

pub type Event = Map<String, Value>;

/// Python truthiness of a JSON value (`None`, `False`, `0`, `0.0`, `""`, `[]`, `{}` are falsy).
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_none_or(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub fn truthy_opt(v: Option<&Value>) -> bool {
    v.is_some_and(truthy)
}

/// Python `str(value)` for the JSON scalars events carry. Containers fall back to their JSON text (Python would
/// print a repr); that only matters for a malformed event.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `str(event.get(key, default))`.
pub fn get_str_or(e: &Event, key: &str, default: &str) -> String {
    e.get(key).map_or_else(|| default.to_owned(), py_str)
}

/// `str(event.get(key) or default)`.
pub fn get_str_truthy_or(e: &Event, key: &str, default: &str) -> String {
    match e.get(key) {
        Some(v) if truthy(v) => py_str(v),
        _ => default.to_owned(),
    }
}

/// The first truthy value among `keys`, as `str()` (Python `a or b or c`, with the all-falsy case as `None`).
pub fn first_truthy(e: &Event, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|k| e.get(*k))
        .find(|v| truthy(v))
        .map(py_str)
}

/// First `n` characters (Python slicing counts code points).
pub fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn truthiness_matches_python() {
        for falsy in [
            json!(null),
            json!(false),
            json!(0),
            json!(0.0),
            json!(""),
            json!([]),
            json!({}),
        ] {
            assert!(!truthy(&falsy), "{falsy}");
        }
        for t in [
            json!(true),
            json!(1),
            json!("0"),
            json!([0]),
            json!({"a": 1}),
        ] {
            assert!(truthy(&t), "{t}");
        }
    }

    #[test]
    fn first_truthy_skips_falsy() {
        let e = json!({"inviteId": "", "userId": null, "ownerUserId": "u1"});
        let e = e.as_object().cloned().unwrap_or_default();
        assert_eq!(
            first_truthy(
                &e,
                &["inviteId", "userId", "ownerUserId", "recipientUserId"]
            )
            .as_deref(),
            Some("u1")
        );
        assert_eq!(first_truthy(&e, &["inviteId", "userId"]), None);
    }

    #[test]
    fn str_of_scalars() {
        assert_eq!(py_str(&json!(null)), "None");
        assert_eq!(py_str(&json!(true)), "True");
        assert_eq!(py_str(&json!(3)), "3");
        assert_eq!(py_str(&json!("x")), "x");
    }
}
