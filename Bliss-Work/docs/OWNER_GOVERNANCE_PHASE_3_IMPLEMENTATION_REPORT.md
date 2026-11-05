# Owner Governance — Phase 3 Implementation Report

Date: 2026-11-05 · Branch `Prod-Sid` · **Nothing is committed, pushed or deployed.** All changes are uncommitted working-tree edits plus new files. Nothing was run against production or the dev stack; every database used was a throwaway Postgres on `127.0.0.1:55444`.

Companion documents: `OWNER_GOVERNANCE_PHASE_2_SECURITY_AUDIT.md` (findings, unedited), `OWNER_GOVERNANCE_PHASE_3_REMEDIATION_PLAN.md` (architecture §3 is the design reference for the Owner model; decisions D1–D5 and F-11 in §4/§9), `OWNER_GOVERNANCE_PHASE_3_SECURITY_VALIDATION.md` (evidence).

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
