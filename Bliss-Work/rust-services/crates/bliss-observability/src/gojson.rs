//! JSON text as Go's `log/slog` JSONHandler writes it.
//!
//! Two escaping rules apply in one handler (both observed by running the real handler):
//! * slog's own, for the message, attribute keys and string values: only `"`, `\`, `\n`, `\r`,
//!   `\t` get short escapes; every other control character (including `\b` and `\f`) is
//!   `\u00XX`; U+2028 and U+2029 are `\u2028` / `\u2029`; everything else (DEL, U+FFFF, all other
//!   non-ASCII) is written raw.
//! * `encoding/json` (HTML escaping off), for arrays and objects (`slog.Any`): object keys sorted;
//!   `\b` and `\f` DO have short escapes here; otherwise as above.

use std::fmt::Write as _;

use serde_json::Value;

use crate::shortest::{mantissa, positional, shortest};

pub(crate) fn slog_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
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

fn json_string(out: &mut String, s: &str) {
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

/// Go's `strconv.AppendFloat` as `encoding/json` uses it: shortest digits, plain notation unless
/// the magnitude is below 1e-6 or at least 1e21, then `e+XX` / `e-X` (a leading zero on a
/// negative exponent is dropped: `1e-07` is written `1e-7`).
pub(crate) fn float(f: f64) -> String {
    let Some(sh) = shortest(f) else {
        return if f.is_sign_negative() { "-0" } else { "0" }.to_owned();
    };
    if sh.exp10 < -6 || sh.exp10 >= 21 {
        let sign = if sh.exp10 < 0 { '-' } else { '+' };
        let width = if sh.exp10 < 0 { 1 } else { 2 };
        return format!("{}e{sign}{:0width$}", mantissa(&sh), sh.exp10.abs());
    }
    positional(&sh)
}

fn number(out: &mut String, n: &serde_json::Number) {
    if let Some(i) = n.as_i64() {
        let _ = write!(out, "{i}");
    } else if let Some(u) = n.as_u64() {
        let _ = write!(out, "{u}");
    } else if let Some(f) = n.as_f64() {
        out.push_str(&float(f));
    }
}

fn nested(out: &mut String, v: &Value) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => number(out, n),
        Value::String(s) => json_string(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, e) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                nested(out, e);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                json_string(out, k);
                out.push(':');
                nested(out, &map[k]);
            }
            out.push('}');
        }
    }
}

/// An attribute value as `slog` writes it.
pub(crate) fn attr_value(out: &mut String, v: &Value) {
    match v {
        Value::String(s) => slog_string(out, s),
        Value::Array(_) | Value::Object(_) => nested(out, v),
        other => nested(out, other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_format_matches_go_json_marshal_over_the_bulk_corpus() {
        let g: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(format!(
                "{}/tests/data/float_golden.json",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap(),
        )
        .unwrap();
        let (bits, want) = (g["bits"].as_array().unwrap(), g["go"].as_array().unwrap());
        assert!(bits.len() >= 15_000);
        for (b, w) in bits.iter().zip(want) {
            let f = f64::from_bits(b.as_str().unwrap().parse().unwrap());
            assert_eq!(float(f), w.as_str().unwrap(), "bits {b}");
        }
    }
}
