//! The shortest decimal digits that round-trip a double, chosen the way Python's `repr` and Go's
//! `strconv` choose them.
//!
//! Rust's own `Display`/`LowerExp` also print shortest digits, but when two equally short
//! candidates are equally close to the value (an exact tie such as `1500000000000000.25`) Rust
//! rounds up where Python and Go round to even (`...0.2`). That was found by differential testing
//! against both (`tests/data/float_golden.json`), not by reading documentation. Ryu rounds ties to
//! even and agrees with both on all 17,114 doubles in that corpus.

/// `value = 0.d1 d2 ... dn` style decomposition: `digits` has no leading or trailing zeros and
/// `value = d1.d2...dn * 10^exp10`.
pub(crate) struct Shortest {
    pub negative: bool,
    pub digits: String,
    pub exp10: i32,
}

/// `None` for zero (callers print zero themselves) and for non-finite values.
pub(crate) fn shortest(f: f64) -> Option<Shortest> {
    if f == 0.0 || !f.is_finite() {
        return None;
    }
    let mut buf = ryu::Buffer::new();
    let s = buf.format_finite(f.abs());
    let (mantissa, e) = match s.split_once('e') {
        Some((m, e)) => (m, e.parse::<i32>().ok()?),
        None => (s, 0),
    };
    let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let all = format!("{int_part}{frac_part}");
    let leading = all.bytes().take_while(|b| *b == b'0').count();
    let digits = all[leading..].trim_end_matches('0').to_owned();
    let point = i32::try_from(int_part.len()).ok()? + e; // decimal point position within `all`
    Some(Shortest {
        negative: f.is_sign_negative(),
        digits,
        exp10: point - i32::try_from(leading).ok()? - 1,
    })
}

/// Positional notation (`123.45`, `0.00012`, `1500000000000000.2`, `1000`), no exponent, no
/// trailing `.0`.
pub(crate) fn positional(s: &Shortest) -> String {
    let mut out = String::new();
    if s.negative {
        out.push('-');
    }
    let d = s.digits.as_bytes();
    let n = d.len() as i32;
    if s.exp10 < 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n(
            '0',
            usize::try_from(-s.exp10 - 1).unwrap_or(0),
        ));
        out.push_str(&s.digits);
    } else if n <= s.exp10 + 1 {
        out.push_str(&s.digits);
        out.extend(std::iter::repeat_n(
            '0',
            usize::try_from(s.exp10 + 1 - n).unwrap_or(0),
        ));
    } else {
        let split = usize::try_from(s.exp10 + 1).unwrap_or(0);
        out.push_str(&s.digits[..split]);
        out.push('.');
        out.push_str(&s.digits[split..]);
    }
    out
}

/// `d[.ddd]` with the sign, for exponent notation.
pub(crate) fn mantissa(s: &Shortest) -> String {
    let mut out = String::new();
    if s.negative {
        out.push('-');
    }
    out.push_str(&s.digits[..1]);
    if s.digits.len() > 1 {
        out.push('.');
        out.push_str(&s.digits[1..]);
    }
    out
}
