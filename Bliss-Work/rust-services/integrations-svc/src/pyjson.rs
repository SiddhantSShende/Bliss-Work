//! `json.dumps(dict_of_str)` exactly as Python writes it (`ensure_ascii`, `", "` / `": "`).
//!
//! Slack connections store their pasted credentials as `json.dumps(metadata)` inside
//! `metadata_enc`; the Rust service writes the same text so either implementation can read
//! the other's rows.

use std::fmt::Write as _;

fn string(out: &mut String, s: &str) {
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
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
}

/// `json.dumps({k: v, ...})` for string keys and string values, in the given order.
pub fn dumps_str_map(entries: &[(&str, &str)]) -> String {
    let mut out = String::from("{");
    for (index, (key, value)) in entries.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        string(&mut out, key);
        out.push_str(": ");
        string(&mut out, value);
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::dumps_str_map;

    #[test]
    fn matches_python_json_dumps_for_ascii_and_non_ascii() {
        assert_eq!(dumps_str_map(&[]), "{}");
        assert_eq!(
            dumps_str_map(&[("botToken", "xoxb-1"), ("signingSecret", "s\"q")]),
            r#"{"botToken": "xoxb-1", "signingSecret": "s\"q"}"#
        );
        // json.dumps({"k": "é😀\x7f\x00"}) == '{"k": "\\u00e9\\ud83d\\ude00\\u007f\\u0000"}'
        assert_eq!(
            dumps_str_map(&[("k", "é😀\u{7f}\u{0}")]),
            "{\"k\": \"\\u00e9\\ud83d\\ude00\\u007f\\u0000\"}"
        );
    }
}
