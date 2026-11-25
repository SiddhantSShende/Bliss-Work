# D-T1 — Time-zone / DST library for task-svc deadline and recurrence rules

**Status:** needs owner approval of a new dependency; nothing implemented that depends on it
**Scope:** `task-svc`: `resolve_deadline` (legacy `deadlines.py`), the schedule worker's recurrence maths (`schedule_worker.py`),
and schedule creation inside task creation (`tasks_write.py`). Also relevant to any other service that computes local times.

## Exact legacy behaviour

- `resolve_deadline(rule, occurrence_at)`: RELATIVE MINUTES/HOURS add elapsed time; RELATIVE DAYS add calendar days on the wall clock of
  the rule's IANA zone ("a day is a day across DST"); FIXED_TIME is a time of day on the occurrence's own date in that zone.
- DST edge cases are Python `zoneinfo` `fold=0`: a time that does not exist (spring forward, 02:30) resolves FORWARD by the gap
  (03:30); a time that happens twice (clocks go back) resolves to its FIRST occurrence. The legacy code says it relies on this "on purpose and
  covered by tests".
- Rules carry an IANA name (`America/New_York` etc.), up to 64 characters, supplied by the client.

## What the Rust workspace has

- **No time-zone crate** (`chrono-tz`, `jiff`, `time-tz`) is in `Cargo.toml` or `Cargo.lock`. `chrono` 0.4.45 IS in the lock file and is a direct
  dependency of telemetry-svc (`telemetry-svc/Cargo.toml`), although `deny.toml` (D-08, RUSTSEC-2026-0543, informational) says it should only
  reach the graph through `rskafka` and that `tools/dev/audit.sh` fails if anything else depends on it; with rskafka replaced by rdkafka (D-10)
  that supply-chain note and the audit script need re-checking regardless of this decision. A new crate cannot be added by hand-editing `Cargo.lock` (it needs checksums and a download), and `deny.toml` licence
  and advisory policy must be re-run for it.
- Fixed-offset ISO-8601 parsing needs none and is already hand-written (`schedules.rs`).

## Options

| Option | Consequence | Risk |
|---|---|---|
| A — Add `jiff` (bundled tz database, `fold`-style disambiguation is configurable) | Clean DST semantics in Rust; one new dependency with its own transitive set. | Supply-chain review (D-08/D-09 gate); the disambiguation must be pinned to Python's fold=0 by a differential test over all zones and DST transitions. |
| B — Add `chrono-tz` | Widely used; `chrono` is already in the workspace (telemetry-svc), so only `chrono-tz` and its tz data are new. | Depends on the unresolved D-08 status of `chrono`; same differential requirement. |
| C — Do the arithmetic in PostgreSQL (`AT TIME ZONE`) | No new crate. | PostgreSQL resolves an ambiguous local time to the SECOND occurrence by default, unlike Python's first; a correction layer is required and the host tz database version may differ from Python's. Harder to unit test. |

**Recommendation: A**, with a differential suite that compares Rust against real `zoneinfo` for every IANA zone across a span of years
including each transition (and an explicit test of the spring-forward and fall-back cases above). C is acceptable only if the owner
refuses a new dependency, and then needs the same suite against PostgreSQL.

## Decisions required from the owner

1. Approve option A, B or C.
2. If A or B: approve the dependency and its licence/advisory entries in `deny.toml`, and the tz-database source (bundled versus system).
3. Confirm the legacy `fold=0` behaviour is the contract to preserve (gap resolves forward; ambiguity resolves to the first occurrence).

## Blocked until answered

`resolve_deadline`, the schedule worker's `next_run` computation for DAILY/WEEKLY/MONTHLY series, and creation of scheduled or recurring
tasks. Everything that does not depend on zone arithmetic (sweeper, list/cancel/reschedule, reassign, comments, reviews) is written.

## Update: telemetry-svc analytics (2026-11-20)

The telemetry reconciliation (`reconcile.rs`: hour heatmap and day windows) and analytics (`today`, day bounds) also need local-time arithmetic. They are written behind a `ZoneRules` trait with UTC and fixed-offset implementations only, and `ROLLUP_TIMEZONE` other than UTC is now rejected at startup. **If production sets a non-UTC `ROLLUP_TIMEZONE`, the Rust telemetry-svc cannot start until this decision is made.** Please state the production value (or confirm UTC) with the decision above. A time-zone crate (option A or B) would implement `ZoneRules` for both services.
