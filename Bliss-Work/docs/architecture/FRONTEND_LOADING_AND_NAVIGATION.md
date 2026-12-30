# Frontend loading, navigation and request lifecycle

**Purpose.** How the BlissWork client (web, desktop, mobile-shared code) loads a module, fetches its data, survives slow or failing
requests, and reports how long that took; plus the measured evidence and the **still-open macOS validation**.
**Scope.** `packages/app` (routes, query client, retry policy, connection state, startup/on-demand request audit §7), `packages/shared/src/api/client.ts` (request layer), the
desktop renderer's `file://` loading. Authentication/refresh behaviour is in [`AUTHENTICATION_AND_SESSION_MANAGEMENT.md`](AUTHENTICATION_AND_SESSION_MANAGEMENT.md).
**Last verified:** 2026-11-04 (§1–§6); §7 merged 2026-12-04 and its statuses re-checked by grep in the tree (no tests or app run). Measurements were taken on **Linux** (headless Chromium 1243 and real Electron 42.11.18 under Xvfb) against a fake API that answers
only `/auth/refresh`. **No macOS measurement exists.** The original ~15 s macOS module-switch delay is **not shown to be resolved**: two ~15 s code paths were found
and fixed, but whether the Mac was taking either one is unconfirmed (§5).

## 1. Current implementation

### 1.1 Loading a module
- Every authenticated route is a lazy chunk (`lib/lazyRoute.tsx`; `AppShell` itself too). Signed-out screens are eager. Chunk filenames come from Rollup (`Settings-<hash>.js`).
- Page content renders inside `features/RouteOutlet.tsx`: its **own** `ErrorBoundary` + `Suspense`, so a pending or failed module costs only the content pane — the rail and top bar stay usable.
- Navigation runs in a React transition (react-router 7): the URL changes at once and the **previous page stays on screen** until the next is ready, which is why a switch costing ~45 ms shows no
  intermediate state. The `Suspense` is deliberately **not** keyed per module: keying forced a fallback commit and React's ~300 ms reveal throttle (measured 43 → 327 ms median first visit).
  Feedback for a slow switch is a thin progress bar after 400 ms (`lib/navPending.ts`, `useTransition().isPending`).
- After 2 s idle the app prefetches the nine modules behind the rail, one at a time, each capped at 5 s, skipped on save-data; prefetch failures never reload the app (`runInBackground`).
- Pages render their own loading states; **nothing waits on any API request to switch modules** (commit 38–161 ms with every request failing).

### 1.2 Chunk failures
| Case | Behaviour |
|---|---|
| Import still pending after 15 s (`ROUTE_CHUNK_TIMEOUT_MS`) | `ChunkLoadError("timeout")`: in-pane error with **Retry**, no reload. The import is not cancelled and may complete; Retry re-awaits it |
| Import failed (404, parse error) | `ChunkLoadError("failed")` + one loop-guarded reload (`chunkReloadRecovery`, 10 s guard). Chromium **caches a failed dynamic import** for the document's life, so retrying in place cannot work; only a new document can |
| `vite:preloadError` from a background prefetch | ignored (`backgroundLoads` counter); the real navigation reports it if the chunk is truly unreachable |
| Rejected `React.lazy` | React caches rejection forever, so `resetFailedChunks()` (called by `ErrorBoundary.onReset` on Retry or navigation) builds a fresh lazy for the next mount — **not** at failure time, where React's synchronous re-render would swallow the error |
| Error thrown in the same commit that changes `resetKey` | `ErrorBoundary` records the key in `componentDidMount/Update` (React runs `componentDidUpdate` before `componentDidCatch`) so the error survives its own commit |

### 1.3 Request lifecycle
- `ApiClient.req`: one `fetch` per call with a **30 s abort** (`timeoutMs`, covers the body read), `credentials: include`, automatic 401 → refresh → single replay (authenticated requests only), response validated
  with zod. Failures are `ApiError` (status, code, `requestId`, `local` for client-raised validation/size failures, `clientTimeout` for its own abort, `retryAfterMs` parsed from `Retry-After`) or a raw `TypeError`
  when `fetch` itself rejected. **No `AbortSignal` from callers** reaches `fetch` (except `staticMap`); leaving a page cancels React Query *retries* but not the one request in flight (≤ 30 s).
- **`staticMap`** (optional location thumbnail) has an 8 s deadline covering the body read, honours the query's abort signal, returns `null` for "no thumbnail" and rejects with `TimeoutError` on deadline so a slow moment is not cached as "no map".
- One `QueryClient` (`lib/appQueryClient.ts`): `staleTime` 10 s; interactive retry policy by default; a patient **background** policy for `unreadCounts`, `notifications/unreadCount`, `tasks/availability`, `presence`;
  mutations **never** retry; `refetchOnWindowFocus` only for queries currently in error. Requests for one key are deduplicated; cache is cleared on user/org change.

### 1.4 Retry policy (`lib/retryPolicy.ts`)
Failures are classified, each class has a bounded budget, delays use equal jitter, and a **global cap of 24 retries per 10 s** across all queries prevents retry storms.

| Failure | Interactive | Background |
|---|---|---|
| 400/401/403/404/409/422 and other 4xx | never | never |
| client-raised (`ApiError.local`: schema failure, size/collection limit) | never | never |
| non-network exception (`SyntaxError`, our own `TypeError`) | never | never |
| transport (`TypeError`: Failed to fetch / Load failed / NetworkError / net::ERR_*) | 3 retries, 0.5→4 s, ≲ 3.5 s total | 4 retries, 1→8 s, ≲ 15 s |
| client timeout (408 with `clientTimeout`) | none | 1 |
| 429 | 1, after `Retry-After` (+0–250 ms), only if ≤ 10 s | 2, ≤ 30 s |
| 500 | 1 | 1 |
| 502 / 503 / 504 | 2, 0.3→2 s | 2, 1→8 s |
| 501 / 505 | never | never |

`Retry-After` is only readable cross-origin if the server exposes it: **messaging-svc now does in source (undeployed)**; the Python services already did. **`/auth/refresh` is never retried.**

### 1.5 Connection state (`lib/connectionHealth.ts`, `features/ConnectionNotice.tsx`)
A module-independent strip with **Retry now**: *"Can't reach the server"* when a request got **no response** (reset, DNS, offline) for > 1.2 s; *"The server is slow to respond"* when **≥ 2 distinct queries** hit
the client's own 30 s timeout. A lone timeout, or a 408 the **server** sent, raises nothing. Retry now refetches every query failing for either reason.

### 1.6 Instrumentation (`lib/navPerf.ts`, `lib/queryPerf.ts`)
`window.__bwNavPerf.summary()` / `.entries()` (DevTools console; View → Toggle Developer Tools): per module `<m>` — `nav:<m>` (rail click → page committed), `nav:<m>:firstRequest`, `nav:<m>:firstData`,
`nav:<m>:settled` (page committed and all non-background queries settled), `query:<m>:<key>` (duration + retry count), `chunk:<Name>`. Only the first query-key segment is recorded — never URLs, ids,
parameters, tokens or payloads (unit-tested). In-memory only; slow (> 1 s) or failed samples are also logged. The `auth:bootstrap` / `auth:refresh` / `auth:me` samples and the 3 s attribution window for `firstRequest`/`firstData` are described in §8.

### 1.7 Test coverage (where the behaviour above is pinned)

`packages/app/src/lib`: `lazyRoute.test.tsx`, `navPerf.test.ts`, `queryPerf.test.ts`, `retryPolicy.test.ts`, `appQueryClient.test.ts` (wall-clock to error, single attempt on 4xx, cancel-on-unmount, org-switch stale response, mutations never re-sent),
`connectionHealth.test.tsx`, `refresh.outcome.test.ts`, `SessionBootstrap.test.tsx`; `features/RouteOutlet.test.tsx`, `features/LocationBubble.staticMap.test.tsx`. `packages/shared/src/api`: `client.timeout.test.ts`, `client.localFailures.test.ts`,
`client.staticMap.test.ts`, `apiError.retryAfter.test.ts`. Go: `services/messaging-svc/internal/api/cors_expose_test.go`. Real-browser and real-Electron scenarios (stall, hard failure, status matrix, rapid switching, recovery, bootstrap hang) are run with the
out-of-repo harness listed below, not in CI.

## 2. Root causes found (proven on Linux)



| | Mechanism | Where | Proven by |
|---|---|---|---|
| A | `ROUTE_CHUNK_TIMEOUT_MS = 15_000` raced against `import()`; on timeout it called `reloadForStaleChunk()` | `packages/app/src/App.tsx` (old `lazyRoute`, old `ProjectWorkspacePage`) → `lib/chunkReloadRecovery.ts:19` | Real browser, Tasks chunk held: 15.1 s frozen old page, reload; blank; reload at 30.7 s and 45.8 s |
| A′ | Loop guard `LOOP_GUARD_MS = 10_000` is **shorter** than the 15 s timeout, so it never trips for timeouts → infinite reload loop | `lib/chunkReloadRecovery.ts:2` | same run (3 reloads in 50 s) |
| A″ | Transitions: react-router keeps the previous page up while the next chunk loads and the URL has already changed → no feedback at all | `App.tsx` single top-level `Suspense` | trace: at t=1.8 ms path = `/app/tasks/allocated`, content still Analytics |
| A‴ | A superseded stalled chunk still reloaded the window | same | click Mail at 5 s: Mail opens in 70 ms, window reloads at 15.2 s anyway |
| B | `shouldRetryQuery`: any non-`ApiError` (transport) is retried 5× with 0.5→8 s backoff | `lib/retryPolicy.ts` (`NETWORK_MAX_RETRIES = 5`) | `fetch` failed at network level: attempts at 0.13, 0.63, 1.64, 3.64, 7.65, **15.65 s** |

Why the timeout exists: commit `0ce37e91` (2026-08-27) — a hard refresh makes every chunk a cold fetch and a stalled
fetch gave Suspense nothing to reject. The protection is kept; its *action* changed (§1.2).

Also established: **a failed dynamic import is cached by Chromium for the life of the document.** Retried in place
after the server was fixed: second `import()` fails with zero new requests. So an in-page "retry" only helps a
*slow* import that later completes, never a failed one. This drives the policy in §1.2.

**API retries (the second ~15 s path).**

Navigation itself never waited on data: with *every* API call failing, a module switch still committed in 38–161 ms,
because pages render their own loading states. What lasted ~15 s was **the module's loading state**, held open by
`retryPolicy`'s one flat rule: *any non-`ApiError` is a network failure → 5 retries, 0.5→8 s backoff*. Measured
(before), attempts for one request: `0.17, 0.68, 1.68, 3.69, 7.69, 15.70 s`. The rule was too coarse in four ways:

| Input | Before | Why it was wrong |
|---|---|---|
| connection reset / DNS failure | 6 attempts, **15.7 s** | too patient for something a user is staring at |
| 200 with a non-JSON body (captive portal, proxy page) → `SyntaxError` | 6 attempts, **15.7 s** | not a network failure at all; never succeeds |
| 200 with a body that fails our schema (client raises `ApiError(502)`) | 3 attempts | deterministic; same bytes every time |
| 30 s client timeout (408) | 3 × 30 s = **~90 s** | user already waited 30 s; waits two more |
| 429 + `Retry-After` | 1 attempt, header ignored | server said when; client never listened |
| any failure | no jitter, no global cap | N failed queries = N synchronized retry loops |

Also found: `messaging-svc` (chats, channels, mail, meetings) sends `Retry-After` on 429/202 but its CORS config does
not expose it, so **no browser or Electron client could read it** (the Python services already expose it).

## 3. Evidence

### 3.1 Chunk stage on the shipped bundle (`app.asar` from the diagnostic ZIP, `file://`, 8 cold launches)

| Module | cold P50 / P95 (ms) | 2nd visit |
|---|---|---|
| AppShell | 115 / 162 | 0.3 |
| ChannelView | 62 / 76 | 0.4 |
| Tasks | 45 / 49 | 0.4 |
| MemberDetail / MailLayout / MeetingsCalendar / Settings | 11–17 / 14–18 | 0.2–0.4 |
| everything else | 4–6 | 0.1–0.2 |

No import errors in 240 samples. Both ZIPs are Electron 42.11.18 (Chrome 148); `x64` zip is Mach-O x86_64, the
`arm64` zip is native arm64 (an arm64 test zip also sits in `downloads/`, but see §5 — it is probably not launchable).

### 3.2 Click → content committed (headless Chromium, web build, fake API; n=40 cold / 120 repeat per pass)

| | cold first visit P50/P95/P99 | repeat visit P50/P95/P99 | first visit after 9 s idle P50/P95/P99 |
|---|---|---|---|
| before | 43 / 157 / 182 | 24 / 37 / 47 | 39 / 109 / 115 |
| after | 52 / 137 / 139 | 29 / 43 / 49 | 33 / 65 / 67 |

Two further interleaved before/after passes (3 runs each) agree: cold and repeat differ by less than run-to-run
spread (P50 cold: after 52–64 vs before 52–55 ms; repeat: after 25–30 vs before 27–28 ms); **first visit after idle P95:
before 123 / 119 → after 65 / 71 ms**. So:
no regression on the healthy path, and prefetch buys ≈45 ms at the tail. That is the whole measured benefit on this
host — it is *not* a fix for 15 s.

Real Electron (file://, HashRouter), after only: cold 39 / 110, repeat 21 / 31, after-idle 26 / 64 ms
(n = 16 / 32 / 16). `__bwNavPerf` populated correctly there.

Not measured: P99 on real data, React Profiler flame graphs, main-thread blocking (no profiler attached), and anything
on macOS or behind a real backend.

### 3.3 Failure behaviour (same harness; Tasks chunk held or failed)

| Scenario | before | after |
|---|---|---|
| Chunk stalls (50 s window) | frozen old page 15 s → reload ×3, blank between | **0 reloads**; bar at 0.4 s; in-pane error at 15.1 s; rail intact |
| Stalled, user clicks Mail at 5 s | Mail OK (70 ms), **reload at 15.2 s** | Mail OK (61 ms), **0 reloads** |
| Chunk 404 / failed | 1 reload, then error screen **replaces the whole shell** | 1 reload (kept: only a new document can recover), error **inside the pane**, shell intact |
| Real Electron: stall + click, fail | — | 0 reloads / 1 reload, same in-pane error |

### 3.4 Requests per module switch (404-stubbed so retries do not inflate counts)

Tasks 6, Mail 2, Meetings 3, Chats 2, Channels 1, Members 2, Settings 0, Org 1. Issued in parallel (all within
~10 ms of each other), **no sequential waterfall, no exact duplicates** within a switch. After the 10 s `staleTime`,
a revisit re-fetches the same set in the background while cached data renders. `/auth/directory` is fetched by 4
modules (Tasks, Meetings, Chats, Members) — see §6.

### Retry matrix, before → after


| Scenario | Before | After |
|---|---|---|
| 400 / 403 / 404 | `[0.15]` | `[0.1]` |
| 401 | `[0.15, 0.21]`, 1 refresh | `[0.09, 0.10]`, 1 refresh |
| 429 `Retry-After: 2` | `[0.15]` (no retry) | `[0.1, 1.34]` — header **not visible** in the harness (see below); with it exposed, ≥ 2 s |
| 500 | 3 attempts `[0.17 … 0.79]` | 2 attempts `[0.09, 0.27]` |
| 503 | 3 attempts `[0.12 … 0.75]` | 3 attempts `[0.1, 0.37, 0.75]` (bounded) |
| 200 failing schema (`{}`) | 3 attempts | **1** |
| 200 non-JSON (captive portal) | 6 attempts, **15.7 s** | **1** |
| connection reset | 6 attempts, **15.7 s** | 4 attempts, **2.87 s**; notice at 1.35 s |
| DNS failure | 6 attempts, **15.7 s** | 4 attempts, **2.78 s**; notice at 1.35 s |
| request hangs (30 s abort) | 3 attempts at 0 / 30.3 / 60.7 s (**~90 s**) | 1 attempt, fails at **30.1 s** |
| total API requests in a failing Tasks switch | 33 | 24–26 |

The 429 row: the harness server did not list `Retry-After` in `Access-Control-Expose-Headers` (credentialed
requests ignore `*`), so the client correctly fell back to its 1 s default — the same situation as production
`messaging-svc` today. Header parsing itself is unit-tested; the exposure fix is in the Go change above.

Other measured behaviour (after):
* **Rapid switching during an outage** (5 modules × 150 ms): each abandoned module made exactly **1** request, none
  retried (React Query cancels retries when the last observer unmounts) — identical before and after; only still-mounted
  queries retry. Navigation commits stayed 38–115 ms.
* **Recovery**: server comes back → **Retry now** clears the notice in **1.25 s**; window focus clears it in **4.2 s**
  (bounded by background queries' next attempt).
* **Org switch** mid-request: the old org's late response does not land in the new cache (unit test).

### Dependency map: what each request is


| Class | Requests | Blocks |
|---|---|---|
| **Gates the whole app** | `POST /auth/refresh` (SessionBootstrap, 30 s abort); route chunk | the shell. Not retried (see `AUTHENTICATION_AND_SESSION_MANAGEMENT.md` §1.3). Failure → sign-in screen |
| **Authorization** | the session itself (JWT + `user.roles`, `orgId`) from refresh; per-request 401 → refresh → replay | nothing is deferred or decoupled: roles arrive *with* the session, no separate permission request exists |
| **Core, per module** (first paint of the module's own list/detail) | Tasks: `tasks/assigned`, `tasks/sent`, `projects`; Mail: `inbox`, `inbox/peers`; Meetings: `calls`, `calls/range`; Chats: `conversations`; Channels: `channels`; Org: `auth/orgs/mine` | only that module's own pane loading state |
| **Supporting** | `auth/directory` (names; Tasks, Meetings, Chats, Members) | names render as fallbacks until it lands |
| **Background** | `unreadCounts`, `notifications/unread-count`, `tasks/availability`, `presence`, telemetry beacon | nothing; they drive badges |
| **Module navigation** | none | nothing waits on any API request: shell + pane commit on chunk arrival |

Per-switch request counts (404-stubbed): Tasks 6, Mail 2, Meetings 3, Chats 2, Channels 1, Members 2, Settings 0,
Org 1 — fired within ~10 ms of each other (no waterfall), no duplicates (React Query dedupes by key).

### Acceptance targets (measured, Linux, no real backend)


| Target | Result |
|---|---|
| Cached module navigation < 500 ms | repeat visit P50 22–29 ms, P95 31–50 ms, P99 ≤ 72 ms (web), Electron P50 22 / P95 35 |
| Normal module navigation < 1 s | cold first visit P50 39–47 ms, P95 123–152 ms (chunk + render) |
| Complex module navigation < 2 s | **not measured** (needs real data) |
| Unrelated API request blocking | **zero** — commit 38–161 ms with all requests failing |
| Unnecessary retries | none of the deterministic classes retried; transient ones bounded and capped |
| Unhandled navigation failures | none observed across the matrix; a stuck chunk or request ends in an in-pane state with Retry |

## 4. macOS and Electron notes


* The supplied ZIP is **x86_64**. macOS 26 runs on Apple silicon (and only a few Intel models), so a Mac mini on 26.6.2
  is very likely Apple silicon running this build **under Rosetta 2** — *to be confirmed* (Activity Monitor → Kind column shows "Intel" for a
  translated process, "Apple" for a native one). Rosetta slows V8/JIT
  but not by 15 s; it is a contributor, not an explanation.
  **Caution on "just test arm64":** a project note (another session's verification, *not re-checked here*) records that the
  Linux-cross-built `BlissWork-mac-arm64-unsigned-test.zip` in `downloads/` has a stale Electron Framework signature
  (fuse flip) and will not launch on Apple silicon — which would also explain why the x64 build is the one running
  under Rosetta. A native arm64 build has to come from a macOS runner (`.github/workflows/release-macos.yml`, or a Mac
  via `electron-builder.mac-arm64.cjs`); see `MACOS_RELEASE_DECISION.md` (section "Merged record: macOS Apple Silicon release runbook").
* `koffi` is loaded on win32 only (`foreground-win32.ts`, `desktop-layer.ts`); desktop pin/layer is win32; login item
  and dock handling are one-shot lifecycle code. Nothing macOS-specific runs during a module switch.
* `file://` chunk loading itself is healthy (§3.1). CSP is `script-src 'self'`; chunks and CSS resolve.

## 5. The macOS question — status

**Inconclusive. No Mac was available in any phase.** What is established: chunk loads are 4–115 ms cold over `file://` on this build; the two ~15 s paths above are real, reproduced and fixed. What is **not** established:
which (if either) the Mac mini was taking. Likely contributors that cannot be assessed here: an **x64 build running under Rosetta** on Apple silicon (macOS 26 almost certainly implies Apple silicon — *to confirm*), and the network path from that Mac to
`app.blissworknetwork.com`. A native arm64 build must be made on a Mac or CI: a Linux cross-built arm64 zip has a stale Electron Framework signature (fuse flip) and will not launch on Apple silicon (project note, not re-verified here) —
see `MACOS_RELEASE_DECISION.md` (section "Merged record: macOS Apple Silicon release runbook").

Package prepared for the run (not published): `~/scratch-mac-pkg/pkg-x64/BlissWork-mac-x64.zip`, x86_64, v0.1.0, SHA-256 `94ef21bb7609b05f698f0a46455451cca2d324ddafc17d0027c3156fa28f941b`, unsigned (needs
`xattr -dr com.apple.quarantine`), production backend, built from `8e2fe50a` + uncommitted tree (including other sessions' desktop edits). **It predates the staticMap / 408 / bootstrap-recovery changes** — rebuild before the run.

### 5.1 Reproduction protocol (run on the Mac)
#### Machine facts (Terminal)
```sh
sw_vers; uname -m; sysctl -n machdep.cpu.brand_string; sysctl -n hw.model
sysctl -n hw.optional.arm64              # 1 = Apple silicon
file /Applications/BlissWork.app/Contents/MacOS/BlissWork     # binary architecture
/usr/bin/arch                           # shell arch
# Rosetta: Activity Monitor > CPU tab > "Kind" column for BlissWork and its Helper processes
#   "Intel" on an Apple-silicon Mac = running under Rosetta; "Apple" = native.
networksetup -getdnsservers Wi-Fi; scutil --proxy | head -20    # DNS / proxy / VPN in play
curl -sS -o /dev/null -w "dns=%{time_namelookup}s connect=%{time_connect}s tls=%{time_appconnect}s ttfb=%{time_starttransfer}s\n" https://app.blissworknetwork.com/
```
Record `x86_64 binary + hw.optional.arm64=1` as "x64 under Rosetta". Also record Electron/Chromium from
Help → About (or `strings` of the framework), and the backend you are signed into.

#### Capture
1. Quit BlissWork. Launch the new build; note wall-clock launch → shell visible (stopwatch or screen recording).
2. Sign in, open DevTools (View → Toggle Developer Tools), paste `~/scratch-nav-perf/mac-capture.js` into Console
   (Appendix A). It clicks every rail module for 3 rounds, times click → pane DOM changed, and prints one JSON
   blob (also copied to the clipboard) including `__bwNavPerf.summary()`. Verified to run against the real web build on
   Linux (9 clicks, 0 timeouts).
3. Run the scenario list below; after each, run `__bwNavPerf.summary()` and keep the JSON.

| # | Scenario | How to induce it | What to read |
|---|---|---|---|
| 1 | Cold launch | quit, relaunch, stopwatch to shell | launch→shell; `chunk:AppShell`; was "Loading…" shown (refresh gate, §5.2) |
| 2 | First visit to each module | right after launch, click each once (capture script round 1) | `nav:<m>`, `chunk:<m>`, `query:<m>:*` |
| 3 | Switch between visited modules | capture script rounds 2–3 | `nav:<m>` should be tens of ms |
| 4 | Cached-data switch | revisit within 10 s of a visit | no `query:` rows, `nav:<m>` only |
| 5 | Switch while requests pending | click a module, immediately click 3 others | each abandoned module should show 1 attempt, no retries |
| 6 | Temporary network loss | turn Wi-Fi off, switch modules, wait ~10 s | expect strip "Can't reach the server" at ~1.3 s; `query:*` with `retries` 3 and `max` ≈ 3 s |
| 7 | Recovery | turn Wi-Fi on; press **Retry now**; separately repeat and just refocus the window | strip clears (Phase 1–2 Linux: 1.25 s button / 4.2 s focus) |
| 8 | Expired session | revoke this session from another device (Settings → Active sessions), then switch modules | one `/auth/refresh`, then sign-in screen; no reload loop |
| 9 | Org switch | Org → switch workspace, then open Tasks/Chats | new org's data only; no flash of the old org's lists |
| 10 | Background queries running | leave the app idle 60 s, then switch | `settled` unaffected by badge/poll queries |

Per navigation record (all available from `__bwNavPerf`): click→shell (`nav:<m>`), first request
(`nav:<m>:firstRequest`), first data (`…:firstData`), settled (`…:settled`), request count and retries (`query:*`
`count`, `retries`), request duration (`max`), chunk duration (`chunk:<Name>`), errors/recovery (`failed`, strip seen,
reload seen). **Route-transition timestamp is not separately instrumented** — the URL changes at click time; use
click→`nav:<m>`.

#### Result tables — **EMPTY: to be filled from the Mac**

| Scenario | Click→shell P50/P95/max | First req | First data | Settled | Requests | Retries | Longest request | Chunk | Errors / recovery |
|---|---|---|---|---|---|---|---|---|---|
| 1 Cold launch | | | | | | | | | |
| 2 First visit (each module) | | | | | | | | | |
| 3 Visited→visited | | | | | | | | | |
| 4 Cached | | | | | | | | | |
| 5 Pending | | | | | | | | | |
| 6 Network loss | | | | | | | | | |
| 7 Recovery | | | | | | | | | |
| 8 Expired session | | | | | | | | | |
| 9 Org switch | | | | | | | | | |
| 10 Background running | | | | | | | | | |

#### Architecture comparison — **not performed**

If the machine facts show Apple silicon: build native arm64 **on the Mac/CI**, repeat the capture with the same version, backend, account
and click order, alternating builds, ≥ 3 runs each, and compare P50/P95 of click→shell and `chunk:*`. If Intel:
"ARM64 comparison not applicable." No improvement may be attributed to architecture without both sets.
### 5.2 Remaining 30-second paths (source audit; D1–D3 below have since been fixed)

| Path | Where | Class | Can hold module readiness? | Legit 30 s? | Cancellable | Surfaced |
|---|---|---|---|---|---|---|
| **Every JSON REST/GraphQL request** | `shared/src/api/client.ts:430` (default `timeoutMs` 30 s; renderer `runtime.tsx:47` and the desktop ws-process client set none) | interactive queries, background queries and mutations alike | **Yes** — a silent connection holds that module's own pane for 30 s (shell/rail stay usable) | unknown: candidates are exports (`/tasks/export`, `/telemetry/export`) and the analytics overview; no server latency data was available | **No** — no `AbortSignal` is passed; leaving a module cancels *retries* only, the one in-flight request runs to completion/30 s | `ApiError(408)` → query error; module error UI where it has one |
| **`/auth/refresh`** | `lib/refresh.ts:149`, gates `SessionBootstrap` | auth | **Yes, the whole app**: "Loading…" for up to 30 s on cold launch if the auth host does not answer; then sign-in screen | no | no | silently becomes the sign-in screen |
| `staticMap` (location bubbles) | `client.ts:1859` | background | no | — | no | **has no timeout at all**; failure swallowed |
| WhatsApp media forward | `lib/useWhatsAppMediaForward.ts:70` | user action | no | plausible | yes (own controller) | toast |
| Super-admin login / session check | `superAdminAuth.ts` 15 s / 10 s | admin | no | no | yes | UI |
| Admin API | `features/admin/api.ts` 20 s | admin | no | no | yes | UI |
| Attachment open (main) | `attachment-open.ts` 5 min | user action | no | yes (large files) | `AbortSignal.timeout` | dialog |
| Startup GPU guard | `main/startup.ts` 15 s | crash handler | no — it only *relaunches* if the GPU process dies in the first 15 s | n/a | n/a | silent relaunch |
| Call ring timeout, lobby poll, WS backoff cap, telemetry flush | various, 30 s | timers, not waits | no | by design | n/a | n/a |

**No timeout value was changed.** Evidence needed first: p99 server latency per endpoint, and — from the Mac — whether
any `query:*` row has `max ≈ 30000`.
### 5.3 Reading the Mac result — decision aid (no macOS analysis has been done)

Decision aid for when the Mac data exists (every row is directly readable from the capture):

| Observation on the Mac | Category |
|---|---|
| `chunk:*` `max` ≈ 15000 or `failed` > 0; Network tab shows a pending/failed `assets/*.js` | lazy chunk stall (Phase 1) — check the `userData/logs` renderer-load log |
| `query:*` `retries` 3–5 with `max` ≈ 3–15 s; strip appears | API connection never established (DNS / firewall / VPN / proxy / IPv6) — **reachability, not the app** |
| `query:*` `max` ≈ 30000, `retries` 0, no strip | silent connection (see §5.2; the strip now says "slow to respond" once ≥ 2 queries time out — D1, fixed) |
| `query:*` slow with 0 retries, the `curl` timings from the machine facts are high | API latency / backend |
| `/auth/refresh` pending at launch | authentication refresh |
| `nav:<m>` large but `chunk:*` and `query:*` small | main-thread blocking or rendering → take a DevTools Performance trace of one switch |
| everything small yet it *feels* slow | not navigation; trace |
| all timings uniformly ~2–3× the Linux figures, x64 binary on Apple silicon | Rosetta translation (confirm with the arm64 build; architecture is not a cause until measured) |

Do not name a cause from elapsed time alone; name the row that carries the time.
### 5.4 Linux reference figures (**not macOS**)

| Metric (Linux, no real backend) | Value |
|---|---|
| Click → pane, repeat visit | P50 22–29 ms, P95 31–50 ms, P99 ≤ 72 ms |
| Click → pane, cold first visit | P50 39–47 ms, P95 123–152 ms |
| Cold chunk import (shipped bundle, `file://`) | 4–115 ms |
| Navigation commit with every API call failing | 38–161 ms |
| Interactive request that cannot connect | fails in ~2.8 s (was 15.7 s) |
| Hung request | 30.1 s (was ~90 s) |
| Chunk stall | in-pane error at 15.1 s, 0 reloads (was reload loop every ~15 s) |

The Mac's numbers should be compared against these as *an order-of-magnitude baseline*. A Mac figure within ~3× is
unremarkable; a figure of seconds is not explained by anything measured here.
### 5.5 Remaining 15-second delay and its cause

**Unknown — not reproduced or ruled out on macOS.** Known 15 s sources that remain *by design*: the chunk-load
failure report (15 s, now in-pane, no reload), background-query transport patience (≤ ~15 s, invisible to the user), and
the unrelated GPU-guard window. Known long waits that remain *unmitigated*: 30 s request timeout and the 30 s
`/auth/refresh` boot gate (§5.2).
### 5.6 Defects found in validation (D1–D3 since remediated; D4 deferred)

| # | Defect | Evidence | Smallest fix |
|---|---|---|---|
| D1 | A **hung** connection gets no "Can't reach the server" strip, now or after the 30 s timeout | Phase 2 run, `STATUS_MODE=timeout`: `noticeShownAtSec: null`; `isUnreachable` only counts `TypeError`s, and the 408 is an `ApiError` | count `ApiError` 408 as unreachable in `lib/connectionHealth.ts:isUnreachable` (+1 test); strip then appears when the first 30 s elapses |
| D2 | Cold launch with an unresponsive auth host shows a bare "Loading…" for up to 30 s, then the sign-in screen, with no explanation | `lib/refresh.ts:148–149`, `App.tsx` `SessionBootstrap` | show the same strip/Retry on the bootstrap screen after ~5 s; **do not** auto-retry refresh (rotating tokens — lost response + replay = reuse = session revoked) |
| D3 | `staticMap` fetch has no timeout | `client.ts:1859` | add the standard 30 s (or shorter) abort |
| D4 | No `AbortSignal` reaches `fetch`; an abandoned module's one in-flight request runs ≤ 30 s | `client.ts` `req` | only worth doing if Mac data shows it matters |
| D5 | `Retry-After` on 429 unreadable from `messaging-svc` until redeployed | Phase 2 | already fixed in source; **needs deploy** |
| D6 | `apps/desktop` vitest: 3 files fail to load (`@electron-internal/extract-zip`, Electron not installed in this tree) | `notifier`, `notification-open`, `notification-read-state` tests | environment, not code |
### 5.7 Authorized remediation (D1–D3), 2026-11-04

| Defect | Status | What it does now |
|---|---|---|
| D1 hung connection shows no notice | **fixed** | `ApiError.clientTimeout` marks this client's own 30 s abort (a server-sent 408 is not marked). `lib/connectionHealth` keeps two states: **unreachable** (any request with no response: reset, DNS, offline) and **slow** (≥ 2 distinct queries timed out). A lone timeout raises nothing; the strip never says "can't reach" for timeouts. Real browser: hung connection → "The server is slow to respond." at 30.2 s; reset → "Can't reach the server". |
| D2 bare "Loading…" at launch | **fixed** | `lib/SessionBootstrap.tsx` (moved out of `App.tsx`) + typed `refreshSessionDetailed` outcomes. 5 s → "Still connecting…" (no button, no second request). Offline (nothing sent) → "Try again". Lost/unreadable response → explanation and **only** "Sign in again". Never an automatic or manual replay. Real browser: held refresh → exactly 1 request in 40 s, recovery screen at ~30 s. |
| D3 `staticMap` unbounded | **fixed** | 8 s deadline (also over the body read), caller `AbortSignal` honoured, timeout rejects with `TimeoutError` (not cached as "no map"), `useStaticMap` passes the query's signal. |
| D4 in-flight cancellation across ~120 call sites | **deferred** as instructed | — |

Backend finding behind D2: `auth-svc` tolerates exactly ONE replay of a rotated refresh token, only within
`REFRESH_REPLAY_GRACE` = 30 s of the original rotation and only while the successor is the newest in the family; a
second replay or a later one revokes the whole family. There is no idempotency key, and the client's own abort fires at
that 30 s edge, so it is a safety net for honest replays, not a contract to build a Retry button on.

## 6. Known limitations

- macOS behaviour unmeasured (§5). All figures are chunk + render only, with no real backend data; "complex module < 2 s" was not measured; main-thread blocking and React Profiler traces were not captured.
- The 30 s request timeout is the longest unmitigated wait; no caller `AbortSignal` reaches `fetch` (D4, deferred pending Mac data).
- Transport failures still show a loading state for up to ~3 s (interactive) or ~15 s (background, invisible); a 5–10 s Wi-Fi handoff now surfaces an error state with Retry now instead of being ridden out.
- `Retry-After` on production 429s is unreadable until messaging-svc is redeployed with the CORS change.
- `auth/directory` (whole-org list) is refetched by four modules once stale.
- Non-English strings for the connection notice and bootstrap screens are unreviewed.
- Full `packages/app` suite: 28 failures in 6 files (`CallRoom*`, `CallTile`, `CallSpeakerFilmstrip`, `telemetryQueue`, `useWhatsAppMediaForward`) predate and are unrelated to this work.

## 7. API lazy-loading audit (merged from API-LAZY-LOADING-AUDIT.md)

**Purpose.** Which API data the client fetches at startup, on navigation and on demand, and which of those fetches are unnecessary. The audit was written as **audit-only** (code read, nothing changed, no traffic data); three of its recommendations were implemented afterwards. Statuses below were **re-checked by grep in the tree on 2026-12-04** (no tests or app run). Code comments cite "docs/API-LAZY-LOADING-AUDIT.md D1/S3" — in this document that means **audit finding D1** and **plan item S3** below.

**ID collision warning.** The audit's finding IDs **D1–D3** and plan IDs **S1–S4** are unrelated to the macOS-investigation defects **D1–D6** in §5.6/§5.7 above. In this section "audit D1" means the AppShell badge queries; §5.6's D1 is the hung-connection notice.

### 7.1 Findings and status

| ID | Endpoint / screen | Issue | Status (checked 2026-12-04) |
|---|---|---|---|
| **D1** | `AppShell` (`packages/app/src/routes/AppShell.tsx`), every `/app/*` mount: `notifications()`, `conversations()`, `channels()`, `useInboxPeers()` | Four **full-list** queries fired on every shell mount only to sum `.unread` for the rail badges; no counts-only endpoint existed. Tasks users paid for Chats/Channels/Mail lists they never opened | **Implemented / unverified (source).** `AppShell` now calls `api.unreadCounts()` (`GET /api/v1/unread-counts`, messaging-svc: `{conversations, channels, inboxPeers}`) and `api.notificationsUnreadCount()` (`GET /api/v1/notifications/unread-count`, notification-svc: `{unreadCount, tasksUnreadCount}`). Handlers exist in Go (`services/messaging-svc/internal/api/api.go:427`, `store/unread_counts.go` + `unread_counts_db_test.go`; `services/notification-svc/internal/httpapi/httpapi.go:83`) and in the Rust ports (`rust-services/messaging-svc`, `notification-svc`: source, not deployed). Whether the current production build serves them was not checked |
| **S3** (plan for D1) | the three list-badge sources | Replace the full-list badge fetches with lightweight count endpoints; the full lists then fetch once, when `ChatsList`/`ChannelsList`/`MailFolders` first mount | **Implemented / unverified** — same evidence as D1. Accepted trade-off: the first open of a section is now a real fetch rather than a cache hit (the old cache-priming benefit is gone). Parity risk (badge vs list mismatch) is covered only by the Go DB test; no before/after parity run on real accounts is recorded. `queryBridge.tsx` invalidates `qk.unreadCounts` (and the notification-count key) on the same WS events that used to refresh the list-based badges, so real-time badge updates are intended to be unchanged |
| **S4** (notifications badge) | AppShell `notifications()` | Defer or replace the bell's full list | **Implemented** by the same change: the bell list (`useNotificationPages`, unread and read feeds) loads only when the panel is opened (`notifOpen`); the badge uses the count endpoint. The Tasks rail badge uses the server-computed `tasksUnreadCount` (TASK_* kinds only). The count is every unread notification, not just the ≤ 200 most recent the list endpoint returns (so it is more accurate for deep backlogs) |
| **S1 / Q2** | `features/AvailablePeople.tsx` (Tasks "Available" bucket) | Called the deprecated org-wide `api.presence()` every 20 s — the endpoint `usePresence.ts` documents as replaced by chunked `POST /presence/query` because polling a whole org does not scale | **Implemented / unverified.** `AvailablePeople.tsx` now uses `usePresence(roster.map(p => p.user.id))`; `grep` finds no remaining caller of `.presence()` (the `presence()` method still exists in `packages/shared/src/api/client.ts`). Not browser-tested |
| **D2 / S2** | `routes/Search.tsx` | `directory()`, `taskAssigned()`, `tasksSent()` fire on Search mount, not gated on a non-empty query (instant client-side filtering, no round trip per keystroke) | **Not implemented — open product decision.** The queries are still ungated. Side-effect found by grep: `channels()` and `conversations()` are also queried unconditionally in `Search.tsx`; the audit called these cache hits off AppShell, but since D1/S3 AppShell no longer primes them, opening Search first now costs five fetches. Proposed fix: `enabled: query.length > 0` or a short debounce, at the cost of first-keystroke latency (needs product sign-off) |
| **D3** | `lib/userLabel.ts` `useUserLabels` (Meetings calendar/detail/list) | When `config.graphBase` is not configured, resolving a few names fetches the full `directory()` (no batched resolve endpoint) | **Deployment-dependent; not settled.** The tree's `useUserLabels(ids)` takes the scoped GraphQL path only when `config.graphBase` is set **and** the caller passes `ids`; otherwise it fetches the whole directory. `VITE_GRAPH_BASE` is a build arg in `apps/web/Dockerfile`; the audit noted a prod env that set it — not re-verified (do not read `.env.prod`). Related known limitation: `auth/directory` is refetched by four modules (§6) |
| **Q3 / O** | Electron auto-start | Packaged builds default to `openAtLogin: true, openAsHidden: true`; the hidden window runs the full renderer, so (once a valid refresh token silently succeeds) AppShell's startup queries fire at every OS boot with no user action | **Mitigated as a consequence of D1/S3/S4** (the startup queries are now two counts, not four lists); no Electron-specific change was or is planned. Not re-checked in `main/index.ts` |
| **R (org switch)** | AppShell query keys across an org switch | The audit could not tell whether a stale cross-org cache entry could show briefly (**UNKNOWN**) | **Largely superseded.** §1.3 states the single `QueryClient` is cleared on user/org change and `appQueryClient.test.ts` covers "org-switch stale response". Not re-traced for the new `unreadCounts` keys |
| E1–E4 | Global by design | Auth/session bootstrap (`SessionBootstrap`, `refreshSession()`); the post-auth WebSocket (`WsEventBridge`, `queryBridge.tsx`); Electron sticky task-note delivery (`ws-process.ts` `tasksSticky()`/`stickyPins()`, token-gated); Electron auto-updater (`updater.ts`, launch + 3 min re-check, `app.isPackaged`) | **Kept global, no action** — deferring any of them would break a cross-cutting need |

**Items the audit found correct (no action):** every authenticated route is `React.lazy` and only one matched route mounts at a time (layout routes `MailLayout`/`MeetingsLayout` hold zero queries); feature queries are gated on route params (`enabled: !!channelId`, `!!conversationId`, `!!callId`), so deep links, refresh and logout/login behave like click-through; `BrowserStickies` (`enabled = authed && !isElectron && inApp`) and `MeetingHost` (`enabled: !!callId && !dismissed && sessionStatus==="authed"`) render outside `RequireAuth` but are correctly gated; `CallProvider`, `TelemetryBridge`, `RoomHandoff` fetch nothing eagerly; `WsEventBridge` only `invalidate()`s, which refetches **active** queries and merely marks inactive ones stale, so the socket does not cause eager list fetches; Electron `ws-process.ts` connects and fetches stickies only inside `case "token"` (token forwarded over IPC from the renderer's `refreshSession()`) — not eager regardless of login; sticky/chat-sticky/meeting-invite windows contain no network code; the Electron meeting window opens its own second `WsClient` (`CallWindow.tsx` → `useConnectEventBridge()`), correctly scoped to the call. No blind prefetch was found: every prefetch has a stated consumer. Nothing in the audited fetch paths goes through Kafka/NATS.

### 7.2 Request inventory (audit, with the post-D1 delta)

| Section | Requests when the section is opened | Notes |
|---|---|---|
| Shell (every `/app/*` mount) | **now:** `unread-counts`, `notifications/unread-count` (**was:** `notifications()`, `conversations()`, `channels()`, `inboxPeers`) | the old four were the audit's single high-impact finding |
| Tasks | `taskAssigned()` (`Tasks.tsx`), `tasksSent()` ("mine" view), `directory()` and `taskAvailability()` with a 30 s poll (`TasksList` via `useAvailability`) | zero overlap with the shell's queries; poll runs while any Tasks sub-view is open |
| Channels | `channels()` (list pane; was a cache hit, now first-open fetch), `channelMessages(id)`, `channelReadReceipts(id)` 30 s poll while the channel is open; "browse" tab: `openChannels` infinite query on explicit tab choice | |
| Chats | `conversations()` (list pane, now first-open fetch); `messages(id)`/`reactions(id)` only once a chat is selected (`DMView` mounts on `selectedId`) | `/app/chats` is one route |
| Mail | `useInboxPeers()` (`MailFolders`), unified inbox feed (`MailList`), `thread(id)`/`mail(id)` on open | |
| Meetings | `myCallsInRange()` (calendar), `myCalls()`/`callHistory` (list; past bucket) | name resolution via `useUserLabels` (D3) |
| Members | `directory()` (`MembersList`), `memberActivity()` 60 s poll (admin-only), `listMembers()`/`directory()` on profile | no overlap with the shell |
| Presence | chunked `presenceOf(batch)`, 20 s per batch, only while a consuming list (ChatsList/MembersList/DMView/AvailablePeople) is mounted; `onCallUserIds()` 20 s | org-wide `presence()` no longer called (S1) |

**Cache overrides found repo-wide (audit §M)**, global default `staleTime: 10_000`, `refetchOnWindowFocus: false`: `BrowserStickies` focus refetch + `staleTime` 5 s (gated); `Tasks`/`MailList`/`MailTask` `qk.taskPins` focus refetch (desktop-only; repeated pattern, code-quality note); `MailCompose` `staleTime: Infinity` (composer is the only writer); `MeetingHost`/`CallWindow` `staleTime: 0` (gated); `MemberDetail`/`MembersList` `memberActivity` 60 s (shared key); `useAttachmentLinks` 8 min (matches a 10 min signed-URL TTL); `ChannelView` read receipts 30 s; `useStaticMap` `Infinity`; `useAvailability` 30 s + focus refetch; `usePresence` 20 s. No "leave → return → needless refetch" case was found.

### 7.3 Measurements and method

- **Request count at startup** — *counted from code paths, not measured*: for a Tasks-only user the audit listed 8 startup-adjacent requests of which 4 (the old AppShell lists) belonged to services never opened. No request-volume, analytics, query-plan or production-traffic data was used; the DB/Redis impact of the count endpoints is an **ESTIMATE** (a `COUNT()`/aggregate instead of a full row scan with joins), not a measurement. No before/after network-log comparison of the implemented change is recorded (audit validation test 10, §7.4 item 5).
- The only *measured* navigation/request evidence is in §3 (Linux, fake API). The audit itself recorded no timings.
- Same-count/different-cost note: the post-S3 startup has the same number of shell requests but each returns a number, so the saving is bytes and DB work, not call count.

### 7.4 Open work and decisions

1. **S2 (Search gating)** — product decision; unchanged. If taken, also decide whether `channels()`/`conversations()` in `Search.tsx` should be gated too (see D2 side-effect).
2. **Parity verification of S3** — compare each count with summing `.unread` over the old full-list response across real accounts (zero unread, some, org-wide edge cases); the audit called this a hard requirement before shipping.
3. **Deployment check** — confirm which build production serves for `unread-counts` / `unread-count` (frontend and Go or Rust backend); the Rust handlers are source-only.
4. **D3** — re-verify `VITE_GRAPH_BASE` in the production build and consider passing `ids` from remaining name-resolving callers.
5. Validation plan not run (audit §T): startup (only the two counts fire), Channels/Tasks/Mail open, direct-route load, refresh, tab-switch inside 10 s `staleTime`, cache reopen of Members within `staleTime`, logout/login (extended to check org-switch cache keying), and a fresh-login network-log before/after comparison.
6. **Rollback** (audit): revert `AppShell` to the full-list `queryFn`s; the new endpoints can stay deployed unused. For S1 revert `AvailablePeople.tsx`; for S2 revert the `enabled` condition.

**Risks recorded by the audit:** badge/list count mismatch after the S3 swap (visible to every user; mitigated by parity testing); one extra round trip on first section open (accepted); Search feels slower on first keystroke if S2 ships; none of S1–S4 touches auth, WS lifecycle or delivery guarantees. Making every AppShell query lazy *without* count endpoints was explicitly rejected (it would trade a load reduction for loss of accurate unopened-section badges).

## 8. Settings navigation metric: attribution window and auth samples (merged 2026-12-30 from `AUTH_REMEDIATION/SETTINGS_NAVIGATION_PERFORMANCE_REPORT.md`)

Measurements dated **2026-12-08**. Status: **fixed in the working tree as of 2026-12-08; not re-verified against a deployed build on 2026-12-30.** **No baseline-vs-after measurement of the live app exists.** The Chromium numbers in §8.5 are from a local, non-production stack; staging/production numbers are still outstanding.

### 8.1 What the "21 s" log lines actually said

```
[navPerf] nav:settings:firstRequest slow after 21262ms
[navPerf] nav:settings:firstData    slow after 21360ms
```

- They are **98 ms apart**: whichever query was "first" took 98 ms end to end. The backend (and any pre-flight refresh, which runs *inside* a query's duration, after `navPerf` stamped its start) was not slow at that moment.
- `firstRequest` is stamped when a non-background React-Query fetch *begins* while `activeModule === "settings"` (`lib/queryPerf.ts` → `navPerf.queryStarted`). The 21 s is therefore the time from the rail click until **some query began**, not the duration of a request.
- **`routes/Settings.tsx` makes no request on mount** (re-checked 2026-12-30: the file has no `useQuery`/`api.` call; its child features `SettingsSupport` and `DeleteAccountSection`, the latter added after 2026-12-08, call `api.submitSupportRequest` / `api.accountDeletionPreflight` from handlers — whether `DeleteAccountSection` runs its preflight on mount was **not checked**). The shell and theme controls are not Settings' data; the built Settings chunk was 24 KB (2026-12-08).
- Conclusion: the samples were the first *unrelated* query (a poll, a socket-driven refetch, a shell component) that started inside the previous 60 s attribution window. Same artefact class as the earlier "firstRequest 469187 ms" report (the 60 s cut-off was the previous patch; too wide). **The metric was mis-defined; it does not show that Settings took 21 s to load.**

### 8.2 Other candidates examined

| Candidate | Status |
|---|---|
| Authentication refresh waiting | Excluded as the cause of this sample (the refresh sits inside a query's duration; that query took 98 ms). A stale-token pre-flight adds one round trip to the first query of a burst (single-flight). |
| Blocked `/auth/me` | Not on the Settings path (only theme sync once after sign-in, and MFA screens). |
| Slow backend | Not supported by the 98 ms gap. |
| Sequential requests / duplicates / retry loops | None on this route. Tests added: a burst of N requests makes ≤ 1 refresh and no replays. |
| Route chunk stall | **Not excluded.** If `nav:settings` (shell visible) or `chunk:Settings` was also ~21 s, the chunk stalled (15 s `ROUTE_CHUNK_TIMEOUT_MS` in `lib/lazyRoute.ts` + retry fits a 21 s total). The pasted lines contained neither, though both are logged when slow (≥ 1 s). Open request: `__bwNavPerf.summary()` from that session. |
| Frontend initialisation | Nothing blocking beyond `SessionBootstrap`'s single refresh (bounded 30 s). |

### 8.3 Fix: attribute only what the navigation caused

`lib/navPerf.ts`: a query that starts more than `ATTRIBUTION_WINDOW_MS` (**3 s**, verified in source 2026-12-30) after the module's page **committed** no longer counts as the navigation's `firstRequest`/`firstData` and does not hold `settled` open. Mount-time queries start in the commit's effect phase (milliseconds); a waterfall's second query starts within a round trip. The query's own `query:<module>:<key>` sample, the click→commit sample `nav:<m>` and `settled` are unchanged. Known limitation unchanged: `settled` fires the first time nothing is in flight, so a waterfall reports settled between its two queries.

Reproduction with the report's own numbers (40 ms commit; unrelated query at +21 222 ms taking 98 ms; deterministic fake clock), a **model of the metric, not a measurement of the app**:

| Rule | `nav:settings` | `firstRequest` | `firstData` | `settled` |
|---|---|---|---|---|
| Before (window disabled; verified by mutation) | 40 ms | **21 262 ms** | **21 360 ms** | 40 ms |
| After | 40 ms | *not recorded* (no request was caused) | *not recorded* | 40 ms |

The brief's targets (first request < 1 s, first data < 2 s) are **not applicable to Settings** (no request or data). The meaningful Settings numbers are `nav:settings` and `nav:settings:settled`.

### 8.4 Auth instrumentation added (names only; never URLs, tokens, cookies or ids)

| Sample | Definition |
|---|---|
| `auth:bootstrap` | `SessionBootstrap` mount → app allowed to render (includes peer-session wait, lock wait, refresh, and any 503 retries); FAILED if it ends unavailable |
| `auth:refresh` | the `/auth/refresh` round trip; ok = the server answered *with any status* (a 401 for a signed-out visitor is healthy), FAILED = no answer / abort |
| `auth:me` | `GET /auth/me` (theme sync) round trip |

(Existing samples kept: `chunk:<Name>`, `nav:<m>`, `nav:<m>:firstRequest|firstData|settled`, `query:<m>:<key>` — §1.6.) Organisation context and permissions arrive **inside the session payload** (`SessionDTO.user.orgId/roles`) from login/refresh, so there is no separate org/permission request at startup and no separate sample (it is inside `auth:refresh`).

Request waterfall on direct navigation / browser refresh of `/app/settings` (code review, not a DevTools capture): `SessionBootstrap` (one `POST /auth/refresh`) → `RequireAuth` → AppShell → lazy `Settings` chunk → render. The `getToken` pre-flight refresh is single-flight with that call; `refresh.apiclient.test.ts` asserts one refresh and zero doomed 401s for six concurrent requests with an expired token.

### 8.5 Real-browser measurements (final-verification pass, 2026-12-08)

**Method.** Chromium 156 loading the production web bundle through a small local edge in front of the fixed auth-svc on real Postgres. Other backend services (tasks, notifications, messaging, WS) were **absent** (404), so their queries fail and are not representative. `performance.getEntriesByType`, CDP network emulation and `__bwNavPerf.summary()` were read from the page. Cold = HTTP cache disabled, 5 runs per profile, direct load of `/app/settings` with a valid refresh cookie. The edge served **uncompressed** assets (1.53 MB of JS in 61 files); production compression was not observed, so the slow-network column overstates production transfer time.

| Metric (ms), median [min–max] | Loopback, no throttle | Emulated 150 ms RTT / 1.6 Mbps |
|---|---|---|
| First contentful paint | 704 [696–736] | 7068 [7044–7084] |
| DOMContentLoaded | 612 [586–626] | 7014 [6988–7021] |
| First `/api/` request issued (after JS loaded and executed) | 708 [701–743] | 7055 [7033–7086] |
| `auth:refresh` | 29 [25–64] | 165 [163–166] |
| `auth:bootstrap` | 87 [82–103] | 193 [193–199] |
| `auth:me` | 153 [100–192] | 354 [351–357] |
| `chunk:AppShell` | 198 [196–272] | 2177 [2170–2184] |
| `chunk:Settings` | 7 [7–125] | 311 [278–334] |
| Longest single JS resource | 173 [101–190] | 6450 [6449–6453] |
| Ended on `/app/settings`, no redirect | 5/5 | 5/5 |

Interpretation (measured; no before/after comparison, **no improvement is claimed**):
- **Authentication is not the slow part.** Refresh + bootstrap total 0.2 s at 150 ms RTT. On the throttled profile ~99 % of time-to-first-API-request is downloading and executing the bundle (the longest single resource is 6.4 s of the 7 s). The heavier chunk is **AppShell** (~2.2 s throttled), not Settings.
- The `query:settings:*` samples seen in the browser (`tasks`, `subscription`, `stickyPinStates`) are not issued by `routes/Settings.tsx`; they are shell-level queries labelled by whichever route is current — the same mis-attribution mechanism as the original 21 s. The 3 s window limits it; the label is still the *current* module.
- In-app navigation (pushState) between `/app/tasks`, `/app/settings`, `/app/analytics` never re-ran auth: `auth:refresh` stayed at count 1.
- The reported 21 s was **not reproduced**: even the 7 s throttled cold load is a bundle-download delay with no auth wait. A 21 s stall is consistent with a stalled *chunk request* or a DNS/edge stall (`chunk:Settings` would show it; instrumentation now records `chunk:*` duration and failures), but that is a hypothesis; production timings were not available.

**Still required (open):** the same `__bwNavPerf.summary()` capture on staging behind the real Caddy with real services and compression — see the staging plan in [`../AUTH_REMEDIATION/COOKIE_AND_SESSION_AUDIT.md`](../AUTH_REMEDIATION/COOKIE_AND_SESSION_AUDIT.md) §8 (row 12).

## Related documentation

[`AUTHENTICATION_AND_SESSION_MANAGEMENT.md`](AUTHENTICATION_AND_SESSION_MANAGEMENT.md) · [`../AUTH_REMEDIATION/COOKIE_AND_SESSION_AUDIT.md`](../AUTH_REMEDIATION/COOKIE_AND_SESSION_AUDIT.md) (staging browser plan, regression evidence) · 
[`../PERFORMANCE_REMEDIATION_STATUS.md`](../PERFORMANCE_REMEDIATION_STATUS.md) · [macOS Apple Silicon release runbook](../macos/MACOS_LINUX_APP_PACKAGING.md#1011-apple-silicon-release-runbook-workflow-path). Harness scripts (outside the repo): `~/scratch-nav-perf/`
(`e2e-nav.mjs`, `e2e-desktop.mjs`, `chunk-cold.mjs`, `mac-capture.js`). Three earlier reports were merged here; the previous `MODULE_NAVIGATION_PERFORMANCE.md` is the unabridged source (until this cleanup). §7 was merged on 2026-12-04 from `API-LAZY-LOADING-AUDIT.md`; code comments that cite that file with "D1/S3" now mean §7 (audit finding D1 / plan item S3). §8 was merged on 2026-12-30 from `docs/AUTH_REMEDIATION/SETTINGS_NAVIGATION_PERFORMANCE_REPORT.md` (inner-repo path; recover with `git show 275ae9a5:Bliss-Work/docs/AUTH_REMEDIATION/SETTINGS_NAVIGATION_PERFORMANCE_REPORT.md` from the outer repo root).

## Appendix A — Mac capture script
Paste into DevTools → Console on a signed-in window. It only clicks rail buttons, reads timings and `__bwNavPerf`, and
writes JSON to the console and clipboard. Copy kept at `~/scratch-nav-perf/mac-capture.js`; Linux harnesses:
`e2e-nav.mjs`, `e2e-desktop.mjs` in the same folder.

```js
// BlissWork module-switch capture. Paste into DevTools > Console (View > Toggle Developer Tools)
// on a signed-in BlissWork window. Drives the rail through every module for 3 rounds, times each
// click until the pane's DOM actually changes, then prints one JSON blob (also copied to the clipboard).
// Touches nothing but the rail buttons. Records no tokens, ids or content (only module names + timings).
(async () => {
  const MODULES = ["Tasks", "Mail", "Meetings", "Chats", "Channels", "Members", "Settings", "Org", "Analytics"];
  const ROUNDS = 3, BUDGET_MS = 45000, SETTLE_MS = 2500;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const rail = (label) => [...document.querySelectorAll("nav button")].find(
    (b) => b.offsetParent !== null && (b.getAttribute("aria-label") || b.title || b.textContent || "").trim() === label);
  const pane = () => document.querySelector("main");
  const busy = () => !!document.querySelector('[aria-busy="true"]:empty, [role="status"][aria-busy="true"]');
  const bar = () => !!document.querySelector('[role="progressbar"]');
  const notice = () => [...document.querySelectorAll('[role="status"]')].some((e) => /reach the server/i.test(e.textContent));
  if (!window.__bwNavPerf) throw new Error("__bwNavPerf missing: this build predates the instrumentation");
  const before = window.__bwNavPerf.entries().length;
  const rows = [];
  for (let round = 1; round <= ROUNDS; round++) {
    for (const label of MODULES) {
      const b = rail(label);
      if (!b) { rows.push({ round, label, error: "no rail button" }); continue; }
      const html0 = pane()?.innerHTML, t0 = performance.now();
      let sawBar = false, sawNotice = false;
      b.click();
      let ms = null;
      while (performance.now() - t0 < BUDGET_MS) {
        await sleep(16);
        sawBar ||= bar(); sawNotice ||= notice();
        if (pane() && pane().innerHTML !== html0 && !busy()) { ms = performance.now() - t0; break; }
      }
      rows.push({ round, label, ms: ms && Math.round(ms), timedOut: ms === null, progressBar: sawBar, unreachableNotice: sawNotice });
      await sleep(SETTLE_MS); // let that module's queries settle before the next click
    }
  }
  const ms = rows.filter((r) => r.ms != null).map((r) => r.ms).sort((a, b) => a - b);
  const q = (p) => ms.length ? ms[Math.min(ms.length - 1, Math.floor(p * ms.length))] : null;
  const out = {
    capturedAt: new Date().toISOString(),
    userAgent: navigator.userAgent,
    online: navigator.onLine,
    hardwareConcurrency: navigator.hardwareConcurrency,
    clicks: rows,
    clickToPane: { n: ms.length, p50: q(0.5), p95: q(0.95), p99: q(0.99), max: ms[ms.length - 1] ?? null },
    perfSummary: window.__bwNavPerf.summary(),
    slowOrFailed: window.__bwNavPerf.entries().slice(before).filter((e) => !e.ok || e.ms >= 1000),
  };
  const text = JSON.stringify(out, null, 1);
  try { await navigator.clipboard.writeText(text); out.copied = true; } catch { out.copied = false; }
  console.log(text);
  return out;
})();
```
