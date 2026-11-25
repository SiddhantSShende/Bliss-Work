//! Indicators that a day of reported activity deserves a human look. Port of
//! `services/telemetry-svc/app/anomaly.py`.
//!
//! What this is NOT: everything the cursor engine reports is a CLAIM made by software on the member's
//! machine and no server can verify that a person was at a keyboard. These are statistical flags about
//! the DATA, never a finding about a PERSON, and every rule lists the innocent explanation it can have.
//! No content of any kind is examined: every rule works on intervals the record already holds and on
//! counts the server kept while accepting or refusing them.
//!
//! Pure: no I/O, no clock. Times are epoch milliseconds.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::{Value, json};

use crate::reconcile::{Segment, Totals};

const H: i64 = 3_600_000;
const MIN: i64 = 60_000;
/// A pause shorter than this does not end a "continuous" stretch (people pause to think).
pub const RUN_GAP_MS: i64 = 5 * MIN;
/// A session's end is its last beat: allow for the beat interval and a missed one before calling activity
/// "without a connection".
pub const CONNECTION_SLACK_MS: i64 = 3 * MIN;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indicator {
    pub code: &'static str,
    /// `info` or `review`.
    pub level: &'static str,
    /// Milliseconds for `*_ms` codes, otherwise a count.
    pub value: i64,
}

impl Indicator {
    pub fn as_json(&self) -> Value {
        json!({"code": self.code, "level": self.level, "value": self.value})
    }
}

/// Longest stretch of ACTIVE/FOCUS in which no break exceeds `gap_ms`; the stretch counts the time between
/// its first and last active instant, so a run with small pauses is one run.
pub fn longest_active_run_ms(segments: &[Segment], gap_ms: i64) -> i64 {
    let mut ordered: Vec<&Segment> = segments.iter().collect();
    ordered.sort_by_key(|segment| segment.start);
    let (mut best, mut start, mut last_end) = (0, None::<i64>, 0);
    for segment in ordered {
        if !matches!(segment.state.as_str(), "ACTIVE" | "FOCUS") {
            continue;
        }
        let run_start = match start {
            Some(existing) if segment.start - last_end <= gap_ms => existing,
            _ => segment.start,
        };
        start = Some(run_start);
        last_end = segment.end;
        best = best.max(last_end - run_start);
    }
    best
}

/// Milliseconds of `active` NOT covered by any server-observed connection (padded by the slack). A
/// connection is a session the SERVER recorded from an authenticated heartbeat, so activity claimed while
/// none existed is the one claim the server can partly cross-check. The innocent explanation is offline
/// work delivered later; the indicator says so, it does not treat it as wrong.
pub fn uncorroborated_ms(active: &[(i64, i64)], sessions: &[(i64, i64)]) -> i64 {
    let mut padded: Vec<(i64, i64)> = sessions
        .iter()
        .map(|(start, end)| (start - CONNECTION_SLACK_MS, end + CONNECTION_SLACK_MS))
        .collect();
    padded.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (start, end) in padded {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    let mut total = 0;
    for (a, b) in active {
        let mut cursor = *a;
        for (start, end) in &merged {
            if *end <= cursor {
                continue;
            }
            if *start >= *b {
                break;
            }
            if *start > cursor {
                total += start - cursor;
            }
            cursor = cursor.max(*end);
            if cursor >= *b {
                break;
            }
        }
        if cursor < *b {
            total += b - cursor;
        }
    }
    total
}

/// The facts `detect` reads besides the reconciled timeline.
pub struct DetectInput<'a> {
    pub segments: &'a [Segment],
    pub totals: &'a Totals,
    pub cursor_active_ms: i64,
    pub uncorroborated_active_ms: i64,
    pub late_bulk_ms: i64,
    pub active_devices: i64,
    pub shared_devices: i64,
    pub accepted: i64,
    pub rejected: i64,
    pub quota_hits: i64,
}

pub fn detect(input: &DetectInput<'_>) -> Vec<Indicator> {
    let mut out = Vec::new();
    // Hours of input with no break longer than five minutes. Innocent: very focused work, a long call spent
    // typing notes. Past eight hours it is rare enough to say so.
    let run = longest_active_run_ms(input.segments, RUN_GAP_MS);
    if run >= 8 * H {
        out.push(Indicator {
            code: "continuous_active",
            level: "review",
            value: run,
        });
    } else if run >= 5 * H {
        out.push(Indicator {
            code: "continuous_active",
            level: "info",
            value: run,
        });
    }
    // A very long active day overall. Innocent: a long shift, a crunch, or several devices.
    let active = input.totals.active_ms;
    if active >= 16 * H {
        out.push(Indicator {
            code: "very_long_active_day",
            level: "review",
            value: active,
        });
    } else if active >= 12 * H {
        out.push(Indicator {
            code: "very_long_active_day",
            level: "info",
            value: active,
        });
    }
    // Activity claimed while the server saw no authenticated connection. Innocent: offline work delivered
    // later, which is what the outbox is for.
    let unc = input.uncorroborated_active_ms;
    if input.cursor_active_ms > 0 && unc >= 60 * MIN && unc * 4 >= input.cursor_active_ms {
        out.push(Indicator {
            code: "active_without_connection",
            level: if unc >= 3 * H { "review" } else { "info" },
            value: unc,
        });
    }
    // A large share of the day arrived more than a day after it happened. Innocent: offline recovery.
    if input.late_bulk_ms >= 2 * H {
        out.push(Indicator {
            code: "late_bulk_delivery",
            level: "info",
            value: input.late_bulk_ms,
        });
    }
    // Many distinct devices claiming activity in one day. Innocent: several browsers and machines.
    if input.active_devices >= 6 {
        out.push(Indicator {
            code: "many_devices",
            level: "info",
            value: input.active_devices,
        });
    }
    // A device id that other people in the organisation also use. Innocent: a shared computer.
    if input.shared_devices >= 1 {
        out.push(Indicator {
            code: "shared_device",
            level: "info",
            value: input.shared_devices,
        });
    }
    // The server refused a lot of what this person's client sent. Innocent: a version mismatch.
    if input.rejected >= 100 || (input.rejected >= 20 && input.rejected >= input.accepted) {
        out.push(Indicator {
            code: "many_rejected_intervals",
            level: "review",
            value: input.rejected,
        });
    }
    // The daily storage quota was reached. Innocent: almost never; an honest client emits hundreds a day.
    if input.quota_hits >= 1 {
        out.push(Indicator {
            code: "daily_quota_reached",
            level: "review",
            value: input.quota_hits,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(start_min: i64, end_min: i64) -> Segment {
        Segment {
            start: start_min * MIN,
            end: end_min * MIN,
            state: "ACTIVE".into(),
            source: "cursor_primary".into(),
            confidence: 90,
            task: None,
            reason: None,
            meeting: false,
        }
    }

    fn input<'a>(segments: &'a [Segment], totals: &'a Totals) -> DetectInput<'a> {
        DetectInput {
            segments,
            totals,
            cursor_active_ms: 0,
            uncorroborated_active_ms: 0,
            late_bulk_ms: 0,
            active_devices: 0,
            shared_devices: 0,
            accepted: 0,
            rejected: 0,
            quota_hits: 0,
        }
    }

    #[test]
    fn a_run_survives_small_pauses_but_not_long_ones() {
        let segments = [active(0, 60), active(63, 120), active(130, 140)];
        assert_eq!(
            longest_active_run_ms(&segments, RUN_GAP_MS),
            120 * MIN,
            "a 3 minute pause is not a break"
        );
        assert_eq!(
            longest_active_run_ms(&segments, 2 * MIN),
            60 * MIN,
            "with a tight gap the blocks are separate runs and the longest is the first"
        );
        assert_eq!(longest_active_run_ms(&[], RUN_GAP_MS), 0);
    }

    #[test]
    fn uncorroborated_time_is_activity_outside_padded_connections() {
        // A 10:00-11:00 connection, padded by 3 minutes either side; 09:00-12:00 of activity.
        let active_spans = [(9 * H, 12 * H)];
        let sessions = [(10 * H, 11 * H)];
        assert_eq!(
            uncorroborated_ms(&active_spans, &sessions),
            3 * H - (H + 6 * MIN)
        );
        assert_eq!(uncorroborated_ms(&active_spans, &[]), 3 * H);
        assert_eq!(uncorroborated_ms(&[], &sessions), 0);
    }

    #[test]
    fn thresholds_escalate_from_info_to_review_and_are_quiet_otherwise() {
        let quiet = Totals::default();
        assert!(detect(&input(&[], &quiet)).is_empty());

        let long = Totals {
            active_ms: 13 * H,
            ..Totals::default()
        };
        let segments = [active(0, 6 * 60)];
        let found = detect(&input(&segments, &long));
        let codes: Vec<(&str, &str)> = found.iter().map(|i| (i.code, i.level)).collect();
        assert_eq!(
            codes,
            [
                ("continuous_active", "info"),
                ("very_long_active_day", "info")
            ]
        );

        let mut busy = input(&segments, &long);
        busy.cursor_active_ms = 4 * H;
        busy.uncorroborated_active_ms = 3 * H;
        busy.rejected = 20;
        busy.accepted = 10;
        busy.quota_hits = 1;
        busy.active_devices = 6;
        busy.shared_devices = 1;
        busy.late_bulk_ms = 2 * H;
        let found = detect(&busy);
        let level = |code: &str| found.iter().find(|i| i.code == code).map(|i| i.level);
        assert_eq!(level("active_without_connection"), Some("review"));
        assert_eq!(level("many_rejected_intervals"), Some("review"));
        assert_eq!(level("daily_quota_reached"), Some("review"));
        assert_eq!(level("many_devices"), Some("info"));
        assert_eq!(level("shared_device"), Some("info"));
        assert_eq!(level("late_bulk_delivery"), Some("info"));
        assert_eq!(found[0].as_json()["code"], "continuous_active");
    }
}
