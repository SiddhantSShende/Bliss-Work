//! The ONLY module of task-svc that does Rust-side calendar arithmetic.
//!
//! WHY IT EXISTS (owner decision D-C1, chrono policy, still open): the workspace has no date-time crate
//! and none may be added by this service, so every timestamp the service reads or writes goes through
//! PostgreSQL (`to_char`, `CAST(.. AS timestamptz)`, `generate_series`, `date_trunc`, interval maths).
//! The arithmetic below is the small residue that cannot be expressed that way without a database round
//! trip per step, or that must decide a legacy `ValueError`/accept rule BEFORE a value may reach SQL:
//!
//! * proleptic-Gregorian conversions (`days_from_civil`, `civil_from_days`), leap years, month lengths,
//!   Monday-based weekdays;
//! * `date.fromisoformat` and `datetime.fromisoformat` acceptance rules (Python 3.13: extended and basic
//!   formats, ISO week dates), used by the analytics `from`/`to` days and the export bounds;
//! * the recurrence maths of `schedule_worker.py` (`next_occurrence`, `first_occurrence`,
//!   `latest_due_occurrence`): it works on UTC-aware datetimes, so it is pure UTC calendar arithmetic and
//!   needs NO time-zone database (this corrects the D-T1 packet, which lists it as zone-dependent; only
//!   `resolve_deadline` and the `timeZone` name checks are, and those live behind
//!   [`crate::deadline_rules::TimeZoneResolver`]);
//! * wall-clock field arithmetic ([`LocalDateTime`]) that the zone resolver contract is expressed in.
//!
//! D-C1 GOVERNS THIS MODULE: if the owner approves a date-time crate (keep `chrono`, or move to `time` /
//! `jiff`), this file is what gets replaced by it; nothing outside it hand-rolls calendar maths (the
//! `schedules.rs` / `create.rs` pydantic datetime parsers use only the primitives exported here).
//!
//! Instants are `i64` microseconds since the unix epoch (Python `datetime` has microsecond resolution, so
//! nothing is lost); "wall-clock" values are the same count read as if the zone were UTC.
//!
//! STATUS: written without a compiler; never compiled or executed.

pub const MICROS_PER_SECOND: i64 = 1_000_000;
pub const MICROS_PER_DAY: i64 = 86_400 * MICROS_PER_SECOND;

pub fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's `days_from_civil`).
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`]: `(year, month, day)`.
pub fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Python `date.weekday()` of a day number: Monday = 0 .. Sunday = 6 (1970-01-01 was a Thursday).
pub fn weekday_of_days(days: i64) -> i64 {
    (days + 3).rem_euclid(7)
}

/// The day number (days since the epoch) containing `micros`, rounding toward negative infinity.
pub fn day_of_micros(micros: i64) -> i64 {
    micros.div_euclid(MICROS_PER_DAY)
}

/// `(year, month, day)` of the UTC calendar date of `micros`.
pub fn utc_date(micros: i64) -> (i64, i64, i64) {
    civil_from_days(day_of_micros(micros))
}

/// Python `datetime.weekday()` of a UTC instant.
pub fn utc_weekday(micros: i64) -> i64 {
    weekday_of_days(day_of_micros(micros))
}

// ---------------------------------------------------------------------------------------------
// Wall-clock fields
// ---------------------------------------------------------------------------------------------

/// A zone-less calendar date and time of day (Python's naive `datetime`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalDateTime {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub micro: i64,
}

impl LocalDateTime {
    /// `None` when any field is out of range (a calendar date that does not exist included).
    pub fn new(
        year: i64,
        month: i64,
        day: i64,
        hour: i64,
        minute: i64,
        second: i64,
        micro: i64,
    ) -> Option<Self> {
        let valid = (1..=9999).contains(&year)
            && (1..=12).contains(&month)
            && (1..=days_in_month(year, month)).contains(&day)
            && (0..24).contains(&hour)
            && (0..60).contains(&minute)
            && (0..60).contains(&second)
            && (0..1_000_000).contains(&micro);
        valid.then_some(Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
            micro,
        })
    }

    /// Microseconds since the epoch of these fields read as if the zone were UTC.
    pub fn as_naive_micros(&self) -> i64 {
        days_from_civil(self.year, self.month, self.day) * MICROS_PER_DAY
            + ((self.hour * 60 + self.minute) * 60 + self.second) * MICROS_PER_SECOND
            + self.micro
    }

    /// Inverse of [`Self::as_naive_micros`].
    pub fn from_naive_micros(micros: i64) -> Self {
        let (year, month, day) = utc_date(micros);
        let rest = micros.rem_euclid(MICROS_PER_DAY);
        let seconds = rest / MICROS_PER_SECOND;
        Self {
            year,
            month,
            day,
            hour: seconds / 3600,
            minute: seconds % 3600 / 60,
            second: seconds % 60,
            micro: rest % MICROS_PER_SECOND,
        }
    }

    /// `local + timedelta(days=n)`: calendar days on the wall clock (the time of day is kept).
    pub fn add_days(&self, days: i64) -> Self {
        Self::from_naive_micros(self.as_naive_micros() + days * MICROS_PER_DAY)
    }

    /// The same date with another time of day (`datetime.combine(date, time)`).
    pub fn with_time(&self, hour: i64, minute: i64) -> Self {
        Self {
            hour,
            minute,
            second: 0,
            micro: 0,
            ..*self
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Python `fromisoformat`
// ---------------------------------------------------------------------------------------------

fn digits(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

/// Number of ISO weeks (52 or 53) of `year`.
fn iso_weeks_in_year(year: i64) -> i64 {
    let jan1 = weekday_of_days(days_from_civil(year, 1, 1));
    if jan1 == 3 || (jan1 == 2 && is_leap(year)) {
        53
    } else {
        52
    }
}

/// Day number of an ISO week date (`year`, week 1..=53, day 1..=7 Monday-based), or `None`.
fn iso_week_to_days(year: i64, week: i64, day: i64) -> Option<i64> {
    if !(1..=9999).contains(&year)
        || !(1..=iso_weeks_in_year(year)).contains(&week)
        || !(1..=7).contains(&day)
    {
        return None;
    }
    let jan4 = days_from_civil(year, 1, 4);
    let week1_monday = jan4 - weekday_of_days(jan4);
    Some(week1_monday + (week - 1) * 7 + (day - 1))
}

/// The date part of `date.fromisoformat` (Python 3.13): `YYYY-MM-DD`, `YYYYMMDD`, `YYYY-Www[-D]`,
/// `YYYYWww[D]`. Returns `(year, month, day)`; any other text, and any impossible date, is `None`.
pub fn parse_iso_date_prefix(bytes: &[u8]) -> Option<(i64, i64, i64)> {
    let from_days = |days: i64| {
        let (y, m, d) = civil_from_days(days);
        (1..=9999).contains(&y).then_some((y, m, d))
    };
    let ymd = |y: i64, m: i64, d: i64| {
        ((1..=9999).contains(&y) && (1..=12).contains(&m) && (1..=days_in_month(y, m)).contains(&d))
            .then_some((y, m, d))
    };
    let week_date = |year: &[u8], week: &[u8], day: Option<&[u8]>| {
        let day = match day {
            Some(d) => digits(d)?,
            None => 1,
        };
        from_days(iso_week_to_days(digits(year)?, digits(week)?, day)?)
    };
    match bytes {
        // 2026-02-28
        [_, _, _, _, b'-', _, _, b'-', _, _] => ymd(
            digits(&bytes[0..4])?,
            digits(&bytes[5..7])?,
            digits(&bytes[8..10])?,
        ),
        // 2026-W05-3
        [_, _, _, _, b'-', b'W', _, _, b'-', _] => {
            week_date(&bytes[0..4], &bytes[6..8], Some(&bytes[9..10]))
        }
        // 2026-W05
        [_, _, _, _, b'-', b'W', _, _] => week_date(&bytes[0..4], &bytes[6..8], None),
        // 2026W053
        [_, _, _, _, b'W', _, _, _] => week_date(&bytes[0..4], &bytes[5..7], Some(&bytes[7..8])),
        // 2026W05
        [_, _, _, _, b'W', _, _] => week_date(&bytes[0..4], &bytes[5..7], None),
        // 20260228
        [_, _, _, _, _, _, _, _] => ymd(
            digits(&bytes[0..4])?,
            digits(&bytes[4..6])?,
            digits(&bytes[6..8])?,
        ),
        _ => None,
    }
}

/// `date.fromisoformat(value)` as the analytics overview uses it: the whole string must be one of the
/// accepted forms. Returns `(year, month, day)`.
pub fn parse_iso_date(value: &str) -> Option<(i64, i64, i64)> {
    if !value.is_ascii() {
        return None;
    }
    parse_iso_date_prefix(value.as_bytes())
}

/// `YYYY-MM-DD`, the text PostgreSQL parses to exactly that date.
pub fn format_date(year: i64, month: i64, day: i64) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

/// A parsed `datetime.fromisoformat` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IsoDateTime {
    pub local: LocalDateTime,
    /// Seconds east of UTC; `None` for a naive datetime.
    pub offset_seconds: Option<i64>,
}

impl IsoDateTime {
    /// The UTC instant. A naive value is read as UTC (the legacy service ran with the container's UTC
    /// local zone, which is how asyncpg encoded a naive `datetime` for a `timestamptz` parameter).
    pub fn instant_micros(&self) -> i64 {
        self.local.as_naive_micros() - self.offset_seconds.unwrap_or(0) * MICROS_PER_SECOND
    }

    /// Text PostgreSQL parses to this instant: `YYYY-MM-DD HH:MM:SS.ffffff+00:00` (always UTC).
    pub fn canonical_utc(&self) -> String {
        micros_to_utc_text(self.instant_micros())
    }
}

/// `YYYY-MM-DD HH:MM:SS.ffffff+00:00` for an instant.
pub fn micros_to_utc_text(micros: i64) -> String {
    let l = LocalDateTime::from_naive_micros(micros);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:06}+00:00",
        l.year, l.month, l.day, l.hour, l.minute, l.second, l.micro
    )
}

fn parse_time_part(bytes: &[u8]) -> Option<(i64, i64, i64, i64)> {
    // HH[:MM[:SS[.f]]] or the basic HH[MM[SS[.f]]]; fraction separator '.' or ','.
    let (main, fraction) = match bytes.iter().position(|b| matches!(b, b'.' | b',')) {
        Some(at) => (&bytes[..at], Some(&bytes[at + 1..])),
        None => (bytes, None),
    };
    let extended = main.contains(&b':');
    let parts: Vec<&[u8]> = if extended {
        main.split(|b| *b == b':').collect()
    } else {
        match main.len() {
            2 => vec![&main[0..2]],
            4 => vec![&main[0..2], &main[2..4]],
            6 => vec![&main[0..2], &main[2..4], &main[4..6]],
            _ => return None,
        }
    };
    if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| p.len() != 2) {
        return None;
    }
    let hour = digits(parts[0])?;
    let minute = parts.get(1).map_or(Some(0), |p| digits(p))?;
    let second = parts.get(2).map_or(Some(0), |p| digits(p))?;
    let micro = match fraction {
        None => 0,
        Some(f) => {
            if f.is_empty() || !f.iter().all(u8::is_ascii_digit) || parts.len() != 3 {
                return None;
            }
            let mut head = f[..f.len().min(6)].to_vec();
            while head.len() < 6 {
                head.push(b'0');
            }
            digits(&head)?
        }
    };
    Some((hour, minute, second, micro))
}

fn parse_offset(bytes: &[u8]) -> Option<i64> {
    let sign = match bytes.first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let rest = &bytes[1..];
    let (main, fraction) = match rest.iter().position(|b| matches!(b, b'.' | b',')) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    let (h, m, s) = if main.contains(&b':') {
        let parts: Vec<&[u8]> = main.split(|b| *b == b':').collect();
        if parts.len() > 3 || parts.iter().any(|p| p.len() != 2) {
            return None;
        }
        (
            digits(parts[0])?,
            parts.get(1).map_or(Some(0), |p| digits(p))?,
            parts.get(2).map_or(Some(0), |p| digits(p))?,
        )
    } else {
        match main.len() {
            2 => (digits(main)?, 0, 0),
            4 => (digits(&main[0..2])?, digits(&main[2..4])?, 0),
            6 => (
                digits(&main[0..2])?,
                digits(&main[2..4])?,
                digits(&main[4..6])?,
            ),
            _ => return None,
        }
    };
    if let Some(f) = fraction {
        // Sub-second offsets are legal in Python but meaningless here; accept and drop them.
        if f.is_empty() || !f.iter().all(u8::is_ascii_digit) {
            return None;
        }
    }
    if h > 23 || m > 59 || s > 59 {
        return None;
    }
    Some(sign * (h * 3600 + m * 60 + s))
}

/// `datetime.fromisoformat(value)` (Python 3.13 rules): a date in any form of [`parse_iso_date`], then
/// optionally ONE separator character and a time `HH[:MM[:SS[.f]]]` (basic form allowed), then optionally
/// `Z` or `±HH[:MM[:SS]]`. A bare date is midnight. Hour 24 is refused. Returns `None` for anything
/// else. Known approximation: Python's C parser is the reference; fraction digits beyond 6 are
/// truncated as it does.
pub fn parse_iso_datetime(value: &str) -> Option<IsoDateTime> {
    if !value.is_ascii() {
        return None;
    }
    let bytes = value.as_bytes();
    // The date part is the longest prefix that parses; try the lengths Python's grammar allows.
    let (date_len, (year, month, day)) = [10usize, 8, 7]
        .into_iter()
        .filter(|len| bytes.len() >= *len)
        .find_map(|len| {
            // A basic or week-form date followed by more text is only a date when the rest begins with
            // a separator; the extended date must be followed by a separator too.
            let parsed = parse_iso_date_prefix(&bytes[..len])?;
            (bytes.len() == len || !bytes[len].is_ascii_digit()).then_some((len, parsed))
        })?;
    let rest = &bytes[date_len..];
    if rest.is_empty() {
        let local = LocalDateTime::new(year, month, day, 0, 0, 0, 0)?;
        return Some(IsoDateTime {
            local,
            offset_seconds: None,
        });
    }
    // One separator character, any non-digit.
    let time_and_zone = &rest[1..];
    let zone_at = time_and_zone
        .iter()
        .position(|b| matches!(b, b'+' | b'-' | b'Z' | b'z'));
    let (time_bytes, zone_bytes) = match zone_at {
        Some(at) => (&time_and_zone[..at], Some(&time_and_zone[at..])),
        None => (time_and_zone, None),
    };
    let (hour, minute, second, micro) = parse_time_part(time_bytes)?;
    let offset_seconds = match zone_bytes {
        None => None,
        Some([b'Z' | b'z']) => Some(0),
        Some(z) => Some(parse_offset(z)?),
    };
    let local = LocalDateTime::new(year, month, day, hour, minute, second, micro)?;
    Some(IsoDateTime {
        local,
        offset_seconds,
    })
}

// ---------------------------------------------------------------------------------------------
// Recurrence (schedule_worker.py), UTC calendar arithmetic
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frequency {
    Daily,
    Weekly,
    Monthly,
}

impl Frequency {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "DAILY" => Some(Self::Daily),
            "WEEKLY" => Some(Self::Weekly),
            "MONTHLY" => Some(Self::Monthly),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonthlyRule {
    DayOfMonth,
    WeekdayPattern,
}

impl MonthlyRule {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "DAY_OF_MONTH" => Some(Self::DayOfMonth),
            "WEEKDAY_PATTERN" => Some(Self::WeekdayPattern),
            _ => None,
        }
    }
}

/// The recurrence columns of a `task_schedules` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recurrence {
    pub start_at: i64,
    pub frequency: Frequency,
    pub interval: i64,
    pub weekdays: Vec<i64>,
    pub monthly_rule: Option<MonthlyRule>,
    pub monthly_day: Option<i64>,
    pub monthly_ordinal: Option<i64>,
    pub monthly_weekday: Option<i64>,
}

/// `_month_add`: `(year, month)` that is `months` after the month of `micros`.
fn month_add(micros: i64, months: i64) -> (i64, i64) {
    let (year, month, _) = utc_date(micros);
    let index = year * 12 + month - 1 + months;
    (index.div_euclid(12), index.rem_euclid(12) + 1)
}

/// `value.replace(year=, month=, day=)`: same time of day, `None` for a year outside 1..=9999 (Python
/// raises there; the worker would park the schedule, `None` ends the search instead).
fn replace_date(micros: i64, year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=9999).contains(&year) {
        return None;
    }
    Some(days_from_civil(year, month, day) * MICROS_PER_DAY + micros.rem_euclid(MICROS_PER_DAY))
}

/// `_monthly_day`.
fn monthly_day(current: i64, day: i64, months: i64) -> Option<i64> {
    let (year, month) = month_add(current, months);
    if day > days_in_month(year, month) {
        return None;
    }
    replace_date(current, year, month, day)
}

/// `_monthly_weekday`.
fn monthly_weekday(current: i64, ordinal: i64, weekday: i64, months: i64) -> Option<i64> {
    let (year, month) = month_add(current, months);
    let first_days = days_from_civil(year, month, 1);
    let delta = (weekday - weekday_of_days(first_days)).rem_euclid(7);
    let day = 1 + delta + (ordinal - 1) * 7;
    if day > days_in_month(year, month) {
        return None;
    }
    replace_date(current, year, month, day)
}

fn monthly_candidate(rule: &Recurrence, current: i64, months: i64) -> Option<i64> {
    match (
        rule.monthly_rule,
        rule.monthly_day,
        rule.monthly_ordinal,
        rule.monthly_weekday,
    ) {
        (Some(MonthlyRule::DayOfMonth), Some(day), _, _) => monthly_day(current, day, months),
        (Some(MonthlyRule::WeekdayPattern), _, Some(ordinal), Some(weekday)) => {
            monthly_weekday(current, ordinal, weekday, months)
        }
        _ => None,
    }
}

/// `next_occurrence`: the occurrence after `current`, or `None` when the rule has none (the series ends).
pub fn next_occurrence(current: i64, rule: &Recurrence) -> Option<i64> {
    match rule.frequency {
        Frequency::Daily => Some(current + rule.interval * MICROS_PER_DAY),
        Frequency::Monthly => {
            let mut months = rule.interval;
            while months <= rule.interval * 1200 {
                if let Some(candidate) = monthly_candidate(rule, current, months)
                    && candidate > current
                {
                    return Some(candidate);
                }
                months += rule.interval;
            }
            None
        }
        Frequency::Weekly => {
            // Weekly rules are anchored to the week containing the original start.
            let start_day = day_of_micros(rule.start_at);
            let anchor_monday = start_day - weekday_of_days(start_day);
            for day_offset in 1..7 * (rule.interval * 1200 + 1) {
                let candidate = current + day_offset * MICROS_PER_DAY;
                let candidate_day = day_of_micros(candidate);
                let week_delta = (candidate_day - anchor_monday).div_euclid(7);
                if week_delta >= 0
                    && week_delta % rule.interval == 0
                    && rule.weekdays.contains(&weekday_of_days(candidate_day))
                {
                    return Some(candidate);
                }
            }
            None
        }
    }
}

/// `first_occurrence`: the first real occurrence at or after the series start.
pub fn first_occurrence(rule: &Recurrence) -> Option<i64> {
    let start = rule.start_at;
    match rule.frequency {
        Frequency::Weekly => (0..7)
            .map(|offset| start + offset * MICROS_PER_DAY)
            .find(|candidate| rule.weekdays.contains(&utc_weekday(*candidate))),
        Frequency::Monthly => {
            let (_, _, start_day) = utc_date(start);
            if rule.monthly_rule == Some(MonthlyRule::DayOfMonth)
                && rule.monthly_day == Some(start_day)
            {
                return Some(start);
            }
            if rule.monthly_rule == Some(MonthlyRule::WeekdayPattern)
                && let (Some(ordinal), Some(weekday)) = (rule.monthly_ordinal, rule.monthly_weekday)
                && let Some(this_month) = monthly_weekday(start, ordinal, weekday, 0)
                && this_month >= start
            {
                return Some(this_month);
            }
            monthly_candidate(rule, start, 1)
        }
        Frequency::Daily => Some(start),
    }
}

/// `_latest_due_occurrence`: the latest occurrence not after `now` (starting from `current`) and its
/// successor, skipping any backlog.
pub fn latest_due_occurrence(current: i64, now: i64, rule: &Recurrence) -> (i64, Option<i64>) {
    let mut latest = current;
    let mut following = next_occurrence(latest, rule);
    while let Some(next) = following
        && next <= now
    {
        latest = next;
        following = next_occurrence(latest, rule);
    }
    (latest, following)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i64, m: i64, d: i64, h: i64, min: i64) -> i64 {
        LocalDateTime::new(y, m, d, h, min, 0, 0)
            .unwrap()
            .as_naive_micros()
    }

    fn rule(frequency: Frequency, start_at: i64) -> Recurrence {
        Recurrence {
            start_at,
            frequency,
            interval: 1,
            weekdays: vec![],
            monthly_rule: None,
            monthly_day: None,
            monthly_ordinal: None,
            monthly_weekday: None,
        }
    }

    #[test]
    fn epoch_conversions_round_trip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        for days in [-800_000, -1, 0, 1, 11_017, 19_000, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        // 2024-01-01 was a Monday, 1970-01-01 a Thursday.
        assert_eq!(weekday_of_days(19_723), 0);
        assert_eq!(weekday_of_days(0), 3);
        assert_eq!(weekday_of_days(-1), 2);
    }

    #[test]
    fn leap_years_and_month_lengths() {
        assert!(is_leap(2024) && is_leap(2000) && !is_leap(1900) && !is_leap(2023));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2023, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(days_in_month(2026, 12), 31);
    }

    #[test]
    fn local_datetime_arithmetic_keeps_wall_clock() {
        let l = LocalDateTime::new(2026, 3, 8, 2, 30, 0, 5).unwrap();
        assert_eq!(
            l.add_days(1),
            LocalDateTime::new(2026, 3, 9, 2, 30, 0, 5).unwrap()
        );
        assert_eq!(
            l.add_days(-8),
            LocalDateTime::new(2026, 2, 28, 2, 30, 0, 5).unwrap()
        );
        assert_eq!(LocalDateTime::from_naive_micros(l.as_naive_micros()), l);
        assert_eq!(
            l.with_time(17, 0),
            LocalDateTime::new(2026, 3, 8, 17, 0, 0, 0).unwrap()
        );
        assert!(LocalDateTime::new(2026, 2, 29, 0, 0, 0, 0).is_none());
        assert!(LocalDateTime::new(2026, 1, 1, 24, 0, 0, 0).is_none());
    }

    #[test]
    fn date_from_isoformat_forms() {
        assert_eq!(parse_iso_date("2026-02-28"), Some((2026, 2, 28)));
        assert_eq!(parse_iso_date("20260228"), Some((2026, 2, 28)));
        assert_eq!(parse_iso_date("2026-02-29"), None);
        assert_eq!(parse_iso_date("2024-02-29"), Some((2024, 2, 29)));
        assert_eq!(parse_iso_date("0000-01-01"), None);
        assert_eq!(parse_iso_date("2026-1-1"), None);
        assert_eq!(parse_iso_date(" 2026-01-01"), None);
        assert_eq!(parse_iso_date("2026-01-01T00:00"), None);
        assert_eq!(parse_iso_date("2026/01/01"), None);
        // ISO weeks: 2026-W01 starts Monday 2025-12-29; 2026-W05-3 is Wednesday 2026-01-28.
        assert_eq!(parse_iso_date("2026-W01"), Some((2025, 12, 29)));
        assert_eq!(parse_iso_date("2026W01"), Some((2025, 12, 29)));
        assert_eq!(parse_iso_date("2026-W05-3"), Some((2026, 1, 28)));
        assert_eq!(parse_iso_date("2026W053"), Some((2026, 1, 28)));
        // 2026 has 53 ISO weeks (1 January 2026 is a Thursday); 2025 has 52.
        assert_eq!(parse_iso_date("2026-W53"), Some((2026, 12, 28)));
        assert_eq!(parse_iso_date("2025-W53"), None);
        assert_eq!(parse_iso_date("2026-W00"), None);
        assert_eq!(parse_iso_date("2026-W05-8"), None);
    }

    #[test]
    fn datetime_from_isoformat_forms() {
        let p = |s: &str| parse_iso_datetime(s);
        let utc = p("2026-11-20T06:03:22Z").unwrap();
        assert_eq!(utc.offset_seconds, Some(0));
        assert_eq!(utc.canonical_utc(), "2026-11-20 06:03:22.000000+00:00");
        assert_eq!(
            p("2026-11-20T06:03:22+05:30").unwrap().canonical_utc(),
            "2026-11-20 00:33:22.000000+00:00"
        );
        assert_eq!(
            p("2026-11-20 06:03:22.5-0800").unwrap().canonical_utc(),
            "2026-11-20 14:03:22.500000+00:00"
        );
        assert_eq!(p("2026-11-20").unwrap().offset_seconds, None);
        assert_eq!(
            p("2026-11-20").unwrap().canonical_utc(),
            "2026-11-20 00:00:00.000000+00:00"
        );
        assert_eq!(p("2026-11-20T06").unwrap().local.hour, 6);
        assert_eq!(p("2026-11-20T0603").unwrap().local.minute, 3);
        assert_eq!(p("20261120T060322").unwrap().local.second, 22);
        assert_eq!(
            p("2026-11-20T06:03:22.1234567").unwrap().local.micro,
            123_456
        );
        assert_eq!(
            p("2026-11-20T06:03:22+00:00:30").unwrap().offset_seconds,
            Some(30)
        );
        for bad in [
            "",
            "x",
            "2026-11-20T",
            "2026-11-20T24:00",
            "2026-11-20T06:60",
            "2026-02-30T00:00",
            "2026-11-20T06:03:22+24:00",
            "2026-11-20T06:03:22.",
        ] {
            assert!(p(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn daily_and_first_occurrence() {
        let start = at(2026, 12, 1, 9, 30);
        let mut daily = rule(Frequency::Daily, start);
        daily.interval = 3;
        assert_eq!(first_occurrence(&daily), Some(start));
        assert_eq!(next_occurrence(start, &daily), Some(at(2026, 12, 4, 9, 30)));
    }

    #[test]
    fn weekly_rule_is_anchored_to_the_start_week() {
        // 2026-12-02 is a Wednesday. Mon+Wed every 2nd week.
        let start = at(2026, 12, 2, 8, 0);
        let mut weekly = rule(Frequency::Weekly, start);
        weekly.weekdays = vec![0, 2];
        weekly.interval = 2;
        assert_eq!(first_occurrence(&weekly), Some(start));
        // Next: Monday of the NEXT matching week = week_delta 2 => Mon 2026-12-14.
        assert_eq!(
            next_occurrence(start, &weekly),
            Some(at(2026, 12, 14, 8, 0))
        );
        assert_eq!(
            next_occurrence(at(2026, 12, 14, 8, 0), &weekly),
            Some(at(2026, 12, 16, 8, 0))
        );
        // First occurrence rolls forward to the first allowed weekday.
        let mut friday_only = rule(Frequency::Weekly, start);
        friday_only.weekdays = vec![4];
        assert_eq!(first_occurrence(&friday_only), Some(at(2026, 12, 4, 8, 0)));
    }

    #[test]
    fn monthly_day_of_month_skips_short_months() {
        let start = at(2026, 1, 31, 7, 0);
        let mut monthly = rule(Frequency::Monthly, start);
        monthly.monthly_rule = Some(MonthlyRule::DayOfMonth);
        monthly.monthly_day = Some(31);
        assert_eq!(first_occurrence(&monthly), Some(start));
        // February has no 31st: the next real 31st is in March.
        assert_eq!(
            next_occurrence(start, &monthly),
            Some(at(2026, 3, 31, 7, 0))
        );
        // A different day than the start's day starts NEXT month (legacy `_monthly_day(start, day, 1)`).
        monthly.monthly_day = Some(15);
        assert_eq!(first_occurrence(&monthly), Some(at(2026, 2, 15, 7, 0)));
        // Interval 2 steps whole two-month hops, wrapping the year.
        monthly.interval = 2;
        monthly.monthly_day = Some(15);
        assert_eq!(
            next_occurrence(at(2026, 11, 15, 7, 0), &monthly),
            Some(at(2027, 1, 15, 7, 0))
        );
    }

    #[test]
    fn monthly_weekday_pattern() {
        // Second Tuesday of each month. 2026-12-08 is the second Tuesday of December 2026.
        let start = at(2026, 12, 1, 12, 0);
        let mut monthly = rule(Frequency::Monthly, start);
        monthly.monthly_rule = Some(MonthlyRule::WeekdayPattern);
        monthly.monthly_ordinal = Some(2);
        monthly.monthly_weekday = Some(1);
        assert_eq!(first_occurrence(&monthly), Some(at(2026, 12, 8, 12, 0)));
        assert_eq!(
            next_occurrence(at(2026, 12, 8, 12, 0), &monthly),
            Some(at(2027, 1, 12, 12, 0))
        );
        // A fifth Friday that a month does not have is skipped: 5th Friday exists in 2026-10 (30th) only.
        monthly.monthly_ordinal = Some(5);
        monthly.monthly_weekday = Some(4);
        assert_eq!(
            next_occurrence(at(2026, 10, 30, 12, 0), &monthly),
            Some(at(2027, 1, 29, 12, 0))
        );
    }

    #[test]
    fn backlog_is_skipped_to_the_latest_due_occurrence() {
        let start = at(2026, 12, 1, 9, 0);
        let daily = rule(Frequency::Daily, start);
        let now = at(2026, 12, 10, 9, 30);
        let (latest, following) = latest_due_occurrence(start, now, &daily);
        assert_eq!(latest, at(2026, 12, 10, 9, 0));
        assert_eq!(following, Some(at(2026, 12, 11, 9, 0)));
        // Nothing newer than the current one is due.
        assert_eq!(
            latest_due_occurrence(start, start, &daily),
            (start, Some(at(2026, 12, 2, 9, 0)))
        );
    }
}
