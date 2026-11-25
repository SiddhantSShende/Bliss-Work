//! JSON text as Python's `json.dumps` (structlog's `JSONRenderer`) writes it: `ensure_ascii`
//! (everything outside printable ASCII is `\uXXXX`, astral characters as surrogate pairs),
//! `", "` and `": "` separators, insertion-ordered keys, floats as `repr`.

use std::fmt::Write as _;

use serde_json::Value;

use crate::shortest::{mantissa, positional, shortest};

pub(crate) fn string(out: &mut String, s: &str) {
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
            ' '..='~' => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{u:04x}");
                }
            }
        }
    }
    out.push('"');
}

/// Python's `repr(float)`: shortest round-trip digits; positional notation when the decimal
/// exponent is in `-4..16`, otherwise `d.ddde+XX` (at least two exponent digits); always a `.0`
/// or an exponent so the result reads as a float.
pub(crate) fn float_repr(f: f64) -> String {
    let Some(sh) = shortest(f) else {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.to_owned();
    };
    if !(-4..16).contains(&sh.exp10) {
        let sign = if sh.exp10 < 0 { '-' } else { '+' };
        return format!("{}e{sign}{:02}", mantissa(&sh), sh.exp10.abs());
    }
    let s = positional(&sh);
    if s.contains('.') { s } else { format!("{s}.0") }
}

pub(crate) fn value(out: &mut String, v: &Value) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                let _ = write!(out, "{i}");
            } else if let Some(u) = n.as_u64() {
                let _ = write!(out, "{u}");
            } else if let Some(f) = n.as_f64() {
                out.push_str(&float_repr(f));
            }
        }
        Value::String(s) => string(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, e) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                value(out, e);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (k, e)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                string(out, k);
                out.push_str(": ");
                value(out, e);
            }
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_repr_matches_python_over_the_bulk_corpus() {
        let g: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(format!(
                "{}/tests/data/float_golden.json",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap(),
        )
        .unwrap();
        let (bits, want) = (g["bits"].as_array().unwrap(), g["py"].as_array().unwrap());
        assert!(bits.len() >= 15_000);
        for (b, w) in bits.iter().zip(want) {
            let f = f64::from_bits(b.as_str().unwrap().parse().unwrap());
            assert_eq!(float_repr(f), w.as_str().unwrap(), "bits {b}");
        }
    }

    #[test]
    fn float_repr_matches_python() {
        for (f, want) in [
            (1.0, "1.0"),
            (1.5, "1.5"),
            (100.0, "100.0"),
            (0.1, "0.1"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1.2345678901234568e17, "1.2345678901234568e+17"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (2.5e-5, "2.5e-05"),
            (1e-7, "1e-07"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (-0.0, "-0.0"),
            (0.0, "0.0"),
            (123456789.123, "123456789.123"),
            (-1e22, "-1e+22"),
            (1.5e-9, "1.5e-09"),
            (9999999999999998.0, "9999999999999998.0"),
        ] {
            assert_eq!(float_repr(f), want);
        }
    }
}
