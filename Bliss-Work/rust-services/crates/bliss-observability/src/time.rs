//! UTC time, formatted the way each legacy dialect formats it.

use std::time::{SystemTime, UNIX_EPOCH};

/// An instant: whole seconds since the Unix epoch plus nanoseconds (`0..1_000_000_000`),
/// i.e. exactly what Go's `time.Unix(secs, nanos)` takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UtcTime {
    pub secs: i64,
    pub nanos: u32,
}

impl UtcTime {
    pub fn new(secs: i64, nanos: u32) -> Self {
        Self {
            secs,
            nanos: nanos % 1_000_000_000,
        }
    }

    pub fn now() -> Self {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => Self {
                secs: i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
                nanos: d.subsec_nanos(),
            },
            Err(e) => {
                // Clock before 1970: count backwards.
                let d = e.duration();
                let n = d.subsec_nanos();
                let s = i64::try_from(d.as_secs()).unwrap_or(i64::MAX);
                if n == 0 {
                    Self { secs: -s, nanos: 0 }
                } else {
                    Self {
                        secs: -s - 1,
                        nanos: 1_000_000_000 - n,
                    }
                }
            }
        }
    }

    /// (year, month, day, hour, minute, second). Proleptic Gregorian, valid for years 0..=9999
    /// (both legacy formatters are only defined there).
    fn civil(&self) -> (i64, u32, u32, u32, u32, u32) {
        let days = self.secs.div_euclid(86_400);
        let rem = self.secs.rem_euclid(86_400) as u32;
        // Howard Hinnant's civil-from-days.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let y = yoe + era * 400 + i64::from(m <= 2);
        (y, m, d, rem / 3600, (rem / 60) % 60, rem % 60)
    }

    fn date_time(&self) -> String {
        let (y, mo, d, h, mi, s) = self.civil();
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}")
    }

    /// Go `time.RFC3339Nano` in UTC: `2026-11-17T10:00:00.123456789Z`; the fraction has its
    /// trailing zeros trimmed and is omitted entirely when zero.
    pub fn rfc3339_nano(&self) -> String {
        let mut out = self.date_time();
        if self.nanos != 0 {
            let frac = format!("{:09}", self.nanos);
            out.push('.');
            out.push_str(frac.trim_end_matches('0'));
        }
        out.push('Z');
        out
    }

    /// Go layout `2006-01-02T15:04:05.000Z` in UTC: exactly three fractional digits, the
    /// remainder TRUNCATED (not rounded), e.g. `2026-11-17T10:00:00.123Z`.
    pub fn rfc3339_millis(&self) -> String {
        format!("{}.{:03}Z", self.date_time(), self.nanos / 1_000_000)
    }

    /// Python `datetime.isoformat()` with `+00:00` replaced by `Z`:
    /// `2026-11-17T10:00:00.123456Z`. Microsecond resolution (nanoseconds truncate), six digits
    /// when non-zero, no fraction at all when zero.
    pub fn iso_micros(&self) -> String {
        let mut out = self.date_time();
        let micros = self.nanos / 1_000;
        if micros != 0 {
            out.push_str(&format!(".{micros:06}"));
        }
        out.push('Z');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_instants() {
        for (secs, nanos, go, py) in [
            (0, 0, "1970-01-01T00:00:00Z", "1970-01-01T00:00:00Z"),
            (
                1_794_909_600,
                123_456_789,
                "2026-11-17T10:00:00.123456789Z",
                "2026-11-17T10:00:00.123456Z",
            ),
            (
                1_794_909_600,
                500_000,
                "2026-11-17T10:00:00.0005Z",
                "2026-11-17T10:00:00.000500Z",
            ),
            (
                1_794_909_600,
                1,
                "2026-11-17T10:00:00.000000001Z",
                "2026-11-17T10:00:00Z",
            ),
            (
                -1,
                500_000_000,
                "1969-12-31T23:59:59.5Z",
                "1969-12-31T23:59:59.500000Z",
            ),
            (
                1_709_208_000,
                0,
                "2024-02-29T12:00:00Z",
                "2024-02-29T12:00:00Z",
            ),
            (
                4_102_444_800,
                5,
                "2100-01-01T00:00:00.000000005Z",
                "2100-01-01T00:00:00Z",
            ),
            (
                253_402_300_799,
                999_999_999,
                "9999-12-31T23:59:59.999999999Z",
                "9999-12-31T23:59:59.999999Z",
            ),
            (
                -62_167_219_200,
                0,
                "0000-01-01T00:00:00Z",
                "0000-01-01T00:00:00Z",
            ),
        ] {
            let t = UtcTime::new(secs, nanos);
            assert_eq!(t.rfc3339_nano(), go, "{secs}.{nanos}");
            assert_eq!(t.iso_micros(), py, "{secs}.{nanos}");
        }
    }

    #[test]
    fn millisecond_layout_truncates() {
        for (secs, nanos, want) in [
            (1_794_909_600, 123_456_789, "2026-11-17T10:00:00.123Z"),
            (1_794_909_600, 0, "2026-11-17T10:00:00.000Z"),
            (1_794_909_600, 999_999_999, "2026-11-17T10:00:00.999Z"),
            (-1, 500_000_000, "1969-12-31T23:59:59.500Z"),
        ] {
            assert_eq!(UtcTime::new(secs, nanos).rfc3339_millis(), want);
        }
    }

    #[test]
    fn every_day_for_four_centuries_has_the_right_calendar_date() {
        // Cross-check the civil conversion against a day-by-day walk (leap years, century rules).
        let (mut y, mut m, mut d) = (1970_i64, 1_u32, 1_u32);
        let dim = |y: i64, m: u32| match m {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
            _ => 28,
        };
        for day in 0..(400 * 366) {
            let t = UtcTime::new(day * 86_400 + 12 * 3600 + 34 * 60 + 56, 0);
            assert_eq!(
                t.rfc3339_nano(),
                format!("{y:04}-{m:02}-{d:02}T12:34:56Z"),
                "day {day}"
            );
            d += 1;
            if d > dim(y, m) {
                d = 1;
                m += 1;
                if m > 12 {
                    m = 1;
                    y += 1;
                }
            }
        }
    }

    #[test]
    fn now_is_after_2026() {
        assert!(UtcTime::now().secs > 1_790_000_000);
    }
}
