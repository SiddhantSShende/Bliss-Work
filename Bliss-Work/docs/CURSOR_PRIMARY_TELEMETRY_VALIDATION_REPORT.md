# Cursor-primary telemetry — validation report (Phase 7)

**Purpose.** Independent validation of the cursor-primary activity measurement described in [CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md](CURSOR_PRIMARY_TELEMETRY_IMPLEMENTATION.md): what was verified with real evidence, what was not testable here, what defects were found, and whether it is ready for production.
**Scope.** Engine, reconciler, ingest, rollup, dashboard API, web client, desktop sampler. Nothing was deployed, committed, published or migrated in production.
**Last verified:** 2026-11-05, working tree, on one shared Linux host (details in §1).

> **Verdict vocabulary.** **PASS** verified with actual evidence · **PARTIAL** some requirements verified · **FAIL** defect or incorrect behaviour confirmed · **NOT TESTED** required environment unavailable. A simulation is never reported as a real-device result.

## Final decision: **NO-GO**

Not because the software failed its tests — most of what could be tested here now passes — but because **the core claim ("native desktop tracking works") has not been observed on a single Windows or macOS machine, and the browsers that most users use besides Chromium were not run.** Those are required evidence, not nice-to-haves, and no amount of jsdom or Linux testing substitutes for them. One confirmed functional gap also remains (§10, D1: no server authority for meetings). The conditions to move to **CONDITIONAL GO** are listed in §12. Do not deploy until they are met and explicitly authorised.

---

## 1. Environment matrix

| Environment | Used | Notes |
|---|---|---|
| Host | Linux 6.14 (Ubuntu 25.04), 8 cores, 23 GB RAM, **swap exhausted (8190/8191 MB)** | **Shared with production containers** (`task-board-prod-*`) and other sessions. Only isolated scratch services of mine ran (own Postgres 17, Redis 7, server on loopback, ≤1 core). Absolute latencies are therefore pessimistic and noisy; relative comparisons against HEAD on the same host are sound. |
| Postgres | `postgres:17-alpine`, scratch container, non-superuser owning role, forced RLS | Not prod config (no pooler, default tuning). |
| Redis | `redis:7-alpine` scratch, `redis==5.2.1` client (production pin) | Used as the rate-limiter store. |
| Server | real `telemetry-svc` app under uvicorn, **1 worker** | Production runs 2 replicas. Only token verification was replaced in the load harness; middleware order, per-user limiter, dependencies and routes were real. |
| Real browser | **Chromium 130.0.6723.31**, headful, under Xvfb + xfwm4 | Input via CDP `Input.dispatch*` (trusted browser events). Virtual display. |
| Real Electron | **Electron 42.5.2 / Chromium 148**, Linux, under Xvfb | Main-process sampler only; the full app was not run (needs an auth backend). Input via `xdotool` (X11 XTest). |
| Windows | **not available** | NOT TESTED |
| macOS | **not available** | NOT TESTED |
| Wayland | **not available** (no compositor) | NOT TESTED |
| Firefox, Safari | **not installed** | NOT TESTED |
| Kafka consumer path | no broker | NOT TESTED (the cursor path does not use Kafka) |

The host being shared is disclosed because the brief forbids load-testing production. No production service was addressed; the risk was resource contention, kept to roughly one core.

## 2. Real-device results (Windows / macOS / Linux)

| Requirement | Windows | macOS | Linux X11 | Linux Wayland |
|---|---|---|---|---|
| Mouse / keyboard / scroll → OS idle counter resets | NOT TESTED | NOT TESTED | **PASS** (virtual X, synthetic input — see below) | NOT TESTED |
| Foreground/background, minimise, tray | NOT TESTED | NOT TESTED | NOT TESTED | NOT TESTED |
| Lock / unlock | NOT TESTED | NOT TESTED | NOT TESTED (no logind) | NOT TESTED |
| Sleep / wake | NOT TESTED | NOT TESTED | NOT TESTED | NOT TESTED |
| App crash and restart | NOT TESTED | NOT TESTED | NOT TESTED | NOT TESTED |
| Network drop | NOT TESTED | NOT TESTED | see §3 (browser) | NOT TESTED |
| Multiple desktop sessions | NOT TESTED | NOT TESTED | NOT TESTED | NOT TESTED |
| Permissions | NOT TESTED | NOT TESTED | n/a | NOT TESTED |

**What was actually observed (Linux X11, real Electron, real `powerMonitor`, my real sampler module, real X input from `xdotool`)** — a virtual display, not a physical device:

| Step | `idleSeconds` | `locked` | signals |
|---|---|---|---|
| first sample after `ready` (listeners attach lazily; no throw) | 2 | false | none |
| immediately after a real X mouse move | **0** | false | none |
| after 6 s of no input | **6** | false | none |
| immediately after a real X key press | **0** | false | none |
| after 11 s of no input | **11** | false | none |
| after a **1 px** jiggle and back | **0** | false | none |

Findings: the OS idle counter works on X11 and the sampler runs cleanly in real Electron (**PASS** for those items). **The OS counter has no jitter filter** — any motion, including a 1 px jiggle, resets it. In OS mode (Windows/macOS) a mouse jiggler or a vibrating desk therefore counts as ACTIVE; the `PointerFilter` that protects the browser path does not apply (**limitation L1**). Lock/suspend signals could not be generated here.

The claim that Linux's counter is unreliable under **Wayland** is *unverified*: the X11 counter works, Wayland was not available. The design excludes Linux from OS mode on that belief; evidence for it is documented-only.

**Differences between environments (documented, not observed):** Windows/macOS use the OS counter and lock/suspend signals; Linux and web use window events and cannot see lock; web cannot see suspend (a gap, not AWAY).

## 3. Browser results

**Chromium 130 (real, headful, real timers, real visibility and focus).** Idle threshold set to the 60 s minimum so phases stay short. Run 1: a continuous script. Run 2: single-input-kind bursts separated by 70 s quiet gaps so each kind is attributable (Run 1 phases fell inside the idle threshold of each other, so ACTIVE legitimately continued across them and cannot attribute kinds — see note).

| Check | Result | Verdict |
|---|---|---|
| Pointer events (real CDP mouse moves) | 14.1 s ACTIVE of 15 s, evidence `["pointer"]` only | **PASS** |
| Keyboard | 8.0 s of 10 s, evidence `["key"]` only | **PASS** |
| Scroll (wheel) | 9.0 s of 10 s, evidence `["scroll"]` only | **PASS** |
| Click | 9.0 s of 10 s, evidence `["click"]` only | **PASS** |
| **Pointer jitter ±1 px @ 100 Hz for 20 s** | **0.0 s ACTIVE, no ACTIVE interval at all** | **PASS** |
| 90 s of inactivity | 90.1 s IDLE, 0 ACTIVE | **PASS** |
| **Hidden tab** (tab B brought to front; A `visibilityState=hidden`, `focus=false` — observed, not assumed) with 40 s of CDP-delivered key events **and** page-script `dispatchEvent` aimed at A | **0.0 s ACTIVE, 0 intervals** | **PASS** — hidden tabs cannot generate active time |
| Refresh mid-activity (`pagehide`) | 3 intervals produced → 5 stored after reload (adds the in-progress), **0 lost**; ACTIVE 18.3 s / 18.2 s of two 20 s typing phases (≈3.5 s = reload downtime) | **PASS** |
| Network interruption (CDP `emulateNetworkConditions` offline — emulated network on a real browser) | 14 intervals held while offline (uploader failed), **all delivered after reconnect**, outbox 0 | **PASS** (emulated) |
| No overlap within one device | 0 overlapping intervals among 23 stored | **PASS** |
| Multiple tabs, alternating foreground (60 s window) | ACTIVE 48.8 s + IDLE 12.2 s of 66 s; only the foreground tab emitted; no double time | **PASS** for time accuracy |
| Multiple tabs — **persisted outbox** | of 14 intervals produced across two tabs, **5 were missing from `localStorage`** (last-writer-wins on the shared key); both tabs still held theirs in memory and delivered at the end | **PARTIAL / FAIL for crash-durability** (D2) |
| Browser minimisation, laptop sleep, window blur | not exercised (hidden tab and tab switching exercise the same `setObserving(false)` path) | NOT TESTED |
| Multiple browsers | one browser engine only | NOT TESTED |
| **Firefox** | not installed | **NOT TESTED** |
| **Safari** | not available | **NOT TESTED** |

Note on method (a mistake of mine, corrected): the first run's "jitter" phase showed 30 s ACTIVE. That is the designed gap tolerance — the next real input arrived inside the 60 s threshold — not a jitter failure. The isolated run is the valid evidence.

## 4. Source precedence verification

I read `reconcile.py` and the engine independently, wrote scenario tests from the brief's list (`tests/test_validation_precedence.py`, 14 tests, written without reusing earlier ones), and ran each scenario again through the **real database and HTTP API** (`test_validation_e2e.py`).

| # | Scenario | Result | Verdict |
|---|---|---|---|
| 1 | Cursor ACTIVE vs legacy IDLE | cursor wins; active 10 min, idle 0 | **PASS** |
| 2 | Cursor IDLE vs legacy ACTIVE | cursor wins (legacy cannot see other windows) | **PASS** |
| 3 | Cursor unavailable, legacy ACTIVE | legacy fills | **PASS** |
| 4 | Cursor unavailable, legacy IDLE | legacy fills | **PASS** |
| 5 | Identical intervals, all sources | counted once | **PASS** |
| 6 | Conflicting timestamps | legacy fills **only the part the cursor did not observe** | **PASS** |
| 7 | Missing cursor events | gap filled by legacy, nothing else | **PASS** |
| 8 | Delayed cursor events | a late cursor interval takes authority from legacy that arrived first; nothing added | **PASS** |
| 9 | Duplicate events | idempotent at ingest and in reconcile (200 shuffles with duplicates) | **PASS** (after fix D3) |
| 10 | Out-of-order events | result independent of order (200 random shuffles) | **PASS** |
| 11 | Devices disagree | union by strength: ACTIVE+IDLE = ACTIVE once; partial overlap 15 min not 20; a lock does not outrank another device's idle; a declared break does | **PASS** |
| – | Through the real DB: cursor IDLE / legacy ACTIVE / no-cursor+legacy ACTIVE / cursor ACTIVE+legacy IDLE / no-cursor+legacy IDLE | dashboard 20 min active, 20 min idle, source split exactly as expected | **PASS** |
| – | **Server-derived meeting events handled by their own authority** | **There is none.** `server_derived` only ever means "connected, nothing observed" (UNKNOWN). `MEETING` exists solely as a client claim; telemetry-svc maps no call/meeting events | **FAIL** (D1) |
| – | Historical records not silently rewritten | a day with legacy counters: all eight legacy columns byte-identical after re-rollup; new figures sit in `rec_*` beside them | **PASS** |
| – | Late arrivals for a past, already-reconciled day | were stored but **never counted** (30 min shown instead of 60) | **FAIL → fixed (D4)**, now **PASS** |

## 5. Accuracy measurements

**Method.** Scripted input with known 10-minute durations through the real `CursorActivity` controller, engine, outbox and uploader on a fake clock (`cursorActivity.accuracy.test.ts`) → the recorded intervals posted to the real ingest endpoint → real rollup → real dashboard summary API (`test_validation_e2e.py`). **This is a simulation of input**: it measures the software against a script, not a person at a device. Each interval batch was also **posted twice** to measure replay.

| Scenario (10 min unless noted) | Expected A / I / Away / Meet / Task (s) | Dashboard | Error (s) |
|---|---|---|---|
| Keyboard (key every 2 s) | 600 / 0 / 0 / 0 / 0 | 598 / 2 / 0 / 0 / 0 | −2 / +2 |
| Mouse (40 px every 1 s) | 600 / 0 / 0 / 0 / 0 | 599 / 1 / 0 / 0 / 0 | −1 / +1 |
| Scroll (wheel every 1 s) | 600 / 0 / 0 / 0 / 0 | 599 / 1 / 0 / 0 / 0 | −1 / +1 |
| Inactivity | 0 / 600 / 0 / 0 / 0 | 0 / 600 / 0 / 0 / 0 | 0 |
| Meeting, no interaction | 0 / 0 / 0 / 600 / 0 | 0 / 0 / 0 / 600 / 0 | 0 |
| Explicit task focus | 600 / 0 / 0 / 0 / 600 | 598 / 2 / 0 / 0 / 598 | −2 / +2 / −2 |
| Device sleep, desktop OS mode (30 s work, 600 s suspend, 10 s after) | 30 / 10 / 600 / 0 / 0 | 29 / 11 / 600 / 0 / 0 | −1 / +1 |
| Web tab frozen 10 min (60 s typing first) | 60 / 0 / 0 / 0 / 0 | 58 / 2 / 0 / 0 / 0 (frozen 10 min **unclaimed**) | −2 / +2 |
| Network down 10 min, delivered after reconnect | 600 / 0 / 0 / 0 / 0 | 598 / 2 / 0 / 0 / 0 | −2 / +2 |
| Two devices active at once | 600 / 0 / 0 / 0 / 0 | **598** / 2 / 0 / 0 / 0 (**not 1196**) | −2 / +2 |
| Hidden tab, 5 min of events | 0 | nothing recorded | 0 |

- **False active time:** 0 s in every scenario where nothing was happening. **Missing activity:** ≤ 2 s per 600 s (0.33 %) — the tail after the last input is recorded as IDLE by design (the scripts type every 2 s, so up to 2 s is the cadence, not an error).
- **Duplicate duration:** 0 s — two devices and replayed batches add nothing (replays accepted 0 intervals).
- **Session recovery:** 14 of 14 intervals held offline were delivered; nothing duplicated.
- **Interval reconciliation accuracy:** dashboard figures equal the script within the tail rule for all 12 scenarios; the cursor/legacy mixed day matched to the second.

**A bias found and fixed by this measurement (D3a).** When observation *ended* (tab close, sign-out, lock, tab hiding, a frozen process) the engine closed an ACTIVE interval at the end time instead of at the last input. Measured: **a person who typed for 58 s then went quiet for 4 min and closed the page was recorded as 300 s ACTIVE** (the same quiet time is IDLE if the engine keeps running). The bias was up to one idle threshold of false active time per session end. Fixed in `engine.ts`; the earlier numbers looked "perfect" (exactly 600) precisely because of it.

## 6. Cross-device reconciliation

PASS (see §4 rows 11 and the two-device row in §5). Added finding fixed during validation (D3b): **two concurrent sessions (two open tabs) made `server_derived` UNKNOWN time count twice** — 120 minutes inside a 60-minute window, inflating "Not observed" and `rec_online_ms`. Fixed by taking the union of server inferences first. Known edge: legacy beacons from a client that sends no `deviceId` resolve as a *separate* device, so a stale cached web tab alongside a new one can contribute a second voice (limitation L4).

## 7. Security assessment (modified client, real HTTP surface, real Postgres)

`test_validation_manipulation.py` — 20 attack tests; tests named `LIMITATION_*` assert behaviour that succeeds by design so it cannot change silently.

| Attack | Outcome | Verdict |
|---|---|---|
| Fabricate cursor events | **Succeeds within the wall clock**: a client claimed 24 h ACTIVE for a day and the dashboard showed 24 h | **Accepted limitation (L2)** |
| Excessive durations (5 devices × 24 h) | capped at 24 h (union), not 120 h; single interval > 1 h refused | **PASS** |
| Replay a batch 25×; same interval in a new batch | 0 new rows; 1 stored; time unchanged | **PASS** |
| Same interval under 30 different device ids | 30 rows stored (bounded by daily quota) but **time unchanged** (unioned) | **PASS** |
| Forge a device id / reuse another user's interval id | separate rows owned by the caller; victim's data and totals untouched | **PASS** |
| Invalid timestamps (future, 8 days old, zero length, end before start, no offset, `9999-12-31`, non-UUIDs, 201 intervals, bad enums, bad platform) | refused (422 or per-interval reason); never a 500 | **PASS** |
| Bypass org tracking control | disabled org → `tracking_disabled`; member `PUT /settings` → 403; `orgId` in body → 422; org A's switch does not touch org B | **PASS** |
| Access another organisation | an **admin** of the wrong org gets 403/404/empty for summary, timeline, sessions, org summary; with the other org's DB context 0 rows (forced RLS) | **PASS** |
| Member reads a colleague | 403 | **PASS** |
| Modify or delete history | no PUT/PATCH/DELETE route (404/405) | **PASS** |
| Add time to a past day | **allowed for up to 7 days** (offline recovery); never reduces; never beyond wall clock; now takes effect automatically (D4) | **Accepted limitation (L3)** |
| Claim MEETING without a call | accepted at face value, kept out of IDLE | **FAIL** (D1) |
| Attach another org's task id | accepted (not verified) | **Accepted limitation (L5)** |
| Rate limit | 60/min per user, 61st → 429 | **PASS** |
| Storage flooding | 10,000 intervals/user/24 h, rest refused `daily_quota` | **PASS** |
| Oversized body | refused (413/422) | **PASS** |

**Residual limitation, stated plainly:** client-side interaction cannot independently prove a person was present. A modified client can claim any activity within the wall clock, and cursor jigglers defeat the OS counter. The record shows what software *reported*; the `source` and `confidence` fields and the wall-clock bound limit the damage but cannot eliminate it. It must not be the sole basis for a decision about a person.

## 8. Performance (real server over TCP, 1 worker, shared host, scratch Postgres/Redis)

Steady-state: every device sends a legacy beacon and a 2-interval batch every 30 s, 1.5 devices/user, 5 % of devices also read the dashboard; **90 s per phase; load generator sharded across 4 processes** (a first run with a single-process generator produced a false "collapse" at 1,000 users — the generator, not the service, was the bottleneck; those numbers were discarded).

| | 100 users (150 dev) | 500 users (759 dev) | 1,000 users (1,509 dev) |
|---|---|---|---|
| Requests (90 s) | 923 | 4,648 | 9,150 |
| `POST /intervals` p50 / p95 / p99 (ms) | 16 / 30 / 41 | 23 / 105 / 252 | 230 / 701 / 1,150 |
| `POST /beacon` p50 / p95 / p99 (ms) | 23 / 42 / 87 | 31 / 137 / 340 | 273 / 718 / 1,153 |
| Errors | 0 | 0 | 1 client timeout of 9,150 |
| Server CPU (1 worker, steady window) | 8.7 % of a core | 41.8 % | **79.9 %** |
| Server RSS peak (idle 110 MB) | 113 MB | 117 MB | 130 MB |
| DB commits / tuples inserted | 947 / 2,476 | 4,709 / 12,123 | 9,615 / 23,830 |
| WAL written | 2.0 MB | 9.5 MB | 21.8 MB |
| Interval rows added | 1,800 | 9,064 | 17,822 |
| Interval table / index growth | 754 KB / 352 KB | 3.4 MB / 1.6 MB | 7.1 MB / 3.2 MB |
| Redis commands / keys / memory | 3,946 / 127 / +22 KB | 19,878 / 736 / +112 KB | 39,308 / 1,569 / +130 KB |
| Network (client→server / back) | 0.40 / 0.09 MB | 2.03 / 0.47 MB | 3.99 / 0.93 MB |

- **Capacity read:** one worker is near saturation at ~1,000 concurrent users on this host (80 % of a core, p95 ≈ 0.7 s); production runs two replicas but that was not tested. **PARTIAL** — single-process, shared host, no real Kafka.
- **Measured per-row footprint:** ≈ 400 B table + ≈ 180 B index ≈ 0.6 KB/row. This load is a deliberately dense stress shape (≈ 470 interval rows per device-hour); a real engine emits far fewer. **No real-traffic growth rate was measured**, so projected table size is not stated.
- **Backlog burst** (outage recovery: 1,000 clients each flush 100 intervals simultaneously): **100,000 rows in 15.9 s, 6,291 intervals/s, 0 errors**, CPU 73 %, RSS peak 339 MB, request p50 10.9 s (serialised by the 10-connection pool).
- **Daily rollup** (480 intervals/user/day, includes legacy rollups): **2.0 s / 10.8 s / 24.2 s** for 100 / 500 / 1,000 users; event-loop stall during it **max 91 / 157 / 180 ms**. Run in a worker thread; before that fix the stall was 1,459 ms.
- **Historical analytics (1,000 members):** member summary 30/90 d p50 ≈ 19 / 14 ms; roster 66 ms; **org-wide summary 30 d 1.58 s / 3.8 MB, 90 d 4.3 s / 10 MB** vs HEAD on identical data **1.33 s / 3.2 MB and 3.6 s / 8.6 MB** (+19 % / +20 %). Before this phase's fixes it was 2.59 s / 6.8 MB and 7.8 s / 18.9 MB (+94 % / +118 %) — a regression I introduced, partly fixed (D5).
- **Event processing lag:** NOT TESTED (no Kafka broker; not on the cursor path). **Redis:** limiter use only, measured above. **Multi-replica, pgbouncer, realistic disk:** NOT TESTED.

## 9. Regression and compatibility

| Suite | HEAD (pristine extract) | Working tree | Conclusion |
|---|---|---|---|
| App, whole (`vitest run src`) | 11 failed files, 46 failed tests, 2,215 passed | **6 failed files, 28 failed, 2,446 passed** | **No file fails only in the tree.** The 6 are `CallRoom`, `CallRoom.tileStability`, `CallSpeakerFilmstrip`, `CallTile`, `useWhatsAppMediaForward`, `telemetryQueue` — identical 28 failures at HEAD. Five HEAD failures are fixed by other sessions' uncommitted work |
| Shared | – | 295 passed | |
| Telemetry unit | – | 184 passed, 2 skipped | `test_authz_guard.py` (another session's new file) cannot be collected: venv lacks `redis` — environment |
| Telemetry integration, my 3 files | – | 21 + 14 + 20 passed | |
| Telemetry integration, 10 existing files | – | all pass | |
| `test_api_roundtrip` | 18 failed / 12 passed | identical | pre-existing (removed agent-token endpoint) |
| `test_activity_sessions_api`, `test_otlp_bridge`, `test_sessionizer` | KeyError `'token'` / 404 | same | pre-existing, same cause |
| Desktop | – | 485 passed; 3 files unloadable | Electron not installed in the checkout — environment |
| `tsc` shared / app | – | clean | desktop: only `main-window-lifecycle.test.ts` (unchanged) |

**Classification of every earlier "baseline failure":** *pre-existing in HEAD* — the six app files above, `test_api_roundtrip` and the three agent-token files. *Environment* — desktop notification tests (no Electron binary in the checkout), `test_authz_guard` (no `redis` package). *Introduced by this implementation* — **none found**. *Unresolved* — all of the above remain unresolved; none was skipped or rewritten. Two of my own earlier engine assertions *were* changed in this phase, because they encoded the defect in D3a (they required ACTIVE to extend to the lock instant despite a 30 s silence); the change is documented in the test names.

Authentication, logout (`signOut` ordering), WebSocket presence, meetings, tasks, notifications and activity dashboards were covered by their **existing automated suites only** (no new failures vs HEAD). They were **not exercised against a running full stack** — **PARTIAL**.

## 10. Defects

| # | Defect | Status |
|---|---|---|
| D1 | **No server authority for meetings.** MEETING is client-claimed only; a member can claim meeting time, and a real meeting with the client closed is not seen. The brief requires server-derived meeting events handled by their own authority | **OPEN — FAIL.** Needs messaging-svc call events (join/leave) consumed by telemetry-svc as a ranked source above client MEETING claims |
| D2 | **Multi-tab outbox is last-writer-wins.** 5 of 14 intervals missing from `localStorage` after alternating two tabs; delivery succeeds while tabs live, but a tab that dies before flushing loses its unsent intervals | **OPEN — PARTIAL.** Fix: merge-on-write by interval id, or a key per tab |
| D3a | False ACTIVE at observation end (up to 300 s per session end) | **FIXED + regression tests** (`engine.ts`) |
| D3b | Overlapping `server_derived` inferences double-counted UNKNOWN/online time (120 min in 60) | **FIXED + regression tests** (`reconcile.py`) |
| D3c | OS counter unreadable: tail claimed as IDLE until the 2nd failure noticed | **FIXED** (`cursorActivity.ts`: observation ends at the last good read) |
| D4 | Intervals delivered after their day was reconciled were stored but never counted | **FIXED** (`rollup_late` in the roller; test) |
| D5 | Org-wide summary 2× slower/larger than HEAD from additive per-member fields; `_merge_days` did 300k pydantic setattrs | **PARTLY FIXED** (now +19–20 % vs HEAD): unused fields excluded for members, accumulators on ints, unused jsonb columns not fetched. Residual +20 % open |
| D6 | The uploader dropped intervals on 404 (client ahead of server) | **FIXED** before this phase (retained and retried) |
| D7 | `activity_intervals` unpartitioned; real growth rate unmeasured | **OPEN — risk.** Tune `INTERVAL_RETENTION_DAYS` or partition before a large org |
| D8 | Org-setting changes not audit-logged to auth-svc | **OPEN** |
| D9 | `taskId` not verified against the user's tasks | **OPEN** (L5) |

## 11. Platform-specific limitations

- **L1** OS-counter mode (Windows/macOS) has no jitter filtering: a jiggler or vibration counts as activity (measured on X11).
- **L2** Fabrication within the wall clock is possible for any modified client.
- **L3** Past days can gain time for up to 7 days (offline recovery); a policy knob, not a bug.
- **L4** A client sending no `deviceId` is treated as its own device.
- **L5** Task attribution is unverified; and **no UI surface declares a task** (§12).
- Web/Linux IDLE means only "no input in BlissWork"; web cannot see lock or suspend (gap, not AWAY); Linux cannot see lock at all; mobile reports nothing.
- Hidden-window timers are throttled by Chromium; the engine treats gaps > 3 min as unobserved.

### Task tracking gap — confirmed, and the smallest safe integration (not implemented)

**Confirmed:** `CursorActivity.setTask` and `ActivityEngine.setTask` are defined and tested but have **no non-test caller**; every task-attribution path (wire, storage, `taskActiveMs`, dashboard split) is therefore dormant and shows 0.

**Smallest safe integration:** an explicit, user-started focus session.
1. A tiny client store `useTaskFocus` holding `{ taskId, startedAt } | null` (sessionStorage so a reload resumes it; cleared on sign-out).
2. One **Start focus / Stop focus** toggle on the assignee's task row (`routes/TasksAssignedBucket.tsx`) and optionally the always-visible `StickyWidget`; only one task at a time.
3. `CursorActivityBridge` subscribes to the store and calls `activity.setTask(id | null)` — nothing else in the engine, wire or server changes.
4. Safety rails: stop automatically on completing/withdrawing the task, on sign-out, after a cap (e.g. 8 h), and never start from a background signal. FOCUS only applies to *active* time (the engine tags ACTIVE intervals), so idle time inside a focus session is not credited.
5. Server follow-up (separate, small): verify `taskId` belongs to the user's org/assignments before accepting it (closes L5).

## 12. Production readiness checklist

- [x] Engine, reconciler, ingest, rollup, dashboard API covered by tests that were run (shared 295, telemetry unit 184, integration 55 new)
- [x] Privacy: closed schemas, no field for forbidden data, hidden-tab and jitter behaviour verified in a real browser
- [x] RLS and cross-org isolation verified with an admin of the wrong org
- [x] Replay, duplicates, forged ids, bad timestamps, quota and rate limit verified
- [x] Accuracy within 2 s per 600 s on controlled scenarios (simulated input)
- [x] Precedence verified in pure code and through the real database
- [x] No regression vs HEAD in the app suite or telemetry suites
- [ ] **Windows desktop** validated on a real machine (OS counter, lock/unlock, sleep/wake, tray, crash/restart)  ← *required*
- [ ] **macOS desktop** validated on a real machine  ← *required*
- [ ] **Firefox and Safari** validated  ← *required*
- [ ] **D1** server authority for meetings, or the requirement formally waived and "In meetings" labelled as self-reported
- [ ] **D2** multi-tab outbox durability fixed
- [ ] Wayland behaviour measured (or Linux OS mode kept off and documented as unverified)
- [ ] Load test on production-shaped infrastructure (2 replicas, real pooler, real Kafka) — the 1,000-user single-worker result is a host-contended lower bound
- [ ] Legal/product sign-off on the notice-only monitoring basis; human review of the eight non-English catalogs
- [ ] Decide D7 (retention/partitioning) and D8 (audit log)

**To reach CONDITIONAL GO:** complete the three "required" real-environment items and either fix D1 or formally waive it. Everything else above is non-critical and may follow in a controlled rollout.

## 13. Changes made during this phase

Source: `packages/shared/src/activity/engine.ts` (D3a); `packages/app/src/lib/cursorActivity.ts` (D3c); `services/telemetry-svc/app/reconcile.py` (D3b), `reconcile_store.py` and `jobs/rollup.py` (D4), `routes/analytics.py`, `analytics_dto.py`, `analytics_sql.py` (D5). Tests (new): `tests/test_validation_precedence.py`, `tests/integration/test_validation_e2e.py`, `tests/integration/test_validation_manipulation.py`, `packages/app/src/lib/cursorActivity.accuracy.test.ts`; (changed): `engine.test.ts`, `cursorActivity.test.ts`. The load and browser harnesses live in `/home/ubuntu/scratch-p7/` (outside the repo, not durable); promote them if the benchmarks should be repeatable.

**Last verified:** 2026-11-05 against the working tree; not against a live system.

## 14. Phase 8 addendum — D7 retention and scalability

Phase 8 addresses the retention portion of D7 without changing the historical findings above:

- Cursor-primary intervals retain the separate `INTERVAL_RETENTION_DAYS` window (default 90 days).
- `legacy_os`, `legacy_renderer`, and `server_derived` inputs use `DERIVED_INTERVAL_RETENTION_DAYS` (default 30 days); derived retention cannot exceed cursor retention.
- A row remains protected while its `(org, user, day)` is unreconciled, up to a 2x safety valve (180 days for cursor-primary and 60 days for derived rows at defaults). Reconciled daily summaries remain after interval deletion.
- Late rollups skip days outside the derived retention horizon minus one day, preventing incomplete inputs from shrinking a stored daily result.
- The safety-valve mutation check failed when its reconciled-day guard was removed, then passed after the original SQL was restored. The complete cursor-primary interval file passed 24 tests on an isolated database.
- Regression execution was sequential and included environment/baseline failures and skips; see [the Phase 8 report](CURSOR_PRIMARY_TELEMETRY_PHASE_8_REPORT.md). They are not reclassified as passes.

`activity_intervals` remains unpartitioned. Partitioning was evaluated and deliberately deferred; the Phase 8 synthetic comparison output was not persisted, and this supplement makes no partitioning performance claim. The available row-density and storage-ratio measurements are Phase 7 synthetic results, not production growth data. No production-shaped retention, vacuum, or disk-reclamation measurement was made.

This mitigates the retention exposure in D7, but does not close its scalability risk: table growth and maintenance behavior remain unmeasured. The overall **NO-GO** decision above is unchanged.
