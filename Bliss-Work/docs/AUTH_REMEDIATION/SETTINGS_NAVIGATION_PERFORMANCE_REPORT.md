# Settings navigation performance report

**No real-browser measurement exists.** There is no browser on this host and production was not touched, so no "after" number for the live app is claimed.
What follows separates what the code proves, what a reproduction proves, and what is still unknown.

## 1. What the two log lines actually say

```
[navPerf] nav:settings:firstRequest slow after 21262ms
[navPerf] nav:settings:firstData    slow after 21360ms
```

* They are **98 ms apart**: whichever query was "first" took 98 ms end to end. The backend (and any pre-flight refresh, which runs *inside* a query's
  duration, after `navPerf` has already stamped its start) was not slow when this happened.
* `firstRequest` is stamped when a non-background React-Query fetch *begins* while `activeModule === "settings"` (`queryPerf.ts` → `navPerf.queryStarted`).
  So the 21 s is the time from the rail click until **some query began** — not the time a request took.
* **The Settings route makes no request on mount.** `routes/Settings.tsx` contains no `useQuery`/`api.*` call except the user-initiated
  `submitSupportRequest`; `SettingsTheme`/`ThemeMenu` and the shell are not Settings' data. The built Settings chunk is 24 KB.

Therefore `nav:settings:firstRequest/firstData` cannot be Settings' own data. They were the first *unrelated* query (a poll, a socket-driven refetch, another
shell component) that happened to start inside the 60 s window `navPerf` allowed. This is the same artefact class as the earlier "firstRequest 469187 ms" report
(60 s staleness cut-off was the previous patch; it was too wide). **The metric was mis-defined; it does not show that Settings took 21 s to load.**

## 2. The other candidates in the brief, and their status

| Candidate | Status |
|---|---|
| Authentication refresh waiting | Excluded as the *cause of this sample*: the refresh sits inside a query's duration, and that query took 98 ms. A stale-token pre-flight does add its own round trip to the first query of a burst (once, single-flight). |
| Blocked `/auth/me` | `/auth/me` is not on the Settings path (only theme sync, once after sign-in, and MFA screens). |
| Slow backend | Not supported by the 98 ms gap. |
| Sequential requests / duplicates / retry loops | None on this route. Added: tests that a burst of N requests makes ≤ 1 refresh and no replays. |
| Route chunk stall | **Not excluded.** If the click→commit sample `nav:settings` (the shell visible) or `chunk:Settings` was also ~21 s, the chunk stalled (15 s `ROUTE_CHUNK_TIMEOUT_MS` + retry fits a 21 s total). The pasted lines contain neither, but both are logged when slow (≥ 1 s). **Ask for** `__bwNavPerf.summary()` from that session. |
| Frontend initialisation | Nothing blocking found beyond `SessionBootstrap`'s single refresh (bounded 30 s). |

## 3. Fix: attribute only what the navigation caused

`navPerf.ts`: a query that starts more than `ATTRIBUTION_WINDOW_MS` (3 s) after the module's page **committed** no longer counts as the navigation's
`firstRequest/firstData` and does not hold `settled` open. Mount-time queries start in the commit's effect phase (milliseconds); a waterfall's second query
starts within a round trip. The query's own `query:<module>:<key>` sample is unchanged. The click→commit (`nav:<m>`) and `settled` samples are unchanged.

Reproduction with the report's own numbers (40 ms commit, unrelated query at +21 222 ms taking 98 ms), deterministic fake clock:

| Rule | `nav:settings` | `firstRequest` | `firstData` | `settled` |
|---|---|---|---|---|
| Before (window disabled; verified by mutation) | 40 ms | **21 262 ms** | **21 360 ms** | 40 ms |
| After | 40 ms | *not recorded* (no request was caused) | *not recorded* | 40 ms |

This is a **model of the metric**, not a measurement of the app. It demonstrates the definition defect; it does not prove 40 ms is what users get.

## 4. Targets

The brief's targets (first request < 1 s, first data < 2 s) are **not applicable to Settings**: it has no request or data. The meaningful Settings numbers are
`nav:settings` (shell visible) and `nav:settings:settled`. First real-browser numbers are in §7 (Chromium, local edge); staging/production numbers are still outstanding.

## 5. Instrumentation added (names only; never URLs, tokens, cookies, ids)

| Sample | Definition |
|---|---|
| `auth:bootstrap` | `SessionBootstrap` mount → app allowed to render (includes peer-session wait, lock wait, refresh, and any 503 retries); FAILED if it ends unavailable |
| `auth:refresh` | the `/auth/refresh` round trip; ok = the server answered *with any status* (a 401 for a signed-out visitor is healthy), FAILED = no answer / abort |
| `auth:me` | `GET /auth/me` (theme sync) round trip |
| existing, kept | `chunk:<Name>`, `nav:<m>`, `nav:<m>:firstRequest|firstData|settled`, `query:<m>:<key>` |

Organisation context and permissions arrive **inside the session payload** (`SessionDTO.user.orgId/roles`) returned by login/refresh — there is no separate
org or permission request at startup, so no separate sample exists (it is inside `auth:refresh`). Known limitation, unchanged: `settled` fires the first time nothing
is in flight, so a waterfall reports settled between its two queries.

## 6. Request waterfall (code review, not capture)

Direct navigation / browser refresh on `/app/settings`: `SessionBootstrap` (one `POST /auth/refresh`) → `RequireAuth` → AppShell → lazy `Settings` chunk → render. The app's
`getToken` pre-flight refresh is single-flight with that call. No sequential duplicate calls were found; `refresh.apiclient.test.ts` asserts one refresh and zero doomed
401s for six concurrent requests with an expired token. Not captured in DevTools.

## 7. Real-browser measurements (final-verification pass)

**What was measured:** Chromium 156 loading the production web bundle served by a small local edge in front of the fixed auth-svc (real Postgres). Other backend services (tasks, notifications, messaging, WS)
are **absent** (404), so their queries fail and are not representative. `performance.getEntriesByType`, CDP network emulation and `__bwNavPerf.summary()` were read from the page. Cold = HTTP cache disabled, 5 runs per profile, direct load of `/app/settings` with a valid refresh cookie.
The edge serves **uncompressed** assets (1.53 MB of JS transferred in 61 files); production compression was not observed, so the slow-network row overstates production transfer time.

| Metric (ms) — median [min–max] | Loopback, no throttle | Emulated 150 ms RTT / 1.6 Mbps |
|---|---|---|
| First contentful paint | 704 [696–736] | 7068 [7044–7084] |
| DOMContentLoaded | 612 [586–626] | 7014 [6988–7021] |
| First `/api/` request issued (= after the JS has loaded and executed) | 708 [701–743] | 7055 [7033–7086] |
| `auth:refresh` (round trip) | 29 [25–64] | 165 [163–166] |
| `auth:bootstrap` (mount → app allowed to render) | 87 [82–103] | 193 [193–199] |
| `auth:me` | 153 [100–192] | 354 [351–357] |
| `chunk:AppShell` | 198 [196–272] | 2177 [2170–2184] |
| `chunk:Settings` | 7 [7–125] | 311 [278–334] |
| Longest single JS resource | 173 [101–190] | 6450 [6449–6453] |
| Ended on `/app/settings`, no redirect | 5/5 | 5/5 |

Interpretation (measured, no before/after comparison — **no improvement is claimed**):

* **Authentication is not the slow part.** Refresh + bootstrap total 0.2 s even with 150 ms RTT. On the throttled profile ~99 % of time-to-first-API-request is downloading and executing the bundle (the single longest resource is 6.4 s of the 7 s).
* `settled` and the Settings chunk are cheap (7 ms warm-ish on loopback, ~0.3 s throttled); the heavier chunk is **AppShell** (≈2.2 s throttled).
* The `query:settings:*` samples seen in the browser (`tasks`, `subscription`, `stickyPinStates`) are **not issued by `routes/Settings.tsx`** (it has no query hooks); they are shell-level queries (sticky pins, billing) labelled by whichever route is current at the time — the
  same mis-attribution mechanism that produced the original 21 s `firstRequest`. The 3 s post-commit attribution window limits it; the label is still the *current* module.
* In-app navigation (pushState) between `/app/tasks`, `/app/settings`, `/app/analytics` never re-ran auth: `auth:refresh` stayed at count 1.

**What this does and does not say about the reported 21 s:** it was **not reproduced** — even the 7 s throttled cold load is a bundle-download delay with no auth wait. A 21 s stall is consistent with a stalled *chunk request* or DNS/edge stall
(`chunk:Settings` would then show it; the instrumentation now records `chunk:*` duration and failures), but that is a hypothesis; production timings were not available.

**Still required:** run the same `__bwNavPerf.summary()` capture on staging behind the real Caddy with real services and compression.
