# API and request-volume optimizations

Date 2026-12-07 · **Local, uncommitted, not deployed.** Status legend: **Implemented** · **Tested** (executed, passed) · **Runtime verified** (observed in a running system) · **Deferred** · **Unverified** · **Blocked**.

Scope of this report: client→server request volume (user-label lookups, telemetry beacons, the lazy emoji picker and browser-stickies gate) and server→server HTTP efficiency (task-svc → messaging-svc). Kafka is in `BLISSWORK_KAFKA_OPTIMIZATION_REPORT.md`; bundle size in `BLISSWORK_BEFORE_AFTER_BENCHMARK.md`.

## Summary table

| # | Item | Implemented | Tested | Runtime verified | Notes |
|---|---|---|---|---|---|
| A1 | Scoped user labels: `GET /auth/users?ids=` instead of the full directory | Yes | Yes | **No** | gateway path already scoped in production; REST path new |
| A2 | Hidden-tab telemetry cadence 30 s → 90 s | Yes | Yes (fake clock) | **No** (real browser) | 66 → 20 beacons / 30 min measured on a fake clock |
| A3 | task-svc → messaging-svc shared HTTP client | Yes | Yes | **No** (no live messaging-svc) | 10.5 ms event-loop CPU per call removed, measured in isolation |
| A4 | Emoji picker / browser-stickies lazy load | Yes | Yes | Build graph only | see benchmark report |
| D1 | `/tasks/assigned` server-side filtering + pagination | **Deferred** | – | – | §6.A |
| D2 | Chat-message cache invalidation reduction | **Deferred** | – | – | §6.B |

## 1. A1 — scoped user labels

**Problem.** `useUserLabels(ids)` fell back to `GET /auth/directory` (the whole active org, up to thousands of rows with email and avatar) whenever no GraphQL gateway was configured, even though the caller named the people it needed. Several screens also passed `undefined` ("unknown set") before their data had loaded, which triggered the directory download on first paint.

**Root cause.** The scoped path was gated on `ids && config.graphBase`. `GET /auth/users?ids=` already existed server-side (`services/auth-svc/app/routes/auth.py`, `MAX_BATCH_IDS = 200`) and had **no client caller**.

**Note on production.** The deployed web bundle has `VITE_GRAPH_BASE` set, so production web already took the gateway's scoped `UsersByIds` operation. The change matters for builds without a gateway (desktop, dev) and removes the directory fallback for scoped callers everywhere. **Production request-volume change: not measured, UNVERIFIED.**

**Implementation.**

| File | Change |
|---|---|
| `packages/shared/src/api/client.ts` | `usersByIds(ids)`: de-duplicates, **chunks at 200** (the server cap), requests the chunks in **waves of at most 4 concurrent requests** (`USERS_BY_IDS_PARALLEL`; added in the final review, §1.1), validates with the existing `UserDTO` schema and the same array/role bounds as `directory()`. |
| `packages/app/src/lib/userLabel.ts` | `scoped = ids !== undefined`. Scoped: gateway if configured, else `api.usersByIds`. Directory query `enabled: !scoped && authed`; lookup `enabled: scoped && authed && wanted.length > 0` (empty id list ⇒ no request in either transport). |
| `packages/app/src/lib/queryKeys.ts` | `directoryAll: ["directory","all"]` nested under `["directory"]`, so prefix invalidation still covers it while exact-key readers do not collide. |
| `routes/OrgActivity.tsx`, `features/ExportActivityDialog.tsx` | use `qk.directoryAll`. |
| `lib/useCall.tsx` (`resolveName`) | one-person lookup through `usersByIdsQuery` instead of the directory. |
| `features/IncomingMeetingNotice.tsx`, `ScheduledMeetingNotice.tsx`, `WorkspaceOverview.tsx`, `ChannelAnalyticsPanel.tsx` | pass `[]` rather than `undefined` until their ids are known. |

**Security / tenancy.** No new endpoint; the existing `GET /auth/users` is org-scoped server-side (RLS / org filter) and returns only the caller's org. The cache key is the sorted id set and the query cache is cleared on identity change (`clearCacheOnIdentityChange.ts`, unchanged), so nothing crosses organisations.

**Trade-off found by tests.** A scoped lookup needs the caller's ids first, so on screens whose ids come from a report (`WorkspaceOverview`) the display name lands one request after the table instead of in parallel. The fallback (the DTO's own username) shows meanwhile. Five existing tests encoded the old "no gateway ⇒ directory" behaviour and were updated to the new contract (below).

**Tests executed.**

| Command (from) | Result |
|---|---|
| `npx vitest run src/api/client.usersByIds.test.ts` (`packages/shared`) | pass (10 tests: exact/de-duplicated/encoded ids, empty list ⇒ no request, tenant-omitted ids absent, **boundaries 199/200/201/400/401**, **peak in-flight ≤ 4**, merged results) |
| `npx vitest run` (`packages/shared`) | **43 files, 312 tests pass** (final run) |
| `npx vitest run src/lib/userLabel.test.tsx` (`packages/app`) | pass (scoped REST path, gateway path, empty ids ⇒ zero requests, no directory call on the scoped path, unscoped caller still uses the directory) |
| `npx vitest run` (`packages/app`) | **266 files, 3017 tests pass** (final run; the stage-2 first run had 5 failures, all in the files below, fixed as described) |
| `npx tsc --noEmit` in `packages/shared`, `packages/app`, `apps/web`, `apps/desktop`, `apps/mobile` | exit 0 ×5 |

Existing tests changed (they described the old fallback): `features/ChannelAnalyticsPanel.test.tsx`, `ProjectAnalyticsPanel.test.tsx`, `TaskAnalyticsPanel.test.tsx`, `WorkspaceOverview.test.tsx`, `MyTasksBoard.test.tsx`. Each now provides `usersByIds`, answering from the same fixture as `directory` narrowed to the ids asked for (the endpoint's contract); `WorkspaceOverview`'s assertion became `findByText` for the extra hop. **Final review:** each of the five also asserts that an unrelated person present in the fixture (`u9`/`u-zed`) is never among the ids requested, so they now catch an over-fetching regression the originals could not; no original assertion was removed (the one replaced assertion is the `findByText` form above). Details: `BLISSWORK_REGRESSION_TEST_REPORT.md` §2.1.

### 1.1 Final-review finding: request bursts

Chunks used to be sent all at once with `Promise.all`. auth-svc's default rate limit is 120 requests/minute (`app/rate_limit.py`; the keying — per caller or per address — was not examined), so a large id set sent as one burst could consume a noticeable share of it and competes with the screen's other requests. `usersByIds` now sends waves of at most 4 chunks (≤ 800 ids per wave); correctness (order of merge, tenant-omitted ids) is unchanged and tested. The practical case (a screen naming a dozen people) is a single request and is unaffected.

**Remaining risks.** Callers that cannot know their set (socket-fed feeds) still download the directory. `usersByIds` was written but not exercised against a live auth-svc. **Rollback:** revert the files above.

## 2. A2 — telemetry beacons from hidden tabs

**Problem.** A tab left open in the background kept beaconing at the visible cadence.

**Root cause.** `telemetry.tsx` retuned only the *heartbeat* timer on `visibilitychange`; the separate 30 s *flush* timer kept its visible cadence while hidden, so a hidden tab still posted every 30 s. The hidden heartbeat constant (5 min) was also **longer than the server's session timeout** (`SESSION_TIMEOUT_SECONDS` default 180, `rust-services/telemetry-svc/src/config.rs`), so only the flush timer was keeping the session alive.

**Implementation** (`packages/app/src/lib/telemetry.tsx`): `HIDDEN_HEARTBEAT_MS = 90_000`, `HIDDEN_FLUSH_MS = HIDDEN_HEARTBEAT_MS`; both timers start visibility-aware and are re-timed together in `retuneHeartbeat` on `visibilitychange`; a tab opened in the background beats at the hidden cadence from its first tick (found in review, fixed). 90 s was chosen over the audit's suggested 5 min because 5 min would let the session expire (180 s).

**Preserved.** Visible cadence unchanged (30 s flush / 60 s heartbeat); flush-on-hide and `pagehide` last-chance send unchanged; idle detection (5 min) unchanged; all timers cleared on unmount (the existing cleanup clears `flushTimer` and `heartbeatTimer`, which are now reassigned `let`s, so the cleanup reads the current ids).

**Measured** (fake timers, 30 minutes hidden, same test body on both trees):

| | beacons / 30 min hidden | longest gap |
|---|---|---|
| original `telemetry.tsx` | **66** | 30 s |
| updated | **20** | 90 s (< 180 s timeout) |

**Caveat.** Chromium's intensive throttling aligns hidden-tab timers to roughly one wake-up per minute after about 5 minutes hidden, so a 90 s timer can fire at ≈ 120 s intervals there. That is still inside 180 s, with a 60 s margin. Real-browser behaviour is **UNVERIFIED** (no browser in this environment). Legitimate session, security and activity tracking: the visible path and the server contract are untouched.

**Tests** (`packages/app/src/lib/telemetry.test.tsx`, 28 tests, all pass): visible tab ≈ every 30 s unchanged; hidden ≈ 90 s with `max gap ≤ 120 s` and `min gap ≥ 60 s` (no doubled timers); returning to visible restores 30 s; a tab that **starts** hidden beacons at 90 s. `npx tsc --noEmit` exit 0.

**Rollback:** revert `telemetry.tsx` / `telemetry.test.tsx` (or set both constants to the old values).

## 3. A3 — shared HTTP client in task-svc

**Problem.** Every call from task-svc to messaging-svc opened its own `httpx.AsyncClient`.

**Root cause / measurement.** Constructing an `AsyncClient` builds an SSL context and loads the CA bundle — synchronous work on the event loop even for `http://` URLs. Measured in the service's own dependency set (httpx 0.28.1, CPython 3.13, `python:3.13-slim`, 200 iterations): **10.48 ms per construct-and-close** versus **0.052 ms** to build a request on an existing client. Each of the four call sites also opened a new TCP connection.

**Implementation.**

| File | Change |
|---|---|
| `services/task-svc/app/http_clients.py` (new) | `messaging_client()` lazily creates one `httpx.AsyncClient` per event loop (default `Timeout(5.0, connect=2.0)`, **no** base_url/headers/cookies); `aclose_clients()` idempotent. |
| `services/task-svc/app/main.py` | `await aclose_clients()` in lifespan shutdown (after the poller stops, before the engine is disposed). |
| `services/task-svc/app/projects.py` | three call sites (`_create_project_channel` 10 s/2 s; `fetch_channel_members` 5 s/2 s; `sync_assignees_to_project_channel` 10 s/2 s) now `await messaging_client().post/get(..., timeout=httpx.Timeout(...))`. |
| `services/task-svc/app/routes/tasks_write.py` | `_resolve_channel_members` (5 s/2 s) likewise. This function is also called from the background `schedule_worker` — same loop, same client. |

Timeouts are passed **per request**, so each site keeps exactly its previous budget. `X-Internal-Token`, org id and caller id remain per-request. Error mapping (`httpx.HTTPError` → 503, non-200/201/204 → 502, 404 → 404) is untouched.

**Review checklist.**

* *Lifecycle*: created lazily inside the running loop; closed on shutdown; a closed or foreign-loop client is replaced, not reused (`test_a_different_event_loop_gets_its_own_client`, `test_closed_client_is_replaced_not_reused`).
* *Pooling*: httpx defaults (100 connections, 20 keep-alive, 5 s keep-alive expiry). The short expiry avoids reusing a connection the peer has already closed.
* *Concurrency*: one client, 50 overlapping requests with per-request org/token/timeouts each got their own response back, peak in-flight > 1 (`test_concurrent_requests_share_one_client_and_do_not_cross_contaminate`).
* *Cancellation*: cancelling an in-flight request leaves the shared client usable (`test_cancelling_a_request_does_not_poison_the_shared_client`).
* *Timeouts/errors*: per-call timeout reaches the transport (`test_per_call_timeout_overrides…`); a transport timeout surfaces as `httpx.HTTPError`, which every site maps to 503.
* *No accidental recreation / leaks*: identity asserted under concurrency; shutdown closes the client (`test_aclose_closes_and_is_idempotent`). No per-request state lives on the client (`test_client_carries_no_per_request_state`).

**Tests executed.** `tools/dev/python-svc-sandbox.sh task-svc tests/test_http_clients.py tests/test_project_channel_creation.py` → **14 passed** (9 new + the 5 existing channel-creation mapping tests, whose fake was moved from the `AsyncClient` constructor to `messaging_client()` and now also asserts the 10 s/2 s write timeout). Full suite: `tools/dev/python-svc-sandbox.sh task-svc` → **618 passed, 1 error**: `tests/integration/test_idempotency_migration_compat.py::test_migration_014_…` needs the Docker socket (testcontainers), which the sandbox withholds by design (`docker.errors.DockerException`). It is environmental and independent of this change (it does not touch HTTP clients); it was not run on the unmodified tree for comparison.

**Not measured:** end-to-end request latency of task creation (no live messaging-svc in the sandbox); production effect **UNVERIFIED**. The 10.5 ms figure is the avoided per-call cost, not a measured p95 change.

**Rollback:** revert the four modified files and delete `http_clients.py` / `tests/test_http_clients.py`; the old per-call clients return.

## 4. A4 — lazy emoji picker and browser-stickies gate

Implemented and tested; the effect is on bytes, so it is reported in `BLISSWORK_BEFORE_AFTER_BENCHMARK.md`. `features/EmojiPicker.tsx` renders a same-size placeholder (`min(350px, calc(100vw - 1rem))` × 420 px, `aria-busy`) while `EmojiPickerImpl.tsx` loads; `features/BrowserStickiesGate.tsx` loads the browser-stickies module only after the gate opens.

**Final-review defect found and fixed — lazy-chunk failure containment.** Both lazy modules were first written without a local error boundary. If the chunk request fails (typically a stale tab after a web publish, which deletes the previous hashed chunks), the rejected `import()` throws during render and would unmount everything up to the nearest boundary — i.e. opening the emoji picker in a stale tab could blank the chat route. Each is now wrapped in the app's `ErrorBoundary` (`EmojiPicker`: a same-size, `aria-hidden` empty box; `BrowserStickiesGate`: `null`), and `features/LazyChunkFailure.test.tsx` (2 tests) renders each with a rejecting import and asserts the surrounding UI stays mounted (it fails without the boundary — negative control run). Existing recovery for route chunks (`chunkReloadRecovery.ts`, `lazyRoute.tsx`) and `CallRoomLazy`'s own boundary are unchanged. A **real-browser** stale-tab check was not run (gap in the regression report §7).

The `charts` chunk (framer-motion) leaving the first-paint closure is a side effect of `BrowserStickiesGate`, explained in `BLISSWORK_BEFORE_AFTER_BENCHMARK.md` §3.2.

## 5. Phase-0 validation of the audit's API findings

| Audit item | Verdict against current code |
|---|---|
| FA-04 telemetry while hidden | **Valid**, and worse than reported (hidden heartbeat exceeded the server timeout). Fixed (A2). |
| Full-directory user lookup | **Valid** for builds without a gateway; **already resolved in production web** (gateway scoped). Fixed (A1). |
| FA-05 `/tasks/assigned` unfiltered history | **Valid**; deferred (§6.A). |
| FB-10/11/12 chat invalidation fan-out | **Partly resolved already** (coalescing + WS cache patching); deferred (§6.B). |
| BP-10 Argon2 on the event loop | **Incorrectly identified**: hashing uses `hash_password_async` / `verify_password_async`. |
| task-svc per-call client | **Valid**, measured. Fixed (A3). |
| Needs runtime evidence | production p50/p95/p99, duplicate requests in a real navigation trace, pool utilisation — **no non-production environment with these exists on this host**; UNVERIFIED. |

## 6. Deferred (not implemented in this stage, by instruction)

### 6.A `/tasks/assigned` server-side filtering and pagination

*Why deferred.* (1) **Coordinated change across implementations**: the Python handler (`services/task-svc/app/routes/tasks_read.py:242`, `_sticky_list`) and the Rust port (`rust-services/task-svc/src/reads.rs`, route at `src/app.rs:219`) must stay in parity, and the TypeScript client (`packages/shared/src/api/client.ts:2514`, `taskListAllPages`) and any gateway operation must change with them. (2) **Optimistic-update redesign**: `qk.assigned` is a single whole-list cache entry that is read by `TasksAssignedBucket.tsx:32`, `TasksList.tsx:28`, `Search.tsx:41`, patched with `setQueryData` in `TasksAssignedBucket.tsx` (≈ lines 107–220: cancel, snapshot, optimistic status patch, rollback), and invalidated from `queryBridge.tsx` (≈ 771–812), `ReassignMemberButton.tsx:49`, `ReassignTaskButton.tsx:37`. Splitting it by status or page changes the shape of every one of those writers. (3) **No measured list-size evidence**: the client already walks pages of `TASK_LIST_PAGE_SIZE` (the server caps at 100 per page), so the cost exists only for users with very long histories, and no production distribution of assigned-task counts was available.

*Future investigation.* Query `task_assignees` row counts per assignee in production (read-only, p50/p95/p99/max); measure `/tasks/assigned` response bytes and server time at those sizes; count which of the three consumers needs history at all (Search likely needs it for lookup only).

*Design sketch.* Optional `status` (repeatable) and keyset `before=(assigned_at,task_id)` parameters, default unchanged; per-status query keys under the `["tasks","assigned"]` prefix so existing prefix invalidation keeps working; optimistic patches applied to every cached status slice that contains the task; Rust parity behind the existing differential harness.

*Acceptance criteria.* Default behaviour byte-identical for old clients; filtered pages total-ordered (`assigned_at DESC, task_id DESC`) with no skipped/repeated rows across page boundaries; multi-tenant isolation test (org A cannot see org B rows, under RLS); optimistic move between statuses stays consistent across slices (cache-consistency test); Python and Rust differential tests equal; and a measured reduction in bytes and server time for a ≥ p95 account.

### 6.B Chat-message invalidation

*Why deferred.* `lib/queryBridge.tsx` already routes events through a coalesced invalidator (`createCoalescedInvalidator`, `lib/coalesceInvalidations.ts`) and patches the message cache directly from the socket event (≈ line 521: "no refetch round-trip"), invalidating only `conversations`, `unreadCounts` and the inbox sidebars after the patch (≈ 533–540). No browser trace exists here showing refetches beyond those, so any reduction would be a guess at correctness-sensitive cache logic.

*Future investigation.* Record a real browser session (React Query devtools or a network HAR) with a busy channel; count requests per received message by query key; check whether `conversations`/`unreadCounts` refetches could be replaced by patches (unread count is derivable from the event).

*Acceptance criteria.* Measured requests per inbound message reduced against the baseline trace; unread counters, ordering and the pending-own-echo dedupe unchanged (existing `queryBridge` tests plus new ones for out-of-order and duplicate events); no stale list after reconnect (replay test).

## 7. Files (this report's scope)

Modified: `packages/shared/src/api/client.ts`; `packages/app/src/lib/{userLabel.ts,queryKeys.ts,useCall.tsx,telemetry.tsx,telemetry.test.tsx}`; `packages/app/src/routes/OrgActivity.tsx`; `packages/app/src/features/{ExportActivityDialog,IncomingMeetingNotice,ScheduledMeetingNotice,WorkspaceOverview,ChannelAnalyticsPanel,EmojiPicker}.tsx`; `packages/app/src/lib/{rtcTuning,screenShareAudio,useCallRoom}.ts`; `packages/app/src/App.tsx`; five updated tests; `services/task-svc/app/{main.py,projects.py,routes/tasks_write.py}`, `tests/test_project_channel_creation.py`. New: `packages/shared/src/api/client.usersByIds.test.ts`, `packages/app/src/lib/userLabel.test.tsx`, `packages/app/src/features/{BrowserStickiesGate,EmojiPickerImpl}.tsx`, `packages/app/src/features/LazyChunkFailure.test.tsx`, `services/task-svc/app/http_clients.py`, `services/task-svc/tests/test_http_clients.py`.
