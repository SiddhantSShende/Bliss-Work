//! UTC calendar arithmetic on epoch microseconds (the workspace has no date-time crate, D-C1).
//!
//! Only what the complimentary-grant CLI and the billing-sync job need, exactly as Python renders it:
//! [`iso_from_micros`] is `datetime.isoformat()` of a UTC-aware datetime (fraction only when non-zero) and
//! [`add_years_micros`] is `complimentary.add_years` (`dt.replace(year=dt.year + n)`, falling back to day 28 for 29 February).

const MICROS: i64 = 1_000_000;
const DAY_MICROS: i64 = 86_400 * MICROS;

/// Days since 1970-01-01 of a proleptic Gregorian civil date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let (yy, mm) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * mm + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date `(year, month, day)` of a day count since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Epoch microseconds of a UTC civil instant.
pub fn micros_from_civil(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64, us: i64) -> i64 {
    days_from_civil(y, mo, d) * DAY_MICROS + (h * 3_600 + mi * 60 + s) * MICROS + us
}

/// Python `datetime.isoformat()` of a UTC-aware datetime: `2026-11-23T09:00:00+00:00`, `.ffffff` only when non-zero.
pub fn iso_from_micros(us: i64) -> String {
    let days = us.div_euclid(DAY_MICROS);
    let rem = us.rem_euclid(DAY_MICROS);
    let (y, m, d) = civil_from_days(days);
    let secs = rem / MICROS;
    let frac = rem % MICROS;
    let mut out = format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        secs / 3_600,
        secs % 3_600 / 60,
        secs % 60
    );
    if frac != 0 {
        out.push_str(&format!(".{frac:06}"));
    }
    out.push_str("+00:00");
    out
}

/// `complimentary.add_years`: the same calendar instant `years` later; 29 February maps to 28 February.
pub fn add_years_micros(us: i64, years: i64) -> i64 {
    let days = us.div_euclid(DAY_MICROS);
    let rem = us.rem_euclid(DAY_MICROS);
    let (y, m, d) = civil_from_days(days);
    let ty = y + years;
    let leap = |yy: i64| (yy % 4 == 0 && yy % 100 != 0) || yy % 400 == 0;
    let day = if m == 2 && d == 29 && !leap(ty) {
        28
    } else {
        d
    };
    days_from_civil(ty, m, day) * DAY_MICROS + rem
}

/// The wall clock as epoch microseconds (log timestamps only; business rules use the database clock).
pub fn now_micros() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip_and_known_epochs() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        for days in [-1, 11_016, 19_000, 20_000, 47_482] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        // 2026-11-23T09:00:00Z (the production grant instant) and 2000-03-01.
        assert_eq!(
            micros_from_civil(2026, 11, 23, 9, 0, 0, 0),
            1_795_424_400 * 1_000_000
        );
        assert_eq!(
            micros_from_civil(2000, 3, 1, 0, 0, 0, 0),
            951_868_800 * 1_000_000
        );
    }

    #[test]
    fn isoformat_matches_python() {
        let t = micros_from_civil(2026, 11, 23, 9, 0, 0, 0);
        assert_eq!(iso_from_micros(t), "2026-11-23T09:00:00+00:00");
        assert_eq!(
            iso_from_micros(t + 123_456),
            "2026-11-23T09:00:00.123456+00:00"
        );
        assert_eq!(iso_from_micros(t + 5), "2026-11-23T09:00:00.000005+00:00");
        assert_eq!(iso_from_micros(0), "1970-01-01T00:00:00+00:00");
        assert_eq!(
            iso_from_micros(micros_from_civil(2027, 11, 23, 23, 59, 59, 999_999)),
            "2027-11-23T23:59:59.999999+00:00"
        );
    }

    #[test]
    fn add_years_keeps_the_calendar_instant_and_maps_29_february_to_28() {
        let n = micros_from_civil(2026, 11, 23, 9, 0, 0, 0);
        assert_eq!(
            iso_from_micros(add_years_micros(n, 1)),
            "2027-11-23T09:00:00+00:00"
        );
        assert_eq!(
            iso_from_micros(add_years_micros(n, 10)),
            "2036-11-23T09:00:00+00:00"
        );
        let leap = micros_from_civil(2024, 2, 29, 12, 30, 0, 7);
        assert_eq!(
            iso_from_micros(add_years_micros(leap, 1)),
            "2025-02-28T12:30:00.000007+00:00"
        );
        assert_eq!(
            iso_from_micros(add_years_micros(leap, 4)),
            "2028-02-29T12:30:00.000007+00:00"
        );
        // 2100 is not a leap year, 2000 is.
        let l2096 = micros_from_civil(2096, 2, 29, 0, 0, 0, 0);
        assert_eq!(
            iso_from_micros(add_years_micros(l2096, 4)),
            "2100-02-28T00:00:00+00:00"
        );
        assert_eq!(
            iso_from_micros(add_years_micros(
                micros_from_civil(1996, 2, 29, 0, 0, 0, 0),
                4
            )),
            "2000-02-29T00:00:00+00:00"
        );
    }
}
