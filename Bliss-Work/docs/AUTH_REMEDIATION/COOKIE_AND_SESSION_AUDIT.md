# Cookie and session audit, regression evidence and staging test plan

**Audience.** Auth/web engineers, QA, and whoever runs the staging verification. **Purpose.** The refresh-cookie contract as emitted and tested, the lifecycle matrix,
what was and was not verified in a browser, the regression/test evidence for the 2026-12-08 auth 503 / navigation remediation, and the reproducible staging browser test plan.
**Path is an interface:** `services/auth-svc/tests/test_refresh_route_cookie_contract.py` cites this file by path; keep it here.
**Status (dated 2026-12-08, unchanged since): fixed in the working tree on the dev tree, verified locally only, "READY FOR STAGING" (final verdict of pass 2); not verified on staging or production.** Nothing from this work was deployed as of 2026-12-08; deployment state on 2026-12-30 was not re-checked (**Unverified**).
**Last verified 2026-12-30:** file/path/identifier references re-checked against the tree (see the corrections marked below); no test was re-run on 2026-12-30.

Related: the transaction ordering, retry-safety table and client outcomes are in [`REFRESH_TRANSACTION_SAFETY.md`](REFRESH_TRANSACTION_SAFETY.md); the token model, rotation/replay rules and the 503-vs-sign-out contract are in
[`../architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md`](../architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md); navigation timing is in [`../architecture/FRONTEND_LOADING_AND_NAVIGATION.md`](../architecture/FRONTEND_LOADING_AND_NAVIGATION.md) §8.

Evidence: source reading plus `services/auth-svc/tests/test_refresh_route_cookie_contract.py` (16 tests reported passing on 2026-12-08; the file has 13 `def test_` functions today, so the count includes parametrised cases — **Unverified**) and the pre-existing
`test_refresh_cookie*.py`, `test_refresh_rejection.py`, `test_origin_guard.py`, `integration/test_refresh_reuse.py` (the last needs Postgres and was **not run** in the first pass; see §9 for the later 20-file integration run).

## 1. Cookie contract (as emitted by the real handlers, asserted by test)

| Attribute | Value | Where | Verdict |
|---|---|---|---|
| Name | `refresh_token` | `routes/cookies.py` | consistent across login, org create/switch, refresh, MFA, invite accept, logout |
| `HttpOnly` | yes | `set_refresh_cookie` | unchanged; JS cannot read it (so the client cannot know whether it exists) |
| `Secure` | `settings.cookie_secure` (default `False`); `COOKIE_SECURE=true` in `.env.prod.example`; config validation lists "COOKIE_SECURE must be true behind TLS in production" | `config.py` (`cookie_secure`; validation a little below it — line numbers drift, grep the name) | correct for prod; **off by default** for local/dev (dev/prod difference, intentional) |
| `SameSite` | `lax` (default); a test fails if it is ever `none` | `test_refresh_cookie_posture.py` | CSRF backstop kept; desktop uses the body token instead |
| `Path` | `/` | `COOKIE_PATH` in `routes/cookies.py` | required: the public URL is `/api/auth/auth/refresh`; Caddy strips the prefix but does not rewrite `Set-Cookie`. Test proves a `/auth` cookie would not be sent |
| `Domain` | absent (host-only) | — | never shared with a sibling subdomain; but a session is invisible across the two hostnames in the two-domain topology |
| `Max-Age` | `jwt_refresh_ttl_seconds` = 2 592 000 (30 d); clear = `Max-Age=0` with the same `Path` | `config.py` (`jwt_refresh_ttl_seconds`) | ok |
| Value in body | never | test | the body carries only `accessToken`, `user`, `expiresIn` |

Nothing was weakened. No cookie attribute, TTL, CSRF check or token-rotation rule was changed by this work.

## 2. Request path and headers

Browser → Caddy `/api/auth/*` (`handle_path`, prefix stripped) → auth-svc `:8001`. Caddy config has no `header_down`/`Set-Cookie` rewriting
(`grep -i cookie infra/caddy/Caddyfile.internal` finds only a log-redaction comment), so `Set-Cookie` and `Cookie` pass through. Requests are
same-origin, so CORS and preflight are not in play for the web app; the only cross-origin class (desktop `file://`/`app://`) uses the body token,
deliberately, because SameSite=Lax cookies are not sent cross-site. The origin guard refuses a present cross-site `Origin` with 403 before any
rotation (tested: no database call, no `Set-Cookie`). Host-level behaviour of the *running* Caddy was not inspected.

## 3. Lifecycle matrix

| Case | Server answer (tested) | Client outcome | Result |
|---|---|---|---|
| Login | session + rotated cookie | — | cookie set with all attributes |
| Refresh, valid cookie | 200, **new** token in `Set-Cookie`, old one not echoed | `ok` | jar test: the next refresh carries the new value (T0→T1→T2) |
| Refresh, no cookie | 401 `missing`, no `Set-Cookie`, DB untouched | `rejected` | signed-out, not logged-out-by-force |
| Invalid token | 401 `unknown`, cookie cleared (`Max-Age=0`, `Path=/`) | `terminal` | session ends, jar drops the cookie |
| Expired | 401 `expired`, cleared | `terminal` | same |
| Revoked / reuse | 401 `reused`, cleared (family revoked in the DB layer) | `terminal` | same |
| Deactivated member | 401 `deactivated`, cleared | `terminal` | same |
| Stale holder replays an old token | 401 `reused` | `terminal` | tested |
| Two holders of one token at once | exactly one 200 and one 401 | — | tested at the route; real replay-grace/family semantics are DB-level (`test_refresh_reuse.py`) |
| Logout with/without a session | 204 either way, cookie cleared with the same Path; family revoked when a token was presented | — | tested |
| Cross-site POST | 403 before rotation | — | tested |
| Body token (desktop/mobile) | takes precedence over the cookie | — | tested |
| **503 from the auth service** | — | `unavailable` (new) | session kept, no redirect (rule in the architecture doc §1.4; retry-safety in `REFRESH_TRANSACTION_SAFETY.md`) |

## 4. Browser-side concurrency

Per-tab single flight, cross-tab Web Locks serialization and sibling-session adoption already existed and are covered by
`refresh.test.ts` / `refresh.outcome.test.ts`. New: a burst of eight 401'd requests during an outage produces **one** refresh and no replays
(`refresh.apiclient.test.ts`). Multi-tab and account-switch behaviour was reviewed in code (`authChannel.ts`, `clearCacheOnIdentityChange`), not exercised in a browser in the first pass (two-tab ×3 runs were done in the final pass, §9).

## 5. Real-browser cookie inspection (final-verification pass, 2026-12-08)

**Browser:** Chromium 156 (Debian 12), driven with playwright-core, against the **fixed auth-svc image run on a throwaway Postgres**, behind a small edge
that serves the production web bundle and applies Caddy's `handle_path /api/auth/*` prefix-strip. The origin was `http://localhost:8080`
(Chromium treats `localhost` as a secure context, so `Secure` cookies are stored and returned). **This is not the production Caddy/domain** — see §7.
Cookie *values* were never printed: attributes, names and an 8-hex-digit hash fingerprint (to prove rotation) only.

| Attribute | Observed in Chromium's cookie jar | Matches contract? |
|---|---|---|
| Name | `refresh_token` (the only auth cookie) | yes |
| HttpOnly | **true** (`document.cookie` does not contain it) | yes |
| Secure | **true** | yes |
| SameSite | **Lax** | yes |
| Path | **/** | yes (required: public URL is `/api/auth/auth/refresh`) |
| Domain | host-only (`localhost`; no `Domain=` attribute was sent) | yes |
| Expiry | 30 days | yes (`Max-Age=2592000`) |
| Sent on requests | `Cookie: refresh_token` present on every `/api/auth/*` call after sign-in; absent before sign-in and after logout/clear | yes |
| Rotation | fingerprint changed on every refresh (reload, outage recovery, login) | yes |

Server-side `Set-Cookie` as seen by the edge (values redacted): `refresh_token=<redacted>; HttpOnly; Max-Age=2592000; Path=/; SameSite=lax; Secure`; clear = `…; expires=…; Max-Age=0; Path=/; SameSite=lax`.
No cookie attribute was changed in this work (no defect was demonstrated).

Browser-verified lifecycle: signed-out deep link → `/login?redirect=%2Fapp%2Fsettings` after exactly one `401 missing` refresh (cookie jar stays empty);
sign-up sets the cookie; reload on `/app/settings` restores the session with one refresh (200) and a rotated cookie; **a bare 503 on the refresh route keeps the cookie, shows "Your session is safe and you have not been signed out", never visits `/login`, and recovers on the next retry** (cookie rotated afterwards);
a garbage cookie → `401` terminal, server clears it (jar empty) → `/login?redirect=…`; login through the real form sets the cookie; logout (204) removes it and a later deep link goes to `/login`.
(The full browser lifecycle table lived in `FINAL_RELEASE_READINESS.md` §2, which is **not in the tree and was never committed** — the list above is the surviving record.)

**Open finding (pre-existing, out of scope, not fixed): access token in the WebSocket URL.** Chromium logs `WebSocket connection to 'ws://…/ws?token=<access token>' failed` — the **short-lived access token travels in the WebSocket URL query**
(`packages/shared/src/ws-client/WsClient.ts`, `?token=` at line 371 on 2026-12-30; was cited as line 350), so it appears in browser console output and proxy/access logs. This is SEC-01 (WS ticket); its design and partial implementation status are in
[`../architecture/WS_TICKET_FINAL_DESIGN.md`](../architecture/WS_TICKET_FINAL_DESIGN.md) (client **not started** as of that document's 2026-12-04 status; re-checked 2026-12-30: `WsClient.ts` still builds `?token=`). It is not the refresh cookie and is not produced by the code changed here,
but it contradicts "no secrets in logs" at the browser level and should be closed before treating logging hygiene as clean.

## 6. Server-side cookie contract at the HTTP level (no browser)

`tests/test_refresh_route_cookie_contract.py` (real routes, jar-honouring client) and `tests/integration/test_auth_http_lifecycle.py` (16 tests, real Postgres) assert the same attributes plus the lifecycle matrix above; the
Rust twin emits identical attributes (`rust-services/auth-svc/src/routes/auth.rs`), covered by its Postgres test run (`auth::`, 19/19 on 2026-12-08).

## 7. What is NOT verified (as of 2026-12-08)

* The **production** cookie as served by the real Caddy on `app.blissworknetwork.com`: a real HTTPS origin, `Secure` over TLS, the live `COOKIE_SECURE`/`WEB_ORIGIN` values. Production was not read or contacted.
* Safari/Firefox behaviour (only Chromium was run), including Safari ITP handling of a cookie set through an XHR.
* Multi-tab behaviour with real tabs beyond the final-pass 2-tab ×3 run; mobile/desktop shells (body-token path covered by HTTP tests only).
* Not proven by anything in this set: production, real Caddy/TLS, Rust DB-outage over real Postgres, and the **root cause of the reported production 503** (self-JWKS dependency and 500-for-outage were fixed; the reported 503's cause remains **unproven**).

## 8. Staging browser test plan (reproducible)

Run on **staging**, behind the real Caddy over HTTPS, in Chromium, Firefox and Safari. Use a throwaway account. **Never paste cookie or token values into tickets**;
record attributes, names and booleans only. DevTools → Application → Cookies for attributes; Network for headers; Console for `__bwNavPerf.summary()`.
The same flows were executed once, automatically, in Chromium 156 against a local edge (§5). Re-running them on staging is what upgrades that evidence from "local" to "staging". **Status: not run on staging (open).**

| # | Step | Expect |
|---|---|---|
| 1 | Open a private window → `/app/settings` | one `POST /api/auth/auth/refresh`, no `Cookie` request header → `401 {"code":"missing"}`; URL becomes `/login?redirect=%2Fapp%2Fsettings`; no further refresh calls (no loop) |
| 2 | Sign in (real form) | `Set-Cookie` once; cookie `refresh_token`: **HttpOnly ✔, Secure ✔, SameSite=Lax, Path=/, no Domain (host-only), expiry ≈ 30 days**; `document.cookie` does not list it; lands on the redirect target |
| 3 | Reload on `/app/settings` | exactly one refresh (200) with the `Cookie` header present; new `Set-Cookie` (value changes — compare the first 6 characters only); no visit to `/login` |
| 4 | Navigate inside the app (tasks → settings → analytics) | no additional refresh; `__bwNavPerf.summary()` shows `auth:refresh` count 1 |
| 5 | Two tabs: open `/app/settings` in both, reload both at once, repeat 3× | both stay signed in; refresh responses all 200; no `reused` |
| 6 | **Outage drill** (staging only, with the operator's approval) **[AUTH]**: make `/api/auth/*` return 503 (stop the staging auth-svc), reload `/app/settings` | boot screen "temporarily unavailable — your session is safe"; URL unchanged; cookie still present; no `/login`; after restart the page recovers by itself within ~25 s (retries at 3.5/7/14 s) or via *Try again* |
| 7 | Mid-session outage **[AUTH]**: while signed in, stop auth-svc and trigger a refresh (wait for token expiry or revoke the access token) | banner "temporarily unavailable" with *Retry now*; app stays usable; clears after restart |
| 8 | Delete the cookie in DevTools, reload | 401 `missing` → `/login?redirect=…` |
| 9 | Corrupt the cookie value, reload | 401 terminal; response clears the cookie (`Max-Age=0`, `Path=/`); `/login` |
| 10 | Sign out | `POST /auth/logout` 204; cookie removed; later deep link → `/login` |
| 11 | Org switching / second org for one identity, if the staging data has it | `orgId` in `/auth/me` matches the active org; no cross-org data after switching |
| 12 | Navigation timing: cold load of `/app/settings` ×5 (disable cache), then `copy(JSON.stringify(__bwNavPerf.summary()))` | record `auth:refresh`, `auth:bootstrap`, `auth:me`, `chunk:AppShell`, `chunk:Settings`, and `performance.getEntriesByType('navigation')[0]`; flag any single JS request > 5 s |
| 13 | Console / network hygiene | no JWT-shaped strings in console text other than the known WS-URL item (SEC-01, §5); no `refresh_token` in any URL, body or log line |
| 14 | Response headers on a 503 | note `Server`, `X-Request-Id`, `Retry-After` — "no `X-Request-Id`, empty body" ⇒ edge origin; `service_unavailable` JSON ⇒ auth-svc DB origin |

Record for each row: browser + version, timestamp (UTC), pass/fail, request ids of any failure.

**How the local run was driven (for reproduction).** `playwright-core` + Debian `chromium` in a `node:22-bookworm-slim` container on a private docker network with: the fixed auth-svc image on a throwaway Postgres; a Node edge serving the built web bundle and proxying
`/api/auth/*` with the prefix stripped (and a toggle that returns a bare 503); origin `http://localhost:8080` so `Secure` cookies are accepted. Scripts and raw logs lived in the session scratchpad and are **not part of the repository** (not recoverable).

## 9. Regression and test evidence (2026-12-08, dev tree)

Two passes. **Pass 2 (final verification) supersedes pass 1** where they differ. Backend tests ran in throwaway containers from the already-built `task-board/auth-svc` image (source mounted read-only; private docker network; throwaway Postgres 17 + Redis 7).
No production network, volume or service was touched. Test-environment deviations were listed in `FINAL_RELEASE_READINESS.md` §3 (**file absent from the tree; not recoverable**).

### 9.1 Pass 2 results

| Check | Command (abridged) | Result |
|---|---|---|
| App unit tests | `npx vitest run` in `packages/app` | **3085 / 3086 pass; 268 / 269 files** |
| …the 1 failure | `noOfficeReaders` "real repository is clean" | **Environmental.** Fails only because of another session's *untracked* probe `docs/security/npm-remediation/final/probes/exceljs-zip.cjs`; `scripts/check-no-office-readers.mjs` is OK on a clean `git archive HEAD` export. Not excluded, not fixed (not ours). |
| …the earlier 2nd failure | `CreateTaskDialog.minDate` (`expected 16 to be 15`) | **Not reproduced**: passes in the full run and alone under UTC, Asia/Kolkata, Pacific/Kiritimati, America/Los_Angeles; file has no diff. Its assertion checks that its own `TZ` switch took effect ⇒ environment-dependent flake, pre-existing. |
| Typecheck | `tsc --noEmit` in `packages/app`, `apps/web`, `apps/desktop`, `apps/mobile`, `packages/shared` | all exit 0 |
| ESLint | `eslint` on the 12 TS/TSX files touched/added by this work | exit 0, no findings. Whole-repo `eslint .` not run. |
| Production build | `vite build --configLoader runner` (placeholder `VITE_*`, output outside the tree; `node_modules/.vite-temp` is root-owned, hence the loader flag) | built in ~24 s; bundle used in the browser tests |
| auth-svc unit | `pytest --ignore=tests/integration` (repo mounted read-only) | **963 passed, 0 failed** (includes the 24 key/JWKS/rotation tests and the 16 cookie-contract tests; the 2 `test_backup_verification` and `test_super_admin_*` items that failed in pass 1 only because of unmounted paths now run and pass) |
| auth-svc integration (real Postgres) | 20 refresh/auth/JWKS/errors-related files under `tests/integration` | **385 passed, 0 failed**, after the final code change |
| `test_auth_http_lifecycle.py` | auth success, missing cookie, expired, revoked, unknown, replay grace, concurrent refresh, org context, profile, DB failure **before** commit (503, DB unchanged, same cookie succeeds on retry), applied-but-unacked COMMIT (500 `refresh_outcome_unknown`), client timeout + late retry, DB severed + recovery, pool exhaustion + recovery | **16 / 16** |
| Whole `tests/integration` directory | one earlier run | all passed except 5 setup errors from the missing `testcontainers` package in the container; the 2 admin-test files that need it re-ran green (8/8) with a DB-only stand-in. A second whole-directory run was abandoned (re-applies all migrations per test; host shared with another session's load test). Directory-wide status after the very last edit is therefore **by the 20-file subset**, not the whole set. |
| Rust unit | `tools/dev/cargo.sh test -p auth-svc` | 174 passed, 0 failed, 1 ignored (126 Postgres tests are `#[ignore]` there) |
| Rust Postgres | `auth-svc/tests/run-postgres-tests.sh auth::` | 19 / 19 passed |
| Frontend flow | `authFlow.routes.test.tsx` | 6 / 6 (real `SessionBootstrap` + `RequireAuth` + `refresh`, `fetch` stubbed) |
| Real browser | Chromium 156, 10 scenarios + 2-tab ×3 + 10 cold loads | scenario table not recoverable (`FINAL_RELEASE_READINESS.md` §2 absent); summarised in §5 above and in `FRONTEND_LOADING_AND_NAVIGATION.md` §8.5 |

Test-code defects found and fixed while writing the new tests (not product defects): commit-failure injection initially patched `AsyncTransaction.commit`, which `engine.begin()` does not call (fixed to the sync `RootTransaction._do_commit`);
a TCP-forwarder helper deadlocked on `wait_closed()` under Python 3.13 (fixed ordering); one browser-script bug (Playwright `waitForFunction` is blocked by the app's CSP) fixed by polling.

### 9.2 Pass 1 (history; superseded where it differs)

Backend tests ran in a throwaway container with no Postgres/Kafka/Redis. Results: app unit **3078 / 3080 pass (266 / 268 files)** — the 2 failures were `CreateTaskDialog.minDate` and `noOfficeReaders` (both unrelated, neither fixed); typecheck clean on `packages/app`, `apps/web`, `apps/desktop`, `apps/mobile`;
`eslint packages/app/src/lib packages/app/src/features/ConnectionNotice.tsx` exit 0; production build ~25 s; new backend tests `test_db_unavailable_and_local_jwks.py` + `test_refresh_route_cookie_contract.py` 16 + 16 pass; full non-integration pytest all pass except 2 `test_backup_verification` tests reading unmounted `/scripts/*`; `tests/integration` **not run**.
**Mutation check:** breaking `503→unavailable` in `refresh.ts` failed 6 tests; reverting `ATTRIBUTION_WINDOW_MS` failed 1; both restored — the tests do bite.

Coverage against the brief's list (pass 1): **Authentication** — login cookie attributes asserted on the shared setter and on refresh/logout through real routes; refresh valid / no cookie / expired / revoked-reuse / invalid; rotation T0→T1→T2; concurrent refresh (server: one wins; client: single flight); logout clearing.
**API failures** — auth 503; DB unavailable (→ 503 envelope); gateway timeout 504; network failure; malformed response (local 502, no fake data); recovery after outage (`refresh.apiclient.test.ts`, `refresh.outcome.test.ts`).
**Frontend** — authenticated init; unauthenticated init (401 `missing` → app/gate, one request); temporary outage stays on `/app/settings` with the session untouched; no redirect loop / infinite refresh (bounded 3 probes / 3 bootstrap retries, asserted over 10 simulated minutes); no duplicate refresh (8-request burst → 1); direct navigation/refresh on Settings (jsdom, not a browser).
**Not tested in pass 1:** organisation switching and the sign-out confirmation flow (no changes made there), multi-tab behaviour in a real browser. **Performance:** no baseline-vs-after measurement of the real app exists (see `FRONTEND_LOADING_AND_NAVIGATION.md` §8).

Acceptance criteria state at pass 1 (kept for the open items): 1 login creates the correct cookie — server contract tested, not in a browser (browser-verified in pass 2, §5); 2 browser sends the cookie — cookie-jar client incl. Path/Secure (browser-verified in pass 2); 3 refresh works with valid sessions — route level (DB-level run in pass 2);
4 missing cookies handled ✔; 5 **503 does not sign users out** ✔ (client, tested); 6 `/auth/me` reliable — **partly**: self-JWKS dependency and 500-for-outage fixed; the reported 503's cause is **unproven**; 7 no redirect loops ✔; 8 Settings navigation no longer waits unnecessarily — the 21 s is explained as a mis-attributed metric, a real chunk stall is not excluded;
9 no duplicate refreshes ✔; 10 relevant tests pass ✔ (2 unrelated pre-existing failures disclosed); 11 existing functionality intact per suites; 12 documented; 13 nothing deployed ✔.

### 9.3 Verdicts and open items

- **Pass 1 verdict (superseded): PARTIALLY COMPLETE.** It required: a real-browser cookie walk, the Postgres integration suites, the original 503 headers/timestamp and `__bwNavPerf.summary()`, native-speaker review of the 8 hand-written translations, and owner decisions (shared-JWKS stale-while-error, `pool_timeout`, the optional "no session" hint).
- **Final verdict (pass 2, 2026-12-08): READY FOR STAGING.** Items 1–3 (browser walk, integration suites, local capture) were done against a local non-production stack. **Still open and not blocking staging:** (4) native-speaker translation review; (5) owner decisions above. **Not proven:** production, real Caddy/TLS, Safari/Firefox, Rust DB-outage over real Postgres, root cause of the reported incident.

## Former documents

Merged here on 2026-12-30 (inner-repo paths `Bliss-Work/docs/AUTH_REMEDIATION/…`; all were tracked at commit 275ae9a5, recover with `git show 275ae9a5:Bliss-Work/docs/AUTH_REMEDIATION/<name>` from the outer repo root):
`STAGING_BROWSER_TEST_PLAN.md` (→ §8), `REGRESSION_TEST_REPORT.md` (→ §9). `SETTINGS_NAVIGATION_PERFORMANCE_REPORT.md` → `FRONTEND_LOADING_AND_NAVIGATION.md` §8. `INVITE_MFA_ORG_SWITCH_INCIDENT_2026-12-23.md` → `AUTHENTICATION_AND_SESSION_MANAGEMENT.md` §1.7 and §5.
Referenced by these documents but **absent from the tree and from every commit and backup** (never committed): `FINAL_RELEASE_READINESS.md`, `API_503_ROOT_CAUSE_REPORT.md` (still cited by comments in `services/auth-svc/tests/test_db_unavailable_and_local_jwks.py` and `test_local_jwks_rotation.py`).
