# Cursor-primary activity measurement

**Purpose.** How BlissWork measures when a person is active, idle, away or in a meeting from keyboard and pointer activity, how that measurement takes precedence over the earlier (legacy) accounting, how several devices are combined without counting any minute twice, and what is and is not verified.
**Scope.** The shared engine, the telemetry-svc ingest/reconcile/storage path, the web and desktop clients, the org setting, and the dashboard. The record as a whole (what else is collected, who sees it, retention, nightly jobs) stays in [TELEMETRY.md](TELEMETRY.md). Mobile is not covered (§6).
**Phase 7 validation** ([CURSOR_PRIMARY_TELEMETRY_VALIDATION_REPORT.md](CURSOR_PRIMARY_TELEMETRY_VALIDATION_REPORT.md)) found and fixed four accuracy defects in this implementation and recorded the open ones; its verdict is **NO-GO** until real Windows/macOS/Firefox/Safari runs exist. Read it before relying on any claim below.
**Last verified:** 2026-11-05 against the working tree, on a scratch Postgres 17 and Node/jsdom. **Not deployed. Not run on Windows, macOS or a real Linux desktop session.** Nothing here has touched production.

> Written to the path the task named. The repo's [documentation standards](DOCUMENTATION_STANDARDS.md) would place a long-lived subsystem description under `docs/architecture/`; move it there if that is preferred, and keep the link in `TELEMETRY.md` §10 pointing at it.

---

## 1. Current implementation

Status words follow the documentation standards. "Verified" names the evidence.

| Part | Status | Evidence |
|---|---|---|
| Engine (`packages/shared/src/activity/`) | **Implemented / verified** | 47 unit tests incl. a seeded fuzz (no overlap, never backwards, whatever order signals arrive); `tsc` clean |
| Server reconciler (`app/reconcile.py`) | **Implemented / verified** | 30 pure tests incl. the five precedence examples in the brief, cross-device union, DST, order-independence fuzz |
| Ingest, storage, settings, rollup, prune, purge | **Implemented / verified** | 21 integration tests on real Postgres (forced RLS, idempotency, refusals, skew, quota, derivation, rollup, summary, export, roster, prune guard); migration applied twice cleanly |
| Web client (window events) | **Implemented / verified** in jsdom | 15 controller tests + 9 bridge tests; **not run in a real browser** |
| Desktop Windows/macOS (OS idle counter) | **Implemented / unverified on the OS** | Sampler unit-tested (8); the controller's OS mode is tested against a fake counter. The real `powerMonitor.getSystemIdleTime()` was never read here |
| Desktop Linux | **Implemented as a different, weaker measurement** | Falls back to window events by design (§6). Unverified on a real Linux session |
| Dashboard (basis card, source breakdown, org setting, tracking status) | **Implemented / verified** in jsdom | 13 component tests; `check-locales` passes; **not seen in a browser** |
| Deployed | **No** | Nothing was committed, deployed, or published |

## 2. Architecture

```
 keyboard / pointer ──► window events (web, Linux desktop) ─┐
 OS idle counter + lock/suspend (Windows, macOS) ───────────┤
                                                            ▼
                                       ActivityEngine  (packages/shared, pure, clock-free)
                                                            │ intervals
                                                            ▼
                         IntervalOutbox (localStorage, per user, ack-based deletion)
                                                            │ IntervalUploader (batch ≤100, backoff)
                                                            ▼
        POST /telemetry/intervals ─► validate + skew-correct ─► activity_intervals (source=cursor_primary)
 legacy beacon ─► telemetry-svc derives intervals from what it CREDITED ─► activity_intervals (source=legacy_*)
                                                            │
                          reconcile.py  (the only place precedence is decided)
                                                            │
                activity_daily.rec_* (derived, recomputable)  +  live "today" for one member
                                                            ▼
                        summary / export / roster  ──►  dashboard
```

Extending `telemetry-svc` only; no new service. The legacy beacon, sessions, sweeper, Kafka consumer and legacy rollups are unchanged apart from the two items in §4.5.

### 2.1 The engine

One state machine, three runtimes (browser tab, Electron renderer, tests). It never reads a clock: every call carries its own time.

- **ACTIVE** while the gap between meaningful inputs stays under the idle threshold. When the threshold passes, ACTIVE is **closed at the last input**, not when idleness was noticed: the minutes spent waiting to be sure are not credited. A lone input is therefore a zero-length span and is dropped.
- **IDLE** from the last input onward. An input already older than the threshold *when observed* (an OS counter reading "61 minutes ago" after a sleep) is a statement of idleness, not evidence of activity.
- **AWAY** with a reason (`lock`, `suspend`, `break`, `quit`); a declared break stays distinguishable from idleness. Input does not wake a paused engine.
- **MEETING** replaces would-be IDLE; an ACTIVE interval during a meeting stays ACTIVE and gains the `meeting` evidence token.
- **FOCUS** is ACTIVE on a declared task (an id, never a title).
- **When observation ends** (stop, lock/suspend, the tab hiding, a frozen process) an open ACTIVE interval is closed at the **last input**, and the quiet time since is recorded as IDLE (MEETING in a meeting) — exactly what happens when the engine keeps running. Closing it at the end time instead credited up to a whole idle threshold of silence as active (found in Phase 7).
- A tick more than 3 minutes after the last (a frozen tab, a suspended VM) is **not claimed as any state**. An honest hole, not invented minutes.
- Long states are cut at 5 minutes (rest states 15) so a crash loses a bounded amount; ACTIVE is never cut past its last input.
- Pointer movement goes through `PointerFilter`: it measures the **extent** of relative movement inside a 1 s window, not path length, so a sensor jittering ±1 px at 1000 Hz never passes (measured: 0 of 5,000,000 jitter events accepted).

### 2.2 Two sources, deliberately different

| | Window events | OS counter |
|---|---|---|
| Where | web; desktop Linux | desktop Windows, macOS |
| Sees | input landing in this window | input anywhere on the machine |
| When it cannot see | **says nothing** (observing=false while hidden or unfocused) | says nothing if the counter cannot be read twice in a row |
| IDLE means | "no input in BlissWork" | "no input on this computer" |
| Listeners | pointer, click, key, wheel, scroll, touch | none; polls every 10 s |

An engine that cannot observe does not report IDLE. Silence leaves a gap that the reconciler fills from other devices or labels UNKNOWN. In OS mode the engine starts unobserved and only begins after the first successful read.

### 2.3 Source precedence and legacy fallback (`reconcile.py`)

1. **Per device**, the most authoritative source that observed an instant wins that instant: `cursor_primary > legacy_os > legacy_renderer > server_derived`. A lesser source is consulted only for instants the better one did not observe. The choice is made instant by instant, so there is no "mode": legacy is the fallback whenever the cursor engine is silent, and the cursor engine resumes authority the moment it is back.
2. A better source reporting IDLE beats a lesser one reporting ACTIVE. This is deliberate: the legacy renderer cannot see input that goes to other windows.
3. **Across devices** states are unioned by strength: `ACTIVE/FOCUS > MEETING > AWAY(break) > IDLE > AWAY(other) > DISCONNECTED > UNKNOWN`. A person interacting on any device is active.
4. `server_derived` is the server's own inference (a connected session with nothing behind it). It fills only instants **no** device observed, and only as UNKNOWN.
5. **Durations are never added.** The output is a partition of the window; totals cannot exceed it. (Fuzzed.)
6. Meeting time is an overlay, not a state.

### 2.4 Cross-device methodology

Per device first, then across devices, as a sweep line over interval endpoints. For each instant, the winning interval per device is chosen by tier then confidence; the winners across devices are then combined by state strength. Two devices both ACTIVE for the same hour yield one hour. Laptop ACTIVE 09:00–10:00 and phone ACTIVE 09:30–10:30 yield 90 minutes. Devices are identified by a random per-install UUID (`activityDevice.ts`); it is not derived from hardware, account or network. Clients that send no device id are resolved per session so they cannot collapse into each other.

## 3. Wire contract and storage

`POST /telemetry/intervals` (60/min per verified user). Body: `{deviceId, batchId, clientNow, platform, intervals[1..200]}`; each interval `{id, state, source:"cursor_primary", startedAt, endedAt, confidence, evidence[], taskId?, reason?}`. Every model is `extra="forbid"`: there is nowhere to put a coordinate, a title or a key, so a client cannot smuggle one in (tested). Identity comes from the token, never the body.

The reply says what happened to every interval: stored, already stored (idempotent: ids are deterministic per user/device/source/id), or **permanently refused** with a reason (`ends_in_future`, `too_old`, `duration_too_long`, `tracking_disabled`, `clock_unusable`, `daily_quota`). The client deletes all three; only a non-2xx means "send again". Intervals are validated against the server clock after **skew correction**: an offset larger than 2 minutes between `clientNow` and the server is corrected and recorded on the row (`clock_offset_ms`); ordinary latency is left alone.

### 3.1 Migration `0013_activity_intervals.sql`

Additive and idempotent (applied twice on a scratch database: only "already exists, skipping" notices; not flagged by `check-migration-backcompat`).

- `activity_intervals` — forced RLS via `apply_org_isolation`; `CHECK ended_at > started_at`; `CHECK (state='AWAY') = (reason IS NOT NULL)`; indexes `(org_id,user_id,started_at)`, `(org_id,started_at)`, `(received_at)`.
- `org_tracking_settings (org_id, enabled, idle_threshold_seconds, updated_at, updated_by)`.
- `user_sessions.device_id` (nullable).
- `activity_daily.rec_*` columns (active, idle, away, meeting, task_active, unknown, online, by_source, by_hour, by_task) and `reconciled_at`, all nullable.

**What is stored per interval:** ids, state, source, start/end, a 0–100 confidence, evidence *tokens* (`pointer`, `click`, `scroll`, `key`, `os_idle`, `meeting`, `lock`, `suspend`, `break`, `quit`), an away reason, an optional task id, a platform label. **Never stored:** cursor coordinates or paths, screenshots, recordings, keystroke contents, clipboard contents, window titles, URLs or page content. There is no column that could hold them (`\d activity_intervals`), and a source scan of the new files for coordinate/key/title/URL/clipboard reads found only unrelated identifiers named `key`.

## 4. Legacy migration strategy

1. **Nothing historical is rewritten.** Reconciled figures are written to *new* `rec_*` columns. A day with `reconciled_at IS NULL` keeps reading its legacy columns exactly as recorded and is labelled `legacy_unreconciled` in the source breakdown.
2. **Legacy keeps flowing and is restated, not trusted blindly.** On each beacon the server writes `legacy_renderer`/`legacy_os` intervals derived from what it **credited** (the server's clamped counters and the events that actually landed), never from the client's raw claim. Retries derive nothing twice.
3. **Mixed ranges are labelled.** A summary spanning both kinds reports `measurement: "mixed"`; the dashboard says the two parts are not directly comparable. A day summed across members is "reconciled" only if every member's was.
4. **Backfill is optional and recomputable.** `rec_*` can be rebuilt from stored intervals at any time (`rollup_day`). Intervals are pruned only after their day is reconciled, or after twice the retention window.
5. **Two changes to legacy behaviour** (both in `sessions.py`, both closing an inflation hole where one request with a fresh session id could book 24 h of active time): a *new* session's first beat is credited at most `FIRST_BEAT_MAX_CREDIT_MS` (default 120 s), and a user opening more than `MAX_NEW_SESSIONS_PER_MINUTE` (10) new sessions a minute gets no first-beat credit. Longer genuinely observed time arrives as validated intervals. This changes legacy totals for exceptional clients only.

## 5. Org setting and dashboard

- `GET /telemetry/settings` (any member — the rules are visible to the people they apply to) and `PUT` (org admin). `enabled` and `idleThresholdSeconds` (60–3600). Off: no intervals are accepted or derived for anyone in the org; already-recorded data is untouched. Clients pick changes up within about 15 minutes.
- Org Activity (admins): a settings card. My activity: a status line stating whether measurement is on, whether it sees this computer or only this window, and what is never recorded; plus a new disclosure bullet. Member Analytics: a "How this was measured" card (basis, active/idle/away/meetings/not observed, the per-source split, and the task split only when task time exists).
- Wording is deliberate: input activity "shows when someone was at their keyboard or mouse. It does not measure productivity or the quality of work", and "active, not tied to a task" is never framed as a shortfall.
- New namespace `activityMeasurement` in all nine locales. The eight non-English catalogs were written without native-speaker review, the same status as the existing catalogs (all non-English locales are `ready:false`).
- All new DTO fields are optional or defaulted: an older server's responses parse, and hand-built `DayBucket`s stay valid.

## 6. Platform capability

| Platform | Source | Lock | Suspend | Meeting | Verified here |
|---|---|---|---|---|---|
| Web | window events (visible **and** focused) | no | gap, not AWAY | in-app room only | jsdom only |
| Windows desktop | OS idle counter | yes | yes | in-app room **and** meeting window | unit only |
| macOS desktop | OS idle counter | yes | yes | same | unit only |
| Linux desktop | window events | **no event exists** | gap, not AWAY | same | unit only |
| Mobile | **none** | – | – | – | not implemented |

**No parity is claimed.** The OS counter is excluded on Linux because Electron reads it through the X11 screensaver extension, which under Wayland is absent or stuck at 0 — a counter stuck at 0 reads as "always active", the worst failure this feature could have. Web and Linux IDLE therefore mean only "no input in BlissWork".

## 7. Performance (measured 2026-11-05, this host, scratch Postgres 17, single process)

| Measurement | Result |
|---|---|
| Engine, an 8 h working day (27,840 calls) | 9.5 ms total, 0.34 µs/call |
| Engine flood, 2,000,000 `input()` | 55 ns/call (18 M/s) |
| Pointer filter, jitter | 8 ns/event |
| Engine memory | ~1.5 KB each |
| Reconcile one person-day, 240 / 480 / 1,322 / 2,264 intervals | 2.7 / 6.5 / 19.8 / 31.6 ms |
| Ingest, batch of 1 / 20 / 100 / 200 | 13 / 13 / 25 / 40 ms p50 |
| Ingest throughput, one in-process client | 1,365 intervals/s |
| Resend of 100 (all duplicates) | 23 ms |
| Live reconcile of one member's "today", 1,000-person org (480,000 intervals) | 16 ms p50 |
| Whole-day rollup, 1,000 people × 480 intervals | ~23 s, in a worker thread |
| Event-loop stall while that rollup ran | max 119 ms, p99 11 ms |

Three defects were found by these measurements and fixed before the numbers above were taken:

1. **Live reconcile scanned the whole org.** A `jsonb_array_elements` pair join hid the row count from the planner, which walked every interval of the day: 268 ms for *one* member, growing with org size. Now `org_id = … AND user_id = ANY(…)` on `idx_intervals_user_time` (268 → 16 ms).
2. **The rollup blocked the event loop for 1.46 s** (200 people's reconcile in pure Python on the loop). Now computed in a worker thread in chunks of 25 (max stall 1,459 → 119 ms; the roll takes ~30% longer, 18 → 23 s, a fair price for a background job every 15 minutes).
3. **Ingest inserted row by row** (one round trip each). Now one set-based `INSERT … ON CONFLICT DO NOTHING` (200-interval batch 182 → 40 ms).

On the client the DOM source accepts at most one input per kind per second, so a 1000 Hz mouse costs one comparison per event and one engine call per second.

## 8. Security and privacy assessment

| Concern | Control | Evidence |
|---|---|---|
| Cross-tenant read | Forced RLS on both new tables | integration test with two orgs |
| Identity spoofing | user/org from the verified token; body carries neither | contract has no such field; `extra="forbid"` |
| Smuggling content | closed schema, closed evidence vocabulary | tests post coordinates, titles, keys → 422 |
| Claiming a legacy/server source | `source` is a literal `cursor_primary` for clients | test |
| Time fabrication | future/age/duration limits, skew correction, union bounded by wall-clock | tests; fuzz |
| Storage flooding | 60 req/min per user, 200/batch, **10,000 stored intervals per user per 24 h** (`MAX_INTERVALS_PER_USER_DAY`) | quota test |
| Session-id farming for first-beat credit | clamp + flood rule | tests |
| Settings tampering | `PUT` requires org admin | test (403 for a member) |
| One user's backlog sent as another | outbox is owner-scoped and deleted on sign-out | tests |
| 500 instead of 422 on bad input | `PydanticCustomError` (a `ValueError` in a validator is un-serialisable by the 422 handler) | test; fixed for `deviceId` |
| Desktop IPC | `activity:os-input` rejects non-main windows; returns a number, a boolean and four signal names | code |

**Residual risks, stated plainly:**

- **Self-reported intervals can still be fabricated within the wall clock.** A modified client can claim ACTIVE for every minute it was connected. The record cannot prove a human was present; `source` labelling and the wall-clock bound limit the damage, not eliminate it. Do not use these figures as the sole basis for a decision about a person.
- A `taskId` is not verified to belong to the user.
- Org-setting changes are logged by the service but **not audit-logged to auth-svc**.
- The desktop-only legacy Windows tracker (`activity-tracker.ts`) still runs unconditionally. It is demoted by precedence, not removed.
- Notice-only basis for monitoring (no per-machine consent) is a legal/product decision this document cannot make — see `TELEMETRY.md` §7.

## 9. Known limitations

- **Table volume.** `activity_intervals` is not partitioned and holds roughly 500–2,000 rows per person per day (the seeded benchmark used 480). At 1,000 people and 90 days that is ~10⁸ rows; the nightly `DELETE` prune and index upkeep will become the cost. Tune `INTERVAL_RETENTION_DAYS` down, or partition by day like `activity_events`, before a large org. *Estimated, not observed.*
- `DISCONNECTED` is reserved and never produced.
- No client surface declares "working on task X", so `taskActiveMs` is 0 until one is wired. The engine, wire, storage and display support it (`CursorActivity.setTask`).
- Two tabs of one browser share an outbox without a lock; a cross-tab race can lose one interval, or send one twice (the server dedupes).
- Hidden-window timers are throttled by Chromium to ~1/min; the engine tolerates gaps up to 3 minutes and treats longer as unobserved.
- `pagehide` delivery is best-effort; what it cannot send stays in the outbox until the next load (up to 7 days / 2,000 intervals).
- A changed idle threshold restarts the engine, closing the open interval at that moment.
- No global kill switch beyond the per-org setting.
- Firefox/Safari: untested.
- The shared client uses `localStorage`; where it is unavailable the outbox is memory-only.

## 10. Operational instructions

Rollout order matters; **do not deploy individual pieces in isolation.**

1. `telemetry-svc` first. Migration `0013` runs at boot and is additive; old clients are unaffected. **[WRITE]**
2. Then web, then the desktop release (manual runbook: [DESKTOP_RELEASE.md](DESKTOP_RELEASE.md)).
3. A client that reaches a server without the route gets 404; the uploader treats 404/405 as "not yet" and keeps the data (bounded), so a skewed rollout loses nothing.

Rollback: set the org setting off (no new measurement; nothing recorded is touched). Rolling the service image back leaves the new columns and tables in place and harmless.

Settings (environment, no prefix): `FIRST_BEAT_MAX_CREDIT_MS` (120000), `MAX_NEW_SESSIONS_PER_MINUTE` (10), `MAX_INTERVALS_PER_USER_DAY` (10000), `INTERVAL_RETENTION_DAYS` (90). Re-reconcile a day: `ROLLUP_DAY=YYYY-MM-DD bash scripts/telemetry-rollup.sh` **[WRITE]**.

Tests (telemetry-svc needs `PYTHONPATH=../shared/kafka_stuck_metrics:../shared/db_pool_metrics` here; run each integration file in its own process):

```bash
cd packages/shared && npx vitest run src/activity src/types
cd packages/app    && npx vitest run src/lib/cursorActivity.test.ts src/lib/CursorActivityBridge.test.tsx src/lib/interval src/features
cd apps/desktop    && npx vitest run src/main/os-input.test.ts src/shared/os-activity.test.ts
cd services/telemetry-svc && .venv/bin/python -m pytest tests/test_reconcile.py
TELEMETRY_DATABASE_URL=… .venv/bin/python -m pytest tests/integration/test_cursor_primary_intervals.py
```

## 11. Regression status — what fails and why it is not this change

| Suite | Result | Notes |
|---|---|---|
| shared | 290 passed | |
| telemetry unit | 170 passed, 2 skipped | |
| telemetry integration, new file | 21 passed | |
| telemetry integration, 10 existing files | all pass | |
| `test_api_roundtrip` (18 fail / 12 pass), `test_activity_sessions_api`, `test_otlp_bridge`, `test_sessionizer` | fail | The agent-token endpoint they call was removed in `10d1735`. For `test_api_roundtrip` the failing set was run against an extract of HEAD on a fresh database: **identical** |
| app (whole) | 2,433 passed, 28 failed in 6 files | `CallRoom*`, `CallSpeakerFilmstrip`, `CallTile`, `useWhatsAppMediaForward`, `telemetryQueue` (backoff jitter test, deterministic failure, file unchanged) — none touch this change |
| desktop | 485 passed; 3 files fail to load | `notifier`, `notification-open`, `notification-read-state`: Electron is not installed in this checkout |
| `tsc` shared / app | clean | desktop: only `main-window-lifecycle.test.ts` (unchanged) |
| `check-locales` | OK, 21 namespaces | |
| `check-migrations` | fails on messaging 0034 and task-svc 014 duplicates | not this change; `0013` is not flagged |

## 12. Production-readiness checklist

- [x] Engine, reconciler, ingest, storage covered by tests that exercised them
- [x] Privacy: no field exists for forbidden data; closed schemas; scan of new code
- [x] RLS forced and tested across orgs
- [x] Idempotent migration, additive, backward-compatible
- [x] Legacy history untouched; mixed ranges labelled
- [x] Bounded: batch, rate, per-user daily quota, outbox, age
- [x] Performance measured; three defects found and fixed
- [ ] **Run on a real Windows desktop** (OS counter, lock/unlock, suspend, meeting window)
- [ ] **Run on a real macOS desktop**
- [ ] **Run in real Chrome, Firefox, Safari** (focus/blur semantics, hidden-tab throttling, pagehide delivery)
- [ ] Human review of the eight non-English catalogs before any locale is flipped to `ready:true`
- [ ] Legal/product sign-off on the notice-only monitoring basis
- [ ] Audit-log org-setting changes to auth-svc
- [ ] Decide whether to wire a task-focus surface, and whether mobile should report
- [ ] Load test at the real org size with real Kafka/Redis, beyond the 1,000-user single-process figure above
- [ ] Deploy in the order in §10, and verify on a live system

## 13. Related documentation

[TELEMETRY.md](TELEMETRY.md) (the record as a whole), [SECURITY.md](SECURITY.md), [THREAT_MODEL.md](THREAT_MODEL.md), [I18N.md](I18N.md), [DESKTOP_RELEASE.md](DESKTOP_RELEASE.md).

**Last verified:** 2026-11-05 against the working tree; not against a live system.
