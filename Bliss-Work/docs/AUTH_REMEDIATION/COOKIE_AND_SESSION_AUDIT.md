# Cookie and session audit

Evidence: source reading plus `services/auth-svc/tests/test_refresh_route_cookie_contract.py` (16 tests, all pass) and the pre-existing
`test_refresh_cookie*.py`, `test_refresh_rejection.py`, `test_origin_guard.py`, `integration/test_refresh_reuse.py` (the last needs Postgres and was **not run**).

## Cookie contract (as emitted by the real handlers, asserted by test)

| Attribute | Value | Where | Verdict |
|---|---|---|---|
| Name | `refresh_token` | `routes/cookies.py` | consistent across login, org create/switch, refresh, MFA, invite accept, logout |
| `HttpOnly` | yes | `set_refresh_cookie` | unchanged; JS cannot read it (so the client cannot know whether it exists) |
| `Secure` | `settings.cookie_secure`; `COOKIE_SECURE=true` in `.env.prod.example`; config validation lists "COOKIE_SECURE must be true behind TLS in production" | `config.py:296` | correct for prod; **off by default** for local/dev (dev/prod difference, intentional) |
| `SameSite` | `lax` (default); a test fails if it is ever `none` | `test_refresh_cookie_posture.py` | CSRF backstop kept; desktop uses the body token instead |
| `Path` | `/` | `COOKIE_PATH` | required: the public URL is `/api/auth/auth/refresh`; Caddy strips the prefix but does not rewrite `Set-Cookie`. Test proves a `/auth` cookie would not be sent |
| `Domain` | absent (host-only) | — | never shared with a sibling subdomain; but a session is invisible across the two hostnames in the two-domain topology |
| `Max-Age` | `jwt_refresh_ttl_seconds` = 2 592 000 (30 d); clear = `Max-Age=0` with the same `Path` | `config.py:32` | ok |
| Value in body | never | test | the body carries only `accessToken`, `user`, `expiresIn` |

Nothing was weakened. No cookie attribute, TTL, CSRF check or token-rotation rule was changed.

## Request path and headers

Browser → Caddy `/api/auth/*` (`handle_path`, prefix stripped) → auth-svc `:8001`. Caddy config has no `header_down`/`Set-Cookie` rewriting
(`grep -i cookie infra/caddy/Caddyfile.internal` finds only a log-redaction comment), so `Set-Cookie` and `Cookie` pass through. Requests are
same-origin, so CORS and preflight are not in play for the web app; the only cross-origin class (desktop `file://`/`app://`) uses the body token,
deliberately, because SameSite=Lax cookies are not sent cross-site. The origin guard refuses a present cross-site `Origin` with 403 before any
rotation (tested: no database call, no `Set-Cookie`). Host-level behaviour of the *running* Caddy was not inspected.

## Lifecycle matrix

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
| Two holders of one token at once | exactly one 200 and one 401 | — | tested at the route; real replay-grace/family semantics are DB-level (`test_refresh_reuse.py`, not run here) |
| Logout with/without a session | 204 either way, cookie cleared with the same Path; family revoked when a token was presented | — | tested |
| Cross-site POST | 403 before rotation | — | tested |
| Body token (desktop/mobile) | takes precedence over the cookie | — | tested |
| **503 from the auth service** | — | `unavailable` (new) | session kept, no redirect (see the root-cause report) |

## Browser-side concurrency

Per-tab single flight, cross-tab Web Locks serialization and sibling-session adoption already existed and are covered by
`refresh.test.ts` / `refresh.outcome.test.ts`. New: a burst of eight 401'd requests during an outage produces **one** refresh and no replays
(`refresh.apiclient.test.ts`). Multi-tab and account-switch behaviour was reviewed in code (`authChannel.ts`, `clearCacheOnIdentityChange`), not exercised in a browser.

## Real-browser cookie inspection (final-verification pass)

**Browser:** Chromium 156 (Debian 12), driven with playwright-core, against the **fixed auth-svc image run on a throwaway Postgres**, behind a small edge
that serves the production web bundle and applies Caddy's `handle_path /api/auth/*` prefix-strip. The origin was `http://localhost:8080`
(Chromium treats `localhost` as a secure context, so `Secure` cookies are stored and returned). **This is not the production Caddy/domain** — see limits below.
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

Browser-verified lifecycle (see `FINAL_RELEASE_READINESS.md` for the full table): signed-out deep link → `/login?redirect=%2Fapp%2Fsettings` after exactly one `401 missing` refresh (cookie jar stays empty);
sign-up sets the cookie; reload on `/app/settings` restores the session with one refresh (200) and a rotated cookie; **a bare 503 on the refresh route keeps the cookie, shows "Your session is safe and you have not been signed out", never visits `/login`, and recovers on the next retry** (cookie rotated afterwards);
a garbage cookie → `401` terminal, server clears it (jar empty) → `/login?redirect=…`; login through the real form sets the cookie; logout (204) removes it and a later deep link goes to `/login`.

**Finding (pre-existing, out of scope, not fixed):** Chromium logs `WebSocket connection to 'ws://…/ws?token=<access token>' failed` — the **short-lived access token travels in the WebSocket URL query**
(`packages/shared/src/ws-client/WsClient.ts:350`), so it appears in browser console output and proxy/access logs. This is the SEC-01 item (WS ticket) that is only partially implemented elsewhere in the tree. It is
not the refresh cookie and is not produced by the code changed here, but it contradicts "no secrets in logs" at the browser level and should be closed before treating logging hygiene as clean.

## Server-side cookie contract at the HTTP level (no browser)

`tests/test_refresh_route_cookie_contract.py` (16 tests; real routes, jar-honouring client) and `tests/integration/test_auth_http_lifecycle.py` (16 tests, real Postgres) assert the same attributes plus the lifecycle matrix above; the
Rust twin emits identical attributes (`routes/auth.rs`), covered by its Postgres test run (`auth::`, 19/19).

## What is NOT verified

* The **production** cookie as served by the real Caddy on `app.blissworknetwork.com`: a real HTTPS origin, `Secure` over TLS, the live `COOKIE_SECURE`/`WEB_ORIGIN` values. Production was not read or contacted.
* Safari/Firefox behaviour (only Chromium was run), including Safari ITP handling of a cookie set through an XHR.
* Multi-tab behaviour in a browser (reviewed in code and covered by jsdom tests; not exercised with two real tabs).
* Mobile/desktop shells (body-token path covered by HTTP tests only).
