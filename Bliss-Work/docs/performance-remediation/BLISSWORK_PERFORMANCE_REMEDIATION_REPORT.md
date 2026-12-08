# BlissWork performance remediation — master report

Date 2026-12-07 (stage 2, revised by the final review the same day) · Branch `Prod-Sid` · **All changes local, uncommitted, undeployed.** No production service, database, environment variable, Docker configuration, container or Kafka setting was touched.

Companion reports (same folder): `BLISSWORK_BEFORE_AFTER_BENCHMARK.md`, `BLISSWORK_API_OPTIMIZATION_REPORT.md`, `BLISSWORK_KAFKA_OPTIMIZATION_REPORT.md`, `BLISSWORK_MICROSERVICE_EFFICIENCY_REPORT.md`, `BLISSWORK_REGRESSION_TEST_REPORT.md`, `BLISSWORK_PRODUCTION_READINESS_ASSESSMENT.md`. The stage-1 audit reports are at the repository root (`BLISSWORK_PERFORMANCE_ARCHITECTURE_AUDIT.md` and four others).

Status legend: **Implemented** · **Tested** (executed, passed) · **Runtime verified** (observed in a running, isolated system) · **Deferred** · **Unverified** (no measurement) · **Blocked** (needs authorization or infrastructure).

## 1. Verdict: **PARTIALLY COMPLETE — implemented and tested; not deployable as-is; runtime half of three items still Unverified**

| # | Acceptance criterion | State after the final review |
|---|---|---|
| 1 | Kafka experiments finish | **Met.** Idle sweep 250 ms–5 s, notification topology, latency/loss/dup/lag (8 runs), **plus** rebalance/shutdown (12 + 5 runs, final review) |
| 2 | MaxWait chosen from measured latency and resource data | **Met.** 1 s: −75 % / −50 % idle traffic, latency/loss/dup/lag unchanged; cost now measured: `Close()` 0.4–0.75 s, post-leave gap ≤ 1.3 s |
| 3 | Both Go services compile and pass relevant tests | **Met, including real-broker tests.** Build, vet, `-race` tests for five Go modules; ws-gateway broker/Redis integration + e2e **258 pass ×2, 0 skips** on a disposable Kafka + Redis. notification-svc against a real broker: **not run** (no such test exists) |
| 4 | Shared HTTP client tests pass | **Met.** 14 targeted, 618 full-suite; the Docker-dependent migration test passes against real Postgres via a scratch harness (the testcontainers path itself is Blocked) |
| 5 | Telemetry tests and TypeScript checks pass | **Met.** 28 telemetry tests; `tsc` exit 0 ×5 (shared, app, web, desktop, mobile) |
| 6 | Frontend bundle comparison complete | **Met.** before/after builds + rebuild of the final tree; charts-chunk cause established |
| 7 | Meeting lazy-loading verified | **Met at build-graph and unit level only.** A real meeting join in a browser was **not** run (gap A) |
| 8 | Seven reports exist and match the evidence | **Met** (revised in the final review; stale statements corrected, §7.4) |
| 9 (final review) | Startup logging of the effective MaxWait | **Met** (Implemented, Tested; not observed in a running service) |

Why not COMPLETE: the real meeting join (A), end-to-end WebSocket-to-browser and notification latency (B-remainder, C), the service-level shutdown run (D) and a browser network log for the first-paint change (G) are not run. They are marked **Unverified/NOT RUN** where they appear, with a verification plan for each (`BLISSWORK_REGRESSION_TEST_REPORT.md` §7).

## 2. Headline measurements (details and method in the benchmark report)

| Metric | Before → After | Status |
|---|---|---|
| ws-gateway idle Kafka traffic | 80 → 20 KB/s each way (−75 %) | Runtime verified (isolated broker); production **Unverified** |
| notification-svc idle Kafka traffic | 27 → 13.5 KB/s (−50 %) | same |
| Kafka delivery latency p50/p95/p99 | ≈ 3 / 3.5 / 4 ms at every MaxWait tested; 0 lost, 0 duplicated, lag 0 | Runtime verified (isolated) |
| Signed-in shell static closure | 2139 → 1565 kB raw (−26.8 %), 605 → 455 kB gzip (−24.7 %) | Build-graph measured |
| Chat route static closure | 2774 → 1873 kB raw (−32 %), 787 → 557 kB gz | Build-graph measured |
| `livekit-client` in the shell | present → absent (lazy `CallRoom` chunk, 649 kB) | Build-graph measured + Tested |
| First-paint closure (login) | 1407.7 → 1284.8 kB raw, 397.8 → 357.8 kB gzip; `charts` chunk (111.7 kB) no longer loaded | Build-graph measured (rebuild of the final tree) |
| Graceful `Close()` of a consumer, 1 s vs 250 ms | 0.16–0.19 s → 0.40–0.75 s | Runtime verified (isolated) |
| Hidden-tab beacons / 30 min | 66 → 20 | Tested (fake clock); real browser **Unverified** |
| task-svc outbound client cost | 10.48 → 0.052 ms per call | Runtime verified (isolated micro-benchmark) |
| API p50/p95/p99, container RAM/CPU after change | – | **Unverified / Blocked** (nothing deployed; no Prometheus) |

## 3. Phase 0 — the audit's findings against current code

| Finding | Classification | Evidence |
|---|---|---|
| Kafka idle amplification (kafka-go MaxWait × partitions) | **Valid, now reproduced** | 79.7/80.3 KB/s in an isolated broker vs 80 KB/s measured in production |
| livekit-client in the shell | **Valid** (shell closure carried a 578 kB chunk with the SDK) | build comparison |
| Directory download for label lookups | **Valid for builds without a gateway; already resolved in production web** (`VITE_GRAPH_BASE` set) | `userLabel.ts` before/after; deployed bundle checked in stage 1 |
| Hidden-tab telemetry | **Valid, and worse than reported**: hidden heartbeat (5 min) exceeded the server session timeout (180 s); the 30 s flush timer was the real keep-alive | `telemetry.tsx`, `telemetry-svc/src/config.rs` |
| task-svc per-call `AsyncClient` | **Valid, measured** | micro-benchmark |
| `/tasks/assigned` unfiltered | **Valid; deferred** | API report §6.A |
| Chat-message invalidation fan-out | **Partly resolved already** (coalescing + socket cache patching); **deferred** | `queryBridge.tsx` |
| Argon2 on the event loop (BP-10) | **Incorrectly identified**: async hashing helpers are used | `hash_password_async`/`verify_password_async` |
| billing-svc still running | **Valid** (2 replicas, ≈ 268 MiB); retirement **blocked** on approval and release mechanics | microservice report |
| itest/test-pg containers | **Valid** (≈ 567 MiB); they are test infrastructure, **left in place** | microservice report |
| Production p50/p95/p99, pool utilisation, duplicate-request traces | **Needs runtime verification**; no environment available | – |
| New findings | MaxWait parser overflow (`Duration` wrap) found in review and fixed; five tests encoding the old label fallback (now strengthened); **lazy chunks without a local error boundary** (found in the final review, fixed, tested); **unbounded `usersByIds` request burst** (capped at 4 in flight); **`Close()` time scales with MaxWait** (measured; ceiling ≈ 2.5 s under Docker's default grace period); `charts` chunk left first paint because `BrowserStickies` was statically imported (cause established) | regression + benchmark + Kafka reports |

Deployed versus repository: production runs image `3d28c0ce`; HEAD is six commits ahead and the working tree carries other sessions' uncommitted work. Findings here were validated against the **repository**; the deployed state was read only for the stage-1 measurements (VITE_GRAPH_BASE, Kafka and container rates) and is stated where used.

## 4. What was implemented (all local, uncommitted)

| Area | Files | Status |
|---|---|---|
| Kafka MaxWait + startup log | `services/shared/kafkaauth/maxwait.go` (+ test); `services/ws-gateway/internal/{fanout/fanout.go,router/consumer.go,revoke/consumer.go}` (+3 tests); `services/notification-svc/internal/consumer/consumer.go` (+ test); startup call in `ws-gateway/cmd/{ws-gateway,delivery-svc}/main.go` and `notification-svc/cmd/server/main.go` (+3 tripwire tests) | Implemented, Tested |
| task-svc shared client | `services/task-svc/app/http_clients.py` (new), `app/main.py`, `app/projects.py`, `app/routes/tasks_write.py`; tests `tests/test_http_clients.py` (new), `tests/test_project_channel_creation.py` | Implemented, Tested |
| Frontend bundle | `packages/app/src/lib/{rtcTuning.ts,rtcTuningLivekit.ts(new),useCallRoom.ts,screenShareAudio.ts,rtcTuning.test.ts}`, `features/{EmojiPicker.tsx,EmojiPickerImpl.tsx(new),BrowserStickiesGate.tsx(new)}` (both lazy modules now inside a local `ErrorBoundary`), `App.tsx`; tests `lib/livekitBoundary.test.ts`, `features/CallRoomChunk.test.tsx`, `features/LazyChunkFailure.test.tsx` (new) | Implemented, Tested |
| Scoped user labels (≤ 4 requests in flight) | `packages/shared/src/api/client.ts`, `lib/{userLabel.ts,queryKeys.ts,useCall.tsx}`, `routes/OrgActivity.tsx`, `features/{ExportActivityDialog,IncomingMeetingNotice,ScheduledMeetingNotice,WorkspaceOverview,ChannelAnalyticsPanel}.tsx`; tests (2 new, 5 updated) | Implemented, Tested |
| Telemetry | `packages/app/src/lib/telemetry.tsx`, `telemetry.test.tsx` | Implemented, Tested |
| Docs | this folder (7 files) | – |

Complete list of modified and new files with line counts: §6.

## 5. Deferred, unverified and blocked

* **Deferred (by instruction, with acceptance criteria):** `/tasks/assigned` server-side filtering/pagination; chat-message invalidation — API report §6.
* **Unverified / NOT RUN:** production effect of every change; real meeting join (A); messaging-svc → gateway → browser and notification Kafka → DB → push latency (B-remainder, C); the service-binary shutdown run (D follow-up); notification-svc real-broker test (E); browser network log of `/login` (G); real-browser telemetry; the mobile/desktop unit suites.
* **Blocked:** deploy (authorization; single-tag/push-is-deploy mechanism ships other sessions' work and a dirty tree); the genuine testcontainers path of the task-svc migration test (no Docker socket in the sandbox, by design); billing-svc retirement (approval); removal or stop of `bliss-itest-*`/`test-pg` (approval); any production measurement (no Prometheus, not authorized).

## 6. Files modified and created

Generated from pre-edit snapshots (`/tmp/claude-1000/s/045785489622/scratchpad/orig`); paths relative to `/home/blisswork/projects/Bliss-Work/Bliss-Work/`. The same changes as a patch: `/home/blisswork/projects/Bliss-Work-perf-remediation-2026-12-07.patch` (53 files; the 46-file stage-2 patch is kept as `….patch.stage2-superseded`).

**Modified (34)**
`packages/app/src/App.tsx` · `…/features/{ChannelAnalyticsPanel.test.tsx, ChannelAnalyticsPanel.tsx, EmojiPicker.tsx, ExportActivityDialog.tsx, IncomingMeetingNotice.tsx, MyTasksBoard.test.tsx, ProjectAnalyticsPanel.test.tsx, ScheduledMeetingNotice.tsx, TaskAnalyticsPanel.test.tsx, WorkspaceOverview.test.tsx, WorkspaceOverview.tsx}` · `…/lib/{queryKeys.ts, rtcTuning.test.ts, rtcTuning.ts, screenShareAudio.ts, telemetry.test.tsx, telemetry.tsx, useCall.tsx, useCallRoom.ts, userLabel.ts}` · `…/routes/OrgActivity.tsx` · `packages/shared/src/api/client.ts` · `services/notification-svc/{cmd/server/main.go, internal/consumer/consumer.go}` · `services/task-svc/{app/main.py, app/projects.py, app/routes/tasks_write.py, tests/test_project_channel_creation.py}` · `services/ws-gateway/{cmd/delivery-svc/main.go, cmd/ws-gateway/main.go, internal/fanout/fanout.go, internal/revoke/consumer.go, internal/router/consumer.go}`

**Created (19 code/test files, plus the 7 reports)**
`packages/app/src/features/{BrowserStickiesGate.tsx, CallRoomChunk.test.tsx, EmojiPickerImpl.tsx, LazyChunkFailure.test.tsx}` · `…/lib/{livekitBoundary.test.ts, rtcTuningLivekit.ts, userLabel.test.tsx}` · `packages/shared/src/api/client.usersByIds.test.ts` · `services/notification-svc/{cmd/server/maxwait_wiring_test.go, internal/consumer/readerconfig_test.go}` · `services/shared/kafkaauth/{maxwait.go, maxwait_test.go}` · `services/task-svc/{app/http_clients.py, tests/test_http_clients.py}` · `services/ws-gateway/{cmd/delivery-svc/maxwait_wiring_test.go, cmd/ws-gateway/maxwait_wiring_test.go, internal/fanout/readerconfig_test.go, internal/revoke/readerconfig_test.go, internal/router/readerconfig_test.go}` · `docs/performance-remediation/` (7 reports)

Outside the repository: the patch (and its superseded predecessor) above; stage-1 reports at the repository root (untracked); scratch experiment harnesses and raw results under `/tmp/claude-1000/s/045785489622/scratchpad/` (`kexp*`, `e2e_results.txt`, `go_all_results.txt`, `vitest_app.txt`, `task_svc_full.txt`); scratch build copies `/home/blisswork/.cache/bliss-perf/{before,after,after2}` (≈ 3.3 GB, **not deleted**: no approval).

Other files already modified in the working tree by other sessions were **not** touched or reverted. `ws-gateway/cmd/ws-gateway/main.go` also carries other sessions' uncommitted edits relative to `HEAD`; the patch contains only my hunks.

## 7. Final review (2026-12-07)

### 7.1 What was implemented in the final review

1. **Startup logging of the effective Kafka `MaxWait`** in ws-gateway, delivery-svc and notification-svc: once per process, one `slog` line with value, source (`default`/`env`), whether the default was selected, validity, default and bounds; a rejected value logs a fixed reason and the raw length, never the value. One shared function, so parsing and logging cannot diverge. Default stays 1000 ms; 50–10000 ms validation and the overflow-safe parse are unchanged. Details and tests: Kafka report §6.
2. **Defects found by the code review and fixed:** lazy emoji-picker/stickies chunks now fail contained (§7.2); `usersByIds` bounded to 4 concurrent requests; the five label tests strengthened.
3. **Evidence added:** real-broker/Redis ws-gateway tests run (258 ×2, 0 skips); rebalance/shutdown experiment; full re-run of Go (5 modules), task-svc, vitest (shared, app), `tsc` ×5, bundle rebuild.

### 7.2 Code review of every modified source file — result

Reviewed for races, resource leaks, lifecycle, allocations, cancellation, timeouts, cache consistency, multi-tenant isolation, authorization, error handling, logging volume and unintended behaviour change.

| Area | Result |
|---|---|
| `kafkaauth/maxwait.go` | Overflow handled before `Duration` conversion; `sync.Once` guards the log; no value echo; pure function otherwise. **No defect left** |
| Consumers (`fanout`, `router`, `revoke`, notification `consumer`) | Only `MaxWait` changed (and config extraction); `MinBytes`, group ids, topics, commit semantics pinned by tests. **Behavioural consequence found by measurement, not by reading:** `Close()` now waits ≈ 0.4–0.75 s (Kafka report §8) |
| `main.go` ×3 | One call before consumer construction; no new goroutine, no new failure path. `gofmt` flags `ws-gateway/cmd/ws-gateway/main.go` for import order — **pre-existing** (same in the pre-edit snapshot) |
| task-svc shared client | One `AsyncClient` per event loop, closed on shutdown, per-request timeouts/headers; error mapping unchanged; OTel `HTTPXClientInstrumentor` is global and unaffected. No defect found; real messaging-svc reuse **Unverified** |
| `userLabel.ts`, `client.ts` | Org scoping is server-side (`auth.py`: `org_id` predicate + org GUC, status-agnostic, ≤ 200 ids); cache is cleared on user/org change; ids are de-duplicated and encoded. **Defect fixed:** unbounded chunk burst |
| `EmojiPicker.tsx`, `BrowserStickiesGate.tsx` | **Defect fixed:** no local error boundary around a lazy chunk |
| `telemetry.tsx` | Hidden cadence 90 s vs server timeout 180 s; visible cadence unchanged; both timers are re-created on every visibility change and the effect cleanup clears the reassigned variables (read in the code), so no timer leaks. No defect |
| Updated tests ×5 | Not weakened; strengthened (Regression report §2.1) |
| `rtcTuning*`, `useCallRoom`, `screenShareAudio` | SDK import isolated to call-room modules (boundary test with negative control); preset constants equal the SDK's (test). Real join **Unverified** |

### 7.3 What is verified, not verified, blocked

* **Verified (executed, results in the reports):** everything marked PASS in the regression report §1 and §3, the Kafka experiments (idle traffic, latency/loss/dup/lag, rebalance/shutdown), the bundle graph and closure numbers.
* **Not verified:** the items in §5 "Unverified / NOT RUN".
* **Blocked:** the items in §5 "Blocked".

### 7.4 Corrections of statements in the stage-2 reports

* "ws-gateway: 14 test packages ok" — it was 16 including two `cmd` packages, and the broker/Redis tests inside them had **skipped**; they have now run.
* "MaxWait helper `maxWaitFrom`, 14/16 cases, per-package `defaultMaxWait`" — replaced by `ResolveMaxWait` (18 cases) and one `kafkaauth.DefaultMaxWait`.
* "kafka-go cancels fetches on `Close`, so no stall" — wrong; `Close()` waits ≈ MaxWait.
* "`charts` chunk left the login closure for an unexplained reason" — explained.
* "Decide whether to log the MaxWait at startup" — done.
* File counts "46 (31 modified, 15 new)" — now 53 (34 modified, 19 new).

### 7.5 Is deployment advisable? **No, not as the release path stands.**

The changes are individually low-to-medium risk, independently reversible and backward compatible with the deployed backend (`/auth/users?ids=` exists in `3d28c0ce`; telemetry timeout needs no change). The blockers are the single-tag/push-is-deploy pipeline and the dirty shared tree, which would ship six other commits (including an auth-svc change that would suspend an organization whose trial ended 2026-12-04), and the Unverified meeting join.

**Exact prerequisites** (full list and sequence: Production-readiness assessment §2.5 and §4):

1. Owner authorization to commit/deploy.
2. This work separated from the other sessions' commits and tree; the isolation-plan hazards resolved; a clean tree (required for web rollback).
3. Non-production browser checks: real meeting join (A) and `/login` network log + stale-tab behaviour (G).
4. Service-level shutdown run on a disposable broker (D) and, preferably, end-to-end latency (B, C).
5. An agreed post-deploy verification and stop-condition list (startup `kafka consumer MaxWait` line, consumer lag, Kafka network, chunk-error telemetry, meeting join from a pre-existing tab).

**Rollback strategy:** MaxWait — env var `KAFKA_CONSUMER_MAX_WAIT_MS` (250/500) + recreate those services, or revert files; task-svc — revert four files; frontend — revert and rebuild web (needs a clean, matching checkout; stale-tab behaviour is the same in reverse); whole work — `git apply -R` of the patch. No data, schema, topic, group-id or env-file change exists, so there is no data rollback. Detail: Production-readiness assessment §2.4 and §5.
