# Authentication, sessions and authorization

**Purpose.** How a person proves who they are, how that proof is kept alive and revoked, how the client and server avoid breaking it,
and where authorization and tenant isolation are enforced.
**Scope.** auth-svc, the token contract every service relies on, and the client behaviour in `packages/app` / `packages/shared` /
`apps/desktop`. The multi-phase hardening plan that produced much of this is `../AUTH_AUTHZ_REMEDIATION_PLAN.md` (kept because
code, CI and config cite it); this document is the current description. Refresh-cookie evidence, the refresh transaction guarantees and the staging browser plan are in
[`../AUTH_REMEDIATION/`](../AUTH_REMEDIATION/COOKIE_AND_SESSION_AUDIT.md) (kept because tests and code cite those files by path).
**Last verified:** 2026-11-04, against the working tree (§1.1–§1.6, §2–§4); §1.4 additions (`unavailable`, `refresh_outcome_unknown`), §1.7 and §5 were merged on 2026-12-30 from the 2026-12-08 / 2026-12-23 remediation reports — their file/identifier references were re-checked in the tree on 2026-12-30, their behavioural claims are as dated in each section and were not re-run. Items are marked **[verified]** (read in code/config/migrations today),
**[plan]** (stated by the plan, not re-verified), or **[in flux]** (uncommitted work by another session — not documented as implemented).

## 1. Current implementation

### 1.1 Tokens **[verified]**

| | Access token | Refresh token |
|---|---|---|
| Form | JWT, **EdDSA (Ed25519)**, `kid` header, public keys at `/.well-known/jwks.json` | Opaque random string; only its **SHA-256 hash** is stored (`refresh_tokens`) |
| Lifetime | **300 s** (`jwt_access_ttl_seconds`) — deliberately short because verification is stateless | **30 days** (`jwt_refresh_ttl_seconds`), rotated on every use |
| Claims | `sub` (user id), `org_id`, `roles`, `username`, `plan`, `jti`, `iss`, `iat`, `exp`; optional `memberships` (≤ 24 `{o,u}` pairs) and `sid` | — |
| Carried by | `Authorization: Bearer` header, held in memory only | Web: `refresh_token` cookie — `HttpOnly`, `SameSite=lax` (default), `Secure` (**startup refuses production without it**), path `/`. Desktop: sent in the request **body** (below) |

`memberships` and `sid` are **not authorization claims**: `memberships` lets ws-gateway mark a person online in every org they belong to;
`sid` (the refresh-token family id) lets ws-gateway tie a socket to the session that opened it. Nothing grants access on their strength.

**Why desktop uses the body.** The packaged desktop renderer loads from `file://`, so every API call is cross-site and Chromium will not send a
`SameSite=lax` cookie. `/auth/refresh` and `/auth/logout` therefore also accept the token in the JSON body; the desktop main process keeps it with
Electron `safeStorage` (`apps/desktop/src/main/session-token.ts`). `SameSite=none` was rejected on purpose: the cookie is set by login, refresh,
logout, org-switch and invite-accept alike, so it would drop the CSRF backstop for every browser user. (A comment in `session-token.ts` used to say
the access TTL is 900 s — that comment was corrected on 2026-11-05; the TTL is 300 s. 900 s was the default before the auth hardening pass.)

**Origin guard (CSRF defence in depth) [verified].** `security/origin.py` rejects, before the handler runs, requests to `/auth/login`, `/auth/refresh`,
`/auth/logout`, `/auth/orgs`, `/auth/invites/accept` whose *present* `Origin`/`Referer` is not the configured web origin or a localhost/`app://`/`file://`
origin. A request with neither header (native clients) is allowed; `null` (sandboxed `file://`) is allowed.

### 1.2 Session lifecycle

1. **Sign-in** (`/auth/login`, invite accept, org create): password check with account lockout (`lockout_minutes = 15`) and CAPTCHA; if the account has MFA
   enrolled the response is an `mfaRequired` pending token, redeemed at `/auth/mfa/challenge/verify`. A successful sign-in mints a **new token family**
   (`family_id`), an access token carrying `sid = family_id`, and a refresh token. **[verified]**
2. **Use.** Services verify the access token locally against the JWKS — no network call to auth-svc — and then check its **authorization version** (`av` claim) against Redis `authz:v:<user>` (verified 2026-11-26; see `operations/OWNER_GOVERNANCE.md` §3), so role/status/ownership changes apply immediately; there is still **no per-token revocation list**. Consequence (stated in `config.py`): logout revokes
   the refresh family but an access token issued just before it stays valid for up to 300 s. **[verified]**
3. **Refresh** (`POST /auth/refresh`): looks the token up by hash (cross-org, so with RLS bypass — §1.5), rotates it within the same family, and returns a new
   session. **[verified]**
4. **Org switch** (`/auth/orgs/{id}/switch`): same identity, a different membership; returns a session for that org (may require MFA). **[verified]**
5. **Sessions UI.** `GET /auth/sessions` lists active sessions (one per family), `DELETE /auth/sessions/{family_id}` revokes one, `POST /auth/sessions/revoke-others` revokes all the caller's others; each revocation emits
   `session.revoked`, which ws-gateway consumes to force-close that session's sockets. **[verified]**
6. **Logout** revokes the whole family; accepts the token in the body or cookie so desktop/mobile can name the session. **[verified]**
7. **Membership changes** (suspend/remove/deactivate, org pending deletion) revoke every family for that user; `/auth/refresh` re-checks membership as a backstop and
   answers `deactivated`. **[verified]**

### 1.3 Rotation, replay and reuse **[verified in `service.rotate_refresh_token`]**

- A used token is revoked and points at its successor (`rotated_to`). Presenting a **revoked or already-rotated** token is *reuse*.
- **Replay grace.** One replay is forgiven if the successor was issued ≤ **30 s** ago **and** is still the newest member of the family (`REFRESH_REPLAY_GRACE`):
  a sibling token is minted instead of revoking, and `rotated_to` is never rewritten, so the window cannot be extended by replaying again. A second replay, or any replay
  older than 30 s, **revokes the entire family** and answers `reused`.
- The revocation is committed *outside* the rejected transaction (an exception leaving `engine.begin()` would otherwise roll the revocation back and let a stolen token's
  family keep rotating).
- Rejection codes: `missing` (no credential — **not** terminal, nobody is logged out), `unknown`, `expired`, `reused`, `deactivated`. The last four are **terminal** (mirrored in
  `packages/app/src/lib/refresh.ts`).
- The grace is a safety net for honest replays (a lost response, two of the user's own clients), **not** an idempotency contract: there is no idempotency key, and the cost is that a
  genuinely stolen token replayed inside the window is honoured. Clients must not build retry logic on it.

### 1.4 Client behaviour **[verified]**

- **Single-flight.** One refresh per tab at a time (`inFlight`), serialised across tabs with a Web Lock (`tb-auth-refresh`), and a sibling tab's just-broadcast session is **adopted** over
  `BroadcastChannel` instead of rotating again. The rotating token is therefore never presented twice concurrently.
- **Circuit breaker.** After a terminal answer (`unknown`/`reused`/`expired`/`deactivated`) refresh answers `null` locally until the user signs in again (a revoked family used to produce an endless
  drip of identical 401s). Offline, refresh makes no request at all.
- **When it runs.** Proactively ~60 s before the 300 s token expires (`runtime.tsx`); reactively when an authenticated request 401s — `ApiClient` refreshes once and replays that request once;
  and for the WebSocket re-auth. A failed refresh deliberately does **not** clear the session (it is usually transient); the call sites that know the context decide.
- **Outcomes.** `refreshSessionDetailed` reports `ok | terminal | rejected | offline | ambiguous | unavailable | superseded` (`packages/app/src/lib/refresh.ts`). `offline` means *no request was sent*. `ambiguous` (connection reset, our 30 s abort, a 5xx **other than 503**,
  an unreadable 200) means the server **may have rotated the token and the client never saw it**.
- **503 is not a sign-out (rule, fixed in tree 2026-12-08, not deployed as of that date).** A 503 from `/auth/refresh` maps to `unavailable`: **never sign out, never redirect**; the session and cookie are untouched and the client retries with bounded backoff
  (3→6→12→…≤30 s; boot screen: 3 automatic retries at 3.5/7/14 s, then "Try again"; a mid-session outage shows a "temporarily unavailable" banner with *Retry now*). This is safe **by construction on the server**: the whole rotation runs in one transaction, so a 503 raised
  before COMMIT (DB unreachable, pool exhausted, any mid-transaction failure; `Retry-After: 2`) leaves the old token exactly as it was. Only the database-unavailable handler produces a 503 on this route (`services/auth-svc/app/errors.py`; Rust twin `rust-services/auth-svc/src/error.rs::db_error`).
- **`outcome_unknown` semantics.** If COMMIT itself fails or its acknowledgement is lost, the server answers **500 `refresh_outcome_unknown`** (no `Set-Cookie`, no `Retry-After`) — deliberately *not* 503 — because the rotation may be durable and the new cookie is lost with the response. The client maps it to `ambiguous`:
  no automatic replay; the user gets "Sign in again". Within the 30 s replay grace (§1.3) exactly one immediate retry with the old cookie would succeed; a second presentation or a retry after 30 s revokes the family (`reused`) — a deliberate trade-off, not a bug. Full failure-point table:
  [`../AUTH_REMEDIATION/REFRESH_TRANSACTION_SAFETY.md`](../AUTH_REMEDIATION/REFRESH_TRANSACTION_SAFETY.md). A bare 503 from Caddy with no upstream (no `X-Request-Id`, empty body) carries no information about whether auth-svc saw the request; it is also treated as retry-safe, with the grace window as the backstop.
- **Never retried.** `/auth/refresh` is not retried automatically or by a button, because replaying a rotated token is exactly what reuse detection punishes (§1.3).
- **App start (`lib/SessionBootstrap.tsx`).** The one request that gates the whole app. 0–5 s "Loading…"; after 5 s "Still connecting to the server…" (no button — the request is still in flight; its
  abort fires at 30 s). `offline` → "Try again" (safe: nothing was sent). `ambiguous` → "We couldn't confirm your session" with **only** "Sign in again" (a fresh credential check starting a new
  family). `terminal`/`rejected`/`superseded` → straight to sign-in as before. Verified in a real browser (held refresh: exactly one request in 40 s).
- **Cache isolation.** `clearCacheOnIdentityChange` empties the whole query cache whenever the signed-in user or org changes (sign-out, different user, org switch, a sibling tab's switch), because query keys
  carry no user/org id.

### 1.5 Authorization and tenant isolation

- **Roles [verified, in flux].** The token carries `roles ⊆ {org_admin, member}`. `require_org_admin` gates admin routes from the token; `require_live_admin` **re-checks the database** so a stale token cannot
  exercise admin power. An explicit **Owner** (`orgs.owner_user_id`) is **implemented and committed** (verified 2026-11-26: migrations `0026_org_owner.sql`–`0031`, `routes/rbac_policy.py`, `routes/ownership.py`); its rules are documented in [`../operations/OWNER_GOVERNANCE.md`](../operations/OWNER_GOVERNANCE.md), not here.
- **Row-level security [verified].** Every org-scoped auth-svc table has RLS enabled **and forced** (migration `0013_org_isolation.sql`); the service connects as a least-privilege role (production startup rejects a superuser).
  The org a request acts in comes from the token's `org_id` alone. The only RLS bypass is `set_bypass_rls`, used for the pre-org-context lookups that must find a token or user across orgs (refresh, logout, login).
- **Encryption.** Personal fields are encrypted with per-org envelope keys (`org_keys`); in production the KEK provider is `dev`, i.e. **KMS/Vault is not active** (see `../PERFORMANCE_REMEDIATION_STATUS.md`, Appendix A).
- **Service-to-service.** One internal secret **per callee** (`AUTH_`, `TASK_`, `MESSAGING_`, `WS_GATEWAY_`, `INTEGRATIONS_`, `STICKY_`, `BILLING_INTERNAL_TOKEN` in `.env.prod.example`); production startup requires `AUTH_INTERNAL_TOKEN`.
- **Audit.** `audit_log` is hash-chained per org (`prev_hash`/`entry_hash`, migration `0004`; `verify_audit_chain()` detects tampering). **[verified]**

### 1.6 MFA **[verified]**

TOTP enrolment (`/auth/mfa/totp/enroll/{start,confirm}`), single-use backup codes, challenge verify, disable, and an org policy "require MFA for admins" with a 14-day grace period (`mfa_grace_period_days`).
**WebAuthn/passkeys do not exist**: they were built and then removed (migration `0020_remove_webauthn.sql` drops `mfa_webauthn_credentials`); the plan still lists them as shipped, and the client DTO only knows `methods: ["totp"]`.

**Challenge and enrolment error contract (fixed in tree 2026-12-23, uncommitted, not deployed).** `routes/mfa_service.py` / `routes/mfa_challenge.py` return distinct codes instead of one generic failure: `mfa_incorrect_code`, `mfa_code_already_used` (replay counter), `mfa_session_expired`, `mfa_not_enrolled`, `mfa_locked`
(constants `MFA_*` in `mfa_service.py`; `_now()` is a test seam). During enrolment the **pending token outranks an ambient Bearer** (previously a request carrying both enrolled the Bearer's user — wrong membership got the secret while the target's challenge stayed open). `MfaPendingDTO` (`schemas_mfa.py`)
gains `joinedOrgId` so the client can continue into the org the person just joined through the ordinary org switch. TOTP: window ±1 step, last accepted step stored (`mfa_totp_last_counter`). All changes additive; no DB change. The Rust auth-svc does **not** have these error codes (not ported).

### 1.7 Invitations (verify / accept) **[fixed in tree 2026-12-23, uncommitted, not deployed]**

- `GET /auth/invites/verify` returns `valid` plus a typed `reason` when not valid: `expired | revoked | accepted | superseded | invalid` (`routes/invites_service.py`, `schemas_invites.py`). `POST /auth/invites/accept` answers an unusable invite with 400 and `error.code = invite_<reason>` (old status and message text kept for older clients).
- **Bounded idempotent replay of an accepted link:** within `INVITE_REPLAY_WINDOW` (15 min) of the first acceptance, the same link + the same credentials (password required, same lockout) replays the first outcome for an **active** membership and creates nothing (no user, role, membership or invite change); it is audited as `invite.accept_replayed`. Past the window an accepted link is just an accepted link.
- Accepting for an identity that already has MFA elsewhere returns an MFA challenge minted for the org that **owns the factor** (`invite_accepted_mfa_pending` in the audit log), not a session in the joined org — hence `joinedOrgId` above.
- Web: `packages/app/src/routes/InviteAccept.tsx` is a state machine (loading / valid / unusable(reason) / unreachable + retry) with mapped accept errors, `replace` navigation and a double-submit guard; `MfaChallenge.tsx` shows per-cause messages. Strings: `auth.json` in 9 locales; zod types in `packages/shared`.
- Known gaps: the invite page cannot name the suspended-org condition; the 409 "username vs membership" distinction is matched on message text.

## 2. Failure and recovery scenarios

| Situation | What happens | User sees |
|---|---|---|
| Access token expires mid-use | `ApiClient` 401 → one refresh → one replay of the request | nothing |
| Refresh answered `unknown/expired/reused/deactivated` | session cleared, breaker opens, toast "session expired" if signed in | sign-in |
| Offline at launch | no request sent | "You appear to be offline" + Try again |
| Connection reset / abort / 5xx other than 503 / unreadable 200 at launch | **ambiguous**: no retry | "We couldn't confirm your session" + Sign in again |
| Auth service answers 503 (DB down / pool exhausted / edge with no upstream) | **unavailable**: session and cookie kept, no redirect, bounded retries (§1.4) | "temporarily unavailable — your session is safe" + Try again; mid-session: banner + Retry now |
| `refresh_outcome_unknown` (500, COMMIT ambiguity) | **ambiguous**: no automatic replay | Sign in again |
| Auth host hangs at launch | ≤ 30 s, then ambiguous | "Still connecting…" at 5 s, then as above |
| Two tabs/windows refresh together | Web Lock + BroadcastChannel adoption | nothing |
| Sign-out in one tab | cache cleared in all via the auth channel | sign-in |
| Session revoked elsewhere | refresh answers terminal; ws-gateway closes that session's sockets | sign-in |

## 3. Security constraints (do not relax)

Never retry or replay `/auth/refresh`. Never persist the access token. Never log tokens. Never widen `SameSite`. Never decide authorization from `memberships` or `sid`.
Resolve `org_id` from the token and ownership from the database inside the transaction. Keep the access TTL short while verification stays stateless.

## 4. Known limitations and open items

- Up to 300 s of access after logout/revocation (stateless verification) — by design.
- A refresh result received after a sign-out/sign-in is dropped (`superseded`); on desktop the rotated token is then not persisted, which is harmless only because a new sign-in follows.
- Owner/RBAC changes are committed (§1.5; rules in `operations/OWNER_GOVERNANCE.md`). WebAuthn is gone (§1.6).
- Plan phases **0, 1, 4, 5, 6, 9, 10** (CI wiring, task-svc internal delete scoping, email-verify, invite rate limits and uniqueness, audit-log IP/UA/session columns, doc reconciliation) were **not individually
  re-verified** for this document; migrations `0015`/`0016` (invite supersession/uniqueness) and `0004`/`0018` (audit chain/ids) exist. Phases 2, 7 (TOTP), 8 and 11 were verified above.
- Production still depends on the host's `.env.prod` (secrets, `COOKIE_SECURE`) being correct; startup validation is the only guard.

## 5. Incident record: invite / authenticator / org-switch, 2026-12-23 (merged 2026-12-30)

**Status: fixed in the working tree, uncommitted, not deployed (as of 2026-12-23; not re-checked 2026-12-30 — Unverified).** Nothing in production was written during the investigation (reads only: audit log, users/invites/tokens metadata, service logs); no secret, token or code was selected or logged.
Subject: an invited administrator whose identity has three memberships — **A** (the only one with MFA enrolled), **S** (no MFA; trial ended 2026-12-04, no subscription → org flagged suspended) and **X** (the org they were invited to, created that day).
Reported: "Invite expired" after accepting; authenticator code "incorrect" while switching organisations; then a run of 403s in the browser console.

### 5.1 Timeline (UTC, 2026-12-23; sources: audit_log, user_tokens, service logs)

| Time | Event |
|---|---|
| 04:16:59 | invite #1 accepted → membership X created, invite `accepted`; **no session** (audit row has no `sessionId`); response was an MFA challenge minted for **A** (`invite_accepted_mfa_pending`) |
| 04:17:17 | TOTP verified, signed into **A** (not X) — `mfa_challenge_ok`; last accepted TOTP step 04:17:00 |
| later | the (now accepted) link is opened again → `GET /auth/invites/verify` 200 `valid:false` → page says "Invite expired" |
| 05:00 | admin removed/reactivated/removed the membership and re-invited (invite #2) |
| 05:14:20 | invite #2 accepted → same user row reactivated, again no session, challenge for A (never completed; superseded 05:38) |
| 05:38:14–05:43:31 | switches X → S → A. The switch to **A** returns a challenge; every `POST /auth/mfa/challenge/verify` after it is **403**; `failed_login_count` stays 0 |

The invitations were never expired (accepted 13 min after creation, TTL 72 h). Acceptance committed both times; no duplicate identity/membership/role; role `org_admin` assigned once.

### 5.2 Root causes

1. **"Invite expired" shown for a non-expired invite (confirmed).** `verify` returned only `valid:false` for accepted / revoked / replaced / unknown, and the page rendered "Invite expired" for that **and for any failed verify request** (network, 429, 5xx). Contributing: acceptance for an identity that already has MFA elsewhere signs the person into the org that owns the factor, so they went looking for the link again. Which click re-opened the link (Back / email link / reload) cannot be proven from logs — **insufficient evidence**.
2. **Authenticator "incorrect" while the code was never checked (confirmed).** `SuspendedOrgMiddleware` (auth-svc `billing/suspension.py`) allow-listed `POST /auth/orgs/{id}/switch` for admins of a suspended org but not the challenge that completes it. The web client sends its current Bearer (org **S**, suspended) with the challenge, so the middleware answered `403 ORG_SUSPENDED` **before the handler**: TOTP verification never ran, no failed-attempt counter moved, and the page printed every failure as "Incorrect code". TOTP itself is healthy (verified at 04:17:17; server clock NTP-synced UTC; window ±1 step; replay counter works). The Redis suspension flag for S was **not read directly** (no credential) — it is implied by `organization_subscriptions` plus identical `organization_suspended` rejections in telemetry/messaging/task logs at the same instants.
3. **`GET /config/client` (feature control) 403s for admins of a suspended org (confirmed)** — same middleware, not allow-listed → `featureControl:refresh_failed`. The controller degrades safely (backoff, stale defaults), but the document gates the app's kill switches / minimum version.
4. **Enrolment with both a Bearer and a pending token enrolled the Bearer's user (confirmed in code; not hit in this incident).**
5. 1 and 2 share the "multi-org identity with MFA owned by one membership" shape but are independent defects. The remaining 403s share one cause: **org S is suspended**.

### 5.3 Failure matrix

| Endpoint | Status | Rejection layer | Root cause | Fix |
|---|---|---|---|---|
| `POST /auth/mfa/challenge/verify` | 403 (repeated) | auth-svc `SuspendedOrgMiddleware` (before TOTP) | Bearer of suspended source org; path not allow-listed | allow-listed (this change) |
| `GET /config/client` | 403 | same middleware | not allow-listed | allow-listed (GET only) |
| `GET /api/v1/unread-counts`, `/api/v1/inbox` (messaging) | 403 `organization_suspended` | shared authz guard | session is in suspended org S | **none — intended enforcement**; org must renew/extend |
| `/telemetry/settings\|intervals\|beacon` | 403 `organization_suspended` | telemetry-svc guard | same | none — intended |
| Analytics projects/tasks (task-svc) | 403 `organization_suspended` | task-svc guard | same | none — intended |
| Invite verify/accept | 200 / 400 | handler | accepted link reported as expired | typed reasons, bounded replay (§1.7) |

Not weakened: the shared guard, org isolation and RBAC are untouched; exactly two (method, path) pairs were added to the auth-svc allow-list (`POST /auth/mfa/challenge/verify`, `GET /config/client`), and the tests assert neighbours (`/auth/mfa/disable`, `POST /config/client`, `GET …/verify`, `/auth/members`, `/auth/invites`) still 403. Re-checked 2026-12-30: the pairs exist in `services/auth-svc/app/billing/suspension.py` and, as **source only, uncompiled, not in prod**, in `rust-services/auth-svc/src/middleware.rs` (with a unit test).

### 5.4 Changes and tests (all additive; DB changes: none)

Python auth-svc (runs in prod): `billing/suspension.py`, `routes/invites_service.py`, `routes/invites.py`, `schemas_invites.py`, `schemas_mfa.py`, `routes/mfa_service.py`, `routes/mfa_challenge.py`. Rust auth-svc: allow-list + unit test only; Rust invite/MFA error codes **not ported**. Web: `InviteAccept.tsx`, `MfaChallenge.tsx`, shared zod types, `auth.json` × 9 locales.
API changes: verify `reason`; accept 400 `error.code`; challenge/enrol-confirm error codes; `MfaPendingDTO.joinedOrgId`.
Tests (sandbox, throw-away Postgres 17 + Redis, network-isolated): new `services/auth-svc/tests/integration/test_invite_mfa_org_switch_journey.py` (HTTP, real app, RLS, TOTP: the whole journey; **negative control** — with the allow-list line removed the journey fails with `403 ORG_SUSPENDED`, as in production); updated `tests/test_suspension_middleware.py`;
web `InviteAccept.states.test.tsx`, `MfaChallenge.errors.test.tsx` plus the existing `InviteAccept.mfa.test.tsx` (all three files exist in `packages/app/src/routes/`). The source report did not record pass/fail counts (**Unverified**); the one failure set it noted belonged to another session's untracked `tests/integration/test_account_deletion.py`.

### 5.5 Open items and owner decisions

- **Org S is suspended** (trial ended 2026-12-04). Until it is renewed/extended the admin legitimately gets 403s for anything inside S (inbox, unread counts, telemetry, tasks, analytics). Switching *out* of S now works. The web app has no screen for a suspended org's admin (no `ORG_SUSPENDED` handling) and the org switcher still offers S. **Owner decision needed.**
- Enrolment-via-pending-token from a suspended org (`/auth/mfa/totp/enroll/*`) is still blocked by the same middleware; not allow-listed because the path cannot distinguish a pending-token call from a Bearer call.
- Redis flag for S not read directly; no real-browser/E2E run was done.
- The same files carried another session's uncommitted CAPTCHA/legal/account-deletion work (`auth.py`, `captcha*`, `InviteAccept.tsx` legal notice); it was neither touched nor reverted.

### 5.6 Recovery runbook for the affected admin (no data change needed)

**Do not reset MFA** — the account, memberships and role are correct. **[AUTH]** Deploy this change (needs authorisation); the admin then signs in, enters the code for the authenticator entry that belongs to org A (if several "BlissWork" entries exist, the one enrolled on 2026-09-23), and continues. To use S, renew/extend S's subscription (owner decision).

## Related documentation

[`../AUTH_AUTHZ_REMEDIATION_PLAN.md`](../AUTH_AUTHZ_REMEDIATION_PLAN.md) · [`../AUTH_REMEDIATION/COOKIE_AND_SESSION_AUDIT.md`](../AUTH_REMEDIATION/COOKIE_AND_SESSION_AUDIT.md) (cookie contract, regression evidence, staging plan) ·
[`../AUTH_REMEDIATION/REFRESH_TRANSACTION_SAFETY.md`](../AUTH_REMEDIATION/REFRESH_TRANSACTION_SAFETY.md) · [`WS_TICKET_FINAL_DESIGN.md`](WS_TICKET_FINAL_DESIGN.md) (SEC-01, access token in WS URL) · [`FRONTEND_LOADING_AND_NAVIGATION.md`](FRONTEND_LOADING_AND_NAVIGATION.md) (request lifecycle, retries) ·
[`../SECURITY.md`](../SECURITY.md) · [`../SECURITY.md` §10 (threat model)](../SECURITY.md#10-threat-model) · [`../KEY-ROTATION.md`](../KEY-ROTATION.md)

## Former documents

Merged on 2026-12-30 (inner-repo paths; tracked at commit 275ae9a5 — recover with `git show 275ae9a5:Bliss-Work/docs/AUTH_REMEDIATION/<name>` from the outer repo root):
`INVITE_MFA_ORG_SWITCH_INCIDENT_2026-12-23.md` → §1.6 (MFA error contract), §1.7, §5. The 503-vs-sign-out rule and `refresh_outcome_unknown` semantics in §1.4 summarise `AUTH_REMEDIATION/REFRESH_TRANSACTION_SAFETY.md`, which is retained.
