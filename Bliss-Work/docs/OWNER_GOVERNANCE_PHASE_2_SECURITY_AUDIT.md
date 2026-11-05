# Owner Governance — Phase 2 Security Audit

Date: 2026-11-04 · Scope: auth-svc Owner/RBAC work from Phase 1 (migration 0026, `rbac_policy.py`, `ownership*.py`, web/mobile UI) and every other writer or consumer of org roles.
Method: **static analysis only**, per the phase restrictions. No migration, test, container, or database was executed; no source was changed. Every statement below is from reading code at the current working tree unless marked *(not reproduced)*. Where I say "confirmed" I mean "the code, as read, does this" — not "I observed it run".

## 0. Corrections to the Phase 1 report

Three statements I made earlier were wrong or overstated. They affect the risk picture:

1. **"Up to an hour" stale-token window is wrong.** `.env`, `.env.prod` and `.env.prod.example` all set `JWT_ACCESS_TTL_SECONDS=300`, and `config.py:31` defaults to 300. The "an hour" wording comes from a stale docstring (`org_lifecycle.py:91-93`) which I repeated. The effective window is **~5 minutes** (assuming the deployed containers use the checked-in env; I did not inspect running containers).
2. **"Idempotent replay" is only partly true** (F-07).
3. **The concurrency test is weaker than I implied.** In my mutation run, removing both locks was caught by only one of the concurrency tests (`..._identical_requests_apply_once`); `..._different_successors_only_one_wins` still passed. I did not mention that. See §13.

## 1. Executive summary

**Verdict: NO-GO for production as it stands** (criteria in §16). The application-layer protections are real and consistently applied on the paths I found: no route in auth-svc lets a non-Owner demote, suspend, remove or transfer the Owner, and no non-Owner can self-modify. But:

- **P1 — org deletion bypasses Owner governance outright** (F-01). Any admin can schedule the whole org for destruction; doing so signs everyone out and blocks *everyone's* login, including the Owner's, so the Owner's window to cancel is the remaining life of an already-issued 5-minute access token.
- **P1 — the database does not guarantee the Owner invariant** (F-02). The trigger guards only `UPDATE OF owner_user_id`. Nothing stops `user_roles`/`users` changes from leaving the Owner demoted, suspended, removed or deleted.
- **P1 (decision) — migration 0026 chooses owners automatically** (F-03) with a rule that can pick the wrong person; no preview has been run. A read-only preview query is in §5.
- Several P2s: any admin can sign the Owner out device-by-device (F-04); the "live" admin check ignores user status (F-05); other services trust role claims for 5 minutes and sockets aren't closed (F-06); idempotency gap (F-07); failure-audit gaps and a mutable audit log (F-08).

None of the P1s is a bug in the transfer workflow itself; the workflow is sound. The gaps are around it.

## 2. Verified architecture

| Concept | Where it actually lives |
|---|---|
| Roles | `roles` table seeded `org_admin`, `member` (`0001_init.sql`); grants in `user_roles(user_id, role_id, org_id)`, PK `(user_id, role_id)`. `Role = Literal["org_admin","member"]` (`schemas_core.py:9`). |
| Owner | One nullable column `orgs.owner_user_id uuid` (`0026_org_owner.sql:15`). No FK, no index, no NOT NULL. `created_by` is separate history. |
| Org creation | Only writer of `orgs` rows: `routes/auth.py:118` (sets `owner_user_id = created_by`). |
| Authn | EdDSA JWT verified against JWKS (`auth_dep.py`); `get_principal` → `Principal(roles from claim)`. Access TTL 300 s. |
| Authz | `require_org_admin` (claim only, `auth_dep.py:152`) → coarse; `require_live_admin` (DB, `members_service.py:105`) on mutating endpoints. |
| Policy | `rbac_policy.assert_member_mutation_allowed` (`rbac_policy.py:49`), called inside the locked tx of `change_role_tx` (:226), `set_status_tx` (:343); `leave_org_tx` (:397) has its own owner check. |
| Transfer | `ownership.py` (route, billing, failure audit) + `ownership_service.py` (tx). |
| Locks | per-org advisory `org_admins:{org}` (`_lock_org_admins`), per-identity advisory (leave), `orgs … FOR UPDATE` (transfer only), per-org audit-chain advisory (`write_audit`). Order: identity → org_admins → orgs row → audit. |
| Migrations | `db.py`: **one transaction for all pending files**, under a global advisory lock, `app.bypass_rls` on for the transaction (`db.py:107-170`). So a boot-time migration is all-or-nothing. |
| Audit | `audit_log` per-org SHA-256 hash chain (`service.write_audit`). Tamper-*evident* only (see F-08). |
| Sessions | Refresh tokens in `refresh_tokens` (revocable). Access tokens carry `roles`, not revocable; `/auth/refresh` → `rotate_refresh_token` → `build_session` re-reads roles from the DB. |

**Who can write the sensitive state** (searched all services, scripts, jobs):

| State | Writers |
|---|---|
| `orgs.owner_user_id` | `auth.py:118` (INSERT), `ownership_service.py:176` (UPDATE), migration 0026 backfill. Nothing else. |
| `user_roles` | `auth.py:171` (founder), `invites_service.py:414` (accept), `members_service.py:262-266` (role change), `:316,334` (`_apply_status` remove/reactivate), `ownership_service.py:125-127`, `jobs/purge_orgs.py:77` (purge), **`scripts/wipe.sql:27`** (ops, hard-coded dev DB). |
| `users.status` | `members_service.py:304` (`_apply_status`, used by suspend/remove/reactivate/leave); `invites_service.py:349` (reactivates a *removed* row); `jobs/purge_orgs.py:82` (DELETE). |
| Org deletion | `org_lifecycle.py:132,212` (request/cancel, any live admin), `purge_orgs.py:167`. |
| Other DBs | No other service writes authdb. The super-admin panel (`admin/*`) only reads these tables. `internal.py` has no role/owner mutation. |

## 3. Ownership integrity assessment (§2.1 of the brief)

| Invariant | Guaranteed by | Verdict |
|---|---|---|
| At most one Owner | single column | **DB-guaranteed** |
| Org has exactly one Owner | nothing: column nullable, backfill leaves admin-less orgs NULL, trigger forbids *clearing* but not *never setting*; no auto-assignment when such an org later gets an admin | **Not guaranteed** (app treats NULL as "no owner rules") |
| Owner is an active org member | trigger, **only at the moment `owner_user_id` is written** | Not guaranteed afterwards |
| Owner has `org_admin` | same | Not guaranteed afterwards |
| Owner cannot be demoted / suspended / removed | app policy on 4 paths, serialized by the org lock | **App-guaranteed, not DB-guaranteed** |
| Owner row cannot be deleted | nothing (no FK, no trigger on `users`) | Not guaranteed |
| Ownership moves only by transfer | app + trigger on the column | App + DB (for the column) |

## 4. Database trigger assessment (§2.2–2.3)

`orgs_owner_guard` (`0026:81`): `BEFORE UPDATE OF owner_user_id ON orgs FOR EACH ROW`.

- **Coverage.** UPDATE of that one column only. No INSERT trigger (org creation intentionally sets the owner before the user row exists, so an INSERT can name *any* uuid). No trigger on `user_roles`, `users`, or on DELETE of `orgs`. The migration directory contains no other trigger (`grep -il trigger` → only 0026).
- **Direct-mutation attacks — all succeed at the DB level (by reading; not executed):**
  - `DELETE FROM user_roles WHERE user_id = <owner>` or flipping the owner's role to `member` → no trigger fires; `owner_user_id` now names a non-admin.
  - `UPDATE users SET status='suspended'|'removed'` or `DELETE FROM users` for the owner → no trigger; owner dangling. (`purge_orgs` does exactly this at org scale; harmless there, but it shows nothing prevents it.)
  - `UPDATE orgs SET owner_user_id = <eligible admin>` is the *only* thing the trigger validates, and it works as intended (I verified that earlier on a scratch DB in Phase 1).
- **TOCTOU at DB level.** The trigger's `EXISTS` check runs at READ COMMITTED with no row locks (`FOR SHARE`) on `users`/`user_roles`. A non-app writer demoting the successor in a concurrent transaction can commit after the check. App paths are safe only because they all hold the org advisory lock.
- **Bypass.** The service role *owns* the tables (comment in `0003_rls.sql`), so it can `ALTER TABLE … DISABLE TRIGGER`, and `session_replication_role = replica` skips triggers. Migrations re-run `DROP TRIGGER IF EXISTS … CREATE TRIGGER` on checksum change (`db.py`), which briefly removes the guard.
- **RLS interaction.** The function is `SECURITY INVOKER`, so its reads of `users`/`user_roles` obey the caller's RLS context. With neither `app.org_id` nor `app.bypass_rls` set, the `EXISTS` sees nothing and the trigger **fails closed** (refuses valid updates) — safe, but an operator running a manual fix without setting the GUC will be confused.
- **Ordering / deferral.** One trigger, immediate (not deferred). No ordering concerns. The transfer works because it promotes the successor first in the same transaction.
- **Deadlocks.** By inspection: transfer takes advisory(org_admins) → `orgs` row → `user_roles`/`refresh_tokens` rows → audit advisory. `request_delete` takes `orgs` row → bulk `refresh_tokens` → audit advisory (no org_admins lock). Both order `orgs` row before `refresh_tokens` before audit, and two transfers are serialized by the advisory lock, so I found no cycle. `purge_one` uses `FOR UPDATE SKIP LOCKED` on the org row, so it skips instead of waiting. *Not proven; not stress-tested.*

**Concrete scenarios** (all need SQL-level access or a code path I did not find): (a) an ops script or hotfix runs `DELETE FROM user_roles WHERE user_id = :owner` → org keeps an Owner who cannot act (`require_live_admin` fails) and no one else may touch them → no in-product recovery (F-09). (b) During a rolling deploy an *old* replica serves `PATCH /members/{owner}/role` → demotes the Owner (F-10).

## 5. Migration 0026 assessment

- **Atomicity.** Safe: the whole boot's migrations are one transaction (`db.py`), taken under the global advisory lock, so two pods can't race and a failure rolls back everything pending, including 0026. Idempotent: `ADD COLUMN IF NOT EXISTS`, `WHERE owner_user_id IS NULL`, `CREATE OR REPLACE`, `DROP TRIGGER IF EXISTS`.
- **RLS.** `app.bypass_rls` is on for the migration transaction, so the backfill sees all orgs. Correct.
- **Backfill rule** (`:23-41`): active user with an `org_admin` row; prefer `created_by`, then oldest `users.created_at`, then lowest id. Cases:
  - Founder still an active admin → founder. Good.
  - Founder removed/suspended/demoted, other admins exist → **oldest active admin**. This is a *guess*. The oldest admin is plausibly an early employee, a contractor, or an automation account — not necessarily the person who should own the org. This is the only part that needs a human.
  - `created_by` NULL (any org not created by `auth.py:118`) → pure age ordering.
  - No active admin → NULL, silently. Those orgs get **no** owner protections and nothing assigns one later.
  - Orgs already `deleted_at`/pending deletion are backfilled too (harmless, noisy).
  - The join does not require `ur.org_id = u.org_id`; a mismatched `user_roles.org_id` row would still qualify the user. I found no code that creates one, but nothing prevents it.
  - Suspended/removed users are excluded; users with both roles are counted once.
- **Rollback/recovery.** No down-migration. Reverting the image leaves the column and trigger in place; old code ignores the column, so the Owner can then be demoted and the pointer goes stale with no reconciliation on re-deploy (F-10).
- **Preview — run before deploy, read-only** *(not executed)*. Review every row where `ambiguous` or `selection_reason <> 'founder_active_admin'`:

```sql
BEGIN READ ONLY;
SELECT set_config('app.bypass_rls', 'on', true);
WITH admins AS (
  SELECT u.org_id, u.id AS user_id, u.created_at
  FROM users u
  JOIN user_roles ur ON ur.user_id = u.id
  JOIN roles r ON r.id = ur.role_id AND r.name = 'org_admin'
  WHERE u.status = 'active'
),
pick AS (                       -- same ordering as 0026
  SELECT DISTINCT ON (a.org_id) a.org_id, a.user_id
  FROM admins a JOIN orgs og ON og.id = a.org_id
  ORDER BY a.org_id, (a.user_id = og.created_by) DESC, a.created_at, a.user_id
)
SELECT o.id                                   AS org_id,
       o.name,                                -- '(deleted)' for purged orgs
       o.created_by                           AS founder_id,
       fu.status                              AS founder_status,
       EXISTS (SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id
               WHERE ur.user_id = o.created_by AND r.name = 'org_admin') AS founder_is_admin,
       o.owner_user_id                        AS current_owner_id,   -- NULL before 0026
       (SELECT count(*) FROM admins a WHERE a.org_id = o.id)          AS eligible_admin_count,
       (SELECT array_agg(a.user_id ORDER BY a.created_at, a.user_id)
          FROM admins a WHERE a.org_id = o.id)                        AS eligible_admin_ids,
       p.user_id                              AS proposed_owner_id,
       CASE WHEN p.user_id IS NULL            THEN 'no_active_admin'
            WHEN p.user_id = o.created_by     THEN 'founder_active_admin'
            ELSE 'oldest_active_admin_founder_unavailable' END        AS selection_reason,
       (p.user_id IS NOT NULL AND p.user_id IS DISTINCT FROM o.created_by
          AND (SELECT count(*) FROM admins a WHERE a.org_id = o.id) > 1) AS ambiguous,
       CASE WHEN p.user_id IS NULL        THEN 'DECIDE: no admin — promote one, then set owner'
            WHEN p.user_id = o.created_by THEN 'none'
            WHEN (SELECT count(*) FROM admins a WHERE a.org_id = o.id) > 1
                                          THEN 'CONFIRM owner with org contact'
            ELSE 'confirm sole admin is the right owner' END          AS manual_decision
FROM orgs o
LEFT JOIN users fu ON fu.id = o.created_by
LEFT JOIN pick  p  ON p.org_id = o.id
WHERE o.deleted_at IS NULL
ORDER BY ambiguous DESC NULLS LAST, selection_reason, o.created_at;
ROLLBACK;
```
Display names/emails are encrypted per org, so the output is ids only; resolve people through the admin panel.

## 6. Authorization bypass assessment — mutation-path matrix

| Path | Gate | Live DB check | Self rule | Owner-target rule | Notes |
|---|---|---|---|---|---|
| `PATCH /auth/members/{id}/role` | claim | yes (route + tx) | yes | yes | OK |
| `POST …/deactivate`, `…/reactivate`, `DELETE /auth/members/{id}` | claim | yes (tx) | yes | yes | OK |
| `POST /auth/orgs/{id}/leave` | member | n/a | Owner refused; others allowed if another admin remains | n/a | Non-owner admin may leave (pre-existing multi-org feature) |
| `POST /auth/org/ownership/transfer` | claim | yes | Owner only | n/a | OK; F-07/F-08/F-13 |
| `POST/DELETE /auth/invites…` | claim | yes | n/a | n/a | Any admin can mint `org_admin` invites |
| `POST /auth/invites/accept` | token | n/a | refuses active members (409); reactivation only of *removed* rows | Owner never removed | OK |
| `POST /auth/org/delete`, `…/cancel` | claim | yes | – | **none** | **F-01** |
| `PUT /auth/org/mfa` | claim | yes | – | – | any admin |
| `DELETE /auth/members/{id}/sessions/{fam}` | claim | **no** | self only | **none** | **F-04** |
| `GET` members / sessions / audit / org / invites | claim | no | – | – | read exposure ≤300 s after demotion |
| Super-admin panel (`admin/*`) | `super_admin` claim | – | – | – | read-only on these tables |
| `internal.py` (`/internal/v1/…`) | shared token | – | – | – | no role/owner/status writes |
| `jobs/purge_orgs.py` | job | – | – | – | deletes roles/users/audit for expired orgs |
| `scripts/wipe.sql` | operator | – | – | – | dev-DB script; deletes roles, users, orgs directly |
| Direct SQL | DB role | – | – | trigger covers only `orgs.owner_user_id` | F-02 |

Specific questions: *Can an admin demote/remove/suspend the Owner through another endpoint?* Not through any auth-svc endpoint I found (403 `INSUFFICIENT_ROLE_PERMISSIONS`). *Forged JWT vs live check?* Forging requires the EdDSA key; a *validly signed but stale* claim is stopped by the live check on all mutating auth-svc endpoints except F-04. *Internal services bypassing RBAC?* No service other than auth-svc can write authdb; but five services **consume the role claim without any live check** (F-06).

## 7. Ownership-transfer assessment

Verified in `ownership_service.py` / `ownership.py`:

1. Only the Owner: actor id comes from the verified principal; compared with `orgs.owner_user_id` read `FOR UPDATE` (`:155`). ✔
2. Live admin check precedes it (`:144`). ✔
3. Successor: UUID parse, not self, row in the caller's org (RLS **and** explicit `org_id` predicate), `status='active'`; foreign and nonexistent ids give an identical message. ✔ Not checked: email verified, MFA enrolled, identity lockout — **business decision** (an unverified or MFA-less admin can become Owner).
4. Former-owner role is a `Literal["org_admin","member"]` (pydantic). ✔
5. Atomic: promote → move owner → demote → audit in one tx; trigger and `begin_nested` convert a guard failure into a full rollback. ✔
6. After commit the old Owner is not the Owner and is refused on retry (403). ✔ The new Owner acts immediately; their role claim is stale only if they were *promoted* (then their sessions are revoked).
7. Sessions: refresh tokens revoked for each user whose role changed, including the actor if demoted. Access tokens/sockets: see §9.
8. Idempotency/audit: see F-07, F-08.

**Concurrency.** Transfer vs transfer, role change, suspend, leave: all take the org advisory lock → serialized; the loser re-reads and is refused. Transfer vs `request_delete`: *not* serialized by the advisory lock but both take the `orgs` row lock, so they order; the semantic race (old owner schedules deletion as the transfer commits) is moot because any admin can delete anyway (F-01). Transfer vs invite-accept: accept only reactivates *removed* rows, which are never valid successors. Operation-id reuse by another actor → 409 (`_replay`). Retry after rollback → starts clean (no audit row). Billing reservations are made *before* the lock and compensated after failure (F-13).

## 8. Session and token assessment

- Access token: `roles` claim, 300 s, not revocable. Refresh token: opaque, DB-backed, revocable per user. `/auth/refresh` re-reads roles, so a re-issued token reflects the new role; after role change/transfer the target's refresh families are revoked, so they cannot refresh at all and must sign in again.
- **What stays effective for ≤300 s after demotion/transfer:** every `require_org_admin`-only endpoint in auth-svc (reads + F-04), and every endpoint in **billing-svc** (all `OrgAdminDep` routes incl. purchases/balance, `auth.py:123`), **integrations-svc** (`integrations_connect.py:151`, `app_creds.py:71,137`, `integrations_disconnect.py:59`), **telemetry-svc** (`subject.py:27,37` — reading another member's activity record), **messaging-svc** (channel moderation, `channels_roles.go:42`), **task-svc** (`auth.py:158`). None re-checks the DB.
- **WebSockets:** ws-gateway does not use roles for authorization, but its revoke consumer closes sockets only on `session.revoked` events (`revoke/consumer.go`). `revoke_all_user_tokens` (`service.py:1016`) just flips `refresh_tokens.revoked` and emits **no** such event, so role changes, suspensions and transfers do not close live sockets; they die at token expiry/renewal (renewal needs a fresh token, which the revoked user can't mint). Not Owner-specific; pre-existing.
- Desktop and mobile use the same refresh mechanism (body-token fallback); I found no platform-specific difference in revocation.
- Server-side authorization **does** reject the former Owner's Owner powers immediately (the Owner check reads the DB), independent of token expiry. What persists is *admin-level* reach through claim-only checks, for ≤300 s.

## 9. Organization deletion assessment

Confirmed by reading: `request_delete` (`org_lifecycle.py:83`) needs only `require_live_admin`. It sets `purge_after` (7 days, `config.py:137`), **revokes every refresh token of every user in the org** (`:148`), and emits `org.delete_requested`. From then on `build_session` and `rotate_refresh_token` refuse *all* logins/refreshes for the org (`service.py:701,861`). `cancel_delete` (`:188`) needs a valid access token plus a live admin check. Consequences:

- One compromised or rogue admin can lock out the Owner and everyone else, and the Owner's cancel window is the remaining life of an unexpired access token (≤300 s), after which no one can authenticate to cancel; only an operator can (no admin-panel route touches these columns). I did not find a notification consumer for `org.delete_requested` in notification-svc, so the Owner may not even be told. *(Static reading; not reproduced — worth a scratch-stack check.)*
- `purge_orgs.py:77-82` then deletes `user_roles`, `invites`, **`audit_log`** and `users` for the org, leaving a stub `orgs` row and a `deleted_orgs` tombstone. The Owner-transfer audit history does not survive a purge.
- Cascades: none declared (`ON DELETE CASCADE` absent; the job orders deletes explicitly). External cleanup is by the `org.deleted` event.

**Recommendation: Owner-only deletion** (request *and* cancel by Owner; cancel additionally allowed to any admin is not enough), plus a way for the Owner to cancel without a session (e.g., emailed one-time cancel link or a login carve-out for the Owner while pending deletion), plus notification of the Owner on request. No documented business requirement for "any admin deletes" turned up in what I read (`SECURITY.md` is under uncommitted edit, so I did not rely on it). **Needs your approval.**

## 10. Frontend and mobile assessment

- `MemberAdmin.tsx`: self/Owner/other-admin branches consistent with the server (self → explanation or transfer button; Owner target → no controls). Controls are advisory; every action I traced is re-checked server-side. Old clients keep working: they ignore `isOwner`, their buttons for the Owner return 403 with a readable message.
- `TransferOwnershipDialog.tsx`: eligibility filter is cosmetic (server re-validates); stale pick → `INVALID_OWNERSHIP_SUCCESSOR` returns to the picker. Weak spots: `crypto.randomUUID()` (`:46`) exists only in secure contexts, so an http, non-localhost deployment would throw on open; the operation id is regenerated every time the dialog opens, so idempotency does not survive close/reopen; roster is not pushed, so other open sessions keep stale Owner indicators until refetch; if the roster hasn't loaded `MemberDetail` falls back to a directory-built DTO with `isOwner:false`, briefly showing the "admin" message to the Owner (cosmetic).
- Mobile `AdminTab.tsx`: guards and wording present; **no transfer flow** — the Owner must use web/desktop. Mobile typecheck is red at baseline; I did not re-run it.
- Locales: key parity passes for all 9 (`check-locales.mjs`). The 8 non-English strings are my translations and have not had native review; the confirmation text is legal-ish and should be reviewed.
- Direct API / multi-session / account switching: nothing in the UI is relied on for authorization.

## 11. Audit-log assessment

- Success entry is written in the same transaction as the change (atomic with it) ✔; rolls back with it ✔. Content: ids, role names, operation id, request metadata; no emails ✔. Actor attributed from the principal ✔.
- **Failure entries are best-effort** (`ownership.py:69-95`): separate transaction, errors swallowed with a log line, skipped for status ≥ 500 and 402. A genuine mid-transaction failure (the case the brief cares about) therefore leaves **no** audit record. Failure rows are also only written after `require_org_admin` and billing calls.
- Any live admin can generate `org.ownership_transfer_failed` rows up to the global 120/min budget (`rate_limit.py`), each taking the per-org audit lock — audit-log flooding and lock contention. No tighter budget exists for this route.
- **Immutability is not enforced.** There is no trigger, `REVOKE`, or separate role on `audit_log` anywhere in migrations 0001-0026; the service role can UPDATE/DELETE it. The hash chain makes edits *detectable* by `verify_audit_chain`, but nothing runs that verification on a schedule that I found, and the purge job legitimately deletes the chain.
- Hash-lock collisions (`hashtext` is 32-bit) would only share a lock between two orgs; no corruption.

## 12. Test coverage gaps

What exists proves the application paths on a real Postgres through the real ASGI app. What it does **not** cover:

- Everything in F-01/F-02/F-04/F-05: no test where an admin schedules deletion, no direct `user_roles`/`users` mutation test (the only trigger test covers `orgs.owner_user_id`), no Owner-session-revoke test.
- Auth is overridden (`get_principal`), so JWT verification, `/auth/refresh` after transfer, and access-token expiry are not exercised; revocation is asserted by counting rows in `refresh_tokens`.
- No WebSocket test; no billing-service interaction test (billing is a no-op when unconfigured).
- Concurrency: only identical-operation races are deterministic; the "different successors" and "transfer vs role change" races are timing-dependent and passed even with locks removed. No transfer-vs-suspend, transfer-vs-delete, or transfer-vs-leave tests.
- Migration: backfill and trigger checks I ran by hand are **not in the repo**; CI has no Postgres service for these. No test for rollback/re-run, NULL-owner orgs, or the preview query.
- Replay by a stepped-down owner is tested but asserts the *failing* behavior (see F-07).
- Older-client compatibility is reasoned, not tested. Mobile has no tests for the new branches.
- `tests/integration/test_admin_success_paths.py` needs Docker/testcontainers and was not runnable by me.

## 13. Findings

Legend: **C** = confirmed by reading the code; **P** = potential (needs a scenario I did not run); **D** = business decision.

### F-01 · P1 · C · Any admin can schedule org deletion and lock the Owner out
- Files: `auth-svc/app/routes/org_lifecycle.py:83-170` (request), `:188-` (cancel); `service.py:701,861`; `jobs/purge_orgs.py:77-82`.
- Root cause: deletion is gated on "live admin", not Owner; request revokes all sessions and the login path refuses the whole org.
- Repro (not run): admin A calls `POST /auth/org/delete` with the slug; Owner's refresh fails; after ≤300 s the Owner cannot sign in to cancel.
- Impact: a single admin defeats Owner governance and can destroy the org after 7 days; audit history is purged with it.
- Existing: typed-slug confirmation, 7-day grace, live admin check.
- Missing: Owner check, Owner notification, session-less cancel.
- Fix: Owner-only request/cancel; let the Owner authenticate while deletion is pending; notify the Owner. **D** — needs your approval.
- Tests: admin (non-owner) gets 403; Owner can request and cancel; Owner can sign in during grace; purge ignores nothing else.

### F-02 · P1 · C (static) · Database does not enforce the Owner invariant
- Files: `migrations/0026_org_owner.sql:49-81`.
- Root cause: guard only on `UPDATE OF owner_user_id`; nothing on `user_roles`/`users`/`orgs` INSERT; row not locked during the check.
- Repro (not run): `DELETE FROM user_roles WHERE user_id=<owner>` leaves the pointer valid and the Owner powerless.
- Impact: any non-app writer (ops SQL, `scripts/wipe.sql`, hotfix, old replica) breaks the invariant silently; the app then has no recovery path (F-09).
- Existing: app policy on all four mutation paths + advisory lock.
- Missing: triggers on `user_roles` (DELETE/UPDATE) and `users` (UPDATE status / DELETE) refusing changes to the current owner unless the same transaction is moving ownership or the org is being purged; INSERT check; consider a periodic invariant query + alert.
- Tests (scratch PG, committed): each direct mutation above is rejected; purge still works; transfer still works.

### F-03 · P1 · D · Migration auto-selects owners without review
- Files: `0026:23-41`.
- Impact: wrong person becomes Owner of every org whose founder is gone; NULL for admin-less orgs.
- Fix: run the §5 preview on prod data (read-only), have each flagged org confirmed, then either seed explicit owners first or ship the migration with a manual-override table. **D.**

### F-04 · P2 · C · Any admin can sign the Owner out, one session at a time
- File: `members.py:275-320` (`revoke_member_session`; also `list_member_sessions`).
- Root cause: claim-only gate, no live check, no Owner rule; `_reject_self` only.
- Impact: harassment/DoS of the Owner; compounds F-01. Stale ex-admins can do it for ≤300 s.
- Fix: add `require_live_admin` and `assert_member_mutation_allowed` (owner-target → 403). Test: admin revokes Owner session → 403; Owner revokes own via self-service route works.

### F-05 · P2 · C · The "live" admin check ignores user status
- Files: `members_service.py:105-116`, `service.py:108-124` (`roles_for_user` has no status/org predicate).
- Root cause: suspension keeps `user_roles` rows (only removal deletes them).
- Impact: a suspended admin with an unexpired token passes `require_live_admin` and can mutate for ≤300 s. Owner governance impact is indirect (the Owner can't be suspended through the app).
- Fix: join `users` and require `status='active'` and matching `org_id`. Test: suspended admin → 403 on role change.

### F-06 · P2 · C · Role claims trusted for 5 minutes by five services; sockets not closed
- Files: billing `auth.py:123`; integrations `integrations_connect.py:151`; telemetry `subject.py:27,37`; messaging `channels_roles.go:42`; task `auth.py:158`; `service.py:1016`.
- Impact: a demoted admin/former Owner keeps billing, integration-credential and member-activity access for ≤300 s; sockets live until expiry. Pre-existing design; documented trade-off in `config.py`.
- Fix options: accept and document; or emit `session.revoked` on role change/transfer/suspend so sockets close, and gate the highest-value endpoints (billing purchases, integration credentials) with a live check.

### F-07 · P2 · C · Transfer replay does not return the original result for a stepped-down owner
- Files: `ownership_service.py:144` (live check) before `:63` `_replay`; test `test_replaying_an_operation_id_is_idempotent` asserts 403.
- Impact: lost response + retry shows failure although the transfer committed (the client then also has revoked tokens, so it would see 401 anyway).
- Fix: attempt `_replay` before the live-admin/owner checks (still actor-matched); surface "already applied" on 401 recovery in the client. Test: replay after step-down returns 200 `alreadyApplied` for the same actor.

### F-08 · P2 · C · Failure auditing is best-effort; audit log is mutable and floodable
- Files: `ownership.py:69-95`; migrations (no immutability); `rate_limit.py` default 120/min.
- Fix: write failure records for 5xx as well (or in a durable outbox); dedicated tighter budget for the route; revoke UPDATE/DELETE on `audit_log` from the app role (purge via a separate privileged job); schedule `verify_audit_chain`.

### F-09 · P2 · C · Dead Owner has no in-product recovery
- Files: `rbac_policy.py:73-77`, `ownership_service.py:144,155`.
- If the Owner becomes inactive/non-admin (via F-02 paths), only an Owner can transfer, no one may touch the Owner, and the trigger forces any repair to name an *eligible active admin*. Recovery is operator SQL (`UPDATE orgs SET owner_user_id = <active admin>` with bypass on).
- Fix: runbook + invariant check query (see F-02); optionally a super-admin "reassign owner" endpoint with its own audit entry.

### F-10 · P2 · C (operational) · Rolling deploy and rollback leave a protection gap
- Facts: two replicas per service (`docker-compose.prod.yml`); the first new pod runs 0026 while old pods keep serving; old code has no Owner rules; revert keeps the column/trigger but not the rules; no reconciliation on re-deploy.
- Fix: deploy auth-svc with all old replicas stopped first (brief downtime) or accept a documented window; add the invariant query to post-deploy checks.

### F-11 · P2 · D · Admin-vs-admin remains unrestricted
- Any admin can demote, suspend or remove any *other* non-Owner admin, so a self-demotion via a peer, or a hostile removal of all other admins, is possible. Your Phase 1 brief said to follow existing policy; the Owner can no longer be targeted. Confirm that is the intended end state.

### F-12 · P3 · C · Successor eligibility is minimal — **D**
- Email-unverified, MFA-less, or identity-locked admins can become Owner. Decide whether to require `email_verified` and (when the org mandates it) MFA enrollment.

### F-13 · P3 · C · Billing is called before authorization
- `ownership.py:25-60`: a non-Owner admin triggers billing reservation/compensation calls and can learn 402/503 before getting 403; restore uses `roles[0]`. Fix: do the Owner check first (cheap pre-read) or move billing after.

### F-14 · P3 · C · Client details
- `crypto.randomUUID` secure-context dependency; op id regenerated per open; no realtime owner indicator; mobile lacks transfer; non-English strings unreviewed. Also stale docstrings claiming a 15-minute/1-hour token life (`members_service.py:108`, `org_lifecycle.py:91`) — fix to 300 s to avoid repeating my error.

### Not findings (checked, no issue found)
Cross-org successor; self-successor; inactive successor; invite acceptance cannot change an active member's role; `internal.py` has no role writes; super-admin panel is read-only for these tables; JWT forgery requires the signing key; lock ordering shows no cycle by inspection.

## 14. Remediation roadmap

1. **Before any deploy (blocking):** decide F-01 (Owner-only deletion) and implement it with session-less Owner cancel + notification; run the §5 preview and resolve every flagged org (F-03); add DB guards on `user_roles`/`users` (F-02) with tests on a scratch PG; fix F-04 and F-05 (small, mechanical).
2. **Deploy plan:** auth-svc first, old replicas drained (F-10); post-deploy invariant query (owner exists, active, org_admin) with an alert; operator runbook for F-09.
3. **Next sprint:** F-07, F-08, F-13; emit `session.revoked` on role/status changes (F-06); live check on billing purchase and integration-credential endpoints.
4. **Decisions for you:** F-11, F-12, whether to make audit truly immutable.
5. **Tests to add (all in repo):** direct-DB mutation tests; deletion governance; refresh-after-transfer via real `/auth/refresh`; deterministic race tests (use barriers/`pg_advisory` hooks rather than `gather`); committed migration backfill test with the §5 scenarios.

## 15. Limitations of this audit

No code, migration, test, container or database was run, so nothing here is observed behaviour; F-01's lockout and F-02's trigger gaps are the two I would most want reproduced on a scratch stack. I did not inspect running containers, so the 300 s TTL is from the checked-in env files. I did not review other sessions' uncommitted work in `docs/` or `packages/shared/src/api/client.ts` beyond my own hunks.

## 16. Production-readiness verdict

**NO-GO.** Unresolved P1 findings affect ownership integrity (F-02), authorization/governance (F-01) and migration safety (F-03). The new Owner workflow itself is correct and well-guarded at the application layer; the path to **CONDITIONAL GO** is: F-01 decided and fixed, F-03 preview reviewed and signed off, F-02 DB guards (or an explicitly accepted, documented limitation with the invariant alert), and F-04/F-05 fixed. Passing tests do not change this: they exercise the application paths, not the gaps above.
