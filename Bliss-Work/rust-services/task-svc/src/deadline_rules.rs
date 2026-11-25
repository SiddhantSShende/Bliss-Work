//! Deadline RULES (`resolve_deadline` of `services/task-svc/app/deadlines.py`) and the boundary behind
//! which every IANA time-zone / DST decision is isolated: [`TimeZoneResolver`].
//!
//! OWNER DECISION D-T1 (time-zone library) IS OPEN. This crate therefore ships the trait, the
//! legacy-observable contract below, and [`UnconfiguredResolver`], which answers
//! [`ZoneError::Unavailable`] to everything. No library was picked and no UTC / fixed-offset stand-in
//! is used. Once the owner decides (A `jiff`, B `chrono-tz`, C PostgreSQL `AT TIME ZONE` plus a fold
//! correction), exactly one new `impl TimeZoneResolver` and one line in `main.rs` are needed.
//!
//! ## What needs the resolver, and what does not (exactly)
//!
//! * `RELATIVE` + `MINUTES` / `HOURS`: elapsed time added to the occurrence instant: NO resolver. (The
//!   legacy code builds `ZoneInfo(rule.tz)` first, which could only fail for an unknown name; creation
//!   already rejected unknown names, so the result is identical.)
//! * `RELATIVE` + `DAYS`: wall-clock calendar days in the rule's zone: resolver (`to_local`, `to_utc`).
//! * `FIXED_TIME`: a time of day on the occurrence's own local date: resolver (`to_local`, `to_utc`).
//! * Request validation of `recurrence.deadline.timeZone` ("must be a valid IANA time zone", at most 64
//!   characters) and of a FIXED_TIME rule against the recurrence start time: resolver
//!   (`is_known_zone`, `to_local`).
//! * The recurrence maths itself (`calendar::next_occurrence` ...) works on UTC instants and needs NO
//!   resolver; the D-T1 packet lists it as zone-dependent, which the legacy source does not support.
//!
//! ## The legacy-observable contract of an implementation (Python `zoneinfo`, `fold=0`)
//!
//! * `is_known_zone(name)`: `ZoneInfo(name)` succeeds. Names are IANA keys exactly as tzdata spells
//!   them (case-sensitive; `UTC`, `Etc/UTC`, `America/New_York`, ...). Unknown keys, absolute paths,
//!   `..` and similar malformed keys are NOT known (`ZoneInfoNotFoundError` / `ValueError` / `OSError`).
//! * `to_local(name, instant)`: `instant.astimezone(zone).replace(tzinfo=None)`: the wall clock in that
//!   zone at that instant, with the zone's rules in force at that instant.
//! * `to_utc(name, local)`: `local.replace(tzinfo=zone).astimezone(utc)` with `fold=0`:
//!   - a wall-clock time that does NOT exist (spring forward, 02:30 on the night clocks skip 02:00 to
//!     03:00) resolves FORWARD by the length of the gap (02:30 becomes 03:30 local, i.e. the instant
//!     02:30 would have had using the offset in force BEFORE the transition);
//!   - a wall-clock time that happens TWICE (clocks go back) resolves to its FIRST occurrence (the
//!     earlier instant, daylight-time offset).
//!
//!   The legacy code relies on this "on purpose and covered by tests". PostgreSQL resolves the second
//!   case to the SECOND occurrence by default, so option C needs a correction layer.
//! * Instants are microseconds since the epoch; no leap seconds.
//!
//! STATUS: written without a compiler; never compiled or executed.

use crate::calendar::{LocalDateTime, MICROS_PER_SECOND};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ZoneError {
    /// No resolver is configured (D-T1 undecided). Callers must fail safe, never substitute UTC.
    #[error("no time-zone resolver is configured (owner decision D-T1)")]
    Unavailable,
    /// The zone name is not one the database knows.
    #[error("unknown time zone")]
    Unknown,
}

/// IANA time-zone / DST resolution, isolated for owner decision D-T1. See the module docs for the
/// contract every implementation must meet.
pub trait TimeZoneResolver: Send + Sync {
    /// Is `zone` a valid IANA key (`ZoneInfo(zone)` succeeds)?
    fn is_known_zone(&self, zone: &str) -> Result<bool, ZoneError>;
    /// The wall clock in `zone` at the UTC instant `instant_micros`.
    fn to_local(&self, zone: &str, instant_micros: i64) -> Result<LocalDateTime, ZoneError>;
    /// The UTC instant (micros) of a wall clock in `zone`, `fold=0`.
    fn to_utc(&self, zone: &str, local: &LocalDateTime) -> Result<i64, ZoneError>;
}

/// The resolver used until D-T1 is decided: it answers [`ZoneError::Unavailable`] to everything.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnconfiguredResolver;

impl TimeZoneResolver for UnconfiguredResolver {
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

pub const MAX_RELATIVE_DEADLINE_MINUTES: i64 = 366 * 24 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelativeUnit {
    Minutes,
    Hours,
    Days,
}

impl RelativeUnit {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "MINUTES" => Some(Self::Minutes),
            "HOURS" => Some(Self::Hours),
            "DAYS" => Some(Self::Days),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minutes => "MINUTES",
            Self::Hours => "HOURS",
            Self::Days => "DAYS",
        }
    }

    /// `_UNIT_MINUTES`.
    pub fn minutes(self) -> i64 {
        match self {
            Self::Minutes => 1,
            Self::Hours => 60,
            Self::Days => 24 * 60,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeadlineRule {
    /// `amount` `unit` after the occurrence.
    Relative {
        zone: String,
        amount: i64,
        unit: RelativeUnit,
    },
    /// `hour:minute` on the occurrence's own date in `zone`.
    FixedTime {
        zone: String,
        hour: i64,
        minute: i64,
    },
}

impl DeadlineRule {
    pub fn zone(&self) -> &str {
        match self {
            Self::Relative { zone, .. } | Self::FixedTime { zone, .. } => zone,
        }
    }

    /// `rule_from_row`: the rule stored on a `task_schedules` row (`deadline_time` as `HH24:MI` text), or
    /// `None` when the row has no deadline rule. A malformed stored rule is an `Err` (the legacy code
    /// would raise and the schedule would be parked).
    pub fn from_columns(
        kind: Option<&str>,
        zone: Option<&str>,
        amount: Option<i32>,
        unit: Option<&str>,
        time: Option<&str>,
    ) -> Result<Option<Self>, String> {
        let Some(kind) = kind else { return Ok(None) };
        let zone = zone.ok_or("deadline rule without a time zone")?.to_owned();
        match kind {
            "RELATIVE" => Ok(Some(Self::Relative {
                zone,
                amount: i64::from(amount.ok_or("relative deadline without amount")?),
                unit: RelativeUnit::parse(unit.ok_or("relative deadline without unit")?)
                    .ok_or("bad deadline unit")?,
            })),
            "FIXED_TIME" => {
                let (hour, minute) = time
                    .and_then(|text| text.split_once(':'))
                    .and_then(|(h, m)| Some((h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)))
                    .ok_or("fixed-time deadline without time")?;
                Ok(Some(Self::FixedTime { zone, hour, minute }))
            }
            _ => Err("unknown deadline kind".to_owned()),
        }
    }
}

/// `resolve_deadline`: the concrete deadline (UTC micros) of the occurrence running at
/// `occurrence_micros`. Only the DAYS and FIXED_TIME forms call the resolver.
pub fn resolve_deadline(
    rule: &DeadlineRule,
    occurrence_micros: i64,
    resolver: &dyn TimeZoneResolver,
) -> Result<i64, ZoneError> {
    match rule {
        DeadlineRule::Relative {
            amount,
            unit: RelativeUnit::Days,
            zone,
        } => {
            let local = resolver.to_local(zone, occurrence_micros)?;
            resolver.to_utc(zone, &local.add_days(*amount))
        }
        DeadlineRule::Relative { amount, unit, .. } => {
            Ok(occurrence_micros + amount * unit.minutes() * 60 * MICROS_PER_SECOND)
        }
        DeadlineRule::FixedTime { zone, hour, minute } => {
            let local = resolver.to_local(zone, occurrence_micros)?;
            resolver.to_utc(zone, &local.with_time(*hour, *minute))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake zone: UTC-5 until the instant `switch`, UTC-4 after it (one spring-forward transition at
    /// `switch`, which is 07:00Z = 02:00 local standard time = 03:00 local daylight time).
    struct FakeNewYork {
        switch: i64,
    }

    impl TimeZoneResolver for FakeNewYork {
        fn is_known_zone(&self, zone: &str) -> Result<bool, ZoneError> {
            Ok(zone == "America/New_York")
        }
        fn to_local(&self, _zone: &str, instant: i64) -> Result<LocalDateTime, ZoneError> {
            let offset = if instant >= self.switch { -4 } else { -5 };
            Ok(LocalDateTime::from_naive_micros(
                instant + offset * 3600 * MICROS_PER_SECOND,
            ))
        }
        fn to_utc(&self, _zone: &str, local: &LocalDateTime) -> Result<i64, ZoneError> {
            // fold=0: the offset in force BEFORE the transition decides a gap time; after-the-gap local
            // times use the daylight offset.
            let naive = local.as_naive_micros();
            let hour = 3600 * MICROS_PER_SECOND;
            if naive + 4 * hour >= self.switch {
                Ok(naive + 4 * hour)
            } else {
                // Before the transition, or in the gap (02:00..03:00 local): the standard offset.
                Ok(naive + 5 * hour)
            }
        }
    }

    fn utc(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
        LocalDateTime::new(y, mo, d, h, mi, 0, 0)
            .unwrap()
            .as_naive_micros()
    }

    #[test]
    fn unconfigured_resolver_refuses_everything() {
        let resolver = UnconfiguredResolver;
        assert_eq!(resolver.is_known_zone("UTC"), Err(ZoneError::Unavailable));
        assert_eq!(resolver.to_local("UTC", 0), Err(ZoneError::Unavailable));
        let rule = DeadlineRule::FixedTime {
            zone: "UTC".into(),
            hour: 17,
            minute: 0,
        };
        assert_eq!(
            resolve_deadline(&rule, 0, &resolver),
            Err(ZoneError::Unavailable)
        );
    }

    #[test]
    fn minutes_and_hours_need_no_resolver() {
        let resolver = UnconfiguredResolver;
        let at = utc(2026, 3, 8, 6, 0);
        let hours = DeadlineRule::Relative {
            zone: "America/New_York".into(),
            amount: 5,
            unit: RelativeUnit::Hours,
        };
        assert_eq!(
            resolve_deadline(&hours, at, &resolver),
            Ok(at + 5 * 3600 * MICROS_PER_SECOND)
        );
        let minutes = DeadlineRule::Relative {
            zone: "x".into(),
            amount: 90,
            unit: RelativeUnit::Minutes,
        };
        assert_eq!(
            resolve_deadline(&minutes, at, &resolver),
            Ok(at + 90 * 60 * MICROS_PER_SECOND)
        );
    }

    #[test]
    fn days_are_wall_clock_days_across_a_transition() {
        // Transition: 2026-03-08 07:00Z. Occurrence Saturday 2026-03-07 10:00 EST = 15:00Z; +1 day is
        // Sunday 10:00 local = EDT = 14:00Z (23 elapsed hours, not 24).
        let resolver = FakeNewYork {
            switch: utc(2026, 3, 8, 7, 0),
        };
        let rule = DeadlineRule::Relative {
            zone: "America/New_York".into(),
            amount: 1,
            unit: RelativeUnit::Days,
        };
        assert_eq!(
            resolve_deadline(&rule, utc(2026, 3, 7, 15, 0), &resolver),
            Ok(utc(2026, 3, 8, 14, 0))
        );
    }

    #[test]
    fn fixed_time_uses_the_occurrences_own_local_date() {
        let resolver = FakeNewYork {
            switch: utc(2026, 3, 8, 7, 0),
        };
        let rule = DeadlineRule::FixedTime {
            zone: "America/New_York".into(),
            hour: 17,
            minute: 0,
        };
        // 2026-03-07 22:30Z is 17:30 EST that day: the local date is 2026-03-07; 17:00 EST = 22:00Z.
        assert_eq!(
            resolve_deadline(&rule, utc(2026, 3, 7, 22, 30), &resolver),
            Ok(utc(2026, 3, 7, 22, 0))
        );
    }

    #[test]
    fn from_columns_reads_the_stored_rule() {
        assert_eq!(
            DeadlineRule::from_columns(None, None, None, None, None),
            Ok(None)
        );
        assert_eq!(
            DeadlineRule::from_columns(Some("FIXED_TIME"), Some("UTC"), None, None, Some("17:05")),
            Ok(Some(DeadlineRule::FixedTime {
                zone: "UTC".into(),
                hour: 17,
                minute: 5
            }))
        );
        assert_eq!(
            DeadlineRule::from_columns(Some("RELATIVE"), Some("UTC"), Some(2), Some("DAYS"), None),
            Ok(Some(DeadlineRule::Relative {
                zone: "UTC".into(),
                amount: 2,
                unit: RelativeUnit::Days
            }))
        );
        assert!(
            DeadlineRule::from_columns(Some("RELATIVE"), Some("UTC"), None, None, None).is_err()
        );
        assert_eq!(RelativeUnit::Days.minutes(), 1440);
    }
}
