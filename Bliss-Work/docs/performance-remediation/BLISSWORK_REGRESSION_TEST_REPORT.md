# Regression test report

Date 2026-12-07 (stage 2, updated by the final review the same day) · every row below was **executed in this session**; nothing is reported as passing that was not run. Status legend: **PASS** (executed, result shown) · **FAIL** · **BLOCKED** (cannot run here, reason given) · **NOT RUN** (could run, was not) · **Unverified**.

## 1. Results at a glance (final run)

| Suite | Command | Result |
|---|---|---|
| Go `shared/kafkaauth` | `go build ./… && go vet ./… && go test -count=1 -race ./…` (golang:1.26, `--network none`, repo mounted read-only, `GOFLAGS=-buildvcs=false`, `CGO_ENABLED=1`) | **PASS** (build, vet, 8 tests) |
| Go `ws-gateway` | same, module `services/ws-gateway` | **PASS**: 16 packages `ok` (incl. `cmd/delivery-svc`, `cmd/ws-gateway`). Broker/Redis tests **skip** in this run — see next row |
| Go `ws-gateway` with a real broker and Redis | same with `-v`, `WS_GATEWAY_TEST_KAFKA_BROKERS`, `WS_GATEWAY_TEST_REDIS_URL` against a disposable `apache/kafka:3.9.0` + `redis:7-alpine` on a Docker `--internal` network; packages `durable server store wsticket fanout revoke router` | **PASS** twice (default MaxWait; `KAFKA_CONSUMER_MAX_WAIT_MS=250`): 258 `--- PASS`, 0 FAIL, **0 SKIP**, 7/7 packages `ok` each |
| Go `notification-svc` | build, vet, `go test -count=1 -race ./…` | **PASS** (6 packages incl. `cmd/server`) |
| Go `messaging-svc`, `sticky-relay`, `region-bridge` | same (they import the changed `kafkaauth` module) | **PASS** (build, vet, tests) |
| Python `task-svc` (full) | `tools/dev/python-svc-sandbox.sh task-svc` | **618 passed, 1 error** (environmental, §3.1) |
| Python `task-svc` Docker-dependent test | same runner + `-p bw_pg_shim tests/integration/test_idempotency_migration_compat.py` (scratch plugin mapping testcontainers onto the sandbox's real Postgres 17) | **PASS** (1 passed). The genuine testcontainers path stays **BLOCKED** (§3.1) |
| TS `packages/shared` | `npx vitest run` | **PASS** 43 files / 312 tests |
| TS `packages/app` | `npx vitest run` | **PASS** 266 files / 3017 tests (includes telemetry, livekit boundary, call-room chunk, lazy-chunk failure and the five strengthened files) |
| Typecheck | `npx tsc --noEmit` in `packages/shared`, `packages/app`, `apps/web`, `apps/desktop`, `apps/mobile` | exit **0** ×5 |
| Production build | `npx vite build` in scratch copy `~/.cache/bliss-perf/after2` (current tree) | built in 20.3 s; closure unchanged vs the earlier "after" (1565.7 vs 1565.4 kB raw) |
| Kafka rebalance / shutdown experiment | scratch harness `kexp3`, disposable broker | **RUN** (`BLISSWORK_KAFKA_OPTIMIZATION_REPORT.md` §8) |
| Real-browser meeting join; notification end-to-end; messaging-svc → gateway → browser latency | – | **NOT RUN / BLOCKED** (§7) |

## 2. Tests added or strengthened for this work

| Optimization | New / changed test file | What it pins |
|---|---|---|
| MaxWait parsing and logging | `services/shared/kafkaauth/maxwait_test.go` | 18 resolver cases (bounds, just outside each bound, zero, negative, garbage, unit suffix, whitespace, int64-max, a value whose `Duration` product wraps into range, beyond-int64), env round trip, default/range pin, startup log: default / env / rejected value never echoed / once only / logged value equals what the reader receives |
| MaxWait reaches the readers | `…/ws-gateway/internal/{fanout,router,revoke}/readerconfig_test.go`, `…/notification-svc/internal/consumer/readerconfig_test.go` | default 1 s; env override; invalid falls back; `MinBytes == 1`; group id, topics and commit interval unchanged (notification `CommitInterval == 0`) |
| Startup call is wired | `…/ws-gateway/cmd/{ws-gateway,delivery-svc}/maxwait_wiring_test.go`, `…/notification-svc/cmd/server/maxwait_wiring_test.go` | tripwire: fails if `main` stops calling `LogMaxWait` (source inspection, not a binary run) |
| Shared HTTP client | `services/task-svc/tests/test_http_clients.py` (9) | reuse, closed-client replacement, idempotent close, per-loop client, no per-request state, per-call timeout, 50-way concurrency without cross-talk, cancellation, timeout→`HTTPError` |
| Existing mapping test adapted | `services/task-svc/tests/test_project_channel_creation.py` (5) | 404/500/invalid body → 502, unreachable → 503, success; asserts the 10 s/2 s write timeout |
| Telemetry cadence | `packages/app/src/lib/telemetry.test.tsx` (+4) | visible ≈ 30 s; hidden ≈ 90 s with gaps 60–120 s; restore on visible; starts-hidden |
| Scoped user labels, transport | `packages/shared/src/api/client.usersByIds.test.ts` (10) | exact/de-duplicated/encoded ids; empty ⇒ no request; **chunk boundaries 199/200/201/400/401**; **peak in-flight ≤ 4**; results merged; tenant-omitted ids absent |
| Scoped user labels, hook | `packages/app/src/lib/userLabel.test.tsx` | REST path, gateway path, empty ids ⇒ no request, no directory on the scoped path |
| Lazy chunks fail contained | `packages/app/src/features/LazyChunkFailure.test.tsx` (2, new in the final review) | a rejected emoji-picker chunk and a rejected browser-stickies chunk each render a fallback and leave the surrounding UI mounted. Negative control: without the new `ErrorBoundary` the test fails |
| livekit boundary | `packages/app/src/lib/livekitBoundary.test.ts` (2) | only call-room modules value-import the SDK; `rtcTuning.ts` imports none. Negative control: a probe importer made it fail |
| Call room still loads | `packages/app/src/features/CallRoomChunk.test.tsx` (3) | real `CallRoom` graph + real `livekit-client` via the app's dynamic import |
| Screen-share presets | `packages/app/src/lib/rtcTuning.test.ts` (updated) | the literal constants in `rtcTuning.ts` equal the SDK presets |

### 2.1 The five tests updated for the user-label change were strengthened, not weakened

`ChannelAnalyticsPanel`, `ProjectAnalyticsPanel`, `TaskAnalyticsPanel`, `WorkspaceOverview` and `MyTasksBoard` had mocked `api.directory()` and implicitly relied on "ids given, no gateway ⇒ download the whole directory". Reviewed one by one against the pre-edit snapshots: every original assertion is still present (same labels rendered, same counts). The only changes are (a) the fake now provides `usersByIds`, answering from the same fixture **narrowed to the ids asked for**, and (b) `WorkspaceOverview` uses `findByText` for the label that now arrives one request later. In the final review each file also gained assertions the old tests could not make: the ids passed to `usersByIds` include the people the report names (e.g. `u1`, `u2`) and **never** an unrelated person present in the fixture (`u9 "Zed Unrelated"`, `u-zed`) — asserted with `not.toContain` on the recorded calls. (There is no assertion that `directory()` is uncalled; the fake only supplies `usersByIds`.) That makes the tests catch a regression to an over-fetching or org-wide lookup, which the originals (whose fake returned the whole directory) could not.

## 3. Failures, errors, skips and harness incidents (not concealed)

1. **task-svc: 1 error (BLOCKED path, PASS via equivalent harness)** — `tests/integration/test_idempotency_migration_compat.py::test_migration_014_…`: `docker.errors.DockerException: Error while fetching server API version`. The test uses testcontainers and the sandbox deliberately has no Docker socket. It is unrelated to the HTTP-client change (it exercises SQL migration 014). To get evidence instead of an assumption it was run through a scratch pytest plugin (`/tmp/claude-1000/s/045785489622/scratchpad/bw_pg_shim.py`, not part of the repo, removed from the sandbox site directory afterwards) that creates an empty database on the sandbox's real Postgres 17 (same image the test requests): **1 passed**. This shows the migration test passes against real Postgres; it does **not** prove the testcontainers start-up path.
2. **ws-gateway: "ok" earlier did not mean the broker tests ran.** The stage-2 run reported "14 packages ok". Tests in `durable`, `server`, `store`, `wsticket` skip unless `WS_GATEWAY_TEST_KAFKA_BROKERS` / `WS_GATEWAY_TEST_REDIS_URL` are set, and they were not. The final run (§1, row 3) executed them with `-v` and confirmed **0 skips**. The stage-2 statement was misleading by omission and is corrected here.
3. **Harness incidents, all environmental:** (a) mounting only `services/` made 8 `wsticket` tests fail (`contracts/ws-ticket/vector.json` not found) — mount the repo root; (b) a read-only module cache made module resolution fail — use a writable copy (`bw-ws-gm`); (c) `go build` of `main` packages in a read-only, non-git mount failed with "error obtaining VCS status" — `-buildvcs=false`; (d) `go test -race` needs `CGO_ENABLED=1`.
4. **A concurrent edit by another session broke the build for about a minute.** During the final run `services/ws-gateway/internal/durable/retrier.go` (not mine) was edited in the shared working tree — `Snapshot()` removed, leaving `"sort"` imported and unused — so every package importing `durable` failed to compile (`internal/durable/retrier.go:5:2: "sort" imported and not used`). It was repaired by its owner within about a minute; I did not touch it, and re-ran the affected tests afterwards (pass). Anything that runs on this working tree can be broken by other sessions' in-flight edits; the results above are for the tree as it was when each command ran.
5. **Not run:** the repository-wide Rust suites (no Rust code changed); mobile and desktop **unit** test suites (only their `tsc` ran; they consume `packages/shared`/`packages/app`); browser/E2E meeting join; notification-svc against a real broker; messaging-svc → ws-gateway → browser end to end (§7).

## 4. Regressions found and fixed

1. **Five failing tests in the first full `packages/app` run** (stage 2, §2.1 above). A deliberate behaviour change (scoped label lookup), not a flaky test.
2. **MaxWait overflow** (stage 2 review): `18446744073760` ms wrapped to ≈ 50.4 ms inside the accepted range. Fixed by range-checking the integer before the `Duration` conversion; pinned by a test case.
3. **Lazy-chunk failure would have crashed the whole page (final review).** Moving `EmojiPicker` and `BrowserStickies` out of the entry bundle made them `React.lazy` chunks without a local error boundary. After a deploy the web publish deletes the old hashed chunks, so a stale tab opening the picker would throw a chunk-load error that propagates to the nearest boundary (the route/app shell), unmounting the chat. Fixed: each is now wrapped in the existing `ErrorBoundary` with a size-stable (emoji) or empty (stickies) fallback; `LazyChunkFailure.test.tsx` fails without it. Existing `chunkReloadRecovery.ts`/`lazyRoute.tsx` still handle route-level chunks; `CallRoomLazy` already had its own boundary.
4. **Burst of label lookups (final review).** `usersByIds` split >200 ids into chunks but sent all chunks at once; auth-svc's default limit is 120 requests/minute. Chunks now go out in waves of at most 4; boundaries and peak concurrency are tested.

## 5. Coverage of the categories in the brief

| Category | Where | State |
|---|---|---|
| Unit | all of §2 | PASS |
| Integration | task-svc sandbox suite (Postgres 17 + Redis, 618 passed); ws-gateway real Kafka + Redis (258 ×2); Kafka rig experiments with the real reader | PASS / runtime verified (non-prod). notification-svc and messaging-svc against a real broker: **NOT RUN** |
| Regression | full `packages/app`, `packages/shared`, task-svc, five Go modules | PASS |
| Failure | shared client: timeout, cancellation, closed client; MaxWait invalid values; scoped lookup empty input; lazy-chunk rejection; Redis outage + process restart (ws-gateway lifecycle tests) | PASS |
| Concurrency | 50 overlapping requests through the shared client; `usersByIds` peak ≤ 4; Kafka 200-message burst | PASS |
| Multi-tenant | the scoped lookup is org-scoped **server-side**: `GET /auth/users?ids=` applies the `org_id` predicate and the org GUC, status-agnostic, ≤ 200 ids (read in `auth.py`, unchanged by this work); the client cache is cleared on user/org change (`clearCacheOnIdentityChange.ts`, unchanged). Client tests assert unrelated people are never requested. **No new server-side cross-org test was added** | server filter: existing behaviour, not re-tested here |
| Pagination boundaries | `usersByIds` 199/200/201/400/401 | PASS; `/tasks/assigned` pagination **Deferred** |
| Cache consistency | `qk.directoryAll` nested key vs prefix invalidation (key shapes asserted); optimistic task caches untouched | PASS (key shapes only) |
| Ordering / real-time | Kafka runs: every sequence number arrived; ws-gateway lifecycle tests (produce → consume → push → ack → disconnect → replay) | PASS (non-prod). Browser-side ordering **Unverified** |

## 6. Re-run

```
# Go (from Bliss-Work/Bliss-Work's parent: the repo root, which must be mounted because wsticket reads contracts/)
docker run --rm --network none -v "$REPO":/repo:ro -v bw-ws-gm:/go/pkg/mod -v bw-gotest-cache:/root/.cache/go-build \
  -w /repo/Bliss-Work/services/ws-gateway -e GOFLAGS=-buildvcs=false -e CGO_ENABLED=1 \
  golang:1.26 sh -c 'go build ./... && go vet ./... && go test -count=1 -race ./...'
#   (volume bw-ws-gm = a writable copy of a populated Go module cache; build it once with network access)
# ws-gateway with real Kafka + Redis: start apache/kafka:3.9.0 and redis:7-alpine on a `docker network create --internal`
#   network, add `--network <that net> -e WS_GATEWAY_TEST_KAFKA_BROKERS=<kafka>:9092 -e WS_GATEWAY_TEST_REDIS_URL=redis://<redis>:6379/0`
#   to the docker run above, add `-v`, and confirm `grep -c -- '--- SKIP'` is 0.
# Python
tools/dev/python-svc-sandbox.sh task-svc            # refuses below 10 GB MemAvailable
# TypeScript
cd packages/shared && npx vitest run && npx tsc --noEmit
cd packages/app    && npx vitest run && npx tsc --noEmit
cd apps/web        && npx tsc --noEmit      # also apps/desktop, apps/mobile
```

## 7. Remaining test gaps: verification plans

Each plan states the environment it needs, the procedure, the pass criteria and **today's status**. Nothing in this section is claimed as verified unless the status says RUN.

### A. Real-browser meeting join with LiveKit — **NOT RUN** (BLOCKED: no browser and no LiveKit stack on this host's non-production side)
*Why it matters:* `livekit-client` (578 kB) moved out of the entry bundle into the lazy `CallRoom` chunk; unit/chunk-load tests prove the module graph, not a live call.
*Environment:* a non-production host with the built *after* bundle (`apps/web/dist`), the dev compose stack (auth, messaging, LiveKit), headless Chromium via Playwright with `--use-fake-device-for-media-stream --use-fake-ui-for-media-stream` (and `--auto-select-desktop-capture-source` for screen share).
*Procedure:* (1) sign in, open the app, record network: assert no `CallRoom-*.js` and no livekit chunk before a call; (2) start/join a meeting: assert the chunk is fetched once on join, the room connects, local video/audio tracks publish, a second browser context sees them; (3) screen share starts with the lowered presets and stops cleanly; (4) leave/rejoin; (5) failure injection: `route.abort()` on the `CallRoom` chunk → the call UI shows its own error boundary and a retry succeeds; (6) repeat on the old bundle (`~/.cache/bliss-perf/before`) for a behavioural diff.
*Pass:* steps 1–6 behave identically to *before* apart from the first-join chunk request.

### B. WebSocket end-to-end delivery — **PARTIAL: gateway half RUN, remainder NOT RUN**
*RUN:* real Kafka producer → real fan-out consumer (group, commits) → real Redis outbox → real WebSocket clients → disconnect → replay, on both MaxWait settings, 0 skips (ws-gateway `TestLifecycle_*`). Pass/fail only; latency not recorded.
*NOT RUN:* messaging-svc (Postgres outbox poller) → Kafka → gateway → a real browser client, with latency.
*Plan:* staging compose with Postgres, Kafka, Redis, messaging-svc, ws-gateway; a script sends 1 000 messages through the REST API at 5 msg/s while a WebSocket client records receipt time per message id; run with `KAFKA_CONSUMER_MAX_WAIT_MS` = 250 and unset (1000). *Pass:* 0 lost, 0 duplicated to the client, p95 difference between settings < 50 ms (the consumer-level measurement showed ≈ 0).

### C. Notification end-to-end delivery — **NOT RUN**
*Plan:* staging notification-svc + Postgres + Kafka + a push stub; produce `task.assigned`/mention events; measure Kafka produce → inbox row → push stub receipt; compare 500 ms (old) vs 1000 ms (new); `SIGTERM` the service mid-stream and verify, after restart, no event is missing (duplicates tolerated). *Pass:* 0 lost, delivery time difference within noise, restart recovers. notification-svc has no real-broker test today — the plan implies writing one.

### D. Rebalance and shutdown with a 1 s MaxWait — **RUN at the reader level; service-level follow-up NOT RUN**
*RUN:* `BLISSWORK_KAFKA_OPTIMIZATION_REPORT.md` §8 — `Close()` ≈ 0.4–0.75 s at 1 s (0.16–0.19 s at 250 ms; 3.4–4.0 s at 5 s); delivery gap after a leave ≤ 1.3 s; ≤ 2 duplicates; 0 lost after the initial join.
*NOT RUN:* the same through the real binaries: two ws-gateway containers on a disposable broker under load, `docker stop` one, read the startup MaxWait line and the shutdown log timing, confirm the process exits before the 10 s default grace period, confirm no loss at the client. Also measure with `stop_grace_period` unset vs 20 s if the knob is ever raised above ≈ 2.5 s.

### E. Real-broker integration tests — **ws-gateway RUN (258 ×2, 0 skips); notification-svc, messaging-svc NOT RUN**
*Plan for the rest:* add `NOTIFICATION_TEST_KAFKA_BROKERS`-style opt-in tests (as ws-gateway has) for the consumer with a real group, commit-after-handle ordering and restart-resume; run on the same disposable Kafka + Redis recipe in §6.

### F. Docker-dependent task-svc test — **BLOCKED as written; PASS through an equivalent harness**
*BLOCKED:* needs a Docker socket (testcontainers); the sandbox forbids it by design. *RUN:* same test against real Postgres 17 via a scratch plugin: 1 passed. *Plan for the genuine path:* on a developer host with Docker, `pytest tests/integration/test_idempotency_migration_compat.py` outside the sandbox (needs `postgres:17-alpine` available). *Pass:* 1 passed, container removed afterwards.

### G. Unnecessary `charts` chunk on the login page — **Build-graph RUN; browser network log NOT RUN**
*Cause established:* `App.tsx` statically imported `BrowserStickies`, which statically imports `framer-motion`; Vite's `manualChunks` puts framer-motion in the `charts` chunk (111.7 kB raw / 36.8 kB gz), so the entry's static closure carried it to every first paint, including the login screen. `BrowserStickiesGate` now lazy-loads it.
*Measured (rebuilt from the current tree, `after2`):* first-paint closure (entry only) **1407.7 → 1284.8 kB raw, 397.8 → 357.8 kB gz**, files 5 → 4, `charts-*.js` absent; signed-in shell closure unchanged by the final review's boundaries (1565.7 vs 1565.4 kB).
*NOT RUN:* a real-browser network log of `/login`. *Plan:* Playwright, cold cache, record requests for `/login` and `/`: assert no `charts-*.js`; open a screen that shows sticky notes and confirm the chunk loads then and the notes work.
