//! RFC 3339 parsing and the two display formats the legacy service needs, without a date-time crate
//! (owner decision D-C1 is open).
//!
//! `parse` follows Go's `time.Parse(time.RFC3339, s)`: `YYYY-MM-DDTHH:MM:SS`, an optional fraction
//! (`.` and one or more digits), then `Z` or `+hh:mm` / `-hh:mm`; field ranges are checked (day against the
//! month, hour < 24, minute < 60, second < 60, zone hour <= 24, zone minute <= 60).
//!
//! STATUS: written without a compiler; never compiled or executed.

/// Unix seconds of Go's zero `time.Time` (0001-01-01T00:00:00Z).
pub const GO_ZERO_UNIX: i64 = -62_135_596_800;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parsed {
    /// The instant as Unix seconds (UTC).
    pub unix: i64,
    /// Fraction digits exactly as written (without the dot), possibly empty.
    pub fraction: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        _ => 28,
    }
}

/// Howard Hinnant's days-from-civil.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_unix(secs: i64) -> Civil {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    Civil {
        year,
        month,
        day,
        hour: (rem / 3600) as u32,
        minute: ((rem / 60) % 60) as u32,
        second: (rem % 60) as u32,
    }
}

fn digits(b: &[u8], from: usize, len: usize) -> Option<u32> {
    let slice = b.get(from..from + len)?;
    if !slice.iter().all(u8::is_ascii_digit) {
        return None;
    }
    slice.iter().try_fold(0u32, |acc, d| {
        acc.checked_mul(10)?.checked_add(u32::from(d - b'0'))
    })
}

pub fn parse(s: &str) -> Option<Parsed> {
    let b = s.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let year = i64::from(digits(b, 0, 4)?);
    let month = digits(b, 5, 2)?;
    let day = digits(b, 8, 2)?;
    let hour = digits(b, 11, 2)?;
    let minute = digits(b, 14, 2)?;
    let second = digits(b, 17, 2)?;
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut at = 19;
    let mut fraction = String::new();
    if b.get(at) == Some(&b'.') {
        let start = at + 1;
        let mut end = start;
        while b.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
        if end == start {
            return None;
        }
        fraction = s[start..end].to_owned();
        at = end;
    }
    let offset = match b.get(at)? {
        b'Z' if at + 1 == b.len() => 0,
        sign @ (b'+' | b'-') if at + 6 == b.len() && b[at + 3] == b':' => {
            let hh = digits(b, at + 1, 2)?;
            let mm = digits(b, at + 4, 2)?;
            if hh > 24 || mm > 60 {
                return None;
            }
            let secs = i64::from(hh * 3600 + mm * 60);
            if *sign == b'-' { -secs } else { secs }
        }
        _ => return None,
    };
    let unix = days_from_civil(year, month, day) * 86_400
        + i64::from(hour * 3600 + minute * 60 + second)
        - offset;
    Some(Parsed { unix, fraction })
}

/// `2026-11-23T10:00:00[.frac]Z` in UTC, the spelling PostgreSQL's `timestamptz` input always accepts.
/// `None` for a year outside 1..=9999 once converted to UTC.
pub fn canonical_utc(parsed: &Parsed) -> Option<String> {
    let c = civil_from_unix(parsed.unix);
    if !(1..=9999).contains(&c.year) {
        return None;
    }
    let mut out = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        c.year, c.month, c.day, c.hour, c.minute, c.second
    );
    if !parsed.fraction.is_empty() {
        out.push('.');
        out.push_str(&parsed.fraction);
    }
    out.push('Z');
    Some(out)
}

/// Go layout `2 January 2006` in UTC.
pub fn format_day(unix: i64) -> String {
    let c = civil_from_unix(unix);
    format!("{} {} {}", c.day, MONTHS[(c.month - 1) as usize], c.year)
}

/// Go layout `2 January 2006 at 15:04 UTC` in UTC.
pub fn format_day_time(unix: i64) -> String {
    let c = civil_from_unix(unix);
    format!(
        "{} {} {} at {:02}:{:02} UTC",
        c.day,
        MONTHS[(c.month - 1) as usize],
        c.year,
        c.hour,
        c.minute
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_z_and_offsets_and_fractions() {
        let z = parse("2026-11-23T10:00:00Z").unwrap();
        let off = parse("2026-11-23T15:30:00+05:30").unwrap();
        assert_eq!(z.unix, off.unix);
        assert_eq!(
            parse("2026-11-23T10:00:00.123456Z").unwrap().fraction,
            "123456"
        );
        assert_eq!(format_day(z.unix), "23 November 2026");
        assert_eq!(format_day_time(z.unix), "23 November 2026 at 10:00 UTC");
        assert_eq!(canonical_utc(&off).unwrap(), "2026-11-23T10:00:00Z");
    }

    #[test]
    fn rejects_what_go_rejects() {
        for bad in [
            "",
            "2026-11-23",
            "2026-11-23 10:00:00Z",
            "2026-02-30T10:00:00Z",
            "2026-11-23T24:00:00Z",
            "2026-11-23T10:60:00Z",
            "2026-11-23T10:00:00",
            "2026-11-23T10:00:00.Z",
            "2026-11-23t10:00:00Z",
            "2026-11-23T10:00:00z",
            "2026-11-23T10:00:00+0530",
            "2026-11-23T10:00:00Z ",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn zero_time_is_recognised() {
        assert_eq!(parse("0001-01-01T00:00:00Z").unwrap().unix, GO_ZERO_UNIX);
        assert_eq!(parse("1970-01-01T00:00:00Z").unwrap().unix, 0);
    }
}
