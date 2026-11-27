# Owner Governance — Phase 3 Implementation Report

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/OWNER_GOVERNANCE_PHASE_2_SECURITY_AUDIT.md` | [Owner Governance — Phase 2 Security Audit](#merged-record-owner-governance--phase-2-security-audit) | `82a389a582eaa289` |
> | `docs/OWNER_GOVERNANCE_PHASE_3_REMEDIATION_PLAN.md` | [Owner Governance — Phase 3 Remediation Plan](#merged-record-owner-governance--phase-3-remediation-plan) | `46b89a61cd2f0abf` |
> | `docs/OWNER_GOVERNANCE_PHASE_3_SECURITY_VALIDATION.md` | [Owner Governance — Phase 3 Security Validation](#merged-record-owner-governance--phase-3-security-validation) | `c88d99a88fc063f2` |


Date: 2026-11-05 · Branch `Prod-Sid` · **Nothing is committed, pushed or deployed.** All changes are uncommitted working-tree edits plus new files. Nothing was run against production or the dev stack; every database used was a throwaway Postgres on `127.0.0.1:55444`.

Companion documents: `OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md` (section below) (findings, unedited), `OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md` (section below) (architecture §3 is the design reference for the Owner model; decisions D1–D5 and F-11 in §4/§9), `OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md` (section below) (evidence).

## 1. Status per finding

| ID | Status | What changed |
|---|---|---|
| F-01 org deletion | **Fixed** | Request and cancel are Owner-only (`require_live_owner`). The Owner is never signed out by a deletion request and may sign in/refresh during the grace period (`service.org_pending_deletion`), so cancel is reachable. Denied attempts are audited (`org.delete_denied`, `org.delete_cancel_denied`). Transfer is refused while deletion is pending (409 `ORG_DELETION_PENDING`). **Not fixed:** the Owner is not *notified* — D3. |
| F-02 DB invariants | **Fixed** | Migration 0027 triggers (section 3). Direct SQL cannot clear, demote, suspend, remove or re-org the Owner. |
| F-03 ownership guessing | **Fixed** | 0026 backfills only a recorded founder who is still an active admin of their own org. Everything else stays `NULL`, listed in view `org_owner_review`, settled via `assign_org_owner()`. |
| F-04 Owner sessions | **Fixed** | `DELETE /auth/members/{id}/sessions/{family}` now needs a live admin and refuses an Owner target. |
| F-05 live-admin check | **Fixed** | One query (`members_service._live_state`) checks user status, org membership, org not deleted, admin role, and that the session family (`sid`) is non-revoked and unexpired. |
| F-06 cross-service / WebSocket freshness | **NOT implemented — blocked on D1** | Other services still trust role claims for up to the 300 s access-token TTL. |
| F-07 idempotency | **Fixed** | Replay is decided before Owner/admin checks, requires same actor, same payload and a live member session; otherwise 409. Client keeps one `operationId` per intent. |
| F-08 audit integrity | **Partly fixed** | Failures of every kind (incl. 5xx) are audited; `audit_log` and `org_owner_assignments` are append-only for live orgs; governance routes are rate-limited. **Not fixed:** true immutability against a DB superuser/table owner — D4. |
| F-09 dead-Owner recovery | **Partly** | `assign_org_owner()` is the recorded operator path (runbook in section 6). The super-admin cooling-off flow is not built — D2. |
| F-10 rolling deploy | **Fixed (by DB enforcement)** | Old replicas fail closed on Owner-mutating SQL. Caveat: old replicas cannot create orgs after 0027. |
| F-11 admin-vs-admin | **Not implemented, by instruction** | Decision in plan §9. |
| F-12 successor eligibility | **Fixed** | Verified email, active, same org. MFA policy still open — D5. |
| F-13 billing before authz | **Fixed** | Authorization precedes any billing call. |
| F-14 minor items | **Fixed / accepted** | Fixed: secure-context UUID fallback, operation id persisted per intent, stale TTL docstrings. Accepted: no realtime Owner indicator, no mobile transfer flow, translations need native review. |

## 2. Modified and new files

**Migrations (new, untracked):** `services/auth-svc/migrations/0026_org_owner.sql` (rewritten in place — it was never applied outside scratch databases), `0027_owner_invariants.sql`.

**auth-svc app:** `app/routes/rbac_policy.py` (new), `ownership.py` (new), `ownership_service.py` (new), `members_service.py`, `members.py`, `org_lifecycle.py`, `auth.py`, `app/service.py`, `app/jobs/purge_orgs.py`, `app/security/auth_dep.py` (`Principal.sid`), `app/rate_limit.py`, `app/errors.py`, `app/main.py`, `app/schemas.py`, `schemas_core.py`, `schemas_admin.py`, `app/admin/routes.py`, `app/admin/authdata.py`.

**auth-svc tests:** new `tests/integration/owner_world.py`, `test_owner_invariants_db.py`, `test_owner_governance_api.py`, `test_owner_migrations.py`, `test_ownership_transfer.py`, `tests/test_rbac_policy.py`; modified `tests/integration/conftest.py`, `test_org_lifecycle_purge_race.py`, `test_create_org_lockout.py`, `tests/test_errors.py`, `tests/test_leave_org.py`, `tests/test_session_deletion_guard.py`.

**Frontend:** `packages/app/src/features/member/TransferOwnershipDialog.tsx`, `MemberAdmin.tsx`, `MemberAdmin.ownership.test.tsx`; `features/DeleteOrgSection.tsx` (+ test); `routes/MemberDetail.tsx`; `packages/app` locale files `members.json` and `org.json` in all 9 locales; `packages/shared/src/types/domain.ts`, `packages/shared/src/api/client.ts`; `apps/mobile/src/screens/more/member/AdminTab.tsx` (guards only).

**Docs:** the Owner-governance documents in `docs/` (Phase 2 audit, Phase 3 plan, this report, the security validation). They are phase-named, which `DOCUMENTATION_STANDARDS.md` discourages; once the open decisions settle they should be folded into `architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md` and `SECURITY.md`.

## 3. Database changes

**0026** — `orgs.owner_user_id uuid` (nullable, no FK, deliberately: users are purged separately); founder-only backfill; view `org_owner_review`; table `org_owner_assignments` (RLS via `apply_org_isolation`); function `assign_org_owner(org, new_owner, approved_by, reason)`.

**0027 — triggers (no bypass flag; exemptions are data states):**

| Trigger | Refuses |
|---|---|
| `orgs_owner_guard` (UPDATE OF owner_user_id) | clearing the owner; naming anyone who is not an active org_admin of that org. Takes `FOR SHARE` on the user and role rows so a concurrent demotion cannot slip in. |
| `orgs_owner_insert_guard` | creating an org with an owner already set (owner is set after the user exists) |
| `orgs_deleted_guard` | setting `deleted_at` without a request and an elapsed grace period; ever reversing it |
| `user_roles_owner_guard` | deleting/changing the Owner's `org_admin` grant on a live org |
| `users_owner_guard` | deleting, suspending/removing or moving the Owner |
| `audit_log_append_only` | any UPDATE; DELETE unless the org is purged (`deleted_at` set) |
| `org_owner_assignments_append_only` | any UPDATE/DELETE |

A DO block emits a NOTICE with the `org_owner_review` counts at apply time. The migration runner re-runs a file when its checksum changes; both files are idempotent.

## 4. Cross-service changes

None. Other services were not modified (that is F-06/D1). `Principal` gained an optional `sid` that is populated from the JWT claim when present.

## 5. Deployment checklist (for review; **nothing here was executed**)

Pre-checks, on a restored copy of production, never production itself:
1. Apply 0001–0027 to the copy; read the NOTICE counts and `SELECT * FROM org_owner_review`. Each listed org needs a human decision before or immediately after the deploy.
2. The Phase 2 §5 preview query described the old seniority-based backfill and no longer applies; on the copy, check instead that the orgs that received an owner are exactly those whose `created_by` is still an active admin.
3. Confirm no external writer touches authdb `orgs`/`user_roles`/`users` (unverified — could not be checked from this repo).

Rollout order:
1. Take a database backup.
2. Deploy auth-svc so that **old replicas are drained first**. After 0027 an old replica can no longer create orgs (its INSERT sets an owner); it can still serve everything else and cannot damage an Owner. Run the two replicas on the new image one after the other, with no long mixed window.
3. Deploy the web/desktop client after auth-svc (new error codes degrade to message text on old clients).
4. Post-deploy: `SELECT count(*) FROM org_owner_review`; confirm triggers exist (`pg_trigger`); create a test org, transfer, and check one `org.ownership_transferred` audit row; confirm `/auth/org/delete` by a non-Owner returns 403 `OWNER_REQUIRED`.
5. Work through the review list, one `assign_org_owner()` call per org (runbook below).

Do **not** run `scripts/wipe.sql` against any database that has 0027 — the guards block it, by design.

## 6. Operator runbook: orgs with no valid Owner

```sql
-- as the migration/ops role; app.bypass_rls is required (RLS)
SELECT set_config('app.bypass_rls','on',false);
SELECT * FROM org_owner_review;   -- candidates are listed per org
SELECT assign_org_owner('<org uuid>', '<chosen admin uuid>', '<approver identity>', '<reason; how identity was verified>');
```
The call is refused if the chosen user is not an active admin of that org, and the decision is recorded in `org_owner_assignments` (append-only). Identity verification of the requester happens out-of-band and is the approver's responsibility; no in-product emergency endpoint exists on purpose (D2).

## 7. Rollback

- Rolling the **code** back is safe against the schema: the triggers only add refusals. Do not treat an older image as a security rollback, though — it cannot create orgs and cannot assign owners.
- Removing the guards is a deliberate manual act: `DROP TRIGGER orgs_owner_guard ON orgs;` and likewise `orgs_owner_insert_guard`, `orgs_deleted_guard` (orgs), `user_roles_owner_guard` (user_roles), `users_owner_guard` (users), `audit_log_append_only` (audit_log), `org_owner_assignments_append_only`. Record who did it and why.
- The column and tables can stay; nothing else reads them.
- Reverting the working-tree changes is a `git checkout` of the modified files and deletion of the new files above, at the user's discretion.

## 8. Known caveats

- A database superuser or table owner can still disable triggers; `TRUNCATE` is not guarded (D4).
- 5xx from a trigger refusal on an old replica surfaces as an internal error, not a friendly message.
- Mobile has guards only; transferring ownership needs web/desktop.
- Pre-existing, unrelated failures: `CallRoom.test.tsx` mock error; messaging/task-svc duplicate migration versions.

---

# Phase 4 — Owner governance completion

Status: **implemented and tested; independent review in §P4.9; verdict in §P4.12.** Phases 1–3 above are unchanged. The user approved D1–D5 and F-11 for this phase. Constraints held: nothing deployed, committed or pushed; scratch databases and a scratch Redis only; no migration run against any existing environment.

## P4.1 Architecture decisions (written before implementation)

**F-06 — authorization version (`av`).**
- `users.authz_version bigint NOT NULL DEFAULT 1` + `authz_changed_at`. Database triggers bump it on `user_roles` insert/update/delete, `users` status/org changes and `orgs.owner_user_id` changes (both old and new Owner), so no code path, old replica or SQL session can forget. Explicit bumps (`authz_bump()`) cover security-sensitive session revocation: admin-ended sessions, sign-out-everywhere/password change, deletion-triggered sign-out. Ordinary single-session logout does **not** bump (it would only force the user's other devices through a refresh).
- Access tokens carry `av` (read in the same query that reads roles at mint and at refresh, so refresh always uses current authorization state).
- Redis holds `authz:v:{userId}` = latest version (monotonic Lua max, 2 h TTL) and a sentinel `authz:ready` (90 s TTL) that auth-svc refreshes every ~20 s **after** republishing every user bumped in the last 15 minutes. The sentinel is what tells a verifier "Redis still holds complete state"; a flushed or restarted Redis loses the sentinel, so it can never silently validate stale claims.
- Publication: after commit, the request path publishes the new versions before returning; if that fails the response is 503 `AUTHZ_PROPAGATION_PENDING` (the change is committed and idempotent to retry) and a reconciler loop publishes it. Pre-commit publishing is rejected: a rolled-back transaction would lock the user out.
- Verifier rule (identical in every service): reject `av` older than Redis ⇒ 401 `stale_authorization`; missing `av` ⇒ 401. If Redis is unreachable or the sentinel is missing: **fail closed** for any token carrying `org_admin`/`super_admin`, and for every non-safe HTTP method; the only fallback is a non-privileged token on GET/HEAD/OPTIONS, bounded by its own ≤300 s expiry (the pre-existing bound; documented as the single accepted residual). Redis unconfigured in production = startup failure.
- Verifiers: Python `shared/authz_version` used by auth, billing, task, telemetry, integrations, sticky; Go `shared/authzver` used by `jwtauth` (messaging, notification) and ws-gateway. ws-gateway additionally checks at handshake, on `auth.renew`, on every ping tick, and subscribes to Redis pub/sub `authz:changed` to close sockets whose `av` is older. Admin sockets close when Redis is unreachable.
- Alerts: Redis/validation failures increment `authz_check_failures_total{reason}`; Prometheus rules page on sustained failure; publisher lag gauge.

**F-09 — runbook only** (`docs/operations/OWNER_RECOVERY.md`); the super-admin flow with a 72 h cooling-off is documented as planned, not built. `assign_org_owner()` additionally requires the successor to have MFA (trigger-level, below).

**D3 — notifications.** Reuse the existing consumers of `auth.events`: notification-svc writes the in-app notification (existing dedup `consumed_events`, outbox → WS push); email-worker sends email (existing claim/dedup/retry/DLQ; recipient address fetched from auth-svc by `outboxId`, never carried over Kafka). New events: `org.delete_requested` (+`ownerUserId`), `org.delete_cancelled`, `org.delete_expiring` (24 h before `purge_after`, emitted once by a sweep that stamps `orgs.delete_warned_at`). Consumers only read events; they never touch ownership or deletion state.

**D4 — audit immutability.**
- Per-org gapless `seq` and hash version 2 (covers `seq`); legacy rows keep version 1. `audit_append()` writes the chain; `audit_purge_org()` is the only deletion path (purged orgs only).
- Privilege separation: `scripts/provision-audit-roles.sql` (one-time, run by a DB superuser, never by the app) moves ownership of `audit_log` and the functions to `audit_owner`, makes the functions `SECURITY DEFINER`, and revokes INSERT/UPDATE/DELETE/TRUNCATE on `audit_log` from `auth_user`. Before provisioning the same code works unprivileged-separated-less, so rollout order is free.
- External archive: a separate database `auditarchivedb` with its own roles (`audit_archive_writer` INSERT+SELECT only; `audit_archive_admin` separate login) and append-only triggers; exporter job in auth-svc ships rows idempotently by (org, seq) with retry; verifier recomputes the chain **inside the archive** and reconciles against authdb (missing / altered / reordered / extra). Retention is a floor-enforced admin-only function. Not independent of the Postgres superuser; a periodic off-host anchor is documented as the remaining control.

**D5 — MFA.** Transfer requires `stepUp` (password + TOTP/backup code, existing `verify_step_up` with identity lockout) from the current Owner, who must be MFA-enrolled, and a successor with `mfa_enrolled = true` read from the database (no JWT claim is consulted). The `orgs` owner trigger also requires `mfa_enrolled` for any owner change except the founder assignment (`NULL → created_by`), so the SQL path cannot bypass it. WebAuthn-only Owners cannot step up with the existing verifier (known limitation, documented).

**F-11 — Owner-only administration of admins** in `rbac_policy.assert_member_mutation_allowed`: an Admin may not demote, suspend, remove, or grant `org_admin` to anyone who is (or becomes) an admin; admin invites are Owner-only. *Judgement call, one condition to reverse:* granting `org_admin` is included because plan §9 specified it.

**M23 — locking review** is recorded in P4.6 once experiments are run.

## P4.2 Requirement status

| Requirement | Result | Where |
|---|---|---|
| **F-06** versioned revocation across services | **Implemented, tested.** Covers all 8 JWT verification sites in 9 services: auth-svc, task, billing, telemetry, integrations, sticky (Python); messaging-svc and notification-svc (one shared Go `jwtauth` site); ws-gateway. (Found by grepping every `jwt.decode`/`ParseString` in the repo.) graph-gw and delivery-svc verify no user tokens. | §P4.1, `docs/operations/OWNER_GOVERNANCE.md` §3 |
| Fail-closed policy | Admin tokens and every non-GET request: 503 when Redis is unreachable or its sentinel is missing. **One fallback**: an ordinary member's GET/HEAD/OPTIONS (≤ the token's own 300 s). Not unconditional fail-open. | `authz_version.py`, `authzver.go` |
| Alerts | 4 authorization alerts + 3 audit-archive alerts + 1 DLQ alert, validated with `promtool check rules` (8 rules). | `infra/observability/prometheus/rules/authorization.yml` |
| **F-09** dead-Owner recovery | Runbook only (no super-admin UI, as instructed); `assign_org_owner()` hardened to a two-person, session-revoking, event-emitting, refusable-in-one-transaction operation. 72 h cooling-off flow documented as planned. | `docs/operations/OWNER_RECOVERY.md`, migration 0026 |
| **D3** deletion notices | Implemented on the existing streams: in-app (notification-svc) and email (email-worker); idempotent; retried; per-notice delivery status (`email_consumed.state/attempts/last_error`); expiry warning (`delete_warned_at`, nightly job); owner-less org falls back to the admins; consumers are read-only. | migration 0030, `org_delete_notices.py`, `orgdelete.go`, `worker.py` |
| **D4** audit immutability | Gapless `seq`, DB-enforced chain, single `audit_append()` write path, operator privilege-separation script, external append-only archive with reconciliation, retention floor. Superuser threat **not** claimed to be solved. | migration 0031, `scripts/provision-audit-roles.sql`, `infra/postgres/audit/archive-init.sql`, `audit_archive.py` |
| **D5** successor MFA | Successor must have *verified* MFA (flag **and** a TOTP secret; read from the database); Owner must complete a step-up in the request; DB trigger blocks every other path; domain errors `SUCCESSOR_MFA_REQUIRED`, `OWNER_MFA_REQUIRED`, `STEP_UP_REQUIRED`; UI states the requirement and disables ineligible successors. | migration 0028, `ownership_service.py`, `TransferOwnershipDialog.tsx` |
| **F-11** Owner-only admin governance | Role change, suspend, reactivate, remove, grant admin, admin invites. Enforced in the backend (web, desktop and mobile all go through it); the UI hides the controls. A code-path allow-list test pins every writer of roles/status. No internal route or job can change another admin: billing's "suspension" is billing-svc's own state, not `users.status`. | `rbac_policy.py`, `members_service.py`, `invites.py` |
| **M23** | Investigated; **both locks retained**; each now has a test that fails without it. | `OWNER_GOVERNANCE.md` §7 |

**Judgement calls, reversible in one condition each:** (1) granting `org_admin` and admin invites are Owner-only (the brief lists remove/suspend/demote/modify; granting was in plan §9); (2) an org with no Owner on record freezes admin management until one is assigned; (3) a member's non-GET requests fail closed during a Redis outage, because the brief permits a fallback only for read-only operations; (4) `assign_org_owner()` refuses an org with a deletion pending.

## P4.3 Files changed (Phase 4)

**New:** migrations `auth-svc/0028_owner_mfa`, `0029_authz_version`, `0030_org_delete_notices`, `0031_audit_integrity`; `email-worker/0005_notice_delivery_status`. auth-svc `app/authz_publish.py`, `audit_archive.py`, `org_delete_notices.py`, `jobs/audit_reconcile.py`. `services/shared/authz_version/` (Python), `services/shared/authzver/` (Go). `notification-svc/internal/consumer/orgdelete.go`. `scripts/provision-audit-roles.sql`, `…-revert.sql`; `infra/postgres/audit/archive-init.sql`; `infra/observability/prometheus/rules/authorization.yml`; `docs/operations/OWNER_GOVERNANCE.md`, `OWNER_RECOVERY.md`. Tests: auth-svc `test_admin_governance`, `test_ownership_mfa`, `test_authz_version`, `test_org_delete_notices`, `test_audit_integrity`; `tests/test_authz_guard.py` in task, billing, telemetry, integrations, sticky; `shared/authz_version/tests`; `shared/authzver/authzver_test.go`; `shared/jwtauth/authz_test.go`; `ws-gateway/internal/server/authz_e2e_test.go`; `notification-svc/…/orgdelete_test.go`; `email-worker/tests/test_org_delete_notice.py`.

**Modified (Phase 4 edits):** auth-svc `rbac_policy.py`, `members_service.py`, `invites.py`, `ownership.py`, `ownership_service.py`, `schemas_admin.py`, `security/auth_dep.py`, `security/keys.py`, `middleware.py`, `service.py`, `main.py`, `routes/org_lifecycle.py`, `routes/internal.py`, `events/outbox.py`, `events/poller.py`, `jobs/purge_orgs.py`, `jobs/redact_expired_secrets.py`, migration `0026`; requirements + Dockerfiles of the 6 Python services; `go.mod/go.sum/Dockerfile` of messaging-svc, notification-svc, ws-gateway; `shared/jwtauth/jwtauth.go`; ws-gateway `auth`, `hub`, `server/{handlews,renew,writeloop,conn,turn,presence_http,health}.go`, `metrics`, `cmd/ws-gateway/main.go`; email-worker `worker.py`, `templates.py`; notification-svc `events`, `consumer.go`; web `MemberAdmin.tsx`, `TransferOwnershipDialog.tsx`, `MemberDetail.tsx`, `InvitePage.tsx`, `notificationDestination.ts`, `NotificationsPanel.tsx`, shared `domain.ts` / `client.ts`, the 9 `members.json` locales; mobile `AdminTab.tsx`, `MemberDetailScreen.tsx`; existing auth-svc tests adjusted to the new rules (admin-governance, MFA-enrolled seeds, two-person recovery).

## P4.4 Database changes

| Migration | Change |
|---|---|
| 0026 (edited in place; never applied outside scratch) | `assign_org_owner()` → 5-arg, two-person, deletion-pending refusal, former-Owner session revocation, `org.ownership_recovered` event; `org_owner_assignments.requested_by` |
| 0028 | `user_has_verified_mfa()`; owner trigger requires it (except the founder assignment NULL→`created_by`) |
| 0029 | `users.authz_version`, `authz_changed_at`; `authz_bump()`; triggers on `user_roles`, `users(status,org_id)`, `orgs(owner_user_id)` |
| 0030 | `orgs.delete_warned_at` |
| 0031 | `audit_log.seq`, `hash_version`, unique `(org_id, seq)`, `audit_log_chain_guard`, `audit_append()`, `audit_purge_org()` |
| email-worker 0005 | `email_consumed.state` += `failed`; `attempts`, `last_error` |
| Operator-run (not migrations) | `provision-audit-roles.sql`; `archive-init.sql` (new database `auditarchivedb`) |

All additive; `check-migration-backcompat` reports "ok" for each. `check-migrations` reports only the pre-existing duplicate-version problems in messaging-svc and task-svc.

## P4.5 Test results (all executed in this session)

| Suite | Result |
|---|---|
| auth-svc unit | 464 passed |
| auth-svc integration (excl. `test_admin_success_paths.py`, needs Docker) | **318 passed** (was 224; +94; includes the review fixes) |
| `shared/authz_version` (real Redis) | 11 passed |
| Per-service guard tests (task, billing, telemetry, integrations, sticky; real Redis, really-signed JWTs) | 5 × 5 passed |
| task / telemetry / integrations / sticky / billing unit suites | 216 / 189 (+2 skipped) / 176 / 58 / 40 passed |
| email-worker | 271 passed (9 new) |
| Go `shared/authzver` (real Redis) / `shared/jwtauth` | 11 / 4 passed |
| Go ws-gateway (all packages; `internal/server` with a real Redis) | passed, incl. 5 new authorization e2e tests |
| notification-svc consumer (real Postgres) | 7 new tests pass |
| web: member / org / notification / routes tests; shared vitest | pass; shared 295 passed (40 files) |
| `tsc --noEmit`: packages/app, packages/shared, apps/mobile | clean |
| `check-locales` | OK (2793 keys, 8 locales) |
| `promtool check rules` | 8 rules OK |

**Not run / failing and not mine:** `test_admin_success_paths.py` (needs Docker/testcontainers). Failing in files this phase never touched: messaging-svc `internal/api` (2 tests: "`leaveCall` is gone from calls.go"), notification-svc `TestGlobalFeedCarriesEveryProducersNotificationsInOneNewestFirstList`, web `CallRoom*`, `CallTile`, `CallSpeakerFilmstrip` (mock error), `telemetryQueue`, `useWhatsAppMediaForward`. Other Claude sessions were editing the same tree while this ran (one `tsc` run failed transiently in `src/activity/engine.test.ts`, then passed). **Not tested anywhere:** a real Kafka broker (the consumers are tested at their handler boundary), a real SMTP server, the production Redis/Postgres topology, TLS (`rediss://`) to Redis, and a multi-node ws-gateway.

## P4.6 M23 — the locking review

Question-by-question answers are in `docs/operations/OWNER_GOVERNANCE.md` §7. In one paragraph: the **database triggers** (`FOR SHARE` on the candidate's rows, BEFORE-ROW guards that lock the tuple *then* read the committed owner) are what make the Owner invariant hold for any interleaving, with or without any application lock. The **per-org advisory lock** is what serializes the application's own check-then-act decisions and gives the loser a clean domain error; the **`orgs … FOR UPDATE`** is what serializes the transfer against writers that do not take the advisory lock (an operator running `assign_org_owner()`). The surviving mutation was therefore an *untested* redundancy, not a dead one: two new tests (a role change must wait behind an in-flight transfer; a transfer must wait for and then defer to an operator's in-flight assignment) fail without the advisory lock and without the row lock respectively. A structural test pins "every writer takes the org lock before its first write" and the identity → org → row → users → roles → audit order. Race tests repeated 12 times (156 runs): no deadlock, no flake. **Neither lock is removed.**

## P4.7 Mutation testing (disposable copies, fresh database per mutation)

| Group | Mutants | Caught |
|---|---|---|
| Phase 3 (M1–M22) | 22 | 22 |
| M23 variants: advisory lock only / row lock only / both | 3 | 3 (the first two needed the new tests) |
| F-11, MFA, authz-version triggers and minting, publisher ordering and ratchet, notices, audit chain, archive (P1–P25) | 25 | 25 |
| Shared Python guard (stale accepted, admin fails open, sentinel ignored, writes fall back, missing claim accepted, prod starts without Redis, no fail-fast) | 7 | 7 |
| Fixes after the independent review (Owner MFA disable route and trigger, stale admin invite, `super_admin` from data/mint, governance before billing, exporter mid-batch hole) — added after §P4.9 | 7 | 7 |
| Go guard + wiring (stale accepted, admin fails open, sentinel ignored, missing claim accepted, `jwtauth` skips guard, ws handshake / ping tick / renewal skip the check, announcement does not close) | 9 | 9 |

Honesty notes: three first attempts were invalid mutants (a syntax error in the mutation; a Go build error) and were rebuilt; M23a/M23b *survived* until the two locking tests above were written; P21 and P25 first survived (a bad mutation; a test that an unrelated assertion also satisfied) and were fixed by a corrected mutation and a sharper test. No mutant was dropped.

## P4.8 Remaining limitations

- **Superuser / `audit_owner` / `audit_archive_admin` on the shared cluster** can rewrite both audit copies; only an off-host anchor (operator practice, documented) detects a consistent rewrite or a double tail-truncation.
- **Direct-SQL changes** are enforced at the next reconcile (≤ ~20 s), not instantly.
- **Redis outage ⇒ members are read-only** and administrators are locked out (503) until it returns — the intended safe state, but an availability cost.
- The archive retains a **purged org's** audit entries for the retention period — needs a legal/retention decision. `admin_audit_log` is not yet covered by the sequence/archive.
- **TOTP/backup codes only**; WebAuthn was removed in 0020, so an Owner with neither cannot transfer.
- The step-up 401 triggers the client's silent refresh-and-retry once, so a wrong password counts twice toward the identity lockout (pre-existing behaviour of every step-up endpoint).
- Pending admin invites created by non-Owner admins before the deploy stay valid until they expire.
- Mobile has no transfer flow; Owner transfer requires web/desktop.
- Email delivery status lives in `email_consumed`; email-worker has no `/metrics`, so its failures are watched via the DLQ topic offset and the table.


## P4.9 Independent review

A fresh reviewer (a separate agent, read-only, given the guarantees to attack but **not** told the code was correct; it was time-boxed and stopped when asked, 78 tool calls over ~67 minutes) inspected the actual code. It reported 16 items; the "checked and found clean" list covers every JWT verification site and both guard twins, `av` type handling, the Lua ratchet, the refresh/suspend race, the lock order and the SECURITY DEFINER search paths. **Not reached:** the rest of the recovery runbook, whether any Go route sits outside the JWT middleware, graph-gw, the internal-token trust boundary.

| # | Severity | Finding | Disposition |
|---|---|---|---|
| 1 | Medium | The Owner could switch their own MFA off (`/auth/mfa/disable`), so "Owner always has MFA" was false | **Fixed**: the route refuses the Owner (409 `OWNER_MFA_REQUIRED`); trigger `users_owner_mfa_guard` (0028) refuses any writer; 3 tests, 2 mutations caught |
| 2 | Medium | `orgs.deleted_at` can be forged by the application role (it also writes `delete_requested_at`/`purge_after`), lifting the Owner and audit guards; `audit_purge_org` is unchecked | **Open.** Fix: trigger fixing the grace window and refusing backdating; `audit_purge_org` to verify a tombstone. Existing tests backdate these columns as setup and would need a superuser helper |
| 3 | Medium | The application role owns the guarded tables and triggers and can disable or replace them | **Open, documented.** Fix: a separate NOLOGIN schema-owner role; migrations under a different role |
| 4 | Medium | Admin invites survived their issuer losing authority (F-11 bypass at accept time) | **Fixed**: accept requires `invited_by` to be the current, active Owner (under the org lock); pre-deploy and stale admin invites now die; 3 tests, 1 mutation caught |
| 5 | Medium | `super_admin` could be produced from the `roles` table and then skips every guard | **Fixed**: `roles_for_user` never returns it; `mint_access_token` refuses it unless the super-admin login asks; 2 tests, 2 mutations caught |
| 6 | Medium | Raw `UPDATE orgs SET owner_user_id` and `assign_org_owner` (callable by the app role, "two people" = two strings) leave no evidence; the founder exemption trusts `created_by` | **Open, documented.** Fix: an AFTER-UPDATE definer trigger always recording `session_user`; revoke EXECUTE from the application role |
| 7 | Medium | The audit hash is unkeyed and the DB does not verify it; `audit_append` trusts caller-supplied `seq`/`prev_hash`/`entry_hash`/`at` | **Open, documented.** Fix: compute hash and `at` inside the definer function with an HMAC key only `audit_owner` holds |
| 8 | Low–Medium | Reconcile can never go green after a legitimate purge; the archive keeps shredded orgs' IP/UA metadata | **Open, documented.** Fix: archive-side purge tombstone |
| 9 | Low–Medium | Exporter hole check covered only each batch's first row; archive writer has no chain guard; retention floor rests on a GUC | **Partly fixed**: every row in a batch must continue seq and hash (test + mutation). Writer chain trigger, conflict comparison and the GUC floor remain **open** |
| 10 | Low–Medium | Any authenticated member can drive audit-table scans and failure-audit writes through the transfer endpoint | **Open, documented** (index on the operation id; Owner check before replay lookup; per-actor limit) |
| 11 | Low | Admin governance ran after the billing call | **Fixed**: checked in the pre-check; test shows billing is never reached; 1 mutation caught |
| 12 | Low | Deletion/cancellation need no step-up | **Open** (recommend `verify_step_up`; needs a UI field) |
| 13 | Low | Owner email is on Kafka via `user.created` | **Documented**: the guarantee applies to the `org.delete_*` events only |
| 14 | Low | Identity lockout can be used against the Owner | **Open, pre-existing design**, documented |
| 15 | Low | ≤20 s publish gap for transactions held open >30 s; 90 s sentinel TTL makes an auth-svc outage platform-wide fail-closed for admins/writes; shared Redis password lets any compromised service write keys; forged Kafka messages can re-send notices; notices lost if email-worker lags >7 days; admins can still end other admins' sessions / revoke admin invites | **Documented**, none changes the headline guarantees (the sentinel TTL is the designed fail-closed trade) |
| 16 | Info | Already-joined LiveKit sessions and signed media grants are outside authz versioning; super-admin tokens are unversioned by design | **Documented** |

After the fixes: auth-svc unit 464 and integration **318** pass; 7 further mutations (R1–R7) are all caught. Total mutants across Phases 3–4: **73, all caught** (22 + 3 + 25 + 7 + 9 + 7). The reviewer's open items 2, 3, 6, 7 are the same class — *the application's own database credentials are not a trust boundary for the Owner and audit guards* — and are the reason this report does not say GO.

## P4.10 Deployment dependencies

Redis reachable from nine services with `noeviction`/AOF; `TB_ENV=production` everywhere; for audit privilege separation, a superuser to run `provision-audit-roles.sql` and create `auditarchivedb` (two role passwords); email-worker 0005 before or with the new worker; nothing else new. Order and checks: `docs/operations/OWNER_GOVERNANCE.md` §4.

## P4.11 Rollback considerations

Code rollback is safe against the schema (the triggers only add refusals) **in this order: other services → auth-svc** (a verifier without `av` minting would refuse every non-super-admin token). The audit privilege separation is reversible with `provision-audit-roles-revert.sql`; the archive database can simply be left unused. The new columns (`authz_version`, `seq`, `delete_warned_at`) are harmless to older code, **but older auth-svc replicas cannot write audit rows once privilege separation is applied** (they INSERT directly) and cannot create orgs after 0027 — drain them first. Removing the guards is a deliberate manual `DROP TRIGGER` list (see Phase 3 §7, plus `users_owner_mfa_guard`, `user_roles_authz_bump`, `users_authz_bump`, `orgs_authz_bump`, `audit_log_chain_guard`).

## P4.12 Production-readiness assessment and verdict

| Acceptance criterion | Met? |
|---|---|
| All services consistently reject stale privileged authorization | **Yes** for all 8 verification sites, with real Redis, really-signed tokens, and a ws-gateway e2e. Not tested: multi-node gateway, TLS Redis. |
| Redis failures cannot silently preserve stale admin privileges | **Yes** (sentinel + fail-closed for admins and writes); costs availability (§P4.8) |
| Dead-Owner recovery documented and controlled | **Yes** (runbook + hardened function); the DB cannot prove two distinct humans (#6) |
| Deletion notifications operationally integrated | **Yes** at handler boundaries; no real Kafka/SMTP run |
| Audit has independent tamper evidence | **Yes against the application role's ordinary misuse and against loss/alteration**; **no** against a superuser, nor a forged self-consistent entry from the application role (#7) |
| Successor MFA mandatory; Owner cannot drop it | **Yes** |
| Admin-versus-admin governance enforced | **Yes**, including accept-time and billing order |
| Ownership invariants intact | **Yes against everything but the table owner** (#2, #3, #6) |
| Existing functionality works / regression passes | **Yes** for everything this work touches; pre-existing unrelated failures listed in §P4.5 |

**Verdict: CONDITIONAL GO — meaning "ready for deployment review", not permission to deploy.** It is not an unconditional GO because the independent reviewer found four confirmed Medium issues (#2, #3, #6, #7) that all reduce to one design decision, which is not a bug in any single line: the application's database role owns the guarded tables. Conditions before anyone approves a production deployment:

1. Decide, in writing, whether the application's database credentials are inside or outside the threat model for the Owner and audit guards. If outside: do the schema-owner split (#3), the `deleted_at` window (#2), recorded Owner changes (#6) and the keyed audit hash (#7) first. If inside: accept #2/#3/#6/#7 explicitly and keep the compensating controls (archive, alerts, off-host anchor).
2. Run the full ordered deployment on a restored copy of production data, including `org_owner_review` and the Phase 2 pre-flight, and confirm every service reaches Redis.
3. Run the actual Kafka → notification-svc/email-worker path and a real SMTP once on a scratch stack (not exercised here).
4. A second independent review of the fixes made after the first (#1, #4, #5, #9, #11): they were tested and mutation-checked by the author only.
5. Confirm the archive retention of purged orgs' audit metadata with legal.
6. Decide on step-up for organization deletion (#12).


---

## Merged record: Owner Governance — Phase 2 Security Audit

> **Former file:** `docs/OWNER_GOVERNANCE_PHASE_2_SECURITY_AUDIT.md` (last modified 2026-11-12, SHA-256 `82a389a582eaa289…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Date: 2026-11-04 · Scope: auth-svc Owner/RBAC work from Phase 1 (migration 0026, `rbac_policy.py`, `ownership*.py`, web/mobile UI) and every other writer or consumer of org roles.
Method: **static analysis only**, per the phase restrictions. No migration, test, container, or database was executed; no source was changed. Every statement below is from reading code at the current working tree unless marked *(not reproduced)*. Where I say "confirmed" I mean "the code, as read, does this" — not "I observed it run".

### 0. Corrections to the Phase 1 report

Three statements I made earlier were wrong or overstated. They affect the risk picture:

1. **"Up to an hour" stale-token window is wrong.** `.env`, `.env.prod` and `.env.prod.example` all set `JWT_ACCESS_TTL_SECONDS=300`, and `config.py:31` defaults to 300. The "an hour" wording comes from a stale docstring (`org_lifecycle.py:91-93`) which I repeated. The effective window is **~5 minutes** (assuming the deployed containers use the checked-in env; I did not inspect running containers).
2. **"Idempotent replay" is only partly true** (F-07).
3. **The concurrency test is weaker than I implied.** In my mutation run, removing both locks was caught by only one of the concurrency tests (`..._identical_requests_apply_once`); `..._different_successors_only_one_wins` still passed. I did not mention that. See §13.

### 1. Executive summary

**Verdict: NO-GO for production as it stands** (criteria in §16). The application-layer protections are real and consistently applied on the paths I found: no route in auth-svc lets a non-Owner demote, suspend, remove or transfer the Owner, and no non-Owner can self-modify. But:

- **P1 — org deletion bypasses Owner governance outright** (F-01). Any admin can schedule the whole org for destruction; doing so signs everyone out and blocks *everyone's* login, including the Owner's, so the Owner's window to cancel is the remaining life of an already-issued 5-minute access token.
- **P1 — the database does not guarantee the Owner invariant** (F-02). The trigger guards only `UPDATE OF owner_user_id`. Nothing stops `user_roles`/`users` changes from leaving the Owner demoted, suspended, removed or deleted.
- **P1 (decision) — migration 0026 chooses owners automatically** (F-03) with a rule that can pick the wrong person; no preview has been run. A read-only preview query is in §5.
- Several P2s: any admin can sign the Owner out device-by-device (F-04); the "live" admin check ignores user status (F-05); other services trust role claims for 5 minutes and sockets aren't closed (F-06); idempotency gap (F-07); failure-audit gaps and a mutable audit log (F-08).

None of the P1s is a bug in the transfer workflow itself; the workflow is sound. The gaps are around it.

### 2. Verified architecture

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

### 3. Ownership integrity assessment (§2.1 of the brief)

| Invariant | Guaranteed by | Verdict |
|---|---|---|
| At most one Owner | single column | **DB-guaranteed** |
| Org has exactly one Owner | nothing: column nullable, backfill leaves admin-less orgs NULL, trigger forbids *clearing* but not *never setting*; no auto-assignment when such an org later gets an admin | **Not guaranteed** (app treats NULL as "no owner rules") |
| Owner is an active org member | trigger, **only at the moment `owner_user_id` is written** | Not guaranteed afterwards |
| Owner has `org_admin` | same | Not guaranteed afterwards |
| Owner cannot be demoted / suspended / removed | app policy on 4 paths, serialized by the org lock | **App-guaranteed, not DB-guaranteed** |
| Owner row cannot be deleted | nothing (no FK, no trigger on `users`) | Not guaranteed |
| Ownership moves only by transfer | app + trigger on the column | App + DB (for the column) |

### 4. Database trigger assessment (§2.2–2.3)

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

### 5. Migration 0026 assessment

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

### 6. Authorization bypass assessment — mutation-path matrix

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

### 7. Ownership-transfer assessment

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

### 8. Session and token assessment

- Access token: `roles` claim, 300 s, not revocable. Refresh token: opaque, DB-backed, revocable per user. `/auth/refresh` re-reads roles, so a re-issued token reflects the new role; after role change/transfer the target's refresh families are revoked, so they cannot refresh at all and must sign in again.
- **What stays effective for ≤300 s after demotion/transfer:** every `require_org_admin`-only endpoint in auth-svc (reads + F-04), and every endpoint in **billing-svc** (all `OrgAdminDep` routes incl. purchases/balance, `auth.py:123`), **integrations-svc** (`integrations_connect.py:151`, `app_creds.py:71,137`, `integrations_disconnect.py:59`), **telemetry-svc** (`subject.py:27,37` — reading another member's activity record), **messaging-svc** (channel moderation, `channels_roles.go:42`), **task-svc** (`auth.py:158`). None re-checks the DB.
- **WebSockets:** ws-gateway does not use roles for authorization, but its revoke consumer closes sockets only on `session.revoked` events (`revoke/consumer.go`). `revoke_all_user_tokens` (`service.py:1016`) just flips `refresh_tokens.revoked` and emits **no** such event, so role changes, suspensions and transfers do not close live sockets; they die at token expiry/renewal (renewal needs a fresh token, which the revoked user can't mint). Not Owner-specific; pre-existing.
- Desktop and mobile use the same refresh mechanism (body-token fallback); I found no platform-specific difference in revocation.
- Server-side authorization **does** reject the former Owner's Owner powers immediately (the Owner check reads the DB), independent of token expiry. What persists is *admin-level* reach through claim-only checks, for ≤300 s.

### 9. Organization deletion assessment

Confirmed by reading: `request_delete` (`org_lifecycle.py:83`) needs only `require_live_admin`. It sets `purge_after` (7 days, `config.py:137`), **revokes every refresh token of every user in the org** (`:148`), and emits `org.delete_requested`. From then on `build_session` and `rotate_refresh_token` refuse *all* logins/refreshes for the org (`service.py:701,861`). `cancel_delete` (`:188`) needs a valid access token plus a live admin check. Consequences:

- One compromised or rogue admin can lock out the Owner and everyone else, and the Owner's cancel window is the remaining life of an unexpired access token (≤300 s), after which no one can authenticate to cancel; only an operator can (no admin-panel route touches these columns). I did not find a notification consumer for `org.delete_requested` in notification-svc, so the Owner may not even be told. *(Static reading; not reproduced — worth a scratch-stack check.)*
- `purge_orgs.py:77-82` then deletes `user_roles`, `invites`, **`audit_log`** and `users` for the org, leaving a stub `orgs` row and a `deleted_orgs` tombstone. The Owner-transfer audit history does not survive a purge.
- Cascades: none declared (`ON DELETE CASCADE` absent; the job orders deletes explicitly). External cleanup is by the `org.deleted` event.

**Recommendation: Owner-only deletion** (request *and* cancel by Owner; cancel additionally allowed to any admin is not enough), plus a way for the Owner to cancel without a session (e.g., emailed one-time cancel link or a login carve-out for the Owner while pending deletion), plus notification of the Owner on request. No documented business requirement for "any admin deletes" turned up in what I read (`SECURITY.md` is under uncommitted edit, so I did not rely on it). **Needs your approval.**

### 10. Frontend and mobile assessment

- `MemberAdmin.tsx`: self/Owner/other-admin branches consistent with the server (self → explanation or transfer button; Owner target → no controls). Controls are advisory; every action I traced is re-checked server-side. Old clients keep working: they ignore `isOwner`, their buttons for the Owner return 403 with a readable message.
- `TransferOwnershipDialog.tsx`: eligibility filter is cosmetic (server re-validates); stale pick → `INVALID_OWNERSHIP_SUCCESSOR` returns to the picker. Weak spots: `crypto.randomUUID()` (`:46`) exists only in secure contexts, so an http, non-localhost deployment would throw on open; the operation id is regenerated every time the dialog opens, so idempotency does not survive close/reopen; roster is not pushed, so other open sessions keep stale Owner indicators until refetch; if the roster hasn't loaded `MemberDetail` falls back to a directory-built DTO with `isOwner:false`, briefly showing the "admin" message to the Owner (cosmetic).
- Mobile `AdminTab.tsx`: guards and wording present; **no transfer flow** — the Owner must use web/desktop. Mobile typecheck is red at baseline; I did not re-run it.
- Locales: key parity passes for all 9 (`check-locales.mjs`). The 8 non-English strings are my translations and have not had native review; the confirmation text is legal-ish and should be reviewed.
- Direct API / multi-session / account switching: nothing in the UI is relied on for authorization.

### 11. Audit-log assessment

- Success entry is written in the same transaction as the change (atomic with it) ✔; rolls back with it ✔. Content: ids, role names, operation id, request metadata; no emails ✔. Actor attributed from the principal ✔.
- **Failure entries are best-effort** (`ownership.py:69-95`): separate transaction, errors swallowed with a log line, skipped for status ≥ 500 and 402. A genuine mid-transaction failure (the case the brief cares about) therefore leaves **no** audit record. Failure rows are also only written after `require_org_admin` and billing calls.
- Any live admin can generate `org.ownership_transfer_failed` rows up to the global 120/min budget (`rate_limit.py`), each taking the per-org audit lock — audit-log flooding and lock contention. No tighter budget exists for this route.
- **Immutability is not enforced.** There is no trigger, `REVOKE`, or separate role on `audit_log` anywhere in migrations 0001-0026; the service role can UPDATE/DELETE it. The hash chain makes edits *detectable* by `verify_audit_chain`, but nothing runs that verification on a schedule that I found, and the purge job legitimately deletes the chain.
- Hash-lock collisions (`hashtext` is 32-bit) would only share a lock between two orgs; no corruption.

### 12. Test coverage gaps

What exists proves the application paths on a real Postgres through the real ASGI app. What it does **not** cover:

- Everything in F-01/F-02/F-04/F-05: no test where an admin schedules deletion, no direct `user_roles`/`users` mutation test (the only trigger test covers `orgs.owner_user_id`), no Owner-session-revoke test.
- Auth is overridden (`get_principal`), so JWT verification, `/auth/refresh` after transfer, and access-token expiry are not exercised; revocation is asserted by counting rows in `refresh_tokens`.
- No WebSocket test; no billing-service interaction test (billing is a no-op when unconfigured).
- Concurrency: only identical-operation races are deterministic; the "different successors" and "transfer vs role change" races are timing-dependent and passed even with locks removed. No transfer-vs-suspend, transfer-vs-delete, or transfer-vs-leave tests.
- Migration: backfill and trigger checks I ran by hand are **not in the repo**; CI has no Postgres service for these. No test for rollback/re-run, NULL-owner orgs, or the preview query.
- Replay by a stepped-down owner is tested but asserts the *failing* behavior (see F-07).
- Older-client compatibility is reasoned, not tested. Mobile has no tests for the new branches.
- `tests/integration/test_admin_success_paths.py` needs Docker/testcontainers and was not runnable by me.

### 13. Findings

Legend: **C** = confirmed by reading the code; **P** = potential (needs a scenario I did not run); **D** = business decision.

#### F-01 · P1 · C · Any admin can schedule org deletion and lock the Owner out
- Files: `auth-svc/app/routes/org_lifecycle.py:83-170` (request), `:188-` (cancel); `service.py:701,861`; `jobs/purge_orgs.py:77-82`.
- Root cause: deletion is gated on "live admin", not Owner; request revokes all sessions and the login path refuses the whole org.
- Repro (not run): admin A calls `POST /auth/org/delete` with the slug; Owner's refresh fails; after ≤300 s the Owner cannot sign in to cancel.
- Impact: a single admin defeats Owner governance and can destroy the org after 7 days; audit history is purged with it.
- Existing: typed-slug confirmation, 7-day grace, live admin check.
- Missing: Owner check, Owner notification, session-less cancel.
- Fix: Owner-only request/cancel; let the Owner authenticate while deletion is pending; notify the Owner. **D** — needs your approval.
- Tests: admin (non-owner) gets 403; Owner can request and cancel; Owner can sign in during grace; purge ignores nothing else.

#### F-02 · P1 · C (static) · Database does not enforce the Owner invariant
- Files: `migrations/0026_org_owner.sql:49-81`.
- Root cause: guard only on `UPDATE OF owner_user_id`; nothing on `user_roles`/`users`/`orgs` INSERT; row not locked during the check.
- Repro (not run): `DELETE FROM user_roles WHERE user_id=<owner>` leaves the pointer valid and the Owner powerless.
- Impact: any non-app writer (ops SQL, `scripts/wipe.sql`, hotfix, old replica) breaks the invariant silently; the app then has no recovery path (F-09).
- Existing: app policy on all four mutation paths + advisory lock.
- Missing: triggers on `user_roles` (DELETE/UPDATE) and `users` (UPDATE status / DELETE) refusing changes to the current owner unless the same transaction is moving ownership or the org is being purged; INSERT check; consider a periodic invariant query + alert.
- Tests (scratch PG, committed): each direct mutation above is rejected; purge still works; transfer still works.

#### F-03 · P1 · D · Migration auto-selects owners without review
- Files: `0026:23-41`.
- Impact: wrong person becomes Owner of every org whose founder is gone; NULL for admin-less orgs.
- Fix: run the §5 preview on prod data (read-only), have each flagged org confirmed, then either seed explicit owners first or ship the migration with a manual-override table. **D.**

#### F-04 · P2 · C · Any admin can sign the Owner out, one session at a time
- File: `members.py:275-320` (`revoke_member_session`; also `list_member_sessions`).
- Root cause: claim-only gate, no live check, no Owner rule; `_reject_self` only.
- Impact: harassment/DoS of the Owner; compounds F-01. Stale ex-admins can do it for ≤300 s.
- Fix: add `require_live_admin` and `assert_member_mutation_allowed` (owner-target → 403). Test: admin revokes Owner session → 403; Owner revokes own via self-service route works.

#### F-05 · P2 · C · The "live" admin check ignores user status
- Files: `members_service.py:105-116`, `service.py:108-124` (`roles_for_user` has no status/org predicate).
- Root cause: suspension keeps `user_roles` rows (only removal deletes them).
- Impact: a suspended admin with an unexpired token passes `require_live_admin` and can mutate for ≤300 s. Owner governance impact is indirect (the Owner can't be suspended through the app).
- Fix: join `users` and require `status='active'` and matching `org_id`. Test: suspended admin → 403 on role change.

#### F-06 · P2 · C · Role claims trusted for 5 minutes by five services; sockets not closed
- Files: billing `auth.py:123`; integrations `integrations_connect.py:151`; telemetry `subject.py:27,37`; messaging `channels_roles.go:42`; task `auth.py:158`; `service.py:1016`.
- Impact: a demoted admin/former Owner keeps billing, integration-credential and member-activity access for ≤300 s; sockets live until expiry. Pre-existing design; documented trade-off in `config.py`.
- Fix options: accept and document; or emit `session.revoked` on role change/transfer/suspend so sockets close, and gate the highest-value endpoints (billing purchases, integration credentials) with a live check.

#### F-07 · P2 · C · Transfer replay does not return the original result for a stepped-down owner
- Files: `ownership_service.py:144` (live check) before `:63` `_replay`; test `test_replaying_an_operation_id_is_idempotent` asserts 403.
- Impact: lost response + retry shows failure although the transfer committed (the client then also has revoked tokens, so it would see 401 anyway).
- Fix: attempt `_replay` before the live-admin/owner checks (still actor-matched); surface "already applied" on 401 recovery in the client. Test: replay after step-down returns 200 `alreadyApplied` for the same actor.

#### F-08 · P2 · C · Failure auditing is best-effort; audit log is mutable and floodable
- Files: `ownership.py:69-95`; migrations (no immutability); `rate_limit.py` default 120/min.
- Fix: write failure records for 5xx as well (or in a durable outbox); dedicated tighter budget for the route; revoke UPDATE/DELETE on `audit_log` from the app role (purge via a separate privileged job); schedule `verify_audit_chain`.

#### F-09 · P2 · C · Dead Owner has no in-product recovery
- Files: `rbac_policy.py:73-77`, `ownership_service.py:144,155`.
- If the Owner becomes inactive/non-admin (via F-02 paths), only an Owner can transfer, no one may touch the Owner, and the trigger forces any repair to name an *eligible active admin*. Recovery is operator SQL (`UPDATE orgs SET owner_user_id = <active admin>` with bypass on).
- Fix: runbook + invariant check query (see F-02); optionally a super-admin "reassign owner" endpoint with its own audit entry.

#### F-10 · P2 · C (operational) · Rolling deploy and rollback leave a protection gap
- Facts: two replicas per service (`docker-compose.prod.yml`); the first new pod runs 0026 while old pods keep serving; old code has no Owner rules; revert keeps the column/trigger but not the rules; no reconciliation on re-deploy.
- Fix: deploy auth-svc with all old replicas stopped first (brief downtime) or accept a documented window; add the invariant query to post-deploy checks.

#### F-11 · P2 · D · Admin-vs-admin remains unrestricted
- Any admin can demote, suspend or remove any *other* non-Owner admin, so a self-demotion via a peer, or a hostile removal of all other admins, is possible. Your Phase 1 brief said to follow existing policy; the Owner can no longer be targeted. Confirm that is the intended end state.

#### F-12 · P3 · C · Successor eligibility is minimal — **D**
- Email-unverified, MFA-less, or identity-locked admins can become Owner. Decide whether to require `email_verified` and (when the org mandates it) MFA enrollment.

#### F-13 · P3 · C · Billing is called before authorization
- `ownership.py:25-60`: a non-Owner admin triggers billing reservation/compensation calls and can learn 402/503 before getting 403; restore uses `roles[0]`. Fix: do the Owner check first (cheap pre-read) or move billing after.

#### F-14 · P3 · C · Client details
- `crypto.randomUUID` secure-context dependency; op id regenerated per open; no realtime owner indicator; mobile lacks transfer; non-English strings unreviewed. Also stale docstrings claiming a 15-minute/1-hour token life (`members_service.py:108`, `org_lifecycle.py:91`) — fix to 300 s to avoid repeating my error.

#### Not findings (checked, no issue found)
Cross-org successor; self-successor; inactive successor; invite acceptance cannot change an active member's role; `internal.py` has no role writes; super-admin panel is read-only for these tables; JWT forgery requires the signing key; lock ordering shows no cycle by inspection.

### 14. Remediation roadmap

1. **Before any deploy (blocking):** decide F-01 (Owner-only deletion) and implement it with session-less Owner cancel + notification; run the §5 preview and resolve every flagged org (F-03); add DB guards on `user_roles`/`users` (F-02) with tests on a scratch PG; fix F-04 and F-05 (small, mechanical).
2. **Deploy plan:** auth-svc first, old replicas drained (F-10); post-deploy invariant query (owner exists, active, org_admin) with an alert; operator runbook for F-09.
3. **Next sprint:** F-07, F-08, F-13; emit `session.revoked` on role/status changes (F-06); live check on billing purchase and integration-credential endpoints.
4. **Decisions for you:** F-11, F-12, whether to make audit truly immutable.
5. **Tests to add (all in repo):** direct-DB mutation tests; deletion governance; refresh-after-transfer via real `/auth/refresh`; deterministic race tests (use barriers/`pg_advisory` hooks rather than `gather`); committed migration backfill test with the §5 scenarios.

### 15. Limitations of this audit

No code, migration, test, container or database was run, so nothing here is observed behaviour; F-01's lockout and F-02's trigger gaps are the two I would most want reproduced on a scratch stack. I did not inspect running containers, so the 300 s TTL is from the checked-in env files. I did not review other sessions' uncommitted work in `docs/` or `packages/shared/src/api/client.ts` beyond my own hunks.

### 16. Production-readiness verdict

**NO-GO.** Unresolved P1 findings affect ownership integrity (F-02), authorization/governance (F-01) and migration safety (F-03). The new Owner workflow itself is correct and well-guarded at the application layer; the path to **CONDITIONAL GO** is: F-01 decided and fixed, F-03 preview reviewed and signed off, F-02 DB guards (or an explicitly accepted, documented limitation with the invariant alert), and F-04/F-05 fixed. Passing tests do not change this: they exercise the application paths, not the gaps above.


---

## Merged record: Owner Governance — Phase 3 Remediation Plan

> **Former file:** `docs/OWNER_GOVERNANCE_PHASE_3_REMEDIATION_PLAN.md` (last modified 2026-11-12, SHA-256 `46b89a61cd2f0abf…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Date: 2026-11-04 · Written **before** implementation. Baseline: branch `Prod-Sid`, 170 changed paths, nothing staged, no commits made. The Phase 2 audit (`OWNER_GOVERNANCE_PHASE_2_SECURITY_AUDIT.md`) is preserved unedited as historical evidence.

### 1. Verification status of the audit findings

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

### 2. Root causes (shared across findings)

1. **Authorization is a property of request handlers, not of data.** F-02, F-04, F-10 and F-01 all exist because rules live in specific routes. Any new route, old replica, or SQL session bypasses them. → Put the invariant in the database; keep route checks as the friendly first line.
2. **"Live admin" is three different things.** Token claim (`require_org_admin`), DB role lookup (`require_live_admin`, ignores status/org/session), nothing (reads). → One centralized helper.
3. **Governance powers were never attached to the Owner**, only to "admin" (F-01).
4. **Ownership assignment was automated where it needs a human** (F-03).
5. **Authorization changes are not propagated**, only refresh tokens are revoked (F-06).

### 3. Architecture of the fix

#### 3.1 Database-enforced Owner invariant (F-02, F-10, part of F-08, F-01)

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

#### 3.2 Explicit ownership assignment (F-03)

Because `0026` was never committed or applied anywhere real, it is **corrected in place** rather than shadowed by a patch migration (a patch could not un-guess assignments already made). New behaviour:
- Backfill assigns **only** the recorded founder (`created_by`) and only if that user is an *active* `org_admin` of that org. No seniority fallback.
- Everything else stays NULL and appears in `org_owner_review` with candidate admins listed for a human.
- Operator assignment: SQL function `assign_org_owner(org, user, approved_by, reason)` writes an append-only `org_owner_assignments` row and updates the owner (trigger validates). Anyone with DB access can still `UPDATE` directly; the function is the documented, recorded path.

#### 3.3 Owner-only deletion and a viable cancel path (F-01)

- `POST /auth/org/delete`: caller must be the **Owner per the database**, re-read under the org lock inside the scheduling transaction (stale JWT, forged claims, former Owner all fail). Orgs with no Owner on record cannot be deleted in-product.
- `POST /auth/org/delete/cancel`: Owner only, same check.
- While deletion is pending, **only the Owner** may sign in/refresh (same password + MFA; no weaker authentication). Everyone else is still refused, so the workspace stays closed. The Owner's own sessions are not revoked by their request. This replaces "cancel needs an access token that expires in 5 minutes".
- Non-Owner attempts (admin/member) → 403 `OWNER_REQUIRED` and an `org.delete_denied` audit row.
- Notification: the existing `org.delete_requested` outbox event is kept; **no consumer exists** (notification-svc / email-worker ignore it). Wiring an email is a cross-service change → outstanding (D3).

#### 3.4 Sessions and live authorization (F-04, F-05)

- One helper `live_authz.require_live_admin(conn, principal)` : user row exists in `principal.org_id`, `status='active'`, holds `org_admin`, org not deleted, and — if the token carries `sid` — that session family is not revoked. `Principal` gains optional `sid`.
- Session endpoints: `revoke_member_session` gets the live check and the Owner-target rule (admins cannot revoke the Owner's sessions; the Owner's self-service route is unchanged).

#### 3.5 Transfer idempotency (F-07)

Replay is evaluated **first**, before the live-admin/Owner checks, and is authorized by identity of the *recorded* actor plus an identical-payload check:
- same `operationId` + same actor + same payload → original result (`alreadyApplied`), even if the actor was since demoted;
- same `operationId` + different payload → 409;
- same `operationId` + different actor → 409 (no disclosure).
A replay requires a currently valid authenticated session of that user in the org (the user may no longer be admin; the response reveals only their own transfer). The Phase 1 test that asserted the failure is rewritten.

#### 3.6 Audit integrity (F-08)

- Failure audit written for **every** error after the actor is authenticated, including 5xx and 402; if the audit write itself fails the failure is logged at error level (cannot be made durable when the database is the thing that failed — documented).
- Dedicated tight rate limit on the transfer route; deletion routes likewise.
- `audit_log` append-only trigger (§3.1).
- Still outstanding: external archival / separate DB role (D4).

#### 3.7 P3 (F-12/13/14)

Successor must be active, have a verified email, and (when the org mandates MFA for admins) be enrolled or within grace — *proposed; see D5*. Billing reservations move after the Owner check. Client items dispositioned in §10.

### 4. Blocking / outstanding decisions (nothing below is implemented until decided)

- **D1 — F-06 cross-service authorization freshness.** Options: (a) *per-user "not-before" in Redis* written by auth-svc on any role/status/owner change and checked in the shared JWT verifiers (Python `jwks_auth`, Go `jwtauth`) and at ws-gateway handshake + ping tick; latency ≈ one ping interval for sockets, immediate for HTTP; adds a hard-ish dependency on Redis (fail-open keeps today's ≤300 s bound; fail-closed risks an outage). (b) per-service live lookups against auth-svc for the sensitive endpoints only. (c) accept ≤300 s and shorten TTL. **Recommendation: (a), fail-open with an alert.** It touches 6 services and two shared libraries, so it should not be done without your agreement.
- **D2 — F-09 dead-Owner recovery.** (a) documented operator runbook using `assign_org_owner` (implemented now, runbook written); (b) a super-admin API with request → cooling-off (72 h) → cancelable by the Owner → completion, notifying all admins. **Recommendation: (a) now, (b) as a follow-up.** An in-product emergency endpoint that is not tied to out-of-band identity verification would be a privilege-escalation path.
- **D3 — Deletion notification channel** (email-worker template vs in-app) for the Owner.
- **D4 — True audit immutability** (separate DB role for the app / external archive).
- **D5 — Successor eligibility policy** (email verified, MFA).
- **F-11 — admin-vs-admin governance** (decision section, §9). Not implemented.

### 5. Compatibility risks

- Org creation on old replicas fails after `0027` (deploy checklist drains first).
- `scripts/wipe.sql` (dev-only) will be blocked by the new guards; it must not be run, and needs an update before any future use.
- Existing integration-test cleanup deletes owner rows; the shared conftest uses `session_replication_role=replica` (superuser-only) for cleanup.
- Clients: new error codes surface through `ApiError.domainCode` (already shipped); old clients show the message text.

### 6. Test strategy

Every guard gets a test that **fails without the guard** (mutation-checked in a disposable copy, never the working tree): direct-SQL attacks on `user_roles`/`users`/`orgs`/`audit_log`; two-connection interleavings for transfer×role-delete and transfer×suspend; deletion authorization matrix; mixed-version simulation (an "old-code" SQL sequence against the new schema); live-authz matrix (suspended, removed, cross-org, revoked session, stale claim); idempotency matrix; migration backfill matrix on scratch DBs; audit append-only. Cross-service freshness tests are written with D1.

### 7. Migration & rollback

- `0026` (corrected in place; untracked): column, founder-only backfill, `org_owner_review`, `assign_org_owner`, `org_owner_assignments`.
- `0027_owner_invariants.sql`: triggers above. Idempotent (`CREATE OR REPLACE`, drop/create trigger).
- Pre-migration check: the `org_owner_review` counts (NOTICE) plus the Phase 2 preview query.
- **Rollback:** do **not** run an older auth-svc image against the new schema as a security rollback (it would fail org creation and could not assign owners). Rolling back *code* to the Phase 1 image is safe against the triggers (they only add refusals). To remove the guards an operator must drop triggers explicitly: `DROP TRIGGER … ` list in the checklist — deliberately a manual, recorded act.

### 8. Rollback of this remediation work itself

All changes are uncommitted working-tree edits plus new files; nothing is deployed. Reverting is `git checkout` of the listed modified files and removal of the new files (listed in the implementation report), at the user's discretion.

### 9. F-11 decision — administrator-vs-administrator authority

**Current behaviour:** any admin can demote, suspend or remove any other non-Owner admin; any admin can mint `org_admin` invites.
- *Security implications:* a compromised admin can strip every other admin (not the Owner); two colluding admins can bypass "no self-demotion" (A demotes B, B demotes A).
- *Operational implications of changing it:* orgs where the founder is gone and several admins share power (common after F-03) could no longer remove a departed admin without an Owner; combined with D2 that makes Owner availability critical.
- **Option A (preserve):** no change. **Option B (hierarchy):** only the Owner may demote/suspend/remove admins, or promote to admin.
- **Recommendation:** B for *removing/demoting admins*, A for ordinary members — but only after D2 is settled, so a missing Owner cannot freeze admin management.
- *Authorization changes if B:* `assert_member_mutation_allowed` gains "target is admin ⇒ actor is Owner". *Tests if B:* admin→admin 403, Owner→admin 200, member-target unchanged.
**Not implemented pending approval.**

### 10. P3 dispositions (planned)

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


---

## Merged record: Owner Governance — Phase 3 Security Validation

> **Former file:** `docs/OWNER_GOVERNANCE_PHASE_3_SECURITY_VALIDATION.md` (last modified 2026-11-12, SHA-256 `c88d99a88fc063f2…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Date: 2026-11-05 · Evidence for `OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md`. Every number below comes from a command run in this session against a scratch Postgres (`127.0.0.1:55444`); nothing touched production or the dev stack.

**Independence caveat.** The tests and mutations were written by the same agent that wrote the fixes. This is not the independent final audit the Phase 3 brief asks for; that has **not** been done.

### 1. Test results (executed)

| Suite | Result |
|---|---|
| auth-svc unit (`tests/`, excluding `tests/integration`) | 464 passed |
| auth-svc integration (all of `tests/integration` except `test_admin_success_paths.py`) | 224 passed |
| `packages/app` — member + DeleteOrgSection files | 14 files, 107 passed |
| `packages/shared` vitest | 39 files, 286 passed |
| `tsc --noEmit` — `packages/app`, `packages/shared` | clean |
| `node scripts/check-locales.mjs` | OK (8 locales match English, 2743 keys) |

**Not run / not runnable:**
- `tests/integration/test_admin_success_paths.py` needs testcontainers/Docker and was not run.
- Mobile typecheck: red at baseline in untouched screens (not re-run).
- Full `packages/app` vitest: red at baseline; judged by the targeted files above.
- No cross-service tests: F-06 is not implemented.

### 2. What the integration tests prove

- **DB invariant (24 raw-SQL/two-connection tests):** the Owner's admin role cannot be deleted or changed, the Owner cannot be suspended, removed, moved or deleted, the owner column cannot be cleared or pointed at an ineligible user, `deleted_at` cannot be set early or reversed, audit rows cannot be rewritten while the org is live. Race tests run two real connections in both orders (transfer vs role delete, transfer vs suspend).
- **API (23 tests):** deletion and cancel authorization matrix (Owner / admin / member / former Owner), Owner stays signed in while others are signed out, live-admin matrix (suspended, removed, cross-org, revoked/expired session), billing never called before authorization, a 5xx during transfer is still audited, rate limits exist and throttle end to end.
- **Transfer (37 tests):** success, validation, replay (same actor + payload only), concurrency (different successors, identical requests applied once, transfer racing a role change returns no 5xx), rollback on mid-transaction failure.
- **Migrations (7 tests, throwaway databases):** legacy-data matrix — only a verified founder is assigned (never the most senior admin); the other seven situations come out ownerless and listed in `org_owner_review` with candidates; re-running preserves decisions and does not silently repair an invalid owner; a failing migration leaves nothing behind; the NOTICE report counts correctly.

### 3. Mutation testing

Method: for each mutation, copy `app/`, `tests/`, `migrations/` to a disposable directory, remove one guard, create a fresh database, run the relevant test files. The working tree was never mutated.

**22 of 23 caught.**

| # | Guard removed | Result |
|---|---|---|
| M1–M2 | `user_roles` / `users` triggers | caught |
| M3 | `FOR SHARE` in the owner-eligibility check | caught (race tests) |
| M4–M6 | `deleted_at` guard, audit append-only, orgs INSERT guard | caught |
| M7–M8 | Owner-only deletion / cancel | caught |
| M9–M10 | Owner revoked with everyone; Owner locked out while pending | caught |
| M11–M14 | session-route Owner rule; live-admin session / status checks | caught |
| M15–M16 | replay ordering; replay payload match | caught |
| M17–M18 | billing before authz; 5xx not audited | caught |
| M19 | migration guesses by seniority | caught |
| M20–M22 | transfer-while-deleting guard; unverified-successor; rate limits | caught |
| **M23** | **per-org advisory lock in transfer** | **SURVIVED** |

**M23, assessed honestly.** The transfer takes the per-org advisory lock and then `SELECT … FROM orgs FOR UPDATE`. Removing only the advisory lock changes no observable outcome: the row lock still serializes transfers against each other, and the trigger's `FOR SHARE` on the user and role rows stops a concurrent demotion from committing around the owner move (that is what the M3 race tests prove). I strengthened the race test (`test_transfer_racing_a_role_change_never_leaves_owner_ineligible` now also asserts no 5xx) and re-ran the mutation; it still survives. I treat it as a redundant defense-in-depth layer, not a test gap I could close without removing the other locks as well. The mutation of removing *both* locks was not run.

### 4. Residual risks

| Risk | Severity | Note |
|---|---|---|
| Demoted/suspended/removed admin's access token stays valid in other services up to 300 s (F-06) | High until decided | D1. TTL value comes from the repo's `.env*` files only; the running prod value was not checked. |
| Orgs without a valid Owner after migration | Operational | Listed in `org_owner_review`; needs a human per org. |
| Dead-Owner recovery is an operator runbook only (F-09) | Medium | D2. |
| Owner is not notified of a deletion request (F-01 remainder) | Medium | D3: the `org.delete_requested` event has no consumer. |
| DB superuser / table owner can disable triggers; `TRUNCATE` unguarded | Medium | D4. |
| Admin-vs-admin removal remains possible (F-11) | Per decision | Not implemented by instruction. |
| Old replicas cannot create orgs after 0027 | Operational | Drain order in the checklist. |
| Other writers to authdb outside this repo | Unknown | Could not be checked. |
| Translations of the new strings are unreviewed | Low | |

### 5. Verdict

**NO-GO** for deployment readiness. F-01 (notification), F-06 and F-09 are open, and the independent final audit has not been performed. Even when those are decided, this verdict means at most "ready for deployment review", not permission to deploy.
