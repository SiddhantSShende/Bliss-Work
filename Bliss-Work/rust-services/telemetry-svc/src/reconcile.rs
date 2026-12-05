//! Reconciliation: many overlapping, differently-trusted observations -> one timeline in which every
//! instant is counted exactly once. Port of `services/telemetry-svc/app/reconcile.py`. This is the ONLY
//! place source precedence is decided; dashboards, the rollup and the live summary all call it.
//!
//! Rules (unchanged from the legacy docstring):
//! 1. PER DEVICE the most authoritative source that observed an instant wins it
//!    (`cursor_primary`/`server_meeting` > `legacy_os` > `legacy_renderer` > `server_derived`); a better
//!    source reporting IDLE beats a lesser one reporting ACTIVE.
//! 2. ACROSS DEVICES states are unioned by strength: ACTIVE/FOCUS > MEETING > AWAY(break) > IDLE >
//!    AWAY(other) > DISCONNECTED > UNKNOWN.
//! 3. `server_derived` fills only instants NO device observed, only as UNKNOWN/DISCONNECTED.
//! 4. Durations are never added: the output partitions the window into non-overlapping segments.
//! 5. MEETING comes only from `server_meeting` intervals and is an overlay (`Segment::meeting`), so an
//!    ACTIVE person in a meeting is ACTIVE *and* in a meeting.
//!
//! Pure: no I/O, no clock. Times are epoch milliseconds. Ties are broken by iteration order exactly as
//! Python's `min` does (the FIRST minimum wins; `Iterator::min_by_key` has the same behaviour), and the
//! sweep keeps insertion order, because the legacy code relies on `dict` ordering.
//!
//! Time zones: the hour heatmap and day windows need local-time arithmetic. That is behind the
//! [`ZoneRules`] trait so the choice of time-zone library (owner decision D-T1) is not made here; only
//! UTC and fixed offsets are provided, and `config.rs` refuses any other `ROLLUP_TIMEZONE` until D-T1.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{BTreeMap, HashMap};

use chrono::NaiveDate;

pub const NO_DEVICE: &str = "~";

fn source_tier(source: &str) -> i32 {
    match source {
        "cursor_primary" | "server_meeting" => 0,
        "legacy_os" => 1,
        "legacy_renderer" => 2,
        "server_derived" => 3,
        _ => 9,
    }
}

/// One observation. `device` falls back to the session (then to a shared pseudo-device) so rows from
/// clients that send no device id still resolve against something rather than colliding with every
/// other such client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iv {
    pub source: String,
    pub state: String,
    pub start: i64,
    pub end: i64,
    pub device: Option<String>,
    pub session: Option<String>,
    pub confidence: i32,
    pub task: Option<String>,
    pub reason: Option<String>,
    pub meeting: bool,
}

impl Iv {
    pub fn device_key(&self) -> String {
        if let Some(device) = &self.device {
            return device.clone();
        }
        match &self.session {
            Some(session) => format!("s:{session}"),
            None => NO_DEVICE.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub start: i64,
    pub end: i64,
    pub state: String,
    pub source: String,
    pub confidence: i32,
    pub task: Option<String>,
    pub reason: Option<String>,
    pub meeting: bool,
}

impl Segment {
    pub fn ms(&self) -> i64 {
        self.end - self.start
    }
}

/// Lower is stronger.
fn rank(state: &str, reason: Option<&str>) -> i32 {
    match state {
        "ACTIVE" | "FOCUS" => 0,
        "MEETING" => 1,
        "AWAY" => {
            if reason == Some("break") {
                2
            } else {
                4
            }
        }
        "IDLE" => 3,
        "DISCONNECTED" => 5,
        _ => 6, // UNKNOWN
    }
}

/// Sort key for "which of these covering intervals wins". Smaller wins. A task-bearing FOCUS beats a bare
/// ACTIVE of the same strength so the attribution is not lost to a tie.
fn key(iv: &Iv, by_tier: bool) -> (i32, i32, i32, i32) {
    let tier = source_tier(&iv.source);
    let rank = rank(&iv.state, iv.reason.as_deref());
    let focus = i32::from(iv.task.is_none());
    if by_tier {
        (tier, rank, focus, -iv.confidence)
    } else {
        (rank, focus, tier, -iv.confidence)
    }
}

/// `(start, end, covering indices in insertion order)` for each maximal stretch with a constant covering
/// set: a sorted-boundary sweep, removals before additions at a tie.
fn sweep(intervals: &[Iv]) -> Vec<(i64, i64, Vec<usize>)> {
    let mut events: Vec<(i64, i32, usize)> = Vec::new();
    for (index, iv) in intervals.iter().enumerate() {
        if iv.end > iv.start {
            events.push((iv.start, 1, index));
            events.push((iv.end, -1, index));
        }
    }
    events.sort_by_key(|event| (event.0, event.1)); // stable, like Python's sort
    let mut out = Vec::new();
    let mut active: Vec<usize> = Vec::new();
    let mut prev: Option<i64> = None;
    let mut i = 0;
    while i < events.len() {
        let t = events[i].0;
        if let Some(prev) = prev
            && !active.is_empty()
            && t > prev
        {
            out.push((prev, t, active.clone()));
        }
        while i < events.len() && events[i].0 == t {
            let (_, kind, index) = events[i];
            if kind == 1 {
                // `active[idx] = ...`: a re-insert keeps the key's original position.
                if !active.contains(&index) {
                    active.push(index);
                }
            } else if let Some(position) = active.iter().position(|candidate| *candidate == index) {
                active.remove(position);
            }
            i += 1;
        }
        prev = Some(t);
    }
    out
}

struct Seg {
    start: i64,
    end: i64,
    iv: Iv,
    meeting: bool,
}

/// Rule 1: within one device, the best source wins each instant.
fn per_device(intervals: &[Iv]) -> Vec<Seg> {
    let mut segs = Vec::new();
    for (start, end, covering) in sweep(intervals) {
        let best_tier = covering
            .iter()
            .map(|index| source_tier(&intervals[*index].source))
            .min()
            .unwrap_or(9);
        let tier_group: Vec<&Iv> = covering
            .iter()
            .map(|index| &intervals[*index])
            .filter(|iv| source_tier(&iv.source) == best_tier)
            .collect();
        let Some(winner) = tier_group.iter().copied().min_by_key(|iv| key(iv, false)) else {
            continue;
        };
        let meeting = tier_group
            .iter()
            .any(|iv| iv.meeting || iv.state == "MEETING");
        segs.push(Seg {
            start,
            end,
            iv: winner.clone(),
            meeting,
        });
    }
    segs
}

/// The deduplicated timeline of `[window_start, window_end)`.
pub fn reconcile(intervals: &[Iv], window_start: i64, window_end: i64) -> Vec<Segment> {
    let mut clipped: Vec<Iv> = Vec::new();
    for iv in intervals {
        let (start, end) = (iv.start.max(window_start), iv.end.min(window_end));
        if end > start {
            let mut copy = iv.clone();
            copy.start = start;
            copy.end = end;
            clipped.push(copy);
        }
    }

    // Devices keep first-seen order (Python dict).
    let mut device_order: Vec<String> = Vec::new();
    let mut by_device: HashMap<String, Vec<Iv>> = HashMap::new();
    let mut server: Vec<Iv> = Vec::new();
    for iv in clipped {
        if iv.source == "server_derived" {
            server.push(iv);
        } else {
            let device = iv.device_key();
            if !by_device.contains_key(&device) {
                device_order.push(device.clone());
            }
            by_device.entry(device).or_default().push(iv);
        }
    }

    // Rule 1, then flatten every device's winning segments into one pool.
    let mut pool: Vec<Iv> = Vec::new();
    for device in &device_order {
        for seg in per_device(&by_device[device]) {
            let winner = &seg.iv;
            pool.push(Iv {
                source: winner.source.clone(),
                state: winner.state.clone(),
                start: seg.start,
                end: seg.end,
                device: Some(winner.device_key()),
                session: None,
                confidence: winner.confidence,
                task: winner.task.clone(),
                reason: winner.reason.clone(),
                meeting: seg.meeting,
            });
        }
    }

    // Rule 2: union across devices by strength.
    let mut segments: Vec<Segment> = Vec::new();
    for (start, end, covering) in sweep(&pool) {
        let Some(winner) = covering
            .iter()
            .map(|index| &pool[*index])
            .min_by_key(|iv| key(iv, false))
        else {
            continue;
        };
        let meeting = covering
            .iter()
            .any(|index| pool[*index].meeting || pool[*index].state == "MEETING");
        segments.push(Segment {
            start,
            end,
            state: winner.state.clone(),
            source: winner.source.clone(),
            confidence: winner.confidence,
            task: winner.task.clone(),
            reason: winner.reason.clone(),
            meeting,
        });
    }

    // Rule 3: the server's inference fills only what no device observed. Union the inferences first: two
    // concurrent sessions (two tabs) or a duplicated row would otherwise fill the same unobserved minute
    // twice.
    if !server.is_empty() {
        let observed: Vec<(i64, i64)> = segments.iter().map(|s| (s.start, s.end)).collect();
        for iv in union_server(&server) {
            segments.extend(uncovered(&iv, &observed));
        }
    }

    segments.sort_by_key(|segment| segment.start);
    merge(segments)
}

/// Merge overlapping server inferences into disjoint ones (strongest state and highest confidence win
/// the merged stretch; the server only infers UNKNOWN/DISCONNECTED, so this is a plain union).
fn union_server(server: &[Iv]) -> Vec<Iv> {
    let mut sorted: Vec<&Iv> = server.iter().collect();
    sorted.sort_by_key(|iv| (iv.start, iv.end));
    let mut merged: Vec<Iv> = Vec::new();
    for iv in sorted {
        if let Some(previous) = merged.last_mut()
            && iv.start <= previous.end
        {
            let state = if rank(&previous.state, None) <= rank(&iv.state, None) {
                previous.state.clone()
            } else {
                iv.state.clone()
            };
            previous.end = previous.end.max(iv.end);
            previous.state = state;
            previous.confidence = previous.confidence.max(iv.confidence);
        } else {
            merged.push(iv.clone());
        }
    }
    merged
}

/// The parts of `iv` that overlap none of `observed` (sorted, non-overlapping).
fn uncovered(iv: &Iv, observed: &[(i64, i64)]) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut cursor = iv.start;
    for (start, end) in observed {
        if *end <= cursor {
            continue;
        }
        if *start >= iv.end {
            break;
        }
        if *start > cursor {
            out.push(server_segment(iv, cursor, *start));
        }
        cursor = cursor.max(*end);
        if cursor >= iv.end {
            break;
        }
    }
    if cursor < iv.end {
        out.push(server_segment(iv, cursor, iv.end));
    }
    out
}

fn server_segment(iv: &Iv, start: i64, end: i64) -> Segment {
    Segment {
        start,
        end,
        state: iv.state.clone(),
        source: "server_derived".to_owned(),
        confidence: iv.confidence,
        task: None,
        reason: None,
        meeting: false,
    }
}

fn merge(segments: Vec<Segment>) -> Vec<Segment> {
    let mut merged: Vec<Segment> = Vec::new();
    for segment in segments {
        if let Some(previous) = merged.last_mut()
            && previous.end == segment.start
            && previous.state == segment.state
            && previous.source == segment.source
            && previous.task == segment.task
            && previous.reason == segment.reason
            && previous.meeting == segment.meeting
        {
            previous.end = segment.end;
            previous.confidence = previous.confidence.min(segment.confidence);
            continue;
        }
        merged.push(segment);
    }
    merged
}

// ── Totals ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Totals {
    pub active_ms: i64,
    pub idle_ms: i64,
    pub away_ms: i64,
    pub meeting_ms: i64,
    pub task_active_ms: i64,
    pub unknown_ms: i64,
    /// Time known to be BREAK (a subset of `away_ms`): a declared break is never reported as idleness.
    pub break_ms: i64,
    pub by_source: BTreeMap<String, BTreeMap<String, i64>>,
    pub by_hour: [i64; 24],
    /// ACTIVE time per 30-minute slot of the day window (slot 0 starts at the window start). Always at least
    /// `SLOTS_PER_DAY` long (a 25-hour local day in a non-UTC zone has 50); every millisecond of `active_ms`
    /// lands in exactly one slot, so `by_slot.iter().sum() == active_ms`. In production the window is the UTC
    /// day, so the slots are UTC half-hours.
    pub by_slot: Vec<i64>,
    pub by_task: BTreeMap<String, i64>,
    /// Indicators from `anomaly::detect`, set by the store layer.
    pub anomalies: Vec<serde_json::Value>,
}

impl Totals {
    pub fn observed_ms(&self) -> i64 {
        self.active_ms + self.idle_ms + self.away_ms + self.unknown_ms
    }
}

/// Local-time arithmetic the hour heatmap and day windows need. Implemented here only for UTC and fixed
/// offsets; a real zone database is owner decision D-T1.
pub trait ZoneRules: Send + Sync {
    /// The UTC offset (milliseconds east) in effect at `epoch_ms`.
    fn utc_offset_ms(&self, epoch_ms: i64) -> i64;
    /// The UTC instant (epoch ms) of local midnight at the start of `date`.
    fn local_midnight_ms(&self, date: NaiveDate) -> i64;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UtcZone;

impl ZoneRules for UtcZone {
    fn utc_offset_ms(&self, _epoch_ms: i64) -> i64 {
        0
    }
    fn local_midnight_ms(&self, date: NaiveDate) -> i64 {
        days_since_epoch(date) * 86_400_000
    }
}

/// A constant offset east of UTC (milliseconds). Used by tests to exercise half-hour zones.
#[derive(Debug, Clone, Copy)]
pub struct FixedZone(pub i64);

impl ZoneRules for FixedZone {
    fn utc_offset_ms(&self, _epoch_ms: i64) -> i64 {
        self.0
    }
    fn local_midnight_ms(&self, date: NaiveDate) -> i64 {
        days_since_epoch(date) * 86_400_000 - self.0
    }
}

fn days_since_epoch(date: NaiveDate) -> i64 {
    let epoch = NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or(NaiveDate::MIN);
    date.signed_duration_since(epoch).num_days()
}

/// Fold a reconciled timeline into the numbers the dashboards show. `active_ms` counts ACTIVE and FOCUS;
/// `task_active_ms` is the part of it with a task attached. MEETING-state time (sitting in a call without
/// interacting) is NOT idle and is reported as `meeting_ms`; ACTIVE time inside a meeting counts in BOTH.
pub fn summarize(segments: &[Segment], zone: &dyn ZoneRules, window_start: i64) -> Totals {
    let mut totals = Totals {
        by_slot: vec![0; SLOTS_PER_DAY],
        ..Totals::default()
    };
    for segment in segments {
        let ms = segment.ms();
        let state = segment.state.as_str();
        let active = matches!(state, "ACTIVE" | "FOCUS");
        let label = if active { "ACTIVE" } else { state };
        *totals
            .by_source
            .entry(segment.source.clone())
            .or_default()
            .entry(label.to_owned())
            .or_insert(0) += ms;
        if active {
            totals.active_ms += ms;
            add_hours(&mut totals.by_hour, segment.start, segment.end, zone);
            add_slots(
                &mut totals.by_slot,
                window_start,
                segment.start,
                segment.end,
            );
            if let Some(task) = &segment.task {
                totals.task_active_ms += ms;
                *totals.by_task.entry(task.clone()).or_insert(0) += ms;
            }
        } else if state == "IDLE" {
            totals.idle_ms += ms;
        } else if state == "AWAY" {
            totals.away_ms += ms;
            if segment.reason.as_deref() == Some("break") {
                totals.break_ms += ms;
            }
        } else if matches!(state, "UNKNOWN" | "DISCONNECTED") {
            totals.unknown_ms += ms;
        }
        if segment.meeting || state == "MEETING" {
            totals.meeting_ms += ms;
        }
    }
    totals
}

/// Width of one heatmap slot.
pub const SLOT_MS: i64 = 1_800_000;
/// Slots in a 24-hour window.
pub const SLOTS_PER_DAY: usize = 48;

/// Spread `[start, end)` over 30-minute slots counted from `window_start`, splitting at each slot boundary.
/// Pure interval overlap at millisecond precision: nothing is rounded and nothing is copied, so the slots sum to
/// exactly `end - start` (for the part at or after `window_start`; segments are clipped to the window upstream).
fn add_slots(slots: &mut Vec<i64>, window_start: i64, start: i64, end: i64) {
    let mut t = start.max(window_start);
    while t < end {
        let index = (t - window_start).div_euclid(SLOT_MS);
        let boundary = window_start + (index + 1) * SLOT_MS;
        let step = end.min(boundary) - t;
        let index = usize::try_from(index).unwrap_or(0);
        if slots.len() <= index {
            slots.resize(index + 1, 0);
        }
        slots[index] += step;
        t += step;
    }
}

/// Spread `[start, end)` over local hours, splitting at each hour boundary.
fn add_hours(buckets: &mut [i64; 24], start: i64, end: i64, zone: &dyn ZoneRules) {
    let mut t = start;
    while t < end {
        let offset = zone.utc_offset_ms(t);
        let local = t + offset;
        let hour = local.div_euclid(3_600_000).rem_euclid(24);
        let boundary = (local.div_euclid(3_600_000) + 1) * 3_600_000 - offset;
        let step = end.min(boundary) - t;
        // `usize::try_from` cannot fail for 0..24; the fallback keeps the library free of unwrap.
        buckets[usize::try_from(hour).unwrap_or(0)] += step;
        t += step;
    }
}

/// `[start, end)` of a local calendar day as epoch milliseconds. The end is the next date's midnight, not
/// start + 24 h, so a 23- or 25-hour day across a DST change is exact for a real zone.
pub fn day_window(date: NaiveDate, zone: &dyn ZoneRules) -> (i64, i64) {
    let next = date.succ_opt().unwrap_or(date);
    (zone.local_midnight_ms(date), zone.local_midnight_ms(next))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    fn iv(source: &str, state: &str, start: i64, end: i64, device: &str, confidence: i32) -> Iv {
        Iv {
            source: source.into(),
            state: state.into(),
            start: start * MIN,
            end: end * MIN,
            device: Some(device.into()),
            session: None,
            confidence,
            task: None,
            reason: None,
            meeting: false,
        }
    }

    fn states(segments: &[Segment]) -> Vec<(i64, i64, &str, &str)> {
        segments
            .iter()
            .map(|s| {
                (
                    s.start / MIN,
                    s.end / MIN,
                    s.state.as_str(),
                    s.source.as_str(),
                )
            })
            .collect()
    }

    #[test]
    fn a_better_source_wins_its_instants_and_a_lesser_one_fills_the_rest() {
        // The cursor engine saw minutes 10-20 (IDLE); the legacy renderer claimed 0-30 ACTIVE.
        let intervals = [
            iv("legacy_renderer", "ACTIVE", 0, 30, "d1", 30),
            iv("cursor_primary", "IDLE", 10, 20, "d1", 90),
        ];
        assert_eq!(
            states(&reconcile(&intervals, 0, 60 * MIN)),
            [
                (0, 10, "ACTIVE", "legacy_renderer"),
                (10, 20, "IDLE", "cursor_primary"),
                (20, 30, "ACTIVE", "legacy_renderer"),
            ],
            "a better source reporting IDLE beats a lesser one reporting ACTIVE"
        );
    }

    #[test]
    fn devices_are_unioned_by_strength_and_never_double_counted() {
        let intervals = [
            iv("cursor_primary", "IDLE", 0, 60, "laptop", 90),
            iv("cursor_primary", "ACTIVE", 20, 40, "phone", 90),
        ];
        let segments = reconcile(&intervals, 0, 60 * MIN);
        assert_eq!(
            states(&segments),
            [
                (0, 20, "IDLE", "cursor_primary"),
                (20, 40, "ACTIVE", "cursor_primary"),
                (40, 60, "IDLE", "cursor_primary"),
            ]
        );
        let totals = summarize(&segments, &UtcZone, 0);
        assert_eq!((totals.active_ms, totals.idle_ms), (20 * MIN, 40 * MIN));
        assert_eq!(totals.observed_ms(), 60 * MIN, "never more than the window");
    }

    #[test]
    fn the_server_only_fills_what_no_device_observed_and_unions_its_own_inferences() {
        let mut server_a = iv("server_derived", "UNKNOWN", 0, 60, "x", 20);
        server_a.device = None;
        server_a.session = Some("s1".into());
        let mut server_b = server_a.clone();
        server_b.session = Some("s2".into()); // a second tab over the same hour
        let observed = iv("cursor_primary", "ACTIVE", 10, 20, "d1", 90);
        let segments = reconcile(&[server_a, server_b, observed], 0, 60 * MIN);
        let totals = summarize(&segments, &UtcZone, 0);
        assert_eq!(totals.active_ms, 10 * MIN);
        assert_eq!(
            totals.unknown_ms,
            50 * MIN,
            "two concurrent sessions are one hour, not two"
        );
    }

    #[test]
    fn meeting_is_an_overlay_not_a_state() {
        let mut active = iv("cursor_primary", "ACTIVE", 0, 10, "d1", 90);
        active.task = Some("task-1".into());
        let meeting = iv("server_meeting", "MEETING", 5, 20, "call", 95);
        let totals = summarize(&reconcile(&[active, meeting], 0, 30 * MIN), &UtcZone, 0);
        assert_eq!(totals.active_ms, 10 * MIN);
        assert_eq!(
            totals.meeting_ms,
            20 * MIN - 5 * MIN,
            "ACTIVE inside the call counts in both"
        );
        assert_eq!(totals.task_active_ms, 10 * MIN);
        assert_eq!(totals.by_task["task-1"], 10 * MIN);
        assert_eq!(totals.idle_ms, 0, "sitting in a call is not idleness");
    }

    #[test]
    fn a_declared_break_outranks_idle_and_is_tracked_separately() {
        let mut away = iv("cursor_primary", "AWAY", 0, 10, "d1", 90);
        away.reason = Some("break".into());
        let idle = iv("cursor_primary", "IDLE", 0, 10, "d2", 90);
        let totals = summarize(&reconcile(&[away, idle], 0, 10 * MIN), &UtcZone, 0);
        assert_eq!(
            (totals.away_ms, totals.break_ms, totals.idle_ms),
            (10 * MIN, 10 * MIN, 0)
        );
    }

    #[test]
    fn hours_are_split_at_local_boundaries() {
        // 09:50 to 10:20 UTC is active; in a +05:30 zone that is 15:20 to 15:50, all in local hour 15.
        let start = (9 * 60 + 50) * MIN;
        let segments = [Segment {
            start,
            end: start + 30 * MIN,
            state: "ACTIVE".into(),
            source: "cursor_primary".into(),
            confidence: 90,
            task: None,
            reason: None,
            meeting: false,
        }];
        let utc = summarize(&segments, &UtcZone, 0);
        assert_eq!((utc.by_hour[9], utc.by_hour[10]), (10 * MIN, 20 * MIN));
        let ist = summarize(&segments, &FixedZone(5 * 3_600_000 + 30 * MIN), 0);
        assert_eq!(ist.by_hour[15], 30 * MIN);
        assert_eq!(ist.by_hour.iter().sum::<i64>(), 30 * MIN);
    }

    #[test]
    fn day_windows_are_midnight_to_midnight() {
        let day = NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        let (start, end) = day_window(day, &UtcZone);
        assert_eq!(end - start, 86_400_000);
        assert_eq!(start % 86_400_000, 0);
        let (ist_start, _) = day_window(day, &FixedZone(5 * 3_600_000 + 30 * MIN));
        assert_eq!(
            start - ist_start,
            5 * 3_600_000 + 30 * MIN,
            "local midnight is earlier in UTC east of Greenwich"
        );
    }
    // ── 30-minute slots ────────────────────────────────────────────────────────────────────────
    const HOUR: i64 = 60 * MIN;
    const DAY: i64 = 24 * HOUR;

    fn active(start: i64, end: i64) -> Segment {
        Segment {
            start,
            end,
            state: "ACTIVE".into(),
            source: "cursor_primary".into(),
            confidence: 90,
            task: None,
            reason: None,
            meeting: false,
        }
    }

    /// An interval in epoch milliseconds (the `iv` helper above takes minutes).
    fn ivms(source: &str, state: &str, start: i64, end: i64, device: &str) -> Iv {
        Iv {
            start,
            end,
            ..iv(source, state, 0, 0, device, 90)
        }
    }

    /// Non-zero slots as `(index, minutes)`.
    fn slots_of(segments: &[Segment], window_start: i64) -> Vec<(usize, i64)> {
        summarize(segments, &UtcZone, window_start)
            .by_slot
            .iter()
            .enumerate()
            .filter(|(_, ms)| **ms != 0)
            .map(|(index, ms)| (index, ms / MIN))
            .collect()
    }

    #[test]
    fn slots_follow_interval_overlap_not_start_time() {
        let at = |h: i64, m: i64| h * HOUR + m * MIN;
        // 09:00-10:00 -> slots 18, 19 (30 min each)
        assert_eq!(
            slots_of(&[active(at(9, 0), at(10, 0))], 0),
            [(18, 30), (19, 30)]
        );
        // 09:30-10:30 -> slots 19, 20
        assert_eq!(
            slots_of(&[active(at(9, 30), at(10, 30))], 0),
            [(19, 30), (20, 30)]
        );
        // 11:45-14:15 -> 15 + 4x30 + 15 minutes over SIX slots (23..=28), not five
        assert_eq!(
            slots_of(&[active(at(11, 45), at(14, 15))], 0),
            [(23, 15), (24, 30), (25, 30), (26, 30), (27, 30), (28, 15)]
        );
        // 18:00-19:00 -> slots 36, 37
        assert_eq!(
            slots_of(&[active(at(18, 0), at(19, 0))], 0),
            [(36, 30), (37, 30)]
        );
        // 08:30-09:30 -> slots 17, 18
        assert_eq!(
            slots_of(&[active(at(8, 30), at(9, 30))], 0),
            [(17, 30), (18, 30)]
        );
    }

    #[test]
    fn slots_keep_millisecond_precision_and_sum_to_active() {
        // Odd millisecond edges, several events inside one slot, one spanning a boundary.
        let segments = [
            active(9 * HOUR + 7, 9 * HOUR + 1_001),
            active(9 * HOUR + 5_000, 9 * HOUR + 29 * MIN + 59_999),
            active(9 * HOUR + 29 * MIN + 59_999, 9 * HOUR + 30 * MIN + 3),
        ];
        let totals = summarize(&segments, &UtcZone, 0);
        assert_eq!(totals.by_slot.iter().sum::<i64>(), totals.active_ms);
        // seg 1 + seg 2, plus the 1 ms of seg 3 before the 09:30 boundary; the other 3 ms fall in slot 19
        assert_eq!(
            totals.by_slot[18],
            (1_001 - 7) + (29 * MIN + 59_999 - 5_000) + 1
        );
        assert_eq!(totals.by_slot[19], 3);
    }

    #[test]
    fn overlapping_sources_count_a_minute_once() {
        let legacy = ivms("legacy_os", "ACTIVE", 9 * HOUR, 10 * HOUR, "d1");
        let cursor = ivms(
            "cursor_primary",
            "ACTIVE",
            9 * HOUR + 15 * MIN,
            9 * HOUR + 45 * MIN,
            "d1",
        );
        let other_device = ivms(
            "cursor_primary",
            "ACTIVE",
            9 * HOUR,
            9 * HOUR + 30 * MIN,
            "d2",
        );
        let segments = reconcile(&[legacy, cursor, other_device], 0, DAY);
        let totals = summarize(&segments, &UtcZone, 0);
        assert_eq!(
            totals.active_ms, HOUR,
            "09:00-10:00 is one hour of presence, however many sources saw it"
        );
        assert_eq!(totals.by_slot.iter().sum::<i64>(), HOUR);
        assert_eq!(
            (totals.by_slot[18], totals.by_slot[19]),
            (30 * MIN, 30 * MIN)
        );
    }

    #[test]
    fn utc_midnight_crossing_splits_across_two_day_windows() {
        let segments_of = |w0: i64, w1: i64| {
            let ivs = [ivms(
                "cursor_primary",
                "ACTIVE",
                DAY - 15 * MIN,
                DAY + 15 * MIN,
                "d1",
            )];
            summarize(&reconcile(&ivs, w0, w1), &UtcZone, w0)
        };
        let first = segments_of(0, DAY);
        let second = segments_of(DAY, 2 * DAY);
        assert_eq!((first.by_slot[47], first.active_ms), (15 * MIN, 15 * MIN));
        assert_eq!((second.by_slot[0], second.active_ms), (15 * MIN, 15 * MIN));
    }

    #[test]
    fn day_window_slot_zero_starts_at_the_window() {
        // A +05:30 rollup zone: local midnight is 18:30 UTC the day before; slot 0 is 00:00-00:30 local.
        let zone = FixedZone(5 * 3_600_000 + 30 * MIN);
        let day = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let (w0, _) = day_window(day, &zone);
        let local_0900 = w0 + 9 * HOUR;
        let totals = summarize(&[active(local_0900, local_0900 + HOUR)], &zone, w0);
        assert_eq!(
            (totals.by_slot[18], totals.by_slot[19]),
            (30 * MIN, 30 * MIN)
        );
        assert_eq!(
            totals.by_hour[9], HOUR,
            "the hourly view of the same time is unchanged"
        );
    }
}
