# BlissWork performance remediation, stage 2 (2026-12-07): master report

**Audience:** engineers, reviewers and operators who change or release the Kafka consumers, task-svc HTTP client, web bundle, user-label lookups or telemetry. **Purpose:** the single record of what stage 2 changed, why, how it was tested, what is still unverified, how to roll it back and what a release needs. Measured numbers and their method are in [BLISSWORK_BEFORE_AFTER_BENCHMARK.md](BLISSWORK_BEFORE_AFTER_BENCHMARK.md) (path cited from tests). This file's path is cited from `packages/app/src/features/EmojiPickerImpl.tsx` (as `docs/BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md`, a path that has never matched; see §12) and `services/shared/kafkaauth/maxwait.go` cites the folder `docs/performance-remediation/`.

## 0. Scope and current status

Stage 2 of the 2026-12-07 performance/architecture work (the stage-1 audit is [../performance/OPTIMISATION_2026-12_FINDINGS.md](../performance/OPTIMISATION_2026-12_FINDINGS.md) and the other `docs/performance/` documents; the earlier Nov 2026 phases are in [../PERFORMANCE_REMEDIATION_STATUS.md](../PERFORMANCE_REMEDIATION_STATUS.md)). Branch `Prod-Sid`.

* **As written 2026-12-07:** all changes local, uncommitted, undeployed. No production service, database, environment variable, Docker configuration, container or Kafka setting was touched.
* **Status checked 2026-12-30 (new):** the changed files are in `HEAD` (e.g. `services/shared/kafkaauth/maxwait.go`, `services/task-svc/app/http_clients.py`, `BrowserStickiesGate.tsx` were first committed in `b99459f9`, 2026-12-08; `git status` shows none of them modified), and `Bliss-Work/.deploy/last-good` reads `f47bfff4`, a descendant of `b99459f9`. So the code is in the revision the deploy pipeline last recorded as good. Whether the **running containers and the published web bundle** match it was not queried (no Docker access in this task): **Deployed = Unknown**; treat every "undeployed" statement below as true at 2026-12-07 only, and every production effect as **Unverified**.
* **Historical wording.** §7.1–7.3 (billing-svc, test containers) and §8 (release path) describe the 2026-12-07 situation; items that have since changed are flagged "(2026-12-30: …)".

Status legend: **Implemented** · **Tested** (executed, passed) · **Runtime verified** (observed in a running, isolated, non-production system) · **Deferred** · **Unverified** (no measurement) · **Blocked** (needs authorization or infrastructure).

## 1. Verdict: PARTIALLY COMPLETE (2026-12-07, after the final review)

Implemented and tested; not deployable as-is at the time; the runtime half of three items still Unverified.

| # | Acceptance criterion | State |
|---|---|---|
| 1 | Kafka experiments finish | **Met.** Idle sweep 250 ms–5 s, notification topology, latency/loss/dup/lag (8 runs), rebalance/shutdown (12 + 5 runs) |
| 2 | MaxWait chosen from measured latency and resource data | **Met.** 1 s: −75 % / −50 % idle traffic, latency/loss/dup/lag unchanged; cost measured: `Close()` 0.4–0.75 s, post-leave gap ≤ 1.3 s |
| 3 | Both Go services compile and pass relevant tests | **Met, including real-broker tests.** Build, vet, `-race` tests for five Go modules; ws-gateway broker/Redis integration + e2e 258 pass ×2, 0 skips on a disposable Kafka + Redis. notification-svc against a real broker: **not run** (no such test exists) |
| 4 | Shared HTTP client tests pass | **Met.** 14 targeted, 618 full-suite; the Docker-dependent migration test passes against real Postgres via a scratch harness (the testcontainers path itself is Blocked) |
| 5 | Telemetry tests and TypeScript checks pass | **Met.** 28 telemetry tests; `tsc` exit 0 ×5 (shared, app, web, desktop, mobile) |
| 6 | Frontend bundle comparison complete | **Met.** before/after builds + rebuild of the final tree; charts-chunk cause established |
| 7 | Meeting lazy-loading verified | **Met at build-graph and unit level only.** Real meeting join in a browser **not run** (gap A) |
| 8 | Reports exist and match the evidence | **Met**; stale statements corrected (§11.3) |
| 9 | Startup logging of the effective MaxWait | **Met** (Implemented, Tested; not observed in a running service) |

Why not COMPLETE: the real meeting join (A), end-to-end WebSocket-to-browser and notification latency (B-remainder, C), the service-level shutdown run (D) and a browser network log for the first-paint change (G) were not run. Plans: §10.

## 2. Headline measurements (details and method: benchmark file)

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
| API p50/p95/p99, container RAM/CPU after change | – | **Unverified / Blocked** (nothing deployed then; no Prometheus) |

## 3. Phase 0: the stage-1 audit's findings against the code

| Finding | Classification | Evidence |
|---|---|---|
| Kafka idle amplification (kafka-go MaxWait × partitions) | **Valid, reproduced** | 79.7/80.3 KB/s in an isolated broker vs 80 KB/s measured in production |
| `livekit-client` in the shell | **Valid** (shell closure carried a 578 kB chunk with the SDK) | build comparison |
| Directory download for label lookups | **Valid for builds without a gateway; already resolved in production web** (`VITE_GRAPH_BASE` set) | `userLabel.ts` before/after; deployed bundle checked in stage 1 |
| Hidden-tab telemetry | **Valid and worse than reported**: hidden heartbeat (5 min) exceeded the server session timeout (180 s); the 30 s flush timer was the real keep-alive | `telemetry.tsx`, `rust-services/telemetry-svc/src/config.rs` (`SESSION_TIMEOUT_SECONDS`, default 180; confirmed 2026-12-30) |
| task-svc per-call `AsyncClient` | **Valid, measured** | micro-benchmark |
| `/tasks/assigned` unfiltered (FA-05) | **Valid; deferred** | §5.1 |
| Chat-message invalidation fan-out (FB-10/11/12) | **Partly resolved already** (coalescing + socket cache patching); **deferred** | §5.2 |
| Argon2 on the event loop (BP-10) | **Incorrectly identified**: async hashing helpers are used (`hash_password_async` / `verify_password_async`) | stage-1 code reading |
| billing-svc still running | **Valid** (2 replicas, ≈ 268 MiB) at 2026-12-07; retirement then Blocked | §7.1 |
| `bliss-itest-*` / `test-pg` containers | **Valid** (≈ 567 MiB); test infrastructure, **left in place** | §7.2 |
| Production p50/p95/p99, pool utilisation, duplicate-request traces | **Needs runtime verification**; no environment available | – |
| New findings of stage 2 | MaxWait parser overflow (`Duration` wrap) found in review and fixed; five tests encoding the old label fallback (now strengthened); lazy chunks without a local error boundary (final review, fixed, tested); unbounded `usersByIds` request burst (capped at 4 in flight); `Close()` time scales with MaxWait (measured; ceiling ≈ 2.5 s under Docker's default grace period); `charts` chunk left first paint because `BrowserStickies` was statically imported (cause established) | §4, benchmark §3.2 |

Deployed versus repository at 2026-12-07: production ran image `3d28c0ce`; HEAD was six commits ahead and the working tree carried other sessions' uncommitted work. Findings were validated against the **repository**; the deployed state was read only for stage-1 measurements (`VITE_GRAPH_BASE`, Kafka and container rates).

## 4. What was implemented

Paths relative to `Bliss-Work/Bliss-Work/`; all present in the tree 2026-12-30 (checked with `ls`). Status for every item: **Implemented, Tested** unless stated.

### 4.1 Kafka consumer MaxWait (ws-gateway, delivery-svc, notification-svc)

**Problem.** Stage-1 production measurement (read-only, Docker stats API, 60 s): the Kafka broker used about a third of a core and about 125 KB/s of network with single-digit events in every topic; ws-gateway alone accounted for about 80 KB/s while idle.

**Root cause (reproduced).** `kafka-go` v0.4.48 runs one fetch goroutine per assigned partition, each parked by the broker for at most `MaxWait` when idle. Idle fetches/s ≈ partitions ÷ MaxWait:

| Consumer | Where | Partitions | MaxWait before | Idle fetches/s |
|---|---|---|---|---|
| ws-gateway broadcast (fanout) | `services/ws-gateway/internal/fanout/fanout.go` | 5 topics × 12 | 250 ms | ≈ 240 |
| ws-gateway session-revoke | `internal/revoke/consumer.go` | 12 | 250 ms | ≈ 48 |
| ws-gateway `router` package (routed fan-out, `WS_FANOUT_MODE=routed`, shared group; used by `delivery-svc`) | `internal/router/consumer.go` | 5 × 12, once per group | 250 ms | ≈ 240 per group |
| notification-svc | `services/notification-svc/internal/consumer/consumer.go` | 4 × 12 | 500 ms | ≈ 96 |

**Selection: 1 second.** 250 ms → 1 s removes 75 % of ws-gateway idle traffic (80 → 20 KB/s) and 50 % of notification-svc's (27 → 13.5 KB/s) with no measured latency, loss or lag change. 2 s saves a further 5 KB/s (ws) / 3 KB/s (notification); 5 s saves 16 KB/s more but only its idle figure and one latency run exist. Beyond 1 s the saving is small against a measured cost: `Close()` ≈ 0.4–0.75 × MaxWait, and post-leave delivery gap and duplicate count grow with it. 1 s takes about 80 % of the available saving at the lowest-risk point, is one value for both services, and is operator-adjustable without a rebuild. Chosen on measured latency **and** resource data, not on CPU savings (broker CPU is noisy).

**Implementation.**

| File | Change |
|---|---|
| `services/shared/kafkaauth/maxwait.go` (new) | `ResolveMaxWait(def)` returns `MaxWaitSetting{Value, Source, DefaultSelected, Valid, Reason, RawLen}`; `MaxWait(def)` is the one-line form every reader uses; `LogMaxWait(log)` writes the startup line. Env var **`KAFKA_CONSUMER_MAX_WAIT_MS`**: whole milliseconds in **[50, 10000]**; anything else selects the default `kafkaauth.DefaultMaxWait` = 1 s. Parsed with `ParseInt(…, 64)` and range-checked **before** conversion to `time.Duration` (review finding: `18446744073760` ms wrapped to ≈ 50.4 ms and would have been accepted). |
| `services/shared/kafkaauth/maxwait_test.go` (new) | 18 resolver cases (unset, both bounds, just outside each bound, zero, negative, garbage, unit suffix, leading space, int64-max, a value that wraps `Duration` into range, beyond-int64), env round trip, default/range pin, four startup-log tests, a "log and reader agree" test |
| `services/ws-gateway/internal/{fanout/fanout.go,router/consumer.go,revoke/consumer.go}` | reader config extracted to `readerConfig(...)` so tests can inspect it; `MaxWait: kafkaauth.MaxWait(kafkaauth.DefaultMaxWait)` (confirmed at `fanout.go:166`, `router/consumer.go:115`, `revoke/consumer.go:82` on 2026-12-30). Per-package `defaultMaxWait` constants removed: one default, in `kafkaauth` |
| `services/notification-svc/internal/consumer/consumer.go` | same (`readerConfig(brokers, topics)`, line 126); `CommitInterval: 0` (synchronous commit) unchanged |
| `services/ws-gateway/cmd/ws-gateway/main.go`, `cmd/delivery-svc/main.go`, `services/notification-svc/cmd/server/main.go` | `kafkaauth.LogMaxWait(log)` before the consumer is constructed |
| four `readerconfig_test.go` + three `cmd/*/maxwait_wiring_test.go` (new) | readers: default 1 s, env override applied, invalid falls back, `MinBytes == 1`, group id/topics/commit interval unchanged; mains: tripwire that fails if the startup call is removed from `main` (source inspection, not a binary run) |

Not changed: `services/ws-gateway/internal/durable/redrive.go` (one-shot bounded replay reader; still `MaxWait: 250 * time.Millisecond`, `MinBytes: 1`, confirmed 2026-12-30), the rdkafka/aiokafka consumers (Python, Rust; they multiplex per broker; idle polling there is stage-1 finding KF-7, open), Kafka broker configuration, compose and env files. **`KAFKA_CONSUMER_MAX_WAIT_MS` is set in no compose or env file** (grep of the tree 2026-12-30: no hits), so the code default applies.

**Startup logging.** Each of the three entry points logs once per process (`sync.Once`; one shared function so parsing and logging cannot diverge) one `slog` record, e.g. `INFO kafka consumer MaxWait max_wait_ms=1000 source=default default_selected=true valid=true default_ms=1000 min_ms=50 max_ms=10000`; with the env set: `max_wait_ms=250 source=env default_selected=false`; for a rejected value `WARN … max_wait_ms=1000 source=default default_selected=true valid=false reason="outside the allowed range 50..10000 ms" raw_len=5` (other fixed reason: `not a whole number of milliseconds`). A rejected value is never echoed, only `raw_len` and the fixed reason (`TestStartupLog_RejectedValueWarnsAndNeverEchoesIt` feeds a secret-looking value and asserts it appears nowhere). `TestLogAndReadersAgree` asserts the logged value equals what a real `kafka.ReaderConfig` receives. The line is observable in `docker logs` of a deployed container; this is **Tested** only, not observed in a running service.

**Shutdown budget (read from code and compose 2026-12-07, re-checked 2026-12-30).** `ws-gateway` drains sockets for up to 8 s, then waits up to 5 s for the consumer to stop (`gracefulShutdown` in `cmd/ws-gateway/main.go`: `8*time.Second` drain, `5 * time.Second` wait, warning "fan-out consumer did not stop within 5s"). Neither `ws-gateway` nor `notification-svc` sets `stop_grace_period` in `docker-compose.prod.yml` (the only one, 20 s, is `graph-gw`), so Docker's 10 s default applies. At 1 s, `Close()` ≤ 0.75 s fits the 5 s consumer wait and, after a full 8 s drain, 10 s. **At the top of the allowed range (10 s) `Close()` would take ≈ 7–8 s: it would exceed the 5 s wait and, after a long drain, risk SIGKILL.** Practical safe ceiling with the default grace period ≈ 2.5 s. The 10000 ms validation bound was kept as instructed; an operator raising the knob above ≈ 2500 ms should also set `stop_grace_period`.

**Behaviour change on deploy (name it in release notes).** ws-gateway 250 ms → 1 s and notification-svc 500 ms → 1 s without any env edit; `delivery-svc` (compose profile `routed`, not default) 250 ms → 1 s if enabled. A graceful restart of either consumer takes ≈ 0.5 s longer; a rolling restart briefly shows up to ≈ 1.3 s of delivery gap for the partitions that move. The revoke reader follows the same setting. A value outside 50–10000 silently selects 1 s (chosen over failing startup so a typo cannot stop a consumer); it is now visible as the WARN above. Which fan-out mode production runs was not checked (`WS_FANOUT_MODE` default `broadcast`).

**Idempotency caveat.** Duplicates on rebalance are at-least-once replays of un-committed offsets (≤ 2 at 1 s in the rig). Whether every downstream handler (ws-gateway outbox, notification-svc) is idempotent for such replays was **not re-verified**.

**Rollback.** Set `KAFKA_CONSUMER_MAX_WAIT_MS=250` (ws-gateway) / `500` (notification-svc) for the exact previous behaviour with no rebuild (the startup line then reads `source=env`); this is an `.env.prod` edit plus container recreate, i.e. a production change needing owner authorization **[AUTH]**. Or revert the files above (new files deleted).

### 4.2 task-svc shared HTTP client

**Problem and measurement.** Every call from task-svc to messaging-svc opened its own `httpx.AsyncClient`; construction builds an SSL context and loads the CA bundle (synchronous work on the event loop even for `http://`), measured at 10.48 ms vs 0.052 ms per call on a reused client (benchmark §5). Each of the four call sites also opened a new TCP connection.

| File | Change |
|---|---|
| `services/task-svc/app/http_clients.py` (new) | `messaging_client()` lazily creates one `httpx.AsyncClient` per event loop (default `Timeout(5.0, connect=2.0)`, **no** base_url/headers/cookies); `aclose_clients()` idempotent |
| `services/task-svc/app/main.py` | `await aclose_clients()` in lifespan shutdown (after the poller stops, before the engine is disposed) |
| `services/task-svc/app/projects.py` | three call sites (`_create_project_channel` 10 s/2 s; `fetch_channel_members` 5 s/2 s; `sync_assignees_to_project_channel` 10 s/2 s) now `await messaging_client().post/get(..., timeout=httpx.Timeout(...))` |
| `services/task-svc/app/routes/tasks_write.py` | `_resolve_channel_members` (5 s/2 s) likewise; also called from the background `schedule_worker` (same loop, same client) |

Timeouts are per request, so each site keeps its exact previous budget. `X-Internal-Token`, org id and caller id stay per-request. Error mapping (`httpx.HTTPError` → 503, non-200/201/204 → 502, 404 → 404) untouched. Review checklist and the tests that pin it: lifecycle (created lazily inside the running loop, closed on shutdown; a closed or foreign-loop client is replaced: `test_a_different_event_loop_gets_its_own_client`, `test_closed_client_is_replaced_not_reused`); pooling (httpx defaults 100 connections / 20 keep-alive / 5 s keep-alive expiry, which avoids reusing a connection the peer already closed); concurrency (50 overlapping requests, each got its own response, peak in-flight > 1); cancellation leaves the client usable; per-call timeout reaches the transport and a transport timeout surfaces as `httpx.HTTPError`; shutdown closes the client; no per-request state on the client. OTel `HTTPXClientInstrumentor` is global and unaffected.

Risks: first reuse of pooled connections to messaging-svc in production (Low–medium); reuse across messaging-svc restarts relies on the 5 s keep-alive expiry and stale-connection detection; a restart during a request maps to the same 503 as before; no retry policy added; real messaging-svc reuse **Unverified**. Related finding (open, stage 1): the same per-call client pattern remains in auth-svc and the shared JWKS cache (PY-23 in [../performance/OPTIMISATION_2026-12_FINDINGS.md](../performance/OPTIMISATION_2026-12_FINDINGS.md)). **Rollback:** revert the four modified files and delete `http_clients.py` / `tests/test_http_clients.py`.

### 4.3 Scoped user labels (REST fallback instead of the full directory)

**Problem.** `useUserLabels(ids)` fell back to `GET /auth/directory` (the whole active org, up to thousands of rows with email and avatar) whenever no GraphQL gateway was configured, even when the caller named the people it needed; some screens passed `undefined` before their data loaded, triggering the download on first paint. Root cause: the scoped path was gated on `ids && config.graphBase`, while `GET /auth/users?ids=` already existed server-side (`services/auth-svc/app/routes/auth.py`, `MAX_BATCH_IDS = 200`) with **no client caller**.

**Production note.** The deployed web bundle has `VITE_GRAPH_BASE` set, so production web already used the gateway's scoped `UsersByIds` operation; the change matters for builds without a gateway (desktop, dev) and removes the directory fallback for scoped callers everywhere. Production request-volume change **Unverified**.

| File | Change |
|---|---|
| `packages/shared/src/api/client.ts` | `usersByIds(ids)`: de-duplicates, **chunks at 200** (server cap), requests chunks in **waves of at most 4 concurrent requests** (`USERS_BY_IDS_PARALLEL = 4`), validates with the existing `UserDTO` schema and the same array/role bounds as `directory()` |
| `packages/app/src/lib/userLabel.ts` | `scoped = ids !== undefined`. Scoped: gateway if configured, else `api.usersByIds`. Directory query `enabled: !scoped && authed`; lookup `enabled: scoped && authed && wanted.length > 0` (empty id list ⇒ no request in either transport) |
| `packages/app/src/lib/queryKeys.ts` | `directoryAll: ["directory","all"]` nested under `["directory"]` so prefix invalidation still covers it and exact-key readers do not collide |
| `routes/OrgActivity.tsx`, `features/ExportActivityDialog.tsx` | use `qk.directoryAll` |
| `lib/useCall.tsx` (`resolveName`) | one-person lookup through `usersByIdsQuery` instead of the directory |
| `features/IncomingMeetingNotice.tsx`, `ScheduledMeetingNotice.tsx`, `WorkspaceOverview.tsx`, `ChannelAnalyticsPanel.tsx` | pass `[]` rather than `undefined` until their ids are known |

**Burst cap (final-review finding).** Chunks were sent with `Promise.all`; auth-svc's default rate limit is 120 requests/minute (`default_limits=["120/minute"]` in `services/auth-svc/app/rate_limit.py`; the keying, per caller or per address, was not examined), so a large id set could consume a visible share of it. Waves of at most 4 chunks (≤ 800 ids per wave); the practical case (a screen naming a dozen people) is one request. Correctness (merge order, tenant-omitted ids) unchanged and tested.

**Security / tenancy.** No new endpoint. `GET /auth/users?ids=` is org-scoped server-side (`org_id` predicate + org GUC, status-agnostic, ≤ 200 ids; read in `auth.py`, unchanged). Cache key is the sorted id set; the query cache is cleared on user/org change (`clearCacheOnIdentityChange.ts`, unchanged). **No new server-side cross-org test was added.**

**Trade-off.** A scoped lookup needs the caller's ids first, so on report-driven screens (`WorkspaceOverview`) the display name lands one request after the table (the DTO's username shows meanwhile). Callers that cannot know their set (socket-fed feeds) still download the directory. `usersByIds` was never exercised against a live auth-svc. Later stage-1 finding FE-10 (label lookup keyed by the exact id set, flicker) is a separate open item. **Rollback:** revert the listed files.

### 4.4 Telemetry cadence for hidden tabs

**Problem and root cause.** `telemetry.tsx` retuned only the heartbeat timer on `visibilitychange`; the separate 30 s flush timer kept its visible cadence, so a hidden tab still posted every 30 s. The hidden heartbeat constant (5 min) was also longer than the server session timeout (180 s), so only the flush timer kept the session alive.

**Change** (`packages/app/src/lib/telemetry.tsx`): `HIDDEN_HEARTBEAT_MS = 90_000`, `HIDDEN_FLUSH_MS = HIDDEN_HEARTBEAT_MS` (confirmed 2026-12-30); both timers start visibility-aware and are re-timed together in `retuneHeartbeat` on `visibilitychange`; a tab opened in the background beats at the hidden cadence from its first tick (review finding, fixed). 90 s was chosen over the audit's suggested 5 min because 5 min would let the session expire (180 s); margin 90 s (Chromium intensive throttling may stretch it to ≈ 120 s, still inside). **Preserved:** visible cadence (30 s flush `FLUSH_MS` / 60 s `HEARTBEAT_MS`), flush-on-hide and `pagehide` last-chance send, idle detection (`IDLE_AFTER_MS` 5 min), timers cleared on unmount (cleanup reads the current ids of the reassigned `let`s: no leak). Tests `telemetry.test.tsx` (28, all pass): visible ≈ 30 s; hidden ≈ 90 s with gaps 60–120 s (no doubled timers); restore on visible; starts-hidden. Real-browser behaviour **Unverified**. **Rollback:** revert `telemetry.tsx` / `telemetry.test.tsx` (or restore the two constants).

### 4.5 Lazy loading: livekit, emoji picker, browser stickies

| File | Change |
|---|---|
| `packages/app/src/lib/{rtcTuning.ts,rtcTuningLivekit.ts (new),useCallRoom.ts,screenShareAudio.ts}`, `rtcTuning.test.ts` | SDK import isolated to call-room modules; preset constants in `rtcTuning.ts` are literals equal to the SDK's (test) |
| `features/{EmojiPicker.tsx,EmojiPickerImpl.tsx (new)}` | `EmojiPicker` renders a same-size placeholder (`min(350px, calc(100vw - 1rem))` × 420 px, `aria-busy`) while `EmojiPickerImpl` loads |
| `features/BrowserStickiesGate.tsx` (new), `App.tsx` | loads the browser-stickies module only after the gate opens |
| tests | `lib/livekitBoundary.test.ts` (boundary, negative control), `features/CallRoomChunk.test.tsx` (3), `features/LazyChunkFailure.test.tsx` (2, new) |

Effect on bytes: benchmark §2–3. The `charts` chunk (framer-motion) leaving first paint is a side effect of `BrowserStickiesGate`.

**Final-review defect found and fixed: lazy-chunk failure containment.** Both lazy modules were first written without a local error boundary. If the chunk request fails (typically a stale tab after a web publish, which deletes the previous hashed chunks), the rejected `import()` throws during render and unmounts everything up to the nearest boundary: opening the emoji picker in a stale tab could blank the chat route. Each is now wrapped in the app's `ErrorBoundary` (`EmojiPicker`: same-size `aria-hidden` empty box; `BrowserStickiesGate`: `null`); `LazyChunkFailure.test.tsx` renders each with a rejecting import and asserts the surrounding UI stays mounted (fails without the boundary: negative control run). Route chunks keep their existing recovery (`chunkReloadRecovery.ts`, `lazyRoute.tsx`); `CallRoomLazy` has its own boundary. A real-browser stale-tab check was **not run**.

### 4.6 Files modified and created (53 files: 34 modified, 19 new code/test files)

*Modified (34):* `packages/app/src/App.tsx` · `packages/app/src/features/{ChannelAnalyticsPanel.test.tsx, ChannelAnalyticsPanel.tsx, EmojiPicker.tsx, ExportActivityDialog.tsx, IncomingMeetingNotice.tsx, MyTasksBoard.test.tsx, ProjectAnalyticsPanel.test.tsx, ScheduledMeetingNotice.tsx, TaskAnalyticsPanel.test.tsx, WorkspaceOverview.test.tsx, WorkspaceOverview.tsx}` · `packages/app/src/lib/{queryKeys.ts, rtcTuning.test.ts, rtcTuning.ts, screenShareAudio.ts, telemetry.test.tsx, telemetry.tsx, useCall.tsx, useCallRoom.ts, userLabel.ts}` · `packages/app/src/routes/OrgActivity.tsx` · `packages/shared/src/api/client.ts` · `services/notification-svc/{cmd/server/main.go, internal/consumer/consumer.go}` · `services/task-svc/{app/main.py, app/projects.py, app/routes/tasks_write.py, tests/test_project_channel_creation.py}` · `services/ws-gateway/{cmd/delivery-svc/main.go, cmd/ws-gateway/main.go, internal/fanout/fanout.go, internal/revoke/consumer.go, internal/router/consumer.go}`.

*Created (19):* `packages/app/src/features/{BrowserStickiesGate.tsx, CallRoomChunk.test.tsx, EmojiPickerImpl.tsx, LazyChunkFailure.test.tsx}` · `packages/app/src/lib/{livekitBoundary.test.ts, rtcTuningLivekit.ts, userLabel.test.tsx}` · `packages/shared/src/api/client.usersByIds.test.ts` · `services/notification-svc/{cmd/server/maxwait_wiring_test.go, internal/consumer/readerconfig_test.go}` · `services/shared/kafkaauth/{maxwait.go, maxwait_test.go}` · `services/task-svc/{app/http_clients.py, tests/test_http_clients.py}` · `services/ws-gateway/{cmd/delivery-svc/maxwait_wiring_test.go, cmd/ws-gateway/maxwait_wiring_test.go, internal/fanout/readerconfig_test.go, internal/revoke/readerconfig_test.go, internal/router/readerconfig_test.go}`.

Other sessions' uncommitted edits were present in five of the modified files (`App.tsx`, `WorkspaceOverview.tsx`, `queryKeys.ts`, `client.ts`, `ws-gateway/cmd/ws-gateway/main.go`) at 2026-12-07 and were not touched or reverted. `gofmt -l` flags `ws-gateway/cmd/ws-gateway/main.go` (import order of `internal/metrics`), already flagged in the pre-edit snapshot; left alone.

Artefacts outside the repository: the 53-file patch `Bliss-Work-perf-remediation-2026-12-07.patch` (and `….stage2-superseded`, 46 files) was in `/home/blisswork/projects/` at 2026-12-07; **not found there or in `~/archive` on 2026-12-30** (the changes are in git history instead). Scratch build copies `/home/blisswork/.cache/bliss-perf/{before,after,after2}` (≈ 3.3 GB at 2026-12-07) exist 2026-12-30; deletion was never approved. Scratch harnesses and raw results lived under a session scratchpad and are gone.

## 5. Deferred (not implemented in stage 2, by instruction)

### 5.1 `/tasks/assigned` server-side filtering and pagination (D1)

*Why deferred.* (1) **Coordinated change across implementations**: the Python handler (`services/task-svc/app/routes/tasks_read.py`, `_sticky_list`; was cited at line 242, now line 131) and the Rust port (`rust-services/task-svc/src/reads.rs`, route `/api/v1/tasks/assigned` in `src/app.rs:219`) must stay in parity, and the TypeScript client (`packages/shared/src/api/client.ts`, `taskListAllPages`, was line 2514, now ≈ 2538, `taskAssigned()` ≈ 2556) and any gateway operation must change with them. (2) **Optimistic-update redesign**: `qk.assigned` is one whole-list cache entry read by `routes/TasksList.tsx`, `routes/Search.tsx` and `features/TasksAssignedBucket.tsx`, patched with `setQueryData` in `TasksAssignedBucket.tsx` (cancel, snapshot, optimistic status patch, rollback; `queryBridge.tsx` also patches it near line 900), and invalidated from `lib/queryBridge.tsx` (several sites, ≈ 772–925), `ReassignMemberButton.tsx`, `ReassignTaskButton.tsx`. Splitting it by status or page changes every writer's shape. (3) **No measured list-size evidence**: the client already walks pages of `TASK_LIST_PAGE_SIZE` = 100 (server cap 100 per page), so the cost exists only for users with very long histories and no production distribution of assigned-task counts was available. Stage-1 finding FE-9 in the findings document tracks the broader sequential-walk problem.

*Future investigation.* Query `task_assignees` row counts per assignee in production (read-only, p50/p95/p99/max); measure `/tasks/assigned` response bytes and server time at those sizes; count which of the three consumers needs history at all (Search likely only for lookup).

*Design sketch.* Optional `status` (repeatable) and keyset `before=(assigned_at,task_id)` parameters, default unchanged; per-status query keys under the `["tasks","assigned"]` prefix so existing prefix invalidation keeps working; optimistic patches applied to every cached status slice that contains the task; Rust parity behind the existing differential harness.

*Acceptance criteria.* Default behaviour byte-identical for old clients; filtered pages total-ordered (`assigned_at DESC, task_id DESC`) with no skipped/repeated rows across page boundaries; multi-tenant isolation test (org A cannot see org B rows, under RLS); optimistic move between statuses consistent across slices (cache-consistency test); Python and Rust differential tests equal; measured reduction in bytes and server time for a ≥ p95 account.

### 5.2 Chat-message invalidation (D2)

*Why deferred.* `lib/queryBridge.tsx` already routes events through a coalesced invalidator (`createCoalescedInvalidator`, `lib/coalesceInvalidations.ts`) and patches the message cache directly from the socket event (comment "no refetch round-trip" at ≈ line 521), invalidating only `conversations`, `unreadCounts` and the inbox sidebars after the patch. No browser trace showed refetches beyond those, so any reduction would be a guess at correctness-sensitive cache logic.

*Future investigation.* Record a real browser session (React Query devtools or HAR) with a busy channel; count requests per received message by query key; check whether `conversations`/`unreadCounts` refetches could be replaced by patches (unread count is derivable from the event).

*Acceptance criteria.* Measured requests per inbound message reduced against the baseline trace; unread counters, ordering and the pending-own-echo dedupe unchanged (existing `queryBridge` tests plus out-of-order and duplicate events); no stale list after reconnect (replay test).

## 6. Services affected by the shared Kafka module

`services/shared/kafkaauth` is imported (`replace ../shared/kafkaauth`) by five Go modules; every Go image copies that module, so all rebuild.

| Service | Calls the new MaxWait API | Runs in production as (2026-12-07) | Effect |
|---|---|---|---|
| `ws-gateway` (broadcast fan-out + session-revoke) | yes | Go (not in `rust-active`) | MaxWait 250 ms → 1 s; startup log |
| `ws-gateway/cmd/delivery-svc` (routed mode, profile `routed`, not default) | yes | not running by default | same, if enabled |
| `notification-svc` | yes | Go | 500 ms → 1 s; startup log |
| `messaging-svc`, `region-bridge` | no | Go | none (rebuilt only; build, vet, tests pass) |
| `sticky-relay` | no | **Rust** (`rust-active`) | none; the rebuilt Go image is not the one in use |

`.deploy/rust-active` (checked 2026-12-30) lists `doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker`, unchanged from 2026-12-07: ws-gateway, notification-svc, task-svc, auth-svc and messaging-svc run their Go/Python implementations, so these changes are the code that runs. The Rust ports of ws-gateway/notification-svc/task-svc are not active; if activated, none of the Kafka or task-svc changes here would apply to them (they use their own Kafka client).

## 7. Service-level efficiency

### 7.1 billing-svc (historical snapshot, 2026-12-07)

Runtime read-only at ≈ 12:00 UTC: two replicas of `task-board/billing-svc:3d28c0ce` healthy (≈ 110 and ≈ 158 MiB resident, ≈ 0.6 % CPU each, `docker stats --no-stream`, one sample, **indicative**): ≈ 268 MiB for a service the repository had already decommissioned. Not stopped or removed by stage 2 (not authorized).

**2026-12-30 state:** `docker-compose.prod.yml` now carries a comment that billing-svc was DECOMMISSIONED from the stack (source kept, not deployed) and the Makefile notes the Rust overlay was removed; whether the two containers still run on the production host is **Unknown** (not queried). Authoritative documents: [../billing/BILLING_SVC_ARCHITECTURE_REVIEW.md](../billing/BILLING_SVC_ARCHITECTURE_REVIEW.md) (legacy, empty credit service, not required), [../billing/BILLING_SVC_DECOMMISSIONING_REPORT.md](../billing/BILLING_SVC_DECOMMISSIONING_REPORT.md), (the final release-readiness and deployment-isolation reports were merged into the decommissioning report on 2026-12-30). Facts recorded in stage 2 that serve as cross-checks:

* The decommissioning documents then said PARTIALLY READY, not ready to push; the isolation plan's key constraint: `make prod-deploy` is single-tag, so a push cannot remove billing-svc without also shipping auth-svc and everything else accumulated since `3d28c0ce` (auth-svc alone: 79 files). Two runtime options (Level 0: do nothing until the full release; Level 1: stop the two named containers by hand, soak, remove), both awaiting owner approval.
* Data: `billingdb` at migration 0011 on production (0012/0013 never applied) and two legacy donation rows, as stated 2026-12-07 (**Unverified** now); `billing.events.v1` topic, its consumers and the exemption data are to be **kept**. notification-svc subscribes to `billing.events.v1` (`consumer.go` subscription list, `resolveSubscription`), which is why the topic stays; its idle fetching on it follows the same `KAFKA_CONSUMER_MAX_WAIT_MS`. No billing jobs/timers were installed on production.
* Safe plan (summary): (1) owner approval; (2) Level 1: `docker stop` the two billing-svc containers only (no `compose up`), keep image, `billingdb` volume and Kafka topic; (3) soak ≥ 1 business cycle watching auth-svc subscription flows and notification-svc logs for errors on `billing.events.v1`; (4) remove the stopped containers, keep the image for the rollback window; (5) ship the repository removal with the next **full** release, not alone; (6) rollback at any step: `docker start` the stopped containers. Rollback images/compose: the `3d28c0ce` set referenced in `.deploy/last-good` at that time (now `f47bfff4`).
* Gain if executed: ≈ 268 MiB RAM and ≈ 1.2 % of a core (single sample; **Unverified** as steady state).

### 7.2 `bliss-itest-*` and `test-pg` containers (observed 2026-12-07; not touched)

Running 4 days (created 2026-12-03) outside the production compose project: `bliss-itest-kafka` (apache/kafka:3.9.0, 442 MiB, 0.9 % CPU), `bliss-itest-pg` (postgres:17-alpine, 84 MiB), `bliss-itest-redis` (redis:7.4-alpine, 4 MiB, 0.7 %), `test-pg` (postgres:17-alpine, 37 MiB; created 1 h 55 min after the itest set; not referenced by any source file; purpose **not established**, no identifiable owner). Together ≈ 567 MiB (one sample each). The `bliss-itest-*` names appear in the audit documents as integration-test infrastructure (their credentials file is read by the test tooling under `~/.cache/`); removing them would break the integration suites that depend on them. The 4 non-prod containers are also listed in [../performance/OPTIMISATION_2026-12.md](../performance/OPTIMISATION_2026-12.md) (32 containers at its date). **Recommendation (not executed):** keep `bliss-itest-*` (stop them on the production VM only if integration testing moves to a non-production host); ask whoever created `test-pg` whether it is still needed; **remove nothing without approval**; rollback of a stop is `docker start`. Volumes were not inspected for data. Stage 2 did not use them: Kafka and Python experiments ran in throw-away containers on isolated networks.

### 7.3 Demand-driven / scale-to-zero activation: Deferred

Idle cost is dominated by polling, not process count (idle Kafka traffic scaled as partitions ÷ MaxWait; a 75 % cut is a larger, safer win than stopping services). Scaling to zero changes failure modes (cold start on first request, consumer-group rebalance on every wake-up, outbox pollers pausing) and deploy tooling is single-tag/all-service. No design implemented or recommended before production load data exists. *Future investigation:* per-service request rate and idle CPU over a week from Prometheus (not deployed on this host), rank candidates by "idle and cold-start tolerant" (billing-svc was the only clear one). *Acceptance criteria:* measured idle RSS/CPU saved against p99 cold-start latency; no consumer-lag growth; authorization, entitlement and audit paths unaffected.

### 7.4 Observability plan (Proposed; nothing installed)

Stage-1 production figures (read-only, one 60 s window): 4.1 GiB resident across containers and ≈ 0.9 core; Kafka ≈ 33 % of a core and ≈ 125 KB/s with single-digit events per topic. No Prometheus/Grafana ran on this host at that date, which is why p50/p95/p99 and per-container before/after figures are Unverified. To close the gap on a **non-production** host first:

| Question | Source | Example query |
|---|---|---|
| Kafka idle network (the 80 KB/s finding) | cAdvisor `container_network_{receive,transmit}_bytes_total` for ws-gateway, notification-svc | `rate(container_network_transmit_bytes_total{name=~".*ws-gateway.*"}[5m])` |
| Kafka CPU / RAM | cAdvisor `container_cpu_usage_seconds_total`, `container_memory_working_set_bytes` for the broker | `rate(container_cpu_usage_seconds_total{name=~".*kafka.*"}[5m])` |
| Consumer lag (must stay ≈ 0 after the MaxWait change) | a Kafka exporter, `kafka_consumergroup_lag` (**exporter not installed**) | `sum by (consumergroup) (kafka_consumergroup_lag)` |
| API latency | task-svc uses `prometheus_fastapi_instrumentator` (`app/main.py`); Go services expose `internal/metrics` | `histogram_quantile(0.95, sum by (le, handler) (rate(http_request_duration_seconds_bucket[5m])))` |
| DB pool pressure | `services/shared/db_pool_metrics` | pool in-use ÷ size per service |
| Stuck consumers | `ws_route_stuck_seconds` (ws-gateway router), `shared/kafka_stuck_metrics` | `max(ws_route_stuck_seconds)` |

Metric names from exporters not in the repository are standard names, not verified against this stack. The Rust/legacy per-service deploy fallback and parity validation are documented in the Rust-migration documents and were not altered.

## 8. Production readiness and release

### 8.1 Verdict by change (2026-12-07; revised by the final review)

**NOT DEPLOYABLE AS-IS at that date; the code was READY FOR OWNER REVIEW, the release path was not.**

| Change | Tests | Runtime (non-prod) | Production effect | Release risk |
|---|---|---|---|---|
| Kafka MaxWait → 1 s, `KAFKA_CONSUMER_MAX_WAIT_MS`, startup log | Tested (Go `-race`; ws-gateway real Kafka + Redis 258 ×2, 0 skips) | Verified at reader level and through gateway fan-out → Redis → WebSocket; rebalance/shutdown measured | **Unverified** | Low. Default changes on deploy; `Close()` ≈ 0.4–0.75 s longer; one env var restores old values. **Do not raise the knob above ≈ 2.5 s without `stop_grace_period`** |
| task-svc shared HTTP client | Tested (14 targeted, 618-pass suite, migration test via real Postgres) | micro-benchmarked only | **Unverified** | Low–medium |
| livekit / emoji / browser-stickies out of shell and first paint | Tested (3017 app tests, boundary, chunk-load, chunk-failure) | build graph measured and rebuilt | **Unverified** | **Medium**: a lazy-chunk failure would affect joining a meeting; a real join has **not** been run (gap A) |
| Scoped user labels, ≤ 4 requests in flight | Tested (boundaries 199–401, peak ≤ 4, five strengthened tests) | not run live | **Unverified** | Low–medium |
| Hidden-tab telemetry 30 s → 90 s | Tested (fake clock) | not run in a browser | **Unverified** | Low; 90 s margin against the 180 s session timeout |
| `/tasks/assigned` pagination; chat invalidation | **Deferred** | – | – | – |
| billing-svc retirement | **Blocked** (approval) at 2026-12-07 | – | – | see §7.1 |

### 8.2 How a release happened at 2026-12-07 (read from `Makefile`, `.github/workflows/deploy-prod.yml`, `docker-compose.prod.yml`; re-checked in part 2026-12-30)

* **Push is deploy.** `deploy-prod.yml` (outer repo `.github/workflows/`) runs on `workflow_run` of CI success for a push to `Prod-Sid`; pushing any commit ships everything on the branch.
* **One tag, all services.** `make prod-deploy` builds every built service image tagged with the checkout's commit (`IMAGE_TAG`), recreates services, health-checks, smoke-tests, then writes `.deploy/last-good`. No per-service partial release on this path. A digest-pinned "release" mode exists (`Makefile rel_*`, `scripts/ci`) and had never run in a real Jenkins.
* **The web bundle is built from the live working tree, not from the image tag** (`web-builder` in `docker-compose.prod.yml`), then published to the nginx volume: new hashed files added beside old ones, `index.html` swapped last, **then files the new build no longer ships are deleted**.
* `.deploy/last-good` was `3d28c0ce`, HEAD six commits ahead, tree dirty with other sessions' work. (2026-12-30: `last-good` = `f47bfff4`.)

**What each change touches.**

| Change | Artifact | Services rebuilt by the single-tag deploy | Services whose **behaviour** changes | Cross-release dependency |
|---|---|---|---|---|
| MaxWait + startup log | Go image(s) | ws-gateway (also builds delivery-svc), notification-svc, and messaging-svc, sticky-relay†, region-bridge (shared module) | ws-gateway, notification-svc (delivery-svc if `routed`) | none; one optional env var; no topic, group or broker change |
| task-svc client | Python image | task-svc | task-svc | messaging-svc reachability only, as before |
| Frontend (lazy chunks, labels, telemetry) | web bundle (and any desktop/mobile build including `packages/app`/`packages/shared`) | `web-builder` → nginx | browser clients | `GET /auth/users?ids=` (≤ 200 ids, org-scoped) exists in `3d28c0ce` (checked in git), so no backend release needed; telemetry server session timeout 180 s needs no change |

† sticky-relay runs Rust in production, so the rebuilt Go image is not in use.

The four change groups are independent and backward compatible with each other and with the deployed backend (new web ↔ old backend works; old web ↔ new consumers works). The coupling that matters is the **pipeline**, not the code. `packages/app` and `packages/shared` are also consumed by `apps/desktop` and `apps/mobile`: their `tsc` passes, their unit suites were **not run**; they get the changes only on their own releases (desktop updater / EAS Update channel), not on a web deploy.

**Frontend vs backend requirements.** Backend Go: nothing; optional `KAFKA_CONSUMER_MAX_WAIT_MS`; raising above ≈ 2.5 s needs `stop_grace_period` on ws-gateway/notification-svc. Backend Python: image rebuild only. Web: a clean source tree matching the commit (web-bundle rollback refuses otherwise) and gap A/G browser checks passed on non-prod. **Stale-tab hazard:** the publish deletes old hashed chunks, so a tab opened before the deploy 404s any chunk it had not yet loaded. Route chunks are handled by `chunkReloadRecovery`/`lazyRoute`; `CallRoomLazy` has its own boundary; the emoji picker and browser stickies are covered by the final-review `ErrorBoundary` fix.

### 8.3 Rollback

* **Backend:** `make prod-rollback` redeploys the `.deploy/last-good` tag and resets the checkout (with a dirty tree it uses `git reset --keep` and warns); code rollback also re-creates every service.
* **Web:** rebuilds the bundle only when the checked-out commit equals the rollback tag **and** the tree is clean (`deploy_rollback` refuses otherwise); rolling back deletes the *new* hashed chunks, giving open tabs the same stale-chunk 404 in reverse; the new boundaries and recovery code cover the lazy parts.
* **MaxWait:** env var (`250` ws-gateway / `500` notification) + recreate **[AUTH]**; reverting code needs a full release.
* **No data rollback exists:** no migration, schema, topic, consumer-group id or env file is part of this work; committed offsets carry over; a restart replays only un-committed offsets (≤ 2 duplicates in the rig).

| Change | Rollback |
|---|---|
| MaxWait | `KAFKA_CONSUMER_MAX_WAIT_MS=250` / `500` + recreate, or revert the files |
| task-svc client | revert `main.py`, `projects.py`, `routes/tasks_write.py`; delete `http_clients.py` |
| Frontend | revert the listed files; rebuild web (no data migration) |
| Telemetry | revert the two constants / file |
| Whole work | at 2026-12-07 `git apply -R` of the 53-file patch (`git apply -R --check` succeeded then; on bare `HEAD` 52 of 53 applied, `packages/shared/src/api/client.ts` conflicted with another session's edits). 2026-12-30: the patch file was not found; the work is in commit history instead, so a whole-work rollback is a reviewed revert of the relevant hunks |

### 8.4 Safe release sequence (for the owner to run, **when authorized**; as written 2026-12-07)

0. **Separate the work** from the other sessions' commits and tree; resolve the isolation-plan hazards (an auth-svc change in the then-unshipped commits would suspend an organization whose trial ended 2026-12-04); get a clean tree so rollback is possible.
1. **Non-production proof** of what is Unverified: gaps A, G, B/C, D at service level (§10). Do not release until A passes.
2. **Release in the narrowest unit the pipeline allows** (prefer the digest-pinned release mode or one-service-at-a-time path).
3. **Order of observation** (independent, lowest risk first): task-svc → notification-svc → ws-gateway (one replica at a time if more than one) → web bundle last, off-peak (a web publish invalidates open tabs).
4. **Per step, verify before continuing:** `docker logs <svc> | grep "kafka consumer MaxWait"` shows `max_wait_ms=1000 source=default valid=true`; consumer lag stays at 0; a WebSocket message reaches a client; Kafka container network falls toward ≈ 20 KB/s (ws-gateway) and ≈ 13.5 KB/s (notification); no chunk-load errors in browser telemetry; a test meeting joins from a fresh tab **and** from a tab opened before the web publish.
5. **Stop conditions:** consumer lag growing; startup line `valid=false`; shutdown logs "fan-out consumer did not stop within 5s"; any `ChunkLoadError` outside the lazy boundaries; a meeting join failure.

### 8.5 Hard blockers (2026-12-07) and pre-release checklist

Blockers: (1) no commit/push/deploy authorization was given; (2) single-tag, push-is-deploy mechanism ships everything, and pushing `Prod-Sid` then was unsafe for reasons independent of this work; (3) the shared working tree was the deploy source and held other sessions' changing work (a compile break in `ws-gateway/internal/durable/retrier.go` appeared and was repaired by its owner during the review); (4) no non-production environment with metrics, load or a browser existed on this host.

| # | Check | Owner | State (2026-12-07) |
|---|---|---|---|
| 1 | Review the patch and decide which parts ride the next release | owner | open |
| 2 | Real meeting join from the built *after* bundle (camera, mic, screen share, PiP); `CallRoom` loads on first join and not before; chunk-failure shows its own error UI (gap A) | engineer | **not done** |
| 3 | Emoji picker opens without layout shift; browser stickies still work; `/login` network log has no `charts-*.js` (gap G) | engineer | not done (build-graph part done) |
| 4 | ws-gateway and notification-svc through the real binaries on a disposable broker: startup line, `docker stop` timing, no loss (gap D) | engineer | not done |
| 5 | messaging-svc → Kafka → ws-gateway → browser latency; notification Kafka → DB → push (gaps B, C) | engineer | not done |
| 6 | task-svc against a live messaging-svc: create task with channel assignees, create project, link channel; watch for connection-reset errors after idle periods | engineer | not done |
| 7 | Hide a tab for 10 min in a real browser; the session stays open (server `last_seen`) | engineer | not done |
| 8 | Decide whether to add `stop_grace_period` to ws-gateway/notification-svc (needed only if the knob is raised above ≈ 2.5 s) | owner | open |
| 9 | Resolve the single-tag/dirty-tree release problem | owner | open |
| 10 | After deploy: compare Kafka network (`docker stats`), consumer lag, web shell size against the benchmark | operator | blocked |

### 8.6 Residual risks and known gaps

Production figures for every improvement are projections from isolated reproductions, not observations; end-to-end latency through ws-gateway to a browser and through notification-svc (DB + push) not measured; the scoped lookup moves a label upgrade one request later on report-driven screens; Chromium throttling could stretch the hidden beacon to ≈ 120 s (< 180 s); `Close()` and the post-leave gap scale with MaxWait while the allowed range tops out well above what the default 10 s Docker grace tolerates; `test-pg`'s owner unknown and `bliss-itest-*` ran on the production VM (≈ 567 MiB); scratch builds ≈ 3.3 GB remain.

## 9. Regression test results (final run, 2026-12-07; every row executed in that session)

Status words: **PASS** (executed, result shown) · **FAIL** · **BLOCKED** (cannot run here, reason given) · **NOT RUN** · **Unverified**.

| Suite | Command | Result |
|---|---|---|
| Go `shared/kafkaauth` | `go build ./… && go vet ./… && go test -count=1 -race ./…` (golang:1.26, `--network none`, repo mounted read-only, `GOFLAGS=-buildvcs=false`, `CGO_ENABLED=1`) | **PASS** (8 tests / 18 resolver cases) |
| Go `ws-gateway` | same, module `services/ws-gateway` | **PASS**: 16 packages `ok` (incl. `cmd/delivery-svc`, `cmd/ws-gateway`); broker/Redis tests **skip** in this run (next row) |
| Go `ws-gateway` with real broker and Redis | `-v`, `WS_GATEWAY_TEST_KAFKA_BROKERS`, `WS_GATEWAY_TEST_REDIS_URL` against disposable `apache/kafka:3.9.0` (KRaft, tmpfs, 1 broker) + `redis:7-alpine` on a Docker `--internal` network; packages `./internal/{durable,server,store,wsticket,fanout,revoke,router}`, `-race -timeout 600s` | **PASS** twice (default MaxWait; `KAFKA_CONSUMER_MAX_WAIT_MS=250`): 258 `--- PASS`, 0 FAIL, **0 SKIP**, 7/7 packages `ok` each; infrastructure removed afterwards (no `bw-e2e-*` container or network remained) |
| Go `notification-svc` | build, vet, `-race` tests | **PASS** (6 packages incl. `cmd/server`) |
| Go `messaging-svc`, `sticky-relay`, `region-bridge` | same (import the changed module) | **PASS** |
| Python `task-svc` (full) | `tools/dev/python-svc-sandbox.sh task-svc` (refuses below 10 GB MemAvailable) | **618 passed, 1 error** (environmental, §9.2) |
| Python `task-svc` Docker-dependent test | same runner + scratch pytest plugin mapping testcontainers onto the sandbox's real Postgres 17 | **PASS** (1 passed); genuine testcontainers path **BLOCKED** |
| TS `packages/shared` | `npx vitest run` | **PASS** 43 files / 312 tests |
| TS `packages/app` | `npx vitest run` | **PASS** 266 files / 3017 tests |
| Typecheck | `npx tsc --noEmit` in `packages/shared`, `packages/app`, `apps/web`, `apps/desktop`, `apps/mobile` | exit **0** ×5 |
| Production build | `npx vite build` in scratch copy `after2` | built in 20.3 s; closure unchanged vs earlier "after" |
| Kafka rebalance/shutdown experiment | disposable broker | **RUN** (benchmark §4.3) |
| Real-browser meeting join; notification end to end; messaging-svc → gateway → browser latency | – | **NOT RUN / BLOCKED** (§10) |

The ws-gateway real-broker tests include `TestLifecycle_ProduceConsumePushAckDisconnectReplay` (real Kafka producer → real fan-out consumer with a real group and commits → real Redis outbox → real WebSocket clients → disconnect → replay), `TestLifecycle_RedisOutageThenProcessRestart`, `TestLifecycle_ParkedRecipientIsRedriven`, `TestBroker_ParkThenRedrive_EndToEndAndIdempotent`: the **gateway** half of end-to-end WebSocket delivery on both MaxWait settings (pass/fail only, latency not recorded). They do **not** cover messaging-svc's Postgres outbox poller, notification-svc's DB/push path, TLS/Caddy, or a browser client.

### 9.1 Tests added or strengthened

| Optimization | New / changed test | What it pins |
|---|---|---|
| MaxWait parsing/logging | `services/shared/kafkaauth/maxwait_test.go` | see §4.1 |
| MaxWait reaches the readers | `ws-gateway/internal/{fanout,router,revoke}/readerconfig_test.go`, `notification-svc/internal/consumer/readerconfig_test.go` | default 1 s; env override; invalid falls back; `MinBytes == 1`; group id, topics, commit interval unchanged (notification `CommitInterval == 0`) |
| Startup call wired | `cmd/{ws-gateway,delivery-svc}/maxwait_wiring_test.go`, `notification-svc/cmd/server/maxwait_wiring_test.go` | tripwire on `main` |
| Shared HTTP client | `services/task-svc/tests/test_http_clients.py` (9) | reuse, closed-client replacement, idempotent close, per-loop client, no per-request state, per-call timeout, 50-way concurrency without cross-talk, cancellation, timeout → `HTTPError` |
| Existing mapping test adapted | `tests/test_project_channel_creation.py` (5) | 404/500/invalid body → 502, unreachable → 503, success; asserts the 10 s/2 s write timeout (fake moved from the `AsyncClient` constructor to `messaging_client()`) |
| Telemetry cadence | `telemetry.test.tsx` (+4) | visible ≈ 30 s; hidden ≈ 90 s gaps 60–120 s; restore on visible; starts-hidden |
| Scoped labels, transport | `client.usersByIds.test.ts` (10) | exact/de-duplicated/encoded ids; empty ⇒ no request; boundaries 199/200/201/400/401; peak in-flight ≤ 4; merged results; tenant-omitted ids absent |
| Scoped labels, hook | `userLabel.test.tsx` | REST path, gateway path, empty ids ⇒ no request, no directory on the scoped path, unscoped caller still uses the directory |
| Lazy chunks fail contained | `LazyChunkFailure.test.tsx` (2) | rejected emoji-picker and browser-stickies chunk each render a fallback and leave surrounding UI mounted; negative control run |
| livekit boundary | `livekitBoundary.test.ts` (2) | only call-room modules value-import the SDK; `rtcTuning.ts` imports none |
| Call room still loads | `CallRoomChunk.test.tsx` (3) | real `CallRoom` graph + real `livekit-client` via the app's dynamic import |
| Screen-share presets | `rtcTuning.test.ts` | literal constants equal the SDK presets |

**Five tests updated for the label change were strengthened, not weakened:** `ChannelAnalyticsPanel`, `ProjectAnalyticsPanel`, `TaskAnalyticsPanel`, `WorkspaceOverview`, `MyTasksBoard` mocked `api.directory()` and relied on "ids given, no gateway ⇒ download the whole directory". Every original assertion remains; the fake now provides `usersByIds`, answering from the same fixture narrowed to the ids asked for; `WorkspaceOverview` uses `findByText` for the label that now arrives one request later. In the final review each also asserts (`not.toContain` on recorded calls) that an unrelated person in the fixture (`u9` / `u-zed`) is never requested, so they catch an over-fetching regression the originals could not. There is no assertion that `directory()` is uncalled.

### 9.2 Failures, errors, skips and harness incidents

1. **task-svc: 1 error (BLOCKED path, PASS via equivalent harness).** `tests/integration/test_idempotency_migration_compat.py::test_migration_014_…`: `docker.errors.DockerException: Error while fetching server API version`: testcontainers needs the Docker socket, which the sandbox withholds by design; unrelated to the HTTP client change (exercises SQL migration 014); not run on the unmodified tree for comparison. Run through a scratch plugin (`bw_pg_shim.py`, not in the repo) creating an empty database on the sandbox's Postgres 17: 1 passed. This shows the migration test passes against real Postgres, **not** the testcontainers start-up path.
2. **ws-gateway "ok" earlier did not mean the broker tests ran.** The stage-2 first run said "14 packages ok"; tests in `durable`, `server`, `store`, `wsticket` skip unless `WS_GATEWAY_TEST_KAFKA_BROKERS` / `WS_GATEWAY_TEST_REDIS_URL` are set. The final run executed them with `-v`, 0 skips.
3. **Harness incidents (environmental):** mounting only `services/` made 8 `wsticket` tests fail (`contracts/ws-ticket/vector.json` not found): mount the repo root; a read-only module cache broke module resolution: use a writable copy (volume `bw-ws-gm`); `go build` of `main` packages in a read-only non-git mount fails with "error obtaining VCS status": `-buildvcs=false`; `go test -race` needs `CGO_ENABLED=1`.
4. **A concurrent edit by another session broke the build for about a minute** (`services/ws-gateway/internal/durable/retrier.go`, `Snapshot()` removed leaving `"sort"` unused); repaired by its owner; affected tests re-run and pass. Anything run on a shared working tree can be broken by in-flight edits of others.
5. **Not run:** repository-wide Rust suites (no Rust code changed); mobile and desktop unit suites (only `tsc`); browser/E2E meeting join; notification-svc against a real broker; messaging-svc → ws-gateway → browser end to end.

### 9.3 Regressions found and fixed

(1) Five failing tests in the first full `packages/app` run: a deliberate behaviour change (scoped label lookup), not flaky. (2) MaxWait overflow (`18446744073760` ms wrapped to ≈ 50.4 ms): range-check before `Duration` conversion, pinned by a test. (3) Lazy-chunk failure would have crashed the page (§4.5). (4) Burst of label lookups (§4.3).

### 9.4 Coverage of categories

| Category | Where | State |
|---|---|---|
| Unit | §9.1 | PASS |
| Integration | task-svc sandbox suite (Postgres 17 + Redis, 618 passed); ws-gateway real Kafka + Redis (258 ×2); Kafka rig experiments with the real reader | PASS / runtime verified (non-prod). notification-svc and messaging-svc against a real broker: **NOT RUN** |
| Regression | full `packages/app`, `packages/shared`, task-svc, five Go modules | PASS |
| Failure | shared client timeout/cancellation/closed client; invalid MaxWait; empty scoped lookup; lazy-chunk rejection; Redis outage + process restart | PASS |
| Concurrency | 50 overlapping shared-client requests; `usersByIds` peak ≤ 4; 200-message Kafka burst | PASS |
| Multi-tenant | scoped lookup org-scoped server-side (§4.3); client tests assert unrelated people never requested; **no new server-side cross-org test** | server filter existing behaviour, not re-tested |
| Pagination boundaries | `usersByIds` 199/200/201/400/401; `/tasks/assigned` **Deferred** | PASS |
| Cache consistency | `qk.directoryAll` nested key vs prefix invalidation (key shapes only); optimistic task caches untouched | PASS |
| Ordering / real-time | Kafka runs: every sequence number arrived; ws-gateway lifecycle tests | PASS (non-prod); browser-side ordering **Unverified** |

### 9.5 Re-run

```
# Go (repo root must be mounted: wsticket reads contracts/)
docker run --rm --network none -v "$REPO":/repo:ro -v bw-ws-gm:/go/pkg/mod -v bw-gotest-cache:/root/.cache/go-build \
  -w /repo/Bliss-Work/services/ws-gateway -e GOFLAGS=-buildvcs=false -e CGO_ENABLED=1 \
  golang:1.26 sh -c 'go build ./... && go vet ./... && go test -count=1 -race ./...'
# (bw-ws-gm = a writable copy of a populated Go module cache; build once with network access)
# real Kafka+Redis: start apache/kafka:3.9.0 and redis:7-alpine on `docker network create --internal`,
#   add `--network <net> -e WS_GATEWAY_TEST_KAFKA_BROKERS=<kafka>:9092 -e WS_GATEWAY_TEST_REDIS_URL=redis://<redis>:6379/0` and `-v`;
#   confirm `grep -c -- '--- SKIP'` is 0.
tools/dev/python-svc-sandbox.sh task-svc              # Python
cd packages/shared && npx vitest run && npx tsc --noEmit
cd packages/app    && npx vitest run && npx tsc --noEmit
cd apps/web        && npx tsc --noEmit                # also apps/desktop, apps/mobile
```

## 10. Remaining test gaps: verification plans (status as of 2026-12-07)

* **A. Real-browser meeting join with LiveKit: NOT RUN (BLOCKED: no browser, no LiveKit stack on a non-production side).** `livekit-client` (578 kB) moved out of the entry bundle into the lazy `CallRoom` chunk; unit/chunk-load tests prove the module graph, not a live call. *Environment:* non-production host with the built *after* bundle, the dev compose stack (auth, messaging, LiveKit), headless Chromium via Playwright with `--use-fake-device-for-media-stream --use-fake-ui-for-media-stream` (and `--auto-select-desktop-capture-source` for screen share). *Procedure:* (1) sign in, record network: no `CallRoom-*.js`/livekit chunk before a call; (2) start/join a meeting: chunk fetched once on join, room connects, local video/audio publish, a second browser context sees them; (3) screen share with the lowered presets starts and stops cleanly; (4) leave/rejoin; (5) failure injection: `route.abort()` on the `CallRoom` chunk → the call UI shows its own error boundary and a retry succeeds; (6) repeat on the old bundle (`~/.cache/bliss-perf/before`) for a behavioural diff. *Pass:* steps 1–6 behave as *before* apart from the first-join chunk request.
* **B. WebSocket end-to-end delivery: PARTIAL.** *RUN:* gateway half (§9). *NOT RUN:* messaging-svc (Postgres outbox poller) → Kafka → gateway → real browser client, with latency. *Plan:* staging compose with Postgres, Kafka, Redis, messaging-svc, ws-gateway; a script sends 1 000 messages through the REST API at 5 msg/s while a WebSocket client records receipt time per message id; run with `KAFKA_CONSUMER_MAX_WAIT_MS` = 250 and unset (1000). *Pass:* 0 lost, 0 duplicated to the client, p95 difference between settings < 50 ms.
* **C. Notification end-to-end: NOT RUN.** *Plan:* staging notification-svc + Postgres + Kafka + a push stub; produce `task.assigned`/mention events; measure produce → inbox row → push stub receipt; compare 500 ms vs 1000 ms; `SIGTERM` mid-stream and verify after restart no event is missing (duplicates tolerated). *Pass:* 0 lost, delivery-time difference within noise, restart recovers. notification-svc has no real-broker test today; the plan implies writing one.
* **D. Rebalance and shutdown with 1 s MaxWait: RUN at reader level; service-level NOT RUN.** *To run:* two ws-gateway containers on a disposable broker under load, `docker stop` one, read the startup MaxWait line and shutdown log timing, confirm exit before the 10 s default grace, confirm no loss at the client; also measure `stop_grace_period` unset vs 20 s if the knob is ever raised above ≈ 2.5 s.
* **E. Real-broker integration tests: ws-gateway RUN; notification-svc, messaging-svc NOT RUN.** *Plan:* add `NOTIFICATION_TEST_KAFKA_BROKERS`-style opt-in tests (as ws-gateway has) for the consumer with a real group, commit-after-handle ordering and restart-resume.
* **F. Docker-dependent task-svc test: BLOCKED as written; PASS via an equivalent harness.** *Plan:* on a developer host with Docker, `pytest tests/integration/test_idempotency_migration_compat.py` outside the sandbox (needs `postgres:17-alpine`); pass = 1 passed, container removed afterwards.
* **G. `charts` chunk on the login page: build-graph RUN; browser network log NOT RUN.** *Plan:* Playwright, cold cache, record requests for `/login` and `/`: no `charts-*.js`; open a screen that shows sticky notes and confirm the chunk loads then and the notes work.

## 11. Final review (2026-12-07)

### 11.1 Added in the final review

Startup logging of the effective MaxWait (§4.1); defects fixed (lazy chunks fail contained, `usersByIds` bounded to 4 concurrent requests, five label tests strengthened); evidence added (real-broker/Redis ws-gateway tests 258 ×2 with 0 skips, rebalance/shutdown experiment, full re-run of Go (5 modules), task-svc, vitest (shared, app), `tsc` ×5, bundle rebuild).

### 11.2 Code review of every modified source file: result

Reviewed for races, resource leaks, lifecycle, allocations, cancellation, timeouts, cache consistency, multi-tenant isolation, authorization, error handling, logging volume and unintended behaviour change.

| Area | Result |
|---|---|
| `kafkaauth/maxwait.go` | Overflow handled before `Duration` conversion; `sync.Once` guards the log; no value echo. No defect left |
| Consumers (`fanout`, `router`, `revoke`, notification `consumer`) | Only `MaxWait` changed (and config extraction); `MinBytes`, group ids, topics, commit semantics pinned by tests. **Behavioural consequence found by measurement, not by reading:** `Close()` waits ≈ 0.4–0.75 s |
| `main.go` ×3 | One call before consumer construction; no new goroutine or failure path |
| task-svc shared client | One `AsyncClient` per event loop, closed on shutdown, per-request timeouts/headers; error mapping unchanged; no defect found |
| `userLabel.ts`, `client.ts` | Org scoping server-side; cache cleared on user/org change; ids de-duplicated and encoded. **Defect fixed:** unbounded chunk burst |
| `EmojiPicker.tsx`, `BrowserStickiesGate.tsx` | **Defect fixed:** no local error boundary around a lazy chunk |
| `telemetry.tsx` | Hidden cadence 90 s vs server timeout 180 s; both timers re-created on every visibility change; cleanup clears the reassigned variables; no leak |
| Updated tests ×5 | Not weakened; strengthened (§9.1) |
| `rtcTuning*`, `useCallRoom`, `screenShareAudio` | SDK import isolated (boundary test with negative control); preset constants equal the SDK's. Real join **Unverified** |

### 11.3 Corrections of statements in the earlier stage-2 reports

"ws-gateway: 14 test packages ok" was 16 including two `cmd` packages, and the broker/Redis tests inside them had skipped; they have now run. "MaxWait helper `maxWaitFrom`, 14/16 cases, per-package `defaultMaxWait`" was replaced by `ResolveMaxWait` (18 cases) and one `kafkaauth.DefaultMaxWait`. "kafka-go cancels fetches on `Close`, so no stall" was wrong; `Close()` waits ≈ MaxWait. "`charts` chunk left the login closure for an unexplained reason" is explained (benchmark §3.2). "Decide whether to log the MaxWait at startup" is done. File counts "46 (31 modified, 15 new)" are now 53 (34 modified, 19 new).

## 12. Discrepancies and known limitations found 2026-12-30

* `EmojiPickerImpl.tsx` cites `docs/BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md`; the file lives at `docs/performance-remediation/BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md`. The citing code may not be edited by documentation work; repoint the comment when that file is next edited.
* `.deploy/last-good` was `3d28c0ce` in the 2026-12-07 text; it is `f47bfff4` on 2026-12-30. The stage-2 text "local, uncommitted, undeployed" is no longer true of the repository (committed `b99459f9`, 2026-12-08); deployment state of the running host is Unknown.
* Line references in §5.1 moved (`tasks_read.py:242` → `_sticky_list` at 131; `client.ts:2514` → ≈ 2538); the stage-1 root reports (`BLISSWORK_PERFORMANCE_ARCHITECTURE_AUDIT.md` and four others, untracked at the time) and the 53-file patch are not at the paths recorded; both are **Unverified/absent**.
* [../performance/OPTIMISATION_2026-12_FINDINGS.md](../performance/OPTIMISATION_2026-12_FINDINGS.md) finding KF-7 cites "BLISSWORK_KAFKA_OPTIMIZATION_REPORT.md section 5"; that content is now §4.1 of this report (the "Not changed" paragraph). That file's index also lists "7 `BLISSWORK_*` reports"; there are now two.
* The billing documents in `docs/billing/` still describe the decommissioning as uncommitted working-tree state; the compose file in `HEAD` already carries the decommission comment (§7.1). Owner of those documents should reconcile.
* Open items from this report that still need verification or an owner: gaps A–G (§10); notification-svc/messaging-svc real-broker tests; idempotency of downstream handlers under at-least-once replay (§4.1); Python/Rust consumers' idle polling (KF-7); mobile/desktop unit suites; real-browser telemetry and stale-tab behaviour; production effect of every change (§8.1); owner of `test-pg`; deletion of `~/.cache/bliss-perf/*` (≈ 3.3 GB).

## Related documentation

* [BLISSWORK_BEFORE_AFTER_BENCHMARK.md](BLISSWORK_BEFORE_AFTER_BENCHMARK.md): every measured number and method (kept; cited by `livekitBoundary.test.ts`).
* [../performance/OPTIMISATION_2026-12.md](../performance/OPTIMISATION_2026-12.md), [../performance/OPTIMISATION_2026-12_FINDINGS.md](../performance/OPTIMISATION_2026-12_FINDINGS.md), [../performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md](../performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md), [../performance/TASK_AUTH_CAPACITY.md](../performance/TASK_AUTH_CAPACITY.md): stage-1 audit and later optimisation work; [../PERFORMANCE_REMEDIATION_STATUS.md](../PERFORMANCE_REMEDIATION_STATUS.md): the earlier Nov 2026 phases (no overlap with stage 2).
* [../billing/BILLING_SVC_DECOMMISSIONING_REPORT.md](../billing/BILLING_SVC_DECOMMISSIONING_REPORT.md) and the other `docs/billing/BILLING_SVC_*` documents: billing-svc retirement.

### Former documents (retired 2026-12-30; inner-repo paths, tracked; recover with `git show 275ae9a5:Bliss-Work/docs/performance-remediation/<name>`)

| Former path | Content now in |
|---|---|
| `BLISSWORK_API_OPTIMIZATION_REPORT.md` | §3 (Phase 0 table), §4.2–4.5, §5, §9.1; measurements: benchmark §5 |
| `BLISSWORK_KAFKA_OPTIMIZATION_REPORT.md` | §4.1, §9, §10 (D, E); measurement tables: benchmark §4 |
| `BLISSWORK_MICROSERVICE_EFFICIENCY_REPORT.md` | §6, §7 |
| `BLISSWORK_PRODUCTION_READINESS_ASSESSMENT.md` | §8 |
| `BLISSWORK_REGRESSION_TEST_REPORT.md` | §9, §10 |

Last verified 2026-12-30 against the working tree and `HEAD` 275ae9a5: file paths, `KAFKA_CONSUMER_MAX_WAIT_MS` (name, bounds, default, no compose/env setting), startup-log call sites, reader `MaxWait` lines, telemetry constants, `USERS_BY_IDS_PARALLEL`, auth rate limit, `SESSION_TIMEOUT_SECONDS`, `stop_grace_period` placement, `.deploy/last-good` and `.deploy/rust-active`, shutdown budget in `cmd/ws-gateway/main.go`, `framer-motion` → `charts` chunking. Test and measurement results are the 2026-12-07 records and were not re-run.
