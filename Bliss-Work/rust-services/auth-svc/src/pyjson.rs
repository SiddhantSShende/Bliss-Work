//! Python `json.dumps` rendering of a `serde_json::Value`.
//!
//! Three places in auth-svc depend on the exact bytes Python produces:
//!
//! * the audit-chain canonical meta (`service._canonical_meta`: `sort_keys=True`,
//!   `separators=(",", ":")`, `ensure_ascii` default) - the SHA-256 of these bytes is stored, so
//!   a different rendering would break verification of every historical row;
//! * the payload the outbox poller publishes (`json.dumps(payload)`: default separators
//!   `", "` / `": "`, `ensure_ascii`), which consumers parse but which should stay byte-compatible;
//! * theme-prefs JSON handed to PostgreSQL.
//!
//! Rules reproduced: `ensure_ascii` (non-ASCII as `\uXXXX`, astral characters as a surrogate pair),
//! the short escapes `\" \\ \n \r \t \b \f`, other C0 controls as `\u00XX`, integers as written,
//! floats via Python's `float.__repr__` (`bliss_observability::python_float_repr`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// `json.dumps(x)`: `", "` between items, `": "` after keys, insertion order.
    Default,
    /// `json.dumps(x, sort_keys=True, separators=(",", ":"))`.
    CanonicalSorted,
    /// `json.dumps(x, separators=(",", ":"))` (PyJWT's payload encoding: insertion order).
    Compact,
}

pub fn dumps(value: &Value, style: Style) -> String {
    let mut out = String::new();
    write_value(value, style, &mut out);
    out
}

/// `json.dumps(value)`.
pub fn dumps_default(value: &Value) -> String {
    dumps(value, Style::Default)
}

/// `json.dumps(value, separators=(",", ":"))`.
pub fn dumps_compact(value: &Value) -> String {
    dumps(value, Style::Compact)
}

/// `json.dumps(value, sort_keys=True, separators=(",", ":"))`.
pub fn dumps_canonical(value: &Value) -> String {
    dumps(value, Style::CanonicalSorted)
}

fn write_value(value: &Value, style: Style, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else if let Some(f) = n.as_f64() {
                out.push_str(&bliss_observability::python_float_repr(f));
            } else {
                out.push_str(&n.to_string());
            }
        }
        Value::String(s) => write_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(item_separator(style));
                }
                write_value(item, style, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            if style == Style::CanonicalSorted {
                // Python sorts by str comparison = code point order. UTF-8 byte order is the
                // same as code point order, so a plain string sort is exact.
                entries.sort_by(|a, b| a.0.cmp(b.0));
            }
            for (index, (key, item)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push_str(item_separator(style));
                }
                write_string(key, out);
                out.push_str(key_separator(style));
                write_value(item, style, out);
            }
            out.push('}');
        }
    }
}

fn item_separator(style: Style) -> &'static str {
    match style {
        Style::Default => ", ",
        Style::CanonicalSorted | Style::Compact => ",",
    }
}

fn key_separator(style: Style) -> &'static str {
    match style {
        Style::Default => ": ",
        Style::CanonicalSorted | Style::Compact => ":",
    }
}

fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if (c as u32) < 0x80 => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_sorts_keys_and_is_compact() {
        let v = json!({"b": 1, "a": [1, 2, {"d": null, "c": true}]});
        assert_eq!(
            dumps_canonical(&v),
            r#"{"a":[1,2,{"c":true,"d":null}],"b":1}"#
        );
    }

    #[test]
    fn default_style_uses_python_separators_and_keeps_order() {
        let v = json!({"b": 1, "a": [1, 2]});
        assert_eq!(dumps_default(&v), r#"{"b": 1, "a": [1, 2]}"#);
    }

    #[test]
    fn ensure_ascii_escapes_like_python() {
        assert_eq!(dumps_default(&json!("é")), "\"\\u00e9\"");
        assert_eq!(dumps_default(&json!("😀")), "\"\\ud83d\\ude00\"");
        assert_eq!(
            dumps_default(&json!("a\"b\\c\n\u{1}")),
            "\"a\\\"b\\\\c\\n\\u0001\""
        );
        assert_eq!(dumps_default(&json!("\u{7f}")), "\"\u{7f}\"");
    }

    #[test]
    fn floats_use_python_repr() {
        assert_eq!(dumps_default(&json!(1.0)), "1.0");
        assert_eq!(dumps_default(&json!(1.5)), "1.5");
    }
}
