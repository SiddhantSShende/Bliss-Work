//! UTC instants with Python `datetime.isoformat()` rendering, and the proleptic-Gregorian calendar
//! helpers the renewal rules need (`calendar.monthrange`, `datetime(y, m, d, tzinfo=utc)`).
//!
//! Why this exists: sqlx is built WITHOUT its chrono feature in this workspace and `chrono` is
//! under an open supply-chain decision (D-C1), so billing carries its own tiny UTC type. Database
//! timestamps are expected to arrive as text (`to_char(ts AT TIME ZONE 'UTC', ...)` or `ts::text`)
//! and are parsed with [`UtcTime::parse`].
//!
//! Ports: the `datetime` / `calendar` use in `app/renewal.py`, `app/ledger.py`,
//! `app/reconciliation.py`, and every `.isoformat()` in the DTO mappers.
//! NOT ported: time zones other than UTC (billing is UTC throughout, see renewal.py docstring).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::{SystemTime, UNIX_EPOCH};

const MICROS_PER_SECOND: i64 = 1_000_000;
const MICROS_PER_DAY: i64 = 86_400 * MICROS_PER_SECOND;

/// A UTC instant, microsecond resolution (Postgres `timestamptz` and Python `datetime` precision).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UtcTime {
    micros: i64,
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Civil date for a day count since 1970-01-01.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// `calendar.monthrange(year, month)[1]`.
pub fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if is_leap(year) {
                29
            } else {
                28
            }
        }
    }
}

impl UtcTime {
    pub const fn from_micros(micros: i64) -> Self {
        Self { micros }
    }

    pub fn micros(self) -> i64 {
        self.micros
    }

    pub fn now() -> Self {
        let micros = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX));
        Self { micros }
    }

    /// `datetime(year, month, day, tzinfo=timezone.utc)` (midnight).
    pub fn from_ymd(year: i64, month: u32, day: u32) -> Self {
        Self {
            micros: days_from_civil(year, month, day) * MICROS_PER_DAY,
        }
    }

    pub fn add_days(self, days: i64) -> Self {
        Self {
            micros: self
                .micros
                .saturating_add(days.saturating_mul(MICROS_PER_DAY)),
        }
    }

    pub fn add_micros(self, micros: i64) -> Self {
        Self {
            micros: self.micros.saturating_add(micros),
        }
    }

    /// (year, month, day, hour, minute, second, microsecond)
    pub fn parts(self) -> (i64, u32, u32, u32, u32, u32, u32) {
        let days = self.micros.div_euclid(MICROS_PER_DAY);
        let rem = self.micros.rem_euclid(MICROS_PER_DAY);
        let (y, m, d) = civil_from_days(days);
        let secs = rem / MICROS_PER_SECOND;
        let us = (rem % MICROS_PER_SECOND) as u32;
        (
            y,
            m,
            d,
            (secs / 3600) as u32,
            ((secs % 3600) / 60) as u32,
            (secs % 60) as u32,
            us,
        )
    }

    pub fn year(self) -> i64 {
        self.parts().0
    }

    pub fn month(self) -> u32 {
        self.parts().1
    }

    pub fn day(self) -> u32 {
        self.parts().2
    }

    /// `datetime.date()` as `YYYY-MM-DD`.
    pub fn date_string(self) -> String {
        let (y, m, d, ..) = self.parts();
        format!("{y:04}-{m:02}-{d:02}")
    }

    /// Python `datetime.isoformat()` for an aware UTC value: `YYYY-MM-DDTHH:MM:SS[.ffffff]+00:00`
    /// (the fractional part is omitted when the microsecond is zero).
    pub fn isoformat(self) -> String {
        let (y, mo, d, h, mi, s, us) = self.parts();
        if us == 0 {
            format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}+00:00")
        } else {
            format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{us:06}+00:00")
        }
    }

    /// `isoformat().replace("+00:00", "Z")` (the form some services publish).
    pub fn isoformat_z(self) -> String {
        let iso = self.isoformat();
        iso.strip_suffix("+00:00")
            .map_or(iso.clone(), |head| format!("{head}Z"))
    }

    /// Parse `YYYY-MM-DD[T| ]HH:MM:SS[.f{1,6}][Z|+00|+00:00|+0000]` (UTC only). Postgres
    /// `timestamptz::text` in a UTC session looks like `2026-11-23 01:02:03.123456+00`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (date, rest) = text.split_once(['T', ' '])?;
        let mut dp = date.split('-');
        let year: i64 = dp.next()?.parse().ok()?;
        let month: u32 = dp.next()?.parse().ok()?;
        let day: u32 = dp.next()?.parse().ok()?;
        if dp.next().is_some()
            || !(1..=12).contains(&month)
            || day < 1
            || day > days_in_month(year, month)
        {
            return None;
        }
        let tz_at = rest.find(['Z', '+', '-']);
        let (clock, zone) = match tz_at {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        if !matches!(
            zone,
            "" | "Z" | "+00" | "+00:00" | "+0000" | "-00" | "-00:00"
        ) {
            return None;
        }
        let (hms, frac) = match clock.split_once('.') {
            Some((a, b)) => (a, b),
            None => (clock, ""),
        };
        let mut cp = hms.split(':');
        let h: i64 = cp.next()?.parse().ok()?;
        let mi: i64 = cp.next()?.parse().ok()?;
        let s: i64 = cp.next().unwrap_or("0").parse().ok()?;
        if cp.next().is_some() || h > 23 || mi > 59 || s > 59 || frac.len() > 6 {
            return None;
        }
        let mut us: i64 = 0;
        if !frac.is_empty() {
            if !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            us = frac.parse::<i64>().ok()? * 10_i64.pow(6 - frac.len() as u32);
        }
        let micros = days_from_civil(year, month, day) * MICROS_PER_DAY
            + (h * 3600 + mi * 60 + s) * MICROS_PER_SECOND
            + us;
        Some(Self { micros })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip_and_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(
            civil_from_days(days_from_civil(2026, 11, 23)),
            (2026, 11, 23)
        );
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(2026, 4), 30);
    }

    #[test]
    fn isoformat_matches_python() {
        let t = UtcTime::from_ymd(2026, 12, 1);
        assert_eq!(t.isoformat(), "2026-12-01T00:00:00+00:00");
        let t = t.add_micros(45);
        assert_eq!(t.isoformat(), "2026-12-01T00:00:00.000045+00:00");
        assert_eq!(t.isoformat_z(), "2026-12-01T00:00:00.000045Z");
    }

    #[test]
    fn parse_postgres_and_iso_forms() {
        let want =
            UtcTime::from_ymd(2026, 11, 23).add_micros((3600 + 120 + 3) * 1_000_000 + 123_456);
        for s in [
            "2026-11-23 01:02:03.123456+00",
            "2026-11-23T01:02:03.123456+00:00",
            "2026-11-23T01:02:03.123456Z",
            "2026-11-23 01:02:03.123456",
        ] {
            assert_eq!(UtcTime::parse(s), Some(want), "{s}");
        }
        assert_eq!(UtcTime::parse("2026-02-30T00:00:00Z"), None);
        assert_eq!(UtcTime::parse("2026-11-23T01:02:03+05:30"), None);
        assert_eq!(
            UtcTime::parse("2026-11-23T01:02:03.5Z").map(UtcTime::micros),
            Some(want.micros() - 123_456 + 500_000)
        );
    }

    #[test]
    fn before_the_epoch_formats_correctly() {
        let t = UtcTime::from_micros(-1);
        assert_eq!(t.isoformat(), "1969-12-31T23:59:59.999999+00:00");
    }
}
