# Staging browser test plan (reproducible)

Run on **staging**, behind the real Caddy over HTTPS, in Chromium, Firefox and Safari. Use a throwaway account. **Never paste cookie or token values into tickets**;
record attributes, names and booleans only. DevTools → Application → Cookies for attributes; Network for headers; Console for `__bwNavPerf.summary()`.

The same flows were executed once, automatically, in Chromium 156 against a local edge (see `FINAL_RELEASE_READINESS.md` §2). Re-running them on staging is what upgrades
that evidence from "local" to "staging".

| # | Step | Expect |
|---|---|---|
| 1 | Open a private window → `/app/settings` | one `POST /api/auth/auth/refresh`, no `Cookie` request header → `401 {"code":"missing"}`; URL becomes `/login?redirect=%2Fapp%2Fsettings`; no further refresh calls (no loop) |
| 2 | Sign in (real form) | `Set-Cookie` once; cookie `refresh_token`: **HttpOnly ✔, Secure ✔, SameSite=Lax, Path=/, no Domain (host-only), expiry ≈ 30 days**; `document.cookie` does not list it; lands on the redirect target |
| 3 | Reload on `/app/settings` | exactly one refresh (200) with the `Cookie` header present; new `Set-Cookie` (value changes — compare the first 6 characters only); no visit to `/login` |
| 4 | Navigate inside the app (tasks → settings → analytics) | no additional refresh; `__bwNavPerf.summary()` shows `auth:refresh` count 1 |
| 5 | Two tabs: open `/app/settings` in both, reload both at once, repeat 3× | both stay signed in; refresh responses all 200; no `reused` |
| 6 | **Outage drill** (staging only, with the operator's approval): make `/api/auth/*` return 503 (stop the staging auth-svc), reload `/app/settings` | boot screen "temporarily unavailable — your session is safe"; URL unchanged; cookie still present; no `/login`; after restart the page recovers by itself within ~25 s (retries at 3.5/7/14 s) or via *Try again* |
| 7 | Mid-session outage: while signed in, stop auth-svc and trigger a refresh (wait for token expiry or revoke the access token) | banner "temporarily unavailable" with *Retry now*; app stays usable; clears after restart |
| 8 | Delete the cookie in DevTools, reload | 401 `missing` → `/login?redirect=…` |
| 9 | Corrupt the cookie value, reload | 401 terminal; response clears the cookie (`Max-Age=0`, `Path=/`); `/login` |
| 10 | Sign out | `POST /auth/logout` 204; cookie removed; later deep link → `/login` |
| 11 | Org switching / second org for one identity, if the staging data has it | `orgId` in `/auth/me` matches the active org; no cross-org data after switching |
| 12 | Navigation timing: cold load of `/app/settings` ×5 (disable cache), then `copy(JSON.stringify(__bwNavPerf.summary()))` | record `auth:refresh`, `auth:bootstrap`, `auth:me`, `chunk:AppShell`, `chunk:Settings`, and `performance.getEntriesByType('navigation')[0]`; flag any single JS request > 5 s |
| 13 | Console / network hygiene | no JWT-shaped strings in console text other than the known WS-URL item (SEC-01); no `refresh_token` in any URL, body or log line |
| 14 | Response headers on a 503 | note `Server`, `X-Request-Id`, `Retry-After` — "no `X-Request-Id`, empty body" ⇒ edge origin; `service_unavailable` JSON ⇒ auth-svc DB origin |

Record for each row: browser + version, timestamp (UTC), pass/fail, request ids of any failure.

## How the local run was driven (for reproduction)

`playwright-core` + Debian `chromium` in a `node:22-bookworm-slim` container on a private docker network with: the fixed auth-svc image on a throwaway Postgres; a Node edge serving the built web bundle and proxying
`/api/auth/*` with the prefix stripped (and a toggle that returns a bare 503); origin `http://localhost:8080` so `Secure` cookies are accepted. Scripts and raw logs lived in the session scratchpad and are not part of the repository.
