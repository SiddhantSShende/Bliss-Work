# Owner Governance — Phase 3 Remediation Plan

Date: 2026-11-04 · Written **before** implementation. Baseline: branch `Prod-Sid`, 170 changed paths, nothing staged, no commits made. The Phase 2 audit (`OWNER_GOVERNANCE_PHASE_2_SECURITY_AUDIT.md`) is preserved unedited as historical evidence.

## 1. Verification status of the audit findings

Phase 2 was static. In Phase 3 every finding is re-checked against the current tree, and the ones that were "not reproduced" are reproduced on an isolated scratch Postgres (never production, never the dev stack) as implementation proceeds.

| ID | Re-verified in code | Needs dynamic reproduction | Notes |
|---|---|---|---|
| F-01 org deletion by any admin | yes (`org_lifecycle.py:83-170`, `service.py:701,861`) | lockout of Owner | Owner-lockout reproduced as a failing test before the fix |
| F-02 DB gaps | yes (only trigger in migrations is `orgs_owner_guard`) | direct-SQL attacks | reproduced as failing tests before the fix |
| F-03 migration guess | yes (`0026:23-41`) | – | `0026` is **untracked and never applied outside scratch DBs** |
| F-04 session revoke | yes (`members.py:275-320`) | – | |
| F-05 live check ignores status | yes (`service.py:108`, `members_service.py:105`) | – | `Principal` also lacks the `sid` claim, so "revoked session" cannot be checked today |
| F-06 claims trusted ~5 min | yes (billing, integrations, telemetry, messaging, task) | latency | **Blocked on a design decision (D1)** |
| F-07 idempotency | yes (`ownership_service.py:144` before `_replay`) | – | my Phase 1 test asserted the failing behaviour |
| F-08 audit | yes (`ownership.py:69`; no immutability; `purge_orgs.py:79`) | – | |
| F-09 dead Owner | yes | – | **Blocked on D2** |
| F-10 rolling deploy | yes (2 replicas) | mixed-version | solved by DB enforcement, see §3 |
| F-11 admin-vs-admin | yes | – | **Decision only; not implemented** |
| F-12/13/14 (P3) | yes | – | dispositions in §10 |

**Could not be verified:** actual deployed TTL (only `.env*` files were read; running containers are production and are not touched); whether anything outside this repo writes authdb.

## 2. Root causes (shared across findings)

1. **Authorization is a property of request handlers, not of data.** F-02, F-04, F-10 and F-01 all exist because rules live in specific routes. Any new route, old replica, or SQL session bypasses them. → Put the invariant in the database; keep route checks as the friendly first line.
2. **"Live admin" is three different things.** Token claim (`require_org_admin`), DB role lookup (`require_live_admin`, ignores status/org/session), nothing (reads). → One centralized helper.
3. **Governance powers were never attached to the Owner**, only to "admin" (F-01).
4. **Ownership assignment was automated where it needs a human** (F-03).
5. **Authorization changes are not propagated**, only refresh tokens are revoked (F-06).

## 3. Architecture of the fix

### 3.1 Database-enforced Owner invariant (F-02, F-10, part of F-08, F-01)

Migration `0027_owner_invariants.sql` (new; additive; one transaction via the runner). The invariant, for every **live** org (`deleted_at IS NULL`) whose `owner_user_id` is set:

> the owner exists, belongs to that org, is `active`, and holds `org_admin`.

Enforcement is by **row triggers that refuse the changes which would break it**, with no flag or setting that can switch them off:

| Trigger | Refuses | Legitimate path that still works |
|---|---|---|
| `user_roles` BEFORE DELETE / BEFORE UPDATE | removing or changing an `org_admin` grant of a live org's owner | transfer moves `owner_user_id` **first**, so the old owner is no longer the owner when demoted; purge (below) |
| `users` BEFORE UPDATE OF `id,org_id,status` / BEFORE DELETE | owner leaving `active`, changing id/org, or being deleted | purge |
| `orgs` BEFORE INSERT | any non-NULL `owner_user_id` (must be assigned by UPDATE once the user exists) | org creation now INSERTs, creates user+role, then UPDATEs the owner |
| `orgs` BEFORE UPDATE OF `owner_user_id` (existing, hardened) | clear; assign to non-eligible user; **now takes `FOR SHARE` locks on the candidate's `users` and `user_roles` rows** | transfer, operator reassignment |
| `orgs` BEFORE UPDATE OF `deleted_at` | un-deleting; deleting before the grace period elapsed (`delete_requested_at` and `purge_after <= now()` required) | purge job |
| `audit_log` BEFORE UPDATE / BEFORE DELETE | any update; deletes unless the org is purged (`deleted_at` set) | purge |

*Concurrency:* each guard runs in a READ COMMITTED statement that waits on the row lock the DML already holds, then re-reads committed state; the candidate-eligibility check takes `FOR SHARE` on the same rows the competing DML locks `FOR UPDATE`. Whichever order two transactions run in, the second sees the first's committed effect and refuses. Lock order is `orgs` row → `users` → `user_roles`; no guard takes a lock another path holds while waiting for `orgs`. Verified by tests that interleave two real connections (§8).

*The only exemption is a state transition, not a switch:* the purge job now sets `deleted_at` **first** (it previously did so last), which the `deleted_at` trigger only allows after a requested, elapsed grace period; guards then treat the org as no longer live.

*Not prevented (accepted, documented):* a PostgreSQL superuser or table owner can `DISABLE TRIGGER` / `session_replication_role=replica`; the app role is the table owner today. True immutability needs a separate privileged role or external archive (D4). `TRUNCATE` is not guarded.

*Existing invalid data:* triggers fire on future writes only. A view `org_owner_review` lists every org that is ownerless or whose owner is ineligible; the migration emits its counts as a NOTICE. Nothing is auto-repaired.

**Mixed-version safety (F-10):** an old replica that tries to demote, suspend, remove or delete an Owner now gets a database error (HTTP 500) instead of succeeding. No version gate or flag is needed for that class of bypass. Old replicas can still *create* orgs only if they are changed — they cannot: the old `INSERT … owner_user_id` is rejected by the new `orgs` INSERT trigger, so **org creation fails on old replicas after 0027** (documented; deploy sequence in the checklist drains old replicas first).

### 3.2 Explicit ownership assignment (F-03)

Because `0026` was never committed or applied anywhere real, it is **corrected in place** rather than shadowed by a patch migration (a patch could not un-guess assignments already made). New behaviour:
- Backfill assigns **only** the recorded founder (`created_by`) and only if that user is an *active* `org_admin` of that org. No seniority fallback.
- Everything else stays NULL and appears in `org_owner_review` with candidate admins listed for a human.
- Operator assignment: SQL function `assign_org_owner(org, user, approved_by, reason)` writes an append-only `org_owner_assignments` row and updates the owner (trigger validates). Anyone with DB access can still `UPDATE` directly; the function is the documented, recorded path.

### 3.3 Owner-only deletion and a viable cancel path (F-01)

- `POST /auth/org/delete`: caller must be the **Owner per the database**, re-read under the org lock inside the scheduling transaction (stale JWT, forged claims, former Owner all fail). Orgs with no Owner on record cannot be deleted in-product.
- `POST /auth/org/delete/cancel`: Owner only, same check.
- While deletion is pending, **only the Owner** may sign in/refresh (same password + MFA; no weaker authentication). Everyone else is still refused, so the workspace stays closed. The Owner's own sessions are not revoked by their request. This replaces "cancel needs an access token that expires in 5 minutes".
- Non-Owner attempts (admin/member) → 403 `OWNER_REQUIRED` and an `org.delete_denied` audit row.
- Notification: the existing `org.delete_requested` outbox event is kept; **no consumer exists** (notification-svc / email-worker ignore it). Wiring an email is a cross-service change → outstanding (D3).

### 3.4 Sessions and live authorization (F-04, F-05)

- One helper `live_authz.require_live_admin(conn, principal)` : user row exists in `principal.org_id`, `status='active'`, holds `org_admin`, org not deleted, and — if the token carries `sid` — that session family is not revoked. `Principal` gains optional `sid`.
- Session endpoints: `revoke_member_session` gets the live check and the Owner-target rule (admins cannot revoke the Owner's sessions; the Owner's self-service route is unchanged).

### 3.5 Transfer idempotency (F-07)

Replay is evaluated **first**, before the live-admin/Owner checks, and is authorized by identity of the *recorded* actor plus an identical-payload check:
- same `operationId` + same actor + same payload → original result (`alreadyApplied`), even if the actor was since demoted;
- same `operationId` + different payload → 409;
- same `operationId` + different actor → 409 (no disclosure).
A replay requires a currently valid authenticated session of that user in the org (the user may no longer be admin; the response reveals only their own transfer). The Phase 1 test that asserted the failure is rewritten.

### 3.6 Audit integrity (F-08)

- Failure audit written for **every** error after the actor is authenticated, including 5xx and 402; if the audit write itself fails the failure is logged at error level (cannot be made durable when the database is the thing that failed — documented).
- Dedicated tight rate limit on the transfer route; deletion routes likewise.
- `audit_log` append-only trigger (§3.1).
- Still outstanding: external archival / separate DB role (D4).

### 3.7 P3 (F-12/13/14)

Successor must be active, have a verified email, and (when the org mandates MFA for admins) be enrolled or within grace — *proposed; see D5*. Billing reservations move after the Owner check. Client items dispositioned in §10.

## 4. Blocking / outstanding decisions (nothing below is implemented until decided)

- **D1 — F-06 cross-service authorization freshness.** Options: (a) *per-user "not-before" in Redis* written by auth-svc on any role/status/owner change and checked in the shared JWT verifiers (Python `jwks_auth`, Go `jwtauth`) and at ws-gateway handshake + ping tick; latency ≈ one ping interval for sockets, immediate for HTTP; adds a hard-ish dependency on Redis (fail-open keeps today's ≤300 s bound; fail-closed risks an outage). (b) per-service live lookups against auth-svc for the sensitive endpoints only. (c) accept ≤300 s and shorten TTL. **Recommendation: (a), fail-open with an alert.** It touches 6 services and two shared libraries, so it should not be done without your agreement.
- **D2 — F-09 dead-Owner recovery.** (a) documented operator runbook using `assign_org_owner` (implemented now, runbook written); (b) a super-admin API with request → cooling-off (72 h) → cancelable by the Owner → completion, notifying all admins. **Recommendation: (a) now, (b) as a follow-up.** An in-product emergency endpoint that is not tied to out-of-band identity verification would be a privilege-escalation path.
- **D3 — Deletion notification channel** (email-worker template vs in-app) for the Owner.
- **D4 — True audit immutability** (separate DB role for the app / external archive).
- **D5 — Successor eligibility policy** (email verified, MFA).
- **F-11 — admin-vs-admin governance** (decision section, §9). Not implemented.

## 5. Compatibility risks

- Org creation on old replicas fails after `0027` (deploy checklist drains first).
- `scripts/wipe.sql` (dev-only) will be blocked by the new guards; it must not be run, and needs an update before any future use.
- Existing integration-test cleanup deletes owner rows; the shared conftest uses `session_replication_role=replica` (superuser-only) for cleanup.
- Clients: new error codes surface through `ApiError.domainCode` (already shipped); old clients show the message text.

## 6. Test strategy

Every guard gets a test that **fails without the guard** (mutation-checked in a disposable copy, never the working tree): direct-SQL attacks on `user_roles`/`users`/`orgs`/`audit_log`; two-connection interleavings for transfer×role-delete and transfer×suspend; deletion authorization matrix; mixed-version simulation (an "old-code" SQL sequence against the new schema); live-authz matrix (suspended, removed, cross-org, revoked session, stale claim); idempotency matrix; migration backfill matrix on scratch DBs; audit append-only. Cross-service freshness tests are written with D1.

## 7. Migration & rollback

- `0026` (corrected in place; untracked): column, founder-only backfill, `org_owner_review`, `assign_org_owner`, `org_owner_assignments`.
- `0027_owner_invariants.sql`: triggers above. Idempotent (`CREATE OR REPLACE`, drop/create trigger).
- Pre-migration check: the `org_owner_review` counts (NOTICE) plus the Phase 2 preview query.
- **Rollback:** do **not** run an older auth-svc image against the new schema as a security rollback (it would fail org creation and could not assign owners). Rolling back *code* to the Phase 1 image is safe against the triggers (they only add refusals). To remove the guards an operator must drop triggers explicitly: `DROP TRIGGER … ` list in the checklist — deliberately a manual, recorded act.

## 8. Rollback of this remediation work itself

All changes are uncommitted working-tree edits plus new files; nothing is deployed. Reverting is `git checkout` of the listed modified files and removal of the new files (listed in the implementation report), at the user's discretion.

## 9. F-11 decision — administrator-vs-administrator authority

**Current behaviour:** any admin can demote, suspend or remove any other non-Owner admin; any admin can mint `org_admin` invites.
- *Security implications:* a compromised admin can strip every other admin (not the Owner); two colluding admins can bypass "no self-demotion" (A demotes B, B demotes A).
- *Operational implications of changing it:* orgs where the founder is gone and several admins share power (common after F-03) could no longer remove a departed admin without an Owner; combined with D2 that makes Owner availability critical.
- **Option A (preserve):** no change. **Option B (hierarchy):** only the Owner may demote/suspend/remove admins, or promote to admin.
- **Recommendation:** B for *removing/demoting admins*, A for ordinary members — but only after D2 is settled, so a missing Owner cannot freeze admin management.
- *Authorization changes if B:* `assert_member_mutation_allowed` gains "target is admin ⇒ actor is Owner". *Tests if B:* admin→admin 403, Owner→admin 200, member-target unchanged.
**Not implemented pending approval.**

## 10. P3 dispositions (planned)

| ID | Disposition |
|---|---|
| F-12 successor eligibility | Remediate (D5 confirms the exact policy; verified-email + active + same-org now) |
| F-13 billing before authorization | Remediate |
| F-14 `randomUUID` secure context | Remediate (fallback generator) |
| F-14 op-id regenerated per open | Remediate (persist per intent until success/cancel) |
| F-14 no realtime Owner indicator | Accept (refetch on focus; server authoritative) |
| F-14 mobile transfer flow | Accept for now (documented: use web/desktop) |
| F-14 stale TTL docstrings | Remediate |
| F-14 untranslated review | Accept; flagged for native review |
