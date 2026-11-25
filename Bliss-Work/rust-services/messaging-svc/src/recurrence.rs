//! Meeting recurrence (`internal/recurrence/recurrence.go` and `store/meeting_series_plan.go`) behind a time-zone boundary.
//!
//! The Go engine is NOT UTC-only: an occurrence is "the anchor's wall-clock hour:minute on the matching LOCAL date of an IANA zone"
//! (`time.Date(.., q.s.Loc)`), so every `After`/`Allows` step needs zone rules. This crate has no date-time or time-zone crate
//! (owner decision D-C1 / D-T1 are open), so the engine is written against [`TimeZoneResolver`], exactly the contract task-svc's
//! `deadline_rules.rs` isolates:
//! * `is_known_zone(name)`: a valid IANA key;
//! * `to_local(zone, instant)`: the wall clock in the zone at an instant;
//! * `to_utc(zone, local)`: the instant of a wall clock, `fold = 0` (a nonexistent time resolves FORWARD by the gap, an ambiguous one
//!   to its FIRST occurrence). Go's `time.Date` documents the gap/overlap choice as "not guaranteed"; its implementation agrees for the
//!   gap and (to be verified against a differential run) for the overlap.
//!
//! [`UnconfiguredResolver`] answers `Unavailable` to everything: no UTC or fixed-offset stand-in is used, so nothing recurring is created,
//! edited or extended until the owner picks a resolver (one new `impl` plus one line in `main.rs`).
//!
//! The calendar-only maths (civil dates, weekdays, month lengths, `AddDate`) is pure and needs no zone: it is implemented here with the
//! proleptic-Gregorian helpers below, the same approach as task-svc's `calendar.rs`.
//!
//! Instants are `i64` microseconds since the epoch.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashSet;

pub const DAILY: &str = "DAILY";
pub const WEEKLY: &str = "WEEKLY";
pub const MONTHLY: &str = "MONTHLY";
pub const END_NEVER: &str = "NO_END";
pub const END_ON_DATE: &str = "ON_DATE";
pub const END_AFTER_COUNT: &str = "AFTER_OCCURRENCES";
pub const MAX_INTERVAL: i64 = 99;
pub const MAX_OCCURRENCES: i64 = 999;
const MAX_END_YEARS: i64 = 10;
const MAX_MONTHLY_SCAN: usize = 600;
const MAX_ZONE_NAME_LEN: usize = 64;
const MICROS_PER_MINUTE: i64 = 60_000_000;
const MICROS_PER_DAY: i64 = 86_400 * 1_000_000;

/// Why a zone question could not be answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ZoneError {
    #[error("no time-zone resolver is configured (owner decision D-T1)")]
    Unavailable,
}

/// A wall clock (no zone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
}

/// IANA zone / DST resolution, isolated for the open owner decision (see the module doc).
pub trait TimeZoneResolver: Send + Sync {
    /// `false` for [`UnconfiguredResolver`]: callers that would only produce a stream of errors (the series top-up sweep) skip instead.
    fn is_configured(&self) -> bool {
        true
    }
    fn is_known_zone(&self, zone: &str) -> Result<bool, ZoneError>;
    fn to_local(&self, zone: &str, instant_micros: i64) -> Result<LocalDateTime, ZoneError>;
    fn to_utc(&self, zone: &str, local: &LocalDateTime) -> Result<i64, ZoneError>;
}

/// The resolver until the decision is made: everything is `Unavailable`.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnconfiguredResolver;

impl TimeZoneResolver for UnconfiguredResolver {
    fn is_configured(&self) -> bool {
        false
    }
    fn is_known_zone(&self, _zone: &str) -> Result<bool, ZoneError> {
        Err(ZoneError::Unavailable)
    }
    fn to_local(&self, _zone: &str, _instant_micros: i64) -> Result<LocalDateTime, ZoneError> {
        Err(ZoneError::Unavailable)
    }
    fn to_utc(&self, _zone: &str, _local: &LocalDateTime) -> Result<i64, ZoneError> {
        Err(ZoneError::Unavailable)
    }
}

/// `recurrence.ErrInvalid` (its text is `invalid recurrence: <detail>`) or an unavailable resolver.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecurrenceError {
    #[error("invalid recurrence: {0}")]
    Invalid(String),
    #[error(transparent)]
    Zone(#[from] ZoneError),
}

fn invalid<T>(detail: impl Into<String>) -> Result<T, RecurrenceError> {
    Err(RecurrenceError::Invalid(detail.into()))
}

/// `Rule`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rule {
    pub frequency: String,
    pub interval: i64,
    pub weekdays: Vec<i64>,
    pub end_condition: String,
    pub end_date: String,
    pub occurrence_count: i64,
}

// ───────────────────────────── calendar primitives (no zone) ─────────────────────────────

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

/// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(year, month, day)` of a day count (inverse of [`days_from_civil`]).
pub fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Monday = 0 ... Sunday = 6 (`weekdayIndex`).
fn weekday_index(days: i64) -> i64 {
    // 1970-01-01 was a Thursday (3).
    (days + 3).rem_euclid(7)
}

/// `roundUp`.
fn round_up(n: i64, step: i64) -> i64 {
    if n <= 0 {
        0
    } else {
        (n + step - 1) / step * step
    }
}

/// `addMonths` over a (year, month) pair.
fn add_months(year: i64, month: i64, k: i64) -> (i64, i64) {
    let index = year * 12 + month - 1 + k;
    (index.div_euclid(12), index.rem_euclid(12) + 1)
}

/// Parse `2006-01-02` strictly (four-digit year, real calendar date) into a day count.
pub fn parse_date(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let part = |range: std::ops::Range<usize>| -> Option<i64> {
        let s = &text[range];
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())
            .flatten()
    };
    let (year, month, day) = (part(0..4)?, part(5..7)?, part(8..10)?);
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

fn format_date(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// `AddDate(years, 0, 0)` on a civil date: Go normalises an impossible day (Feb 29 in a common year) into the next month.
fn add_years(year: i64, month: i64, day: i64, years: i64) -> i64 {
    let y = year + years;
    let overflow = (day - days_in_month(y, month)).max(0);
    days_from_civil(y, month, day - overflow) + overflow
}

// ───────────────────────────── the schedule ─────────────────────────────

/// `Schedule`: a validated rule, its zone and the minute-truncated first start.
pub struct Schedule<'r> {
    pub rule: Rule,
    pub zone: String,
    pub anchor: i64,
    resolver: &'r dyn TimeZoneResolver,
}

/// `LoadLocation`.
fn load_zone(resolver: &dyn TimeZoneResolver, name: &str) -> Result<(), RecurrenceError> {
    if name.is_empty() || name.len() > MAX_ZONE_NAME_LEN || name == "Local" {
        return invalid("timeZone must be an IANA zone name such as Europe/Berlin");
    }
    if !resolver.is_known_zone(name)? {
        return invalid(format!("unknown timeZone {name:?}"));
    }
    Ok(())
}

impl<'r> Schedule<'r> {
    /// `recurrence.New`: validates the rule and zone and proves at least one occurrence exists.
    pub fn new(
        resolver: &'r dyn TimeZoneResolver,
        rule: Rule,
        first_start_micros: i64,
        zone: &str,
    ) -> Result<Self, RecurrenceError> {
        load_zone(resolver, zone)?;
        let anchor = first_start_micros - first_start_micros.rem_euclid(MICROS_PER_MINUTE);
        let mut schedule = Self {
            rule,
            zone: zone.to_owned(),
            anchor,
            resolver,
        };
        schedule.validate()?;
        let first = schedule.after(anchor - 1)?;
        match first {
            Some(at) if schedule.allows(at, 0)? => Ok(schedule),
            _ => invalid("no occurrence falls on or before the end date"),
        }
    }

    fn validate(&mut self) -> Result<(), RecurrenceError> {
        let rule = &self.rule;
        if ![DAILY, WEEKLY, MONTHLY].contains(&rule.frequency.as_str()) {
            return invalid("frequency must be DAILY, WEEKLY or MONTHLY");
        }
        if rule.interval < 1 || rule.interval > MAX_INTERVAL {
            return invalid(format!("interval must be between 1 and {MAX_INTERVAL}"));
        }
        self.normalise_weekdays()?;
        let rule = &self.rule;
        match rule.end_condition.as_str() {
            END_NEVER => {
                if !rule.end_date.is_empty() || rule.occurrence_count != 0 {
                    return invalid(
                        "endDate and occurrenceCount are not valid when the series never ends",
                    );
                }
            }
            END_ON_DATE => {
                if rule.occurrence_count != 0 {
                    return invalid(
                        "occurrenceCount is only valid when the series ends after a number of occurrences",
                    );
                }
                return self.validate_end_date();
            }
            END_AFTER_COUNT => {
                if !rule.end_date.is_empty() {
                    return invalid("endDate is only valid when the series ends on a date");
                }
                if rule.occurrence_count < 1 || rule.occurrence_count > MAX_OCCURRENCES {
                    return invalid(format!(
                        "occurrenceCount must be between 1 and {MAX_OCCURRENCES}"
                    ));
                }
            }
            _ => return invalid("endCondition must be NO_END, ON_DATE or AFTER_OCCURRENCES"),
        }
        Ok(())
    }

    fn normalise_weekdays(&mut self) -> Result<(), RecurrenceError> {
        let rule = &mut self.rule;
        if rule.frequency != WEEKLY {
            if !rule.weekdays.is_empty() {
                return invalid("weekdays are only valid for weekly recurrence");
            }
            return Ok(());
        }
        if rule.weekdays.is_empty() {
            return invalid("weekly recurrence needs at least one weekday");
        }
        let mut seen = HashSet::new();
        for day in &rule.weekdays {
            if !(0..=6).contains(day) {
                return invalid("weekdays must be 0 (Monday) through 6 (Sunday)");
            }
            if !seen.insert(*day) {
                return invalid("weekdays must not repeat");
            }
        }
        rule.weekdays.sort_unstable();
        Ok(())
    }

    fn anchor_local(&self) -> Result<LocalDateTime, ZoneError> {
        self.resolver.to_local(&self.zone, self.anchor)
    }

    fn validate_end_date(&self) -> Result<(), RecurrenceError> {
        let Some(end) = parse_date(&self.rule.end_date) else {
            return invalid("endDate must be a date such as 2026-12-31");
        };
        let a = self.anchor_local()?;
        let start = days_from_civil(a.year, a.month, a.day);
        if end < start {
            return invalid("endDate must not be before the meeting's start date");
        }
        if end > add_years(a.year, a.month, a.day, MAX_END_YEARS) {
            return invalid(format!(
                "endDate must be within {MAX_END_YEARS} years of the start date"
            ));
        }
        Ok(())
    }

    /// `Allows`: may an occurrence at `at` exist, given `produced` already written.
    pub fn allows(&self, at: i64, produced: i64) -> Result<bool, ZoneError> {
        Ok(match self.rule.end_condition.as_str() {
            END_ON_DATE => {
                let local = self.resolver.to_local(&self.zone, at)?;
                format_date(days_from_civil(local.year, local.month, local.day))
                    <= self.rule.end_date
            }
            END_AFTER_COUNT => produced < self.rule.occurrence_count,
            _ => true,
        })
    }

    /// `After`: the first occurrence strictly after `t`.
    pub fn after(&self, t: i64) -> Result<Option<i64>, ZoneError> {
        let a = self.anchor_local()?;
        let tl = self.resolver.to_local(&self.zone, t)?;
        let anchor_day = days_from_civil(a.year, a.month, a.day);
        let from = days_from_civil(tl.year, tl.month, tl.day).max(anchor_day);
        let step = self.rule.interval;
        let at = |day: i64| -> Result<Option<i64>, ZoneError> {
            let (year, month, d) = civil_from_days(day);
            let instant = self.resolver.to_utc(
                &self.zone,
                &LocalDateTime {
                    year,
                    month,
                    day: d,
                    hour: a.hour,
                    minute: a.minute,
                },
            )?;
            Ok((instant > t).then_some(instant))
        };
        match self.rule.frequency.as_str() {
            DAILY => {
                let mut k = round_up(from - anchor_day, step);
                for _ in 0..3 {
                    if let Some(i) = at(anchor_day + k)? {
                        return Ok(Some(i));
                    }
                    k += step;
                }
                Ok(None)
            }
            WEEKLY => {
                let monday = anchor_day - weekday_index(anchor_day);
                let from_monday = from - weekday_index(from);
                let mut w = round_up((from_monday - monday) / 7, step);
                for _ in 0..3 {
                    for wd in &self.rule.weekdays {
                        let day = monday + w * 7 + wd;
                        if day < from {
                            continue;
                        }
                        if let Some(i) = at(day)? {
                            return Ok(Some(i));
                        }
                    }
                    w += step;
                }
                Ok(None)
            }
            MONTHLY => {
                let day_of_month = a.day;
                let (from_y, from_m, _) = civil_from_days(from);
                let months = (from_y - a.year) * 12 + (from_m - a.month);
                let mut k = round_up(months, step);
                for _ in 0..MAX_MONTHLY_SCAN {
                    let (y, m) = add_months(a.year, a.month, k);
                    if day_of_month <= days_in_month(y, m) {
                        let day = days_from_civil(y, m, day_of_month);
                        if day >= from
                            && let Some(i) = at(day)?
                        {
                            return Ok(Some(i));
                        }
                    }
                    k += step;
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}

/// `occurrencePlan` / `planOccurrences`: the instants to write next and the next not-yet-written start (`None` = the series is complete).
pub struct OccurrencePlan<'s, 'r> {
    pub schedule: &'s Schedule<'r>,
    pub start: Option<i64>,
    pub produced: i64,
    pub horizon: i64,
    pub at_least_one: bool,
    pub limit: usize,
    /// Unix SECONDS already present (the Go map is keyed by `Unix()`).
    pub exists: &'s HashSet<i64>,
    /// 0 = none.
    pub not_before: i64,
}

pub fn plan_occurrences(
    plan: &OccurrencePlan<'_, '_>,
) -> Result<(Vec<i64>, Option<i64>), ZoneError> {
    let advance = |t: i64| plan.schedule.after(t);
    let settle = |mut cur: Option<i64>| -> Result<Option<i64>, ZoneError> {
        while let Some(at) = cur {
            if plan.exists.contains(&at.div_euclid(1_000_000))
                || (plan.not_before != 0 && at < plan.not_before)
            {
                cur = advance(at)?;
            } else {
                break;
            }
        }
        Ok(cur)
    };
    let mut planned: Vec<i64> = Vec::new();
    let mut cur = settle(plan.start)?;
    while let Some(at) = cur {
        if planned.len() >= plan.limit {
            break;
        }
        if at > plan.horizon && (!planned.is_empty() || !plan.at_least_one) {
            break;
        }
        if !plan
            .schedule
            .allows(at, plan.produced + planned.len() as i64)?
        {
            cur = None;
            break;
        }
        planned.push(at);
        cur = settle(advance(at)?)?;
    }
    if let Some(at) = cur
        && !plan
            .schedule
            .allows(at, plan.produced + planned.len() as i64)?
    {
        cur = None;
    }
    Ok((planned, cur))
}

/// Whole days between two instants (used by tests and callers that need a day count).
pub fn days_between(a: i64, b: i64) -> i64 {
    (b - a).div_euclid(MICROS_PER_DAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixed-offset resolver for TESTS ONLY (the production resolver is the open owner decision).
    struct Fixed(i64);

    impl TimeZoneResolver for Fixed {
        fn is_known_zone(&self, zone: &str) -> Result<bool, ZoneError> {
            Ok(zone == "Test/Fixed")
        }
        fn to_local(&self, _zone: &str, instant: i64) -> Result<LocalDateTime, ZoneError> {
            let local = instant + self.0 * MICROS_PER_MINUTE;
            let days = local.div_euclid(MICROS_PER_DAY);
            let rem = local.rem_euclid(MICROS_PER_DAY) / MICROS_PER_MINUTE;
            let (year, month, day) = civil_from_days(days);
            Ok(LocalDateTime {
                year,
                month,
                day,
                hour: rem / 60,
                minute: rem % 60,
            })
        }
        fn to_utc(&self, _zone: &str, l: &LocalDateTime) -> Result<i64, ZoneError> {
            Ok(days_from_civil(l.year, l.month, l.day) * MICROS_PER_DAY
                + (l.hour * 60 + l.minute - self.0) * MICROS_PER_MINUTE)
        }
    }

    fn micros(y: i64, m: i64, d: i64, h: i64, min: i64) -> i64 {
        days_from_civil(y, m, d) * MICROS_PER_DAY + (h * 60 + min) * MICROS_PER_MINUTE
    }

    fn rule(frequency: &str) -> Rule {
        Rule {
            frequency: frequency.into(),
            interval: 1,
            end_condition: END_NEVER.into(),
            ..Rule::default()
        }
    }

    #[test]
    fn calendar_primitives() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(
            weekday_index(days_from_civil(2026, 1, 5)),
            0,
            "2026-01-05 is a Monday"
        );
        assert_eq!(parse_date("2026-02-29"), None);
        assert!(parse_date("2024-02-29").is_some());
        assert_eq!(add_years(2024, 2, 29, 10), days_from_civil(2034, 3, 1));
        assert_eq!(add_months(2026, 11, 3), (2027, 2));
    }

    #[test]
    fn unconfigured_resolver_blocks_everything() {
        let err = Schedule::new(&UnconfiguredResolver, rule(DAILY), 0, "Europe/Berlin")
            .err()
            .expect("must be blocked");
        assert_eq!(err, RecurrenceError::Zone(ZoneError::Unavailable));
    }

    #[test]
    fn validation_messages_match_go() {
        let r = &Fixed(0);
        let start = micros(2026, 1, 5, 9, 0);
        let bad = |rule: Rule, zone: &str| {
            Schedule::new(r, rule, start, zone)
                .err()
                .map(|e| e.to_string())
        };
        assert_eq!(
            bad(rule(DAILY), "Local").unwrap(),
            "invalid recurrence: timeZone must be an IANA zone name such as Europe/Berlin"
        );
        assert_eq!(
            bad(rule(DAILY), "Nope/Zone").unwrap(),
            "invalid recurrence: unknown timeZone \"Nope/Zone\""
        );
        assert_eq!(
            bad(rule("YEARLY"), "Test/Fixed").unwrap(),
            "invalid recurrence: frequency must be DAILY, WEEKLY or MONTHLY"
        );
        assert_eq!(
            bad(rule(WEEKLY), "Test/Fixed").unwrap(),
            "invalid recurrence: weekly recurrence needs at least one weekday"
        );
        let mut daily_with_days = rule(DAILY);
        daily_with_days.weekdays = vec![1];
        assert_eq!(
            bad(daily_with_days, "Test/Fixed").unwrap(),
            "invalid recurrence: weekdays are only valid for weekly recurrence"
        );
        let mut count = rule(DAILY);
        count.end_condition = END_AFTER_COUNT.into();
        assert_eq!(
            bad(count, "Test/Fixed").unwrap(),
            "invalid recurrence: occurrenceCount must be between 1 and 999"
        );
        let mut ended = rule(DAILY);
        ended.end_condition = END_ON_DATE.into();
        ended.end_date = "2025-12-31".into();
        assert_eq!(
            bad(ended, "Test/Fixed").unwrap(),
            "invalid recurrence: endDate must not be before the meeting's start date"
        );
    }

    #[test]
    fn daily_weekly_monthly_progress() {
        let r = &Fixed(60); // UTC+1
        let start = micros(2026, 1, 5, 8, 0); // 09:00 local, a Monday
        let mut every_two_days = rule(DAILY);
        every_two_days.interval = 2;
        let daily = Schedule::new(r, every_two_days, start, "Test/Fixed").unwrap();
        assert_eq!(daily.after(start - 1).unwrap(), Some(start));
        assert_eq!(
            daily.after(start).unwrap(),
            Some(start + 2 * MICROS_PER_DAY)
        );

        let mut weekly_rule = rule(WEEKLY);
        weekly_rule.weekdays = vec![4, 0]; // Fri, Mon (sorted on validation)
        let weekly = Schedule::new(r, weekly_rule, start, "Test/Fixed").unwrap();
        assert_eq!(weekly.rule.weekdays, vec![0, 4]);
        assert_eq!(
            weekly.after(start).unwrap(),
            Some(start + 4 * MICROS_PER_DAY)
        );
        assert_eq!(
            weekly.after(start + 4 * MICROS_PER_DAY).unwrap(),
            Some(start + 7 * MICROS_PER_DAY)
        );

        let monthly =
            Schedule::new(r, rule(MONTHLY), micros(2026, 1, 31, 8, 0), "Test/Fixed").unwrap();
        // February has no 31st: the series skips to March.
        assert_eq!(
            monthly.after(micros(2026, 1, 31, 8, 0)).unwrap(),
            Some(micros(2026, 3, 31, 8, 0))
        );
    }

    #[test]
    fn end_conditions_and_planning() {
        let r = &Fixed(0);
        let start = micros(2026, 1, 5, 9, 0);
        let mut counted = rule(DAILY);
        counted.end_condition = END_AFTER_COUNT.into();
        counted.occurrence_count = 3;
        let schedule = Schedule::new(r, counted, start, "Test/Fixed").unwrap();
        let exists = HashSet::new();
        let plan = OccurrencePlan {
            schedule: &schedule,
            start: Some(start),
            produced: 0,
            horizon: start + 100 * MICROS_PER_DAY,
            at_least_one: true,
            limit: 60,
            exists: &exists,
            not_before: 0,
        };
        let (planned, next) = plan_occurrences(&plan).unwrap();
        assert_eq!(planned.len(), 3);
        assert_eq!(
            next, None,
            "a counted series is complete after its last occurrence"
        );

        // the horizon bounds an endless series, but at least one occurrence is always written
        let endless = Schedule::new(r, rule(DAILY), start, "Test/Fixed").unwrap();
        let plan = OccurrencePlan {
            schedule: &endless,
            start: Some(start),
            produced: 0,
            horizon: start + 2 * MICROS_PER_DAY,
            at_least_one: true,
            limit: 60,
            exists: &exists,
            not_before: 0,
        };
        let (planned, next) = plan_occurrences(&plan).unwrap();
        assert_eq!(planned.len(), 3, "day 0, 1, 2 are within the horizon");
        assert_eq!(next, Some(start + 3 * MICROS_PER_DAY));

        // an existing occurrence is skipped, not duplicated
        let mut present = HashSet::new();
        present.insert(start / 1_000_000);
        let plan = OccurrencePlan {
            schedule: &endless,
            start: Some(start),
            produced: 0,
            horizon: start,
            at_least_one: false,
            limit: 60,
            exists: &present,
            not_before: 0,
        };
        let (planned, _) = plan_occurrences(&plan).unwrap();
        assert!(planned.is_empty());
    }
}
