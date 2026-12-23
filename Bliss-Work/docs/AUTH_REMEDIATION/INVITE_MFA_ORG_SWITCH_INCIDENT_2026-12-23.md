# Invitation / authenticator / org-switch incident — 2026-12-23

Subject: an invited administrator (Luv). Reported: "Invite expired" after accepting; authenticator code "incorrect" while
switching organisations; then a run of 403s in the browser console.

Status: **fixed in the working tree, uncommitted, not deployed.** Nothing in production was written (reads only: audit log,
users/invites/tokens metadata, service logs). No secret, token or code was selected or logged.

## What happened (evidence)

Luv's identity has three memberships: **A** (MFA enrolled, the only one), **S** (no MFA; trial ended 2026-12-04, no
subscription → org flagged suspended) and **X** (the org they were invited to, created today).

| Time (UTC) | Event | Source |
|---|---|---|
| 04:16:59 | invite #1 accepted → membership X created, invite `accepted`; **no session** (audit row has no `sessionId`); response was an MFA challenge minted for **A** | audit_log, `invite_accepted_mfa_pending`, user_tokens |
| 04:17:17 | TOTP verified, signed into **A** (not X) — `mfa_challenge_ok`; last accepted TOTP step 04:17:00 | logs, `mfa_totp_last_counter` |
| later | the (now accepted) link is opened again → `GET /auth/invites/verify` 200 `valid:false` → page says "Invite expired" | logs, `InviteAccept.tsx` |
| 05:00 | admin removed/reactivated/removed Luv's membership and re-invited (invite #2) | audit_log |
| 05:14:20 | invite #2 accepted → same user row reactivated, again no session, challenge for A (never completed; superseded 05:38) | audit_log, user_tokens |
| 05:38:14–05:43:31 | switches X → S → A. Switch to **A** returns a challenge; every `POST /auth/mfa/challenge/verify` after it is **403**; `failed_login_count` stays 0 | logs, identities |

The invitations were never expired (accepted 13 min after creation, TTL 72 h). Acceptance committed both times; no
duplicate identity/membership/role; role `org_admin` assigned once.

## Root causes

1. **Confirmed defect — "Invite expired" shown for a non-expired invite.** `verify` returned only `valid:false` for
   accepted / revoked / replaced / unknown; the page rendered "Invite expired" for that **and for any failed verify
   request** (network, 429, 5xx). Contributing: acceptance for an identity that already has MFA elsewhere signs the person
   into the org that *owns the factor*, not the org they joined, so they went looking for the link again. Exactly which
   click re-opened the link (Back / email link / reload) cannot be proven from logs — **insufficient evidence**.
2. **Confirmed defect — authenticator "incorrect" while the code was never checked.** `SuspendedOrgMiddleware`
   allow-lists `POST /auth/orgs/{id}/switch` for admins of a suspended org but not the challenge that completes it. The web
   client sends its current Bearer (org **S**, suspended) with the challenge, so the middleware answered
   `403 ORG_SUSPENDED` *before the handler*: TOTP verification was never executed, no failed-attempt counter moved, and
   the page printed every failure as "Incorrect code". TOTP itself is healthy: it verified at 04:17:17; server clock is
   NTP-synced UTC; window ±1 step; replay counter works. (Redis flag for S was not read directly — no credential; it is
   implied by `organization_subscriptions` + the same `organization_suspended` rejections in telemetry/messaging/task logs
   at the same instants as the switches.)
3. **Confirmed defect — `GET /config/client` (feature control) 403s for admins of a suspended org** (same middleware, not
   allow-listed) → `featureControl:refresh_failed`. The controller degrades safely (backoff, stale defaults), but the
   document gates the app's kill switches / minimum version.
4. **Confirmed (code, not hit by Luv) — enrollment with both a Bearer and a pending token enrolled the Bearer's
   user.** Wrong membership gets the secret while the target's challenge stays open.
5. **Common cause?** 1 and 2 share the "this is a multi-org identity with MFA owned by one membership" shape, but are
   independent defects. The 403s in (2)/(3) and the rest below share one cause: **org S is suspended**.

## Failure matrix

| Endpoint | Status | Rejection layer | Root cause | Fix |
|---|---|---|---|---|
| `POST /auth/mfa/challenge/verify` | 403 (repeated) | auth-svc `SuspendedOrgMiddleware` (before TOTP) | Bearer of suspended source org; path not allow-listed | allow-listed (this change) |
| `GET /config/client` | 403 | same middleware | not allow-listed | allow-listed (GET only) |
| `GET /api/v1/unread-counts`, `/api/v1/inbox` (messaging) | 403 `organization_suspended` | shared authz guard | session is in suspended org S | **none — intended enforcement**; org must renew/extend |
| `/telemetry/settings\|intervals\|beacon` | 403 `organization_suspended` | telemetry-svc guard | same | none — intended |
| Analytics projects/tasks (task-svc) | 403 `organization_suspended` | task-svc guard | same | none — intended |
| Invite verify/accept | 200 / 400 | handler | accepted link reported as expired | typed reasons, replay |

Not weakened: the shared guard, org isolation and RBAC are untouched; only two exact (method, path) pairs were added to the
auth-svc allow-list, and the tests assert neighbours (`/auth/mfa/disable`, `POST /config/client`, `GET …/verify`,
`/auth/members`, `/auth/invites`) still 403.

## Changes

Backend (Python auth-svc; runs in prod): `billing/suspension.py` (allow-list); `routes/invites_service.py`,
`routes/invites.py`, `schemas_invites.py` (verify `reason`; accept 400 carries `invite_<reason>`; bounded idempotent
replay of an accepted link — 15 min, password required, same lockout, creates nothing); `schemas_mfa.py` (`joinedOrgId`);
`routes/mfa_service.py`, `routes/mfa_challenge.py` (codes `mfa_incorrect_code`, `mfa_code_already_used`,
`mfa_session_expired`, `mfa_not_enrolled`, `mfa_locked`; pending token outranks ambient Bearer for enrollment; `_now()`
test seam).
Rust auth-svc (**source only, uncompiled, not in prod**): `middleware.rs` allow-list + unit test. Rust invite/MFA error
codes not ported.
Web: `InviteAccept.tsx` (state machine: loading / valid / unusable(reason) / unreachable+retry; mapped accept errors;
`replace` navigation; double-submit guard), `MfaChallenge.tsx` (per-cause messages; continue to joined org through the
ordinary org switch; double-submit guard), `shared` zod types, `auth.json` in 9 locales.
**API changes (all additive):** verify `reason`; accept 400 `error.code`; challenge/enroll-confirm error codes;
`MfaPendingDTO.joinedOrgId`. **DB changes: none.**

## Tests (sandbox, throw-away Postgres 17 + Redis, network-isolated)

* New `tests/integration/test_invite_mfa_org_switch_journey.py` (HTTP, real app, RLS, TOTP): Luv's whole journey; negative
  control — with the allow-list line removed the journey fails with `403 ORG_SUSPENDED`, as in production.
* Updated `tests/test_suspension_middleware.py`.
* Web: `InviteAccept.states.test.tsx`, `MfaChallenge.errors.test.tsx` + existing `InviteAccept.mfa.test.tsx`.
* Results: see the final summary in the session; the one pre-existing/other-session failure set is
  `tests/integration/test_account_deletion.py` (new untracked file from another session).

## Remaining limitations / owner decisions

* **Org S is suspended** (trial ended 2026-12-04). Until it is renewed/extended, Luv will legitimately get 403s for
  anything inside S (inbox, unread counts, telemetry, tasks, analytics). Switching *out* of S now works. The web app has
  no screen for a suspended org's admin (no `ORG_SUSPENDED` handling); the org switcher still offers S. Decision needed.
* The invite page cannot name the org-S-style condition; 409 username vs membership is matched on message text.
* Enrollment-via-pending-token from a suspended org (`/auth/mfa/totp/enroll/*`) is still blocked by the same middleware;
  not allow-listed because the path cannot tell a pending-token call from a Bearer call.
* Redis flag for S not read directly; a browser/E2E run in a real browser was not done.
* The other session's uncommitted CAPTCHA/legal/account-deletion work is in the same files (`auth.py`, `captcha*`,
  `InviteAccept.tsx` legal notice); I did not touch or revert it.

## Recovering Luv (no data change needed)

Luv's account, memberships and role are correct; **do not reset MFA**. Deploy this change (needs authorisation), then Luv
signs in, enters the code for the authenticator entry that belongs to org A, and continues. To use S, renew/extend S's
subscription (owner decision). If Luv has several "BlissWork" entries in the authenticator app, the one for A is the one
that was enrolled on 2026-09-23.
