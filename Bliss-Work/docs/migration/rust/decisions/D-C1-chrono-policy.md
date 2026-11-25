# D-C1 — `chrono` in the workspace (supply-chain policy versus actual use)

**Status:** investigated; needs an owner policy decision; nothing removed or added
**Scope:** `telemetry-svc`, `integrations-svc`, `deny.toml`, `tools/dev/audit.sh`, and the follow-on choice in [D-T1](D-T1-timezone-library.md).

## Evidence (from `Cargo.lock`, `tools/dev/audit.sh`, `deny.toml`, source)

- `chrono` 0.4.45 is in the lock file. Its **direct dependents are `telemetry-svc` and `integrations-svc`**. `rskafka` is no longer in the lock
  (the Kafka client is `rdkafka` 0.38.0, per D-10).
- `deny.toml` ignores RUSTSEC-2026-0543 (chrono unmaintained, informational, no vulnerability) with the stated condition "in the build graph only
  through rskafka". `tools/dev/audit.sh` enforces it: it **fails unless chrono's only direct dependent is `rskafka`**. As the tree stands that check
  fails (dependents are `integrations-svc telemetry-svc`), so the supply-chain gate is red or silently stale, independent of any new work.
- Actual requirement:
  - telemetry-svc (`src/intervals.rs`, `src/api.rs`, its tests): `DateTime<Utc>`, `Duration`, `SecondsFormat` for interval validation against the
    server clock, ISO-8601 output and the per-minute rate-limit window.
  - integrations-svc (`src/events.rs`, `src/finish.rs`): UTC `now()` and millisecond ISO formatting for event timestamps and cookie expiry.
  - Both need only UTC instants, arithmetic and RFC 3339 formatting; neither needs a time-zone database.
- `time`, `jiff` and `chrono-tz` are **not** in the lock file, so replacing chrono is itself a new-dependency decision (it cannot be done offline).

## Options

| Option | Consequence | Risk |
|---|---|---|
| A — Keep chrono; amend policy | Update the `deny.toml` reason and the `audit.sh` expected dependents to `telemetry-svc integrations-svc`; keep the informational ignore. | Accepts an unmaintained (informational) crate in two services; no code change. |
| B — Replace with `time` (or `jiff`) in both services | Removes the advisory; one maintained crate. Also a natural home for D-T1 if `jiff` is chosen. | New dependency (licence/advisory review), code change in two services, and a differential re-run for timestamp formatting. |
| C — Hand-roll UTC formatting with `std::time` | No dependency. | Reinvents date arithmetic (the schedules parser already hand-rolls a small part); more code to verify. |

**Recommendation: A now, B together with the D-T1 decision.** The advisory is informational, no untrusted input reaches chrono's parsing, and the
real defect is the stale gate. If `jiff` is approved for time zones (D-T1 option A), moving both services to it removes chrono in the same change.

## Decisions required from the owner

1. Accept chrono for telemetry-svc and integrations-svc (A), or require its removal (B or C).
2. If A: approve amending the `audit.sh` expectation and the `deny.toml` reason text.
3. If B: approve the replacement crate (ties to D-T1) and the dependency review.

## Not done

No change to `Cargo.toml`, `Cargo.lock`, `deny.toml` or `audit.sh`; the gate has not been run (it needs `cargo`, which is not run on this host).
