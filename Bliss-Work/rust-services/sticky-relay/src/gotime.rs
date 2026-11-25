//! Whether Go's `time.Parse(time.RFC3339, s)` accepts a string.
//!
//! The relay only needs the verdict: a pin whose `openedAt` Go cannot parse is skipped (it is
//! already claimed upstream, so dropping the whole page would waste an attempt for every pin in
//! it), and the parsed time itself is never used. The grammar is Go's, which is looser than
//! RFC 3339 in places (a one-digit hour, a fraction after the seconds written with `,` or `.`,
//! a zone offset of up to 24:60) and stricter in others (no leap second, lower-case `t`/`z`
//! rejected). Checked against the real parser over 1,560 strings in `tests/legacy_parity.rs`.

fn two_digits(b: &[u8], i: usize) -> Option<u32> {
    let (x, y) = (*b.get(i)?, *b.get(i + 1)?);
    (x.is_ascii_digit() && y.is_ascii_digit())
        .then(|| u32::from(x - b'0') * 10 + u32::from(y - b'0'))
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        _ => 28,
    }
}

/// `true` iff `time.Parse(time.RFC3339, s)` succeeds.
pub fn parses_as_rfc3339(s: &str) -> bool {
    let b = s.as_bytes();
    let year = match b.get(..4) {
        Some(y) if y.iter().all(u8::is_ascii_digit) => {
            y.iter().fold(0_u32, |a, d| a * 10 + u32::from(d - b'0'))
        }
        _ => return false,
    };
    if b.get(4) != Some(&b'-') {
        return false;
    }
    let Some(month) = two_digits(b, 5).filter(|m| (1..=12).contains(m)) else {
        return false;
    };
    if b.get(7) != Some(&b'-') {
        return false;
    }
    if two_digits(b, 8).is_none_or(|d| !(1..=days_in_month(year, month)).contains(&d)) {
        return false;
    }
    if b.get(10) != Some(&b'T') {
        return false;
    }
    // Hour: one or two digits ("15" is not a fixed-width field in Go's parser).
    let mut i = 11;
    let Some(h1) = b.get(i).filter(|c| c.is_ascii_digit()) else {
        return false;
    };
    let mut hour = u32::from(h1 - b'0');
    i += 1;
    if let Some(h2) = b.get(i).filter(|c| c.is_ascii_digit()) {
        hour = hour * 10 + u32::from(h2 - b'0');
        i += 1;
    }
    if hour >= 24 || b.get(i) != Some(&b':') {
        return false;
    }
    i += 1;
    if two_digits(b, i).is_none_or(|m| m >= 60) {
        return false;
    }
    i += 2;
    if b.get(i) != Some(&b':') {
        return false;
    }
    i += 1;
    if two_digits(b, i).is_none_or(|s| s >= 60) {
        return false;
    }
    i += 2;
    // A fractional second is accepted after the seconds even though the layout has none.
    if matches!(b.get(i), Some(b'.' | b',')) && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 2;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    // Zone: `Z`, or sign + hh:mm (hh up to 24 and mm up to 60 are accepted).
    match b.get(i) {
        Some(b'Z') => i += 1,
        Some(b'+' | b'-') => {
            let Some(hh) = two_digits(b, i + 1) else {
                return false;
            };
            if b.get(i + 3) != Some(&b':') {
                return false;
            }
            let Some(mm) = two_digits(b, i + 4) else {
                return false;
            };
            if hh > 24 || mm > 60 {
                return false;
            }
            i += 6;
        }
        _ => return false,
    }
    i == b.len()
}

#[cfg(test)]
mod tests {
    use super::parses_as_rfc3339 as ok;

    #[test]
    fn typical_values() {
        for s in [
            "2026-11-17T10:00:00Z",
            "2026-11-17T10:00:00.123456+00:00",
            "2026-11-17T10:00:00-08:00",
            "2024-02-29T00:00:00Z",
            "2026-11-17T1:00:00Z",
        ] {
            assert!(ok(s), "{s}");
        }
        for s in [
            "",
            "2026-11-17",
            "2026-11-17 10:00:00Z",
            "2023-02-29T00:00:00Z",
            "2026-11-17T10:00:00",
            "2026-11-17T23:59:60Z",
            "2026-11-17t10:00:00Z",
            "2026-11-17T10:00:00z",
        ] {
            assert!(!ok(s), "{s}");
        }
    }
}
