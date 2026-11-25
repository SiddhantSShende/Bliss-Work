//! Exact re-implementations of the few CPython behaviours the original service's
//! observable output depends on. Each one is tested against vectors produced by
//! the real interpreter (`tests/data/python_vectors.json`, regenerated with
//! `tests/data/gen_python_vectors.py` inside the legacy image).

use std::fmt::Write as _;

/// `int(s)` for ASCII input: surrounding whitespace, an optional sign, and digits
/// with single underscores *between* digits. Non-ASCII decimal digits (which
/// CPython also accepts) are rejected: HTTP header bytes and the environment
/// values this is used for never legitimately contain them.
pub fn py_int(s: &str) -> Option<i64> {
    let t = s.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\u{b}');
    let (neg, digits) = match t.as_bytes().first()? {
        b'+' => (false, &t[1..]),
        b'-' => (true, &t[1..]),
        _ => (false, t),
    };
    let b = digits.as_bytes();
    if b.is_empty() || b[0] == b'_' || b[b.len() - 1] == b'_' {
        return None;
    }
    let mut value: i64 = 0;
    let mut prev_underscore = false;
    for &c in b {
        match c {
            b'0'..=b'9' => {
                prev_underscore = false;
                value = value.checked_mul(10)?.checked_add(i64::from(c - b'0'))?;
            }
            b'_' if !prev_underscore => prev_underscore = true,
            _ => return None,
        }
    }
    Some(if neg { -value } else { value })
}

/// `repr(float)` exactly as CPython prints it (shortest round-trip digits; exponent
/// form when the decimal exponent is below -4 or at/above 16; always a `.0` or an
/// exponent so the result reads as a float).
pub fn py_float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x < 0.0 { "-inf" } else { "inf" }.into();
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    // CPython's repr is the SHORTEST digit string that round-trips, and among
    // equally short candidates the one closest to the true value. Formatting with
    // increasing precision gives exactly that: each attempt is the correctly
    // rounded n-digit decimal, so the first one that parses back to `x` is both
    // the shortest and the closest. (Rust's own `{:e}` is also shortest but may
    // pick a different last digit, which is a byte difference in Prometheus text.)
    let abs = x.abs();
    let sci = (0..=16)
        .map(|prec| format!("{abs:.prec$e}"))
        .find(|s| s.parse::<f64>() == Ok(abs))
        .unwrap_or_else(|| format!("{abs:e}"));
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp10: i32 = exp.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let decpt = exp10 + 1; // value = 0.DIGITS * 10^decpt
    let mut out = String::new();
    if x < 0.0 {
        out.push('-');
    }
    if decpt <= -4 || decpt > 16 {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let e = decpt - 1;
        let _ = write!(out, "e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    } else if decpt <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n(
            '0',
            usize::try_from(-decpt).unwrap_or(0),
        ));
        out.push_str(&digits);
    } else {
        let d = usize::try_from(decpt).unwrap_or(0);
        if d >= digits.len() {
            out.push_str(&digits);
            out.extend(std::iter::repeat_n('0', d - digits.len()));
            out.push_str(".0");
        } else {
            out.push_str(&digits[..d]);
            out.push('.');
            out.push_str(&digits[d..]);
        }
    }
    out
}

/// `urlparse(target).path`: drops a fragment and query, treats `//authority/...`
/// as netloc + path, and cuts `;params` off the last path segment.
pub fn py_url_path(target: &str) -> String {
    let mut rest = target;
    // scheme: letters/digits/+-. then ':' (only when followed by something that is
    // not a port-like number, mirroring urlsplit's behaviour for "host:80").
    if let Some(i) = rest.find(':') {
        let scheme = &rest[..i];
        let after = &rest[i + 1..];
        let valid = !scheme.is_empty()
            && scheme
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
        if valid && !(after.chars().all(|c| c.is_ascii_digit()) && !after.is_empty()) {
            rest = after;
        }
    }
    if let Some(r) = rest.strip_prefix("//") {
        // netloc runs to the next '/', '?' or '#'.
        let end = r.find(['/', '?', '#']).unwrap_or(r.len());
        rest = &r[end..];
    }
    let rest = rest.split('#').next().unwrap_or("");
    let rest = rest.split('?').next().unwrap_or("");
    // `;params` belong to the LAST segment only.
    let last_start = rest.rfind('/').map_or(0, |i| i + 1);
    match rest[last_start..].find(';') {
        Some(i) => rest[..last_start + i].to_owned(),
        None => rest.to_owned(),
    }
}

/// `parse_qs(query).get("kind")[0]`, defaulting to "": `&`-separated pairs, `+` and
/// `%XX` decoded (invalid UTF-8 replaced), blank values dropped, first value wins.
pub fn py_query_first(query: &str, name: &str) -> String {
    form_urlencoded::parse(query.as_bytes())
        .find(|(k, v)| k == name && !v.is_empty())
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// `json.dumps(s, ensure_ascii=False)`: only `"`, `\` and control characters are
/// escaped; everything else (including U+007F, U+2028 and astral characters) is
/// emitted as UTF-8.
pub fn py_json_str(s: &str, out: &mut String) {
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
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../tests/data/python_vectors.json"))
            .expect("vectors parse")
    }

    #[test]
    fn float_repr_matches_cpython_for_every_vector() {
        let v = vectors();
        let rows = v["float_repr"].as_array().expect("array");
        assert!(rows.len() > 300);
        for row in rows {
            let (x, want) = (row[0].as_f64().expect("f64"), row[1].as_str().expect("str"));
            assert_eq!(py_float_repr(x), want, "repr({x:e})");
        }
    }

    #[test]
    fn int_parse_matches_cpython_for_ascii_inputs() {
        let v = vectors();
        for row in v["int_parse"].as_array().expect("array") {
            let s = row[0].as_str().expect("str");
            if !s.is_ascii() {
                continue; // documented: non-ASCII decimal digits are rejected here
            }
            assert_eq!(py_int(s), row[1].as_i64(), "int({s:?})");
        }
        assert_eq!(
            py_int("９"),
            None,
            "documented divergence: non-ASCII digits are rejected"
        );
        assert_eq!(
            py_int("99999999999999999999"),
            None,
            "overflow is rejected, not wrapped"
        );
    }

    #[test]
    fn url_path_matches_cpython() {
        let v = vectors();
        for row in v["url_path"].as_array().expect("array") {
            let t = row[0].as_str().expect("str");
            assert_eq!(
                py_url_path(t),
                row[1].as_str().expect("str"),
                "urlparse({t:?}).path"
            );
        }
    }

    #[test]
    fn query_matches_parse_qs() {
        let v = vectors();
        for row in v["kind_query"].as_array().expect("array") {
            let q = row[0].as_str().expect("str");
            assert_eq!(
                py_query_first(q, "kind"),
                row[1].as_str().expect("str"),
                "parse_qs({q:?})"
            );
        }
    }

    #[test]
    fn json_strings_match_json_dumps() {
        let v = vectors();
        for row in v["json_str"].as_array().expect("array") {
            let (s, want) = (row[0].as_str().expect("str"), row[1].as_str().expect("str"));
            let mut got = String::new();
            py_json_str(s, &mut got);
            assert_eq!(got, want, "json.dumps({s:?})");
        }
    }
}
