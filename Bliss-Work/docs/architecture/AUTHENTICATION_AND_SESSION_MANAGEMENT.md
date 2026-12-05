# Authentication, sessions and authorization

**Purpose.** How a person proves who they are, how that proof is kept alive and revoked, how the client and server avoid breaking it,
and where authorization and tenant isolation are enforced.
**Scope.** auth-svc, the token contract every service relies on, and the client behaviour in `packages/app` / `packages/shared` /
`apps/desktop`. The multi-phase hardening plan that produced much of this is `../AUTH_AUTHZ_REMEDIATION_PLAN.md` (kept because
code, CI and config cite it); this document is the current description.
**Last verified:** 2026-11-04, against the working tree. Items are marked **[verified]** (read in code/config/migrations today),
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
- **Outcomes.** `refreshSessionDetailed` reports `ok | terminal | rejected | offline | ambiguous | superseded`. `offline` means *no request was sent*. `ambiguous` (connection reset, our 30 s abort, a 5xx,
  an unreadable 200) means the server **may have rotated the token and the client never saw it**.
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

## 2. Failure and recovery scenarios

| Situation | What happens | User sees |
|---|---|---|
| Access token expires mid-use | `ApiClient` 401 → one refresh → one replay of the request | nothing |
| Refresh answered `unknown/expired/reused/deactivated` | session cleared, breaker opens, toast "session expired" if signed in | sign-in |
| Offline at launch | no request sent | "You appear to be offline" + Try again |
| Connection reset / abort / 5xx / unreadable 200 at launch | **ambiguous**: no retry | "We couldn't confirm your session" + Sign in again |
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

## Related documentation

[`../AUTH_AUTHZ_REMEDIATION_PLAN.md`](../AUTH_AUTHZ_REMEDIATION_PLAN.md) · [`FRONTEND_LOADING_AND_NAVIGATION.md`](FRONTEND_LOADING_AND_NAVIGATION.md) (request lifecycle, retries) ·
[`../SECURITY.md`](../SECURITY.md) · [`../SECURITY.md` §10 (threat model)](../SECURITY.md#10-threat-model) · [`../KEY-ROTATION.md`](../KEY-ROTATION.md)
