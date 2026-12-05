# Owner governance, owner recovery and analytics/meeting governance

## Purpose

Single reference for (1) how an organization's **Owner** is modelled, protected, transferred and recovered; (2) how stale authorization is rejected across services (finding F-06); (3) audit-log integrity; (4) what was implemented and tested in the Owner-governance phases 3–4; (5) the operator runbook for a dead Owner; and (6) the 2026-11-25 analytics / project-visibility / meeting-duration governance requirements.

**Audience:** whoever deploys, monitors or recovers the platform. The recovery runbook (section 8) is for exactly two people: a support/operations engineer (the *requester*) and a security or operations lead (the *approver*).

## Scope and status

| Item | Status |
|---|---|
| Owner model, DB triggers, transfer, deletion rules (migrations 0026–0031, auth-svc) | **Implemented / verified in scratch environments only** (throwaway Postgres 127.0.0.1:55444, scratch Redis). **Not deployed** as of the source documents (2026-11-05). |
| Authorization-version (`av`) propagation, all 8 JWT verification sites | **Implemented / verified** (real Redis, really-signed JWTs) in scratch; not deployed |
| Deletion notices (in-app + email) | **Implemented / verified at handler boundaries**; real Kafka/SMTP never exercised |
| Audit chain, privilege separation, external archive | **Implemented / verified** in scratch; privilege separation and archive are operator-provisioned, not applied anywhere |
| Super-admin recovery request with 72 h cooling-off | **Not implemented** (documented as the intended shape, section 8.8) |
| Independent-review verdict | **CONDITIONAL GO = ready for deployment review, not permission to deploy** (section 10) |
| Analytics / project visibility / meeting limits (requirements 1–6) | **Implemented / tested** in throwaway containers on 2026-11-25. Requirement 6 not exercised end to end. Deployment state **Unknown** (not re-checked) |

Deployment state: the 2026-11-05 documentation audit observed that the production image then running (commit `99244974`) did **not** contain migrations 0026 or 0029 (0031 is newer still). Nothing in the source documents says the owner-governance work was deployed later; treat it as **not deployed / Unknown** until a current deployment record proves otherwise. Do not read any "Implemented" below as "live".

---

## 1. Governance model

### 1.1 Roles

| Role | Definition |
|---|---|
| **Owner** | The single admin named in `orgs.owner_user_id` (nullable column, no FK on purpose: users are purged separately). At most one per org. |
| **Admin** | Anyone holding `org_admin` (`user_roles`). |
| **Member** | Everyone else. Cannot reach member-management endpoints (`require_org_admin` 403s; `require_live_admin` re-checks the database so a stale token cannot). |
| **super_admin** | Platform operator. Belongs to no `users` row and carries no `av`. `roles_for_user` never returns it; `mint_access_token` refuses to produce it unless the super-admin login asks (review fix #5). |

`Role = Literal["org_admin","member"]`. `created_by` on `orgs` is founder history, separate from the Owner.

### 1.2 Rules and where each is enforced

| Rule | Enforced by |
|---|---|
| Every live org has at most one Owner; the Owner is an *active admin* of that org with *verified MFA* and cannot switch MFA off | `orgs.owner_user_id` + triggers on `orgs`, `user_roles`, `users` (0027, 0028). Hold for the application, older replicas and ordinary SQL sessions. **They do not hold against the table owner**: the application's DB role owns these tables and can `DISABLE TRIGGER` / `CREATE OR REPLACE` (section 10) |
| Only the Owner can **delete** the org, **cancel** the deletion, or **transfer** ownership | API (`require_live_owner`), re-checked from the DB inside the transaction under the org lock; stale JWT, forged claim or former Owner all fail. An org with no Owner on record cannot be deleted in-product |
| Transfer needs the successor's **verified MFA** and the Owner's **fresh step-up** (password + TOTP/backup code) | API; the successor rule is also a DB trigger (0028) |
| **Owner and admins hold the same member-management authority**: either may promote, demote, suspend, reactivate or remove any other admin or member, and invite with any role (changed **2026-11-23**). The one exception is the Owner as a *target*: nobody except an ownership transfer can demote, suspend, remove or otherwise change them, and the Owner cannot do it to themself either | `rbac_policy.assert_member_mutation_allowed` (self → 409 `OWNER_TRANSFER_REQUIRED` for the Owner, 409 `SELF_ROLE_MODIFICATION_NOT_ALLOWED` for others; target = Owner → 403 `INSUFFICIENT_ROLE_PERMISSIONS`) used by role change, suspend, reactivate, remove, leave; plus the DB triggers of 0027. Admin invites are honoured at acceptance only while the issuer is still an active admin (`invites_service.accept_invite_tx`; otherwise refused like an expired invite, 400 "invalid or expired invite"). Admin-to-admin actions are audited with `meta.targetRole = org_admin` |
| A role / standing / ownership change takes effect **everywhere immediately** | `users.authz_version` bumped by triggers (0029); tokens carry it (`av`); every service checks it against Redis (section 4) |
| The audit trail has a gapless per-org sequence and cannot be forked | chain-guard trigger + `audit_append()` (0031); optional privilege separation + external archive (section 6) |
| The Owner is told when deletion is requested, cancelled, or about to take effect | `org.delete_*` events → notification-svc (in-app) and email-worker (email) |

**Contradiction resolved (F-11).** The Phase 3 plan proposed, and the Phase 4 report states as implemented, "Owner-only administration of admins" (an admin could not demote/suspend/remove/promote another admin; admin invites Owner-only). That rule was **reversed on 2026-11-23**. Current code (`rbac_policy.py` docstring and function; `invites_service.py` accept check against the issuer's *admin* standing, not Owner standing) matches the "same authority" rule above; `assert_admin_governance` and `ADMIN_MANAGEMENT_REQUIRES_OWNER` no longer exist and nothing should reintroduce an actor-is-Owner test for these actions. The older OWNER_RECOVERY text that said "only the Owner can change, suspend or remove an administrator" was stale and is corrected here. Phase 4 tests that pinned Owner-only behaviour were adjusted when the rule changed; their counts below are the 2026-11-05 figures and were **not re-run** for this consolidation.

An org with **no Owner on record** (`owner_user_id IS NULL`) enforces only the self rule: admins administer it normally but nobody has the Owner protections and nobody can transfer or delete it in-product (listed in `org_owner_review`).

### 1.3 Ownership transfer

`POST /auth/org/ownership/transfer`. Request (`TransferOwnershipRequest`, `extra=forbid`): `successorUserId`, `formerOwnerRole` (`org_admin`|`member`), `confirm` (bool), `operationId` (UUID, client-generated once per user intent), `stepUp` (password + live second factor of the **current Owner**). Missing/invalid values return domain errors (not 422) so they are audited. Response: `operationId`, `organizationId`, `previousOwnerId`, `newOwnerId`, `formerOwnerRole` (and `alreadyApplied` on replay).

Rules:
- Only the Owner, per the DB, read `FOR UPDATE` under the org lock. Live-admin check precedes it. Authorization precedes any billing call (F-13).
- Successor: not self, in the caller's org (RLS **and** explicit predicate), `status='active'`, verified email, **verified MFA read from the DB** (flag **and** a TOTP secret, never a JWT claim); foreign and nonexistent ids return an identical message. Owner must be MFA-enrolled and pass `stepUp`.
- Atomic: promote successor → move `owner_user_id` → demote/keep former Owner per `formerOwnerRole` → audit, in one transaction; a guard failure rolls everything back. Revokes refresh tokens of every user whose role changed; `authz_version` bump kills their outstanding access tokens.
- Refused while a deletion is pending: 409 `ORG_DELETION_PENDING`.
- **Idempotency (F-07):** replay is decided *before* the Owner/admin checks; same `operationId` + same actor + same payload + a currently valid member session → original result (`alreadyApplied`), even if the actor was since demoted; different payload or different actor → 409. `stepUp` is ignored when replaying an operation that already committed. The client keeps one `operationId` per intent (persisted until success/cancel).
- Failures of every kind (including 5xx and 402) are audited as `org.ownership_transfer_failed` (best effort if the DB itself is down). Success is audited `org.ownership_transferred` in the same transaction.
- Rate limit (`app/rate_limit.py`): 5 / 60 s per IP on `/auth/org/ownership/transfer`, `/auth/org/delete`, `/auth/super-admin/login`, `/auth/orgs`, `/auth/mfa/disable`; 10 / 60 s on `/auth/org/delete/cancel`.
- Domain errors: `INVALID_OWNERSHIP_SUCCESSOR`, `OWNERSHIP_TRANSFER_FAILED`, `SUCCESSOR_MFA_REQUIRED`, `OWNER_MFA_REQUIRED`, `STEP_UP_REQUIRED`, `OWNER_REQUIRED`, `ORG_DELETION_PENDING`, `OWNER_TRANSFER_REQUIRED`, `SELF_ROLE_MODIFICATION_NOT_ALLOWED`, `INSUFFICIENT_ROLE_PERMISSIONS`, `AUTHZ_PROPAGATION_PENDING` (503). Old clients ignore unknown codes and show the message text.
- Step-up caveat: the client's silent refresh-and-retry means a wrong password may count **twice** toward the identity lockout (pre-existing behaviour of every step-up endpoint).

### 1.4 Organization deletion (F-01)

- `POST /auth/org/delete` and `POST /auth/org/delete/cancel`: **Owner only**. Non-Owner → 403 `OWNER_REQUIRED` plus audit `org.delete_denied` / `org.delete_cancel_denied`.
- Grace period 7 days (`purge_after`). The Owner's own sessions are **not** revoked by their request; during the grace period **only the Owner** may sign in/refresh (same password + MFA), so cancel stays reachable. Everyone else is refused, so the workspace stays closed.
- Owner notices (D3): `org.delete_requested` (+`ownerUserId`), `org.delete_cancelled`, `org.delete_expiring` (24–48 h before purge; emitted once by the nightly 05:00 purge job, which stamps `orgs.delete_warned_at`; if the grace period is shorter, at the next run). Owner-less org falls back to notifying admins.
- A deletion request's mass sign-out bumps `authz_version`.
- Deletion and cancellation do **not** require a step-up (open, section 10).
- `scripts/wipe.sql` is blocked by the guards by design; never run it against a database that has 0027.

### 1.5 Recovery and break-glass

There is no in-product emergency endpoint (deliberate: one not tied to out-of-band identity verification would be a privilege-escalation path). The only supported way to change an Owner without the Owner's consent is the operator SQL function `assign_org_owner()` under the two-person procedure in section 8. It is the break-glass path and runs as a DB superuser/migration role. A superuser can of course also bypass every trigger; that is outside the threat model the repository claims to cover (section 6.3).

---

## 2. Configuration

| Setting | Where | Required | Notes |
|---|---|---|---|
| `REDIS_URL` (or `AUTHZ_REDIS_URL` to override) | auth-svc, task, billing, telemetry, integrations, sticky, messaging, notification, ws-gateway | **Production: yes — the service refuses to start without it** | Already in `.env.prod` and inherited through `x-svc-defaults`. billing-svc and notification-svc did not use Redis before; check each can reach it |
| `TB_ENV=production` | all | yes | Selects the fail-to-start behaviour. Without it a missing URL silently disables the check (dev only) |
| Redis `maxmemory-policy noeviction`, AOF on | bundled Redis | **yes** | Already so in `docker-compose.prod.yml`. An evicting policy could drop a revocation key while the sentinel stays |
| `AUDIT_ARCHIVE_DATABASE_URL` | auth-svc | recommended | `postgresql://audit_archive_writer:…@host/auditarchivedb`. Unset = no independent copy; alert `AuditArchiveNotConfigured` fires after 1 h |
| `JWT_ACCESS_TTL_SECONDS` | auth-svc | — | 300 in `config.py` default and env examples (the 2026-11-05 audit found stale docstrings saying 15 min / 1 h and corrected them) |
| (none) | notification-svc / email-worker | — | Reuse `auth.events`, `AUTH_INTERNAL_BASE/TOKEN`, `WEB_ORIGIN` |

No new secrets other than the archive database's two role passwords.

---

## 3. Database objects and migrations

All additive; `check-migration-backcompat` reported "ok" for each. `check-migrations` reported only pre-existing duplicate-version problems in messaging-svc and task-svc. The runner applies all pending files in **one transaction** under a global advisory lock with `app.bypass_rls` on, and re-runs a file when its checksum changes (0026/0027 are idempotent). 0026 was rewritten in place (it had never been applied outside scratch databases).

| Migration | Change |
|---|---|
| auth-svc 0026 | `orgs.owner_user_id uuid`; **founder-only backfill** (only a recorded `created_by` who is still an active admin of their own org; never a seniority guess — everything else stays NULL); view `org_owner_review`; table `org_owner_assignments` (RLS via `apply_org_isolation`, columns include `requested_by`); function `assign_org_owner(org, new_owner, requested_by, approved_by, reason)` — two-person, refuses a deletion-pending org, revokes the former Owner's refresh tokens, emits `org.ownership_recovered` |
| 0027 | Invariant triggers (table below); `org_owner_review` NOTICE counts at apply time |
| 0028 | `user_has_verified_mfa()`; owner trigger requires it (except founder assignment `NULL → created_by`); `users_owner_mfa_guard` refuses any writer disabling the Owner's MFA |
| 0029 | `users.authz_version bigint NOT NULL DEFAULT 1`, `authz_changed_at`; `authz_bump()`; triggers on `user_roles` insert/update/delete, `users(status,org_id)`, `orgs(owner_user_id)` (bumps old and new Owner) |
| 0030 | `orgs.delete_warned_at` |
| 0031 | `audit_log.seq`, `hash_version`, unique `(org_id, seq)`, `audit_log_chain_guard`, `audit_append()`, `audit_purge_org()` |
| email-worker 0005 | `email_consumed.state` += `failed`; `attempts`, `last_error` |
| Operator-run (not migrations) | `scripts/provision-audit-roles.sql` (+ `-revert.sql`); `infra/postgres/audit/archive-init.sql` (new database `auditarchivedb`) |

### 3.1 Triggers (no bypass flag; exemptions are data states)

| Trigger | Refuses |
|---|---|
| `orgs_owner_guard` (UPDATE OF owner_user_id) | clearing the owner; naming anyone who is not an active org_admin of that org (and, from 0028, without verified MFA). Takes `FOR SHARE` on the candidate's `users`/`user_roles` rows so a concurrent demotion cannot slip in |
| `orgs_owner_insert_guard` | creating an org with an owner already set (org creation INSERTs, creates user+role, then UPDATEs the owner — so old replicas cannot create orgs after 0027) |
| `orgs_deleted_guard` | setting `deleted_at` without a request and an elapsed grace period; ever reversing it. The purge job sets `deleted_at` **first** |
| `user_roles_owner_guard` | deleting/changing the Owner's `org_admin` grant on a live org |
| `users_owner_guard` | deleting, suspending/removing or moving the Owner |
| `users_owner_mfa_guard` (0028) | any writer disabling the Owner's MFA |
| `audit_log_append_only` | any UPDATE; DELETE unless the org is purged (`deleted_at` set) |
| `org_owner_assignments_append_only` | any UPDATE/DELETE |
| `user_roles_authz_bump`, `users_authz_bump`, `orgs_authz_bump` (0029) | not refusals: bump `authz_version` |
| `audit_log_chain_guard` (0031) | any audit row that does not continue the per-org sequence/hash |

Triggers fire on future writes only. Existing invalid data is listed in `org_owner_review` (`problem = 'no_owner'` or `'invalid_owner'`); nothing is auto-repaired. The owner triggers are `SECURITY INVOKER`: with neither `app.org_id` nor `app.bypass_rls` set the eligibility `EXISTS` sees nothing and **fails closed** — an operator doing a manual fix must `set_config('app.bypass_rls','on',true)`.

### 3.2 Writers of the sensitive state (audited 2026-11-04)

`orgs.owner_user_id`: org creation (INSERT then UPDATE), the transfer, `assign_org_owner()`, the 0026 backfill. `user_roles`/`users`: founder, invite accept, role change, `_apply_status` (suspend/remove/reactivate), transfer, purge job, `scripts/wipe.sql` (blocked). Org deletion: `org_lifecycle` request/cancel, purge job. No other service writes authdb; the super-admin panel reads only; `internal.py` has no role/owner/status writes.

---

## 4. Stale-authorization rejection (F-06)

```
 DB change ──trigger──► users.authz_version++     (role, status, ownership; plus explicit authz_bump())
      │
      └─► the mutating request returns only after auth-svc wrote the new version to Redis
          (503 AUTHZ_PROPAGATION_PENDING if it could not — the change IS committed, retry is safe)

 token  = { …roles…, av: <version at mint> }       (read in the same query as roles at mint and refresh)
 verify = signature ✔ → GET authz:ready, authz:v:<user> from Redis → reject if av < stored (401 stale_authorization)
```

Redis keys (written only by auth-svc): `authz:v:{userId}` (monotonic Lua max, 2 h TTL), `authz:ready` (sentinel, 90 s TTL), pub/sub channel `authz:changed` (`<userId>:<version>`). auth-svc re-publishes every user changed in the last 15 minutes and **then** refreshes the sentinel every ~20 s, so a flushed/replaced Redis loses the sentinel and **cannot** silently re-validate a revoked token. Publishing before commit was rejected (a rolled-back transaction would lock the user out); a reconciler loop covers failures.

| Situation | Administrator token (`org_admin`/`super_admin`) | Any non-GET request | Ordinary member token, GET/HEAD/OPTIONS |
|---|---|---|---|
| Healthy | version checked | version checked | version checked |
| Redis unreachable, or sentinel missing | **503 `authorization_unavailable` (fails closed)** | **503** | **allowed** (the single fallback, bounded by the token's ≤300 s lifetime; counted in `authz_check_total{result="degraded_allow_*"}`) |
| Token without `av` (non-super-admin) | 401 | 401 | 401 |

Clients treat the 401 like an expired token (silent refresh). A Redis outage therefore makes the product **read-only for members** and locks administrators out (503) — the designed safe state, an availability cost.

Verifier sites (all 8 JWT verification sites, found by grepping every `jwt.decode`/`ParseString`): Python `services/shared/authz_version` in auth, billing, task, telemetry, integrations, sticky; Go `services/shared/authzver` via `jwtauth` in messaging and notification; ws-gateway. graph-gw and delivery-svc verify no user tokens. **WebSockets (ws-gateway):** checked at handshake, on `auth.renew`, every ping tick (20 s), and every node closes that user's older sockets on `authz:changed`; an admin socket is dropped when Redis cannot vouch for it, a member socket falls back like a member read.

**What is not instant:** a direct-SQL change (no request, so no publish-on-reply) is enforced at the next reconcile, **up to ~20 s**. Ordinary single-session *logout* deliberately does not bump the version; admin-ended sessions, sign-out-everywhere, password change/reset and a deletion request's mass sign-out do. Already-joined LiveKit sessions and signed media grants are outside authz versioning; super-admin tokens are unversioned by design. There is no per-token (`jti`) denylist: a forged/replayed token is rejected only for the *user* it names.

---

## 5. Audit events and notifications

| Event / row | Emitted by |
|---|---|
| `org.ownership_transferred` / `org.ownership_transfer_failed` | transfer (audit log) |
| `org.delete_denied`, `org.delete_cancel_denied` | non-Owner deletion/cancel attempts |
| `org.delete_requested`, `org.delete_cancelled`, `org.delete_expiring` | outbox events on `auth.events` → notification-svc (in-app via dedup `consumed_events`, outbox → WS push) and email-worker (claim/dedup/retry/DLQ; recipient address fetched from auth-svc by `outboxId`, never carried over Kafka; per-notice status in `email_consumed.state/attempts/last_error`). Consumers are read-only: they never touch ownership or deletion state |
| `org.ownership_recovered` | `assign_org_owner()` via outbox |
| `org.deleted`, `org.created`, `org.orphaned`, `org.mfa_policy_changed`, `org.activity_*` | other org lifecycle events present in auth-svc |
| `org_owner_assignments` row | every `assign_org_owner()` call (requested_by, approved_by, reason, assigned_at; append-only) |

The Owner's email is not on Kafka via `org.delete_*`, but is, like every member's, on `user.created`. Failure-audit rows can be driven by any authenticated member through the transfer endpoint (limit: per IP only).

---

## 6. Audit integrity (D4)

### 6.1 Layers, in order of strength

1. **Chain + sequence (0031).** Each new row has `seq` 1,2,3,… per org and an `entry_hash` (hash version 2 covers `seq`; legacy rows keep version 1). A trigger refuses any row that does not continue the sequence from the previous hash — for every inserter. `service.verify_audit_chain` and the internal audit-verify route report a missing, reordered, renumbered or altered entry. A deleted **tail** is invisible to this layer alone. `audit_append()` is the single write path; `audit_purge_org()` the only deletion path (purged orgs only).
2. **Privilege separation (`scripts/provision-audit-roles.sql`, run once by a DB superuser, never by the app).** `audit_log` and its functions move to NOLOGIN role `audit_owner` (functions `SECURITY DEFINER`); `auth_user` keeps `SELECT` and `EXECUTE audit_append()/audit_purge_org()` and loses insert/update/delete/truncate/alter/trigger rights. Re-runnable and reversible (`scripts/provision-audit-roles-revert.sql`). Consequences: a *future* migration that alters `audit_log` must be run by an operator; `scripts/wipe.sql` is blocked; **older auth-svc replicas cannot write audit rows once separation is applied** (they INSERT directly) — drain them first. Before provisioning the same code works, so rollout order is free.
3. **External archive (`infra/postgres/audit/archive-init.sql`, `services/auth-svc/app/audit_archive.py`).** A second database `auditarchivedb` under different roles: `audit_archive_writer` can only INSERT/SELECT; `audit_archive_admin` is a separate login; append-only triggers; retention function `audit_archive_prune` is admin-only with a 365-day floor. auth-svc ships new entries every 30 s (idempotent by `(org, seq)`, resumable), **refuses to archive over a hole in authdb** (every row in a batch must continue seq and hash), and `python -m app.jobs.audit_reconcile` reports every disagreement (deleted from authdb, altered, chain broken on either side, sequence hole). Unshipped entries are *lag*, never a failure. Run it **daily and after any incident**; exit 1 = tampering evidence, 2 = unconfigured. `--org <uuid>` scopes it.
4. **Anchor (operator practice, not code).** `audit_reconcile --anchor` prints the newest archived `entry_hash` per org. Ship that digest daily to storage the database operators cannot write (object-lock bucket, security mailbox, ticket system). It is the only defence against the threat below.

### 6.2 Locking architecture (M23 — why the "redundant" locks stay)

| Layer | What it guarantees |
|---|---|
| **DB triggers with `FOR SHARE`** on the candidate's rows and BEFORE-ROW guards on `user_roles`/`users` (lock the tuple, *then* read the committed owner) | **The invariant itself**, for any interleaving. Sufficient alone for *safety* (two-connection race tests in both orders) |
| **Per-org advisory lock `org_admins:{org}`** (`_lock_org_admins`), taken first by every writer | Orders the application's check-then-act decisions (policy checks, last-admin counts, replay lookup) so the loser gets a clean domain error instead of a trigger exception. **Required**: removing it lets a role change interleave with a transfer (caught by `test_a_role_change_waits_for_an_in_flight_transfer…`) |
| **`orgs … FOR UPDATE` in the transfer** | Serializes against writers that do not take the advisory lock (an operator running `assign_org_owner()`, another service); makes transfer-vs-transfer exact. Removing it lets a transfer overwrite a concurrent operator assignment (caught by `test_a_transfer_waits_for_an_operators_in_flight_assignment…`) |
| Lock order | identity → org_admins → orgs row → users → user_roles → audit chain; pinned by `test_every_writer_of_roles_or_standing_takes_the_org_lock_before_its_first_write`. The one inversion (the authz-version trigger updating `users` from a `user_roles` trigger) runs inside transactions already serialized by the org lock; no deadlock in the 13 race tests repeated 12× (156 runs) |
| Removing both | Caught (`test_concurrent_transfers_to_different_successors…`) — the invariant holds but two transfers both succeed |

**Both locks are load-bearing for different reasons; neither is removable.** (M23 had *survived* the Phase 3 mutation run until these tests were written.)

### 6.3 Remaining threat model, stated plainly

A Postgres **superuser** (or anyone who can become `audit_owner` / `audit_archive_admin`) on the cluster holding both databases can rewrite both copies consistently. Triggers, roles and separate credentials do not stop that, and nothing here claims they do. Truncating the tail of *both* copies is detected only by the off-host anchor. Entries of a purged org are deleted from authdb (by design) but **retained in the archive** for the retention period — a data-retention decision to confirm with legal. `admin_audit_log` (super-admin actions) has its own chain and is not covered by 0031 or the archive.

---

## 7. What was implemented and tested

### 7.1 Finding status (Phase 2 audit F-01…F-14 → current)

| ID | Status | Resolution |
|---|---|---|
| F-01 org deletion by any admin | **Fixed** | Owner-only, session-less cancel path, Owner notified (section 1.4) |
| F-02 DB does not enforce Owner invariant | **Fixed** | 0027 triggers (except against table owner, section 10) |
| F-03 migration guessed owners | **Fixed** | Founder-only backfill; `org_owner_review`; `assign_org_owner()` |
| F-04 any admin can revoke the Owner's sessions | **Fixed** | `DELETE /auth/members/{id}/sessions/{family}` needs a live admin and refuses an Owner target |
| F-05 "live admin" check ignored status | **Fixed** | `members_service._live_state`: user status, org membership, org not deleted, admin role, session family (`sid`) non-revoked and unexpired |
| F-06 role claims trusted ~5 min cross-service, sockets not closed | **Fixed (Phase 4, decision D1 approved)** | Authorization version, section 4 |
| F-07 replay | **Fixed** | Section 1.3 |
| F-08 audit | **Mostly fixed** | Failures audited, append-only for live orgs, governance routes rate-limited, chain + archive; not immune to superuser (6.3) |
| F-09 dead-Owner recovery | **Runbook + hardened function**; 72 h super-admin flow **Not implemented** | Section 8 |
| F-10 rolling deploy | **Fixed by DB enforcement** | Old replicas fail closed on Owner-mutating SQL; they cannot create orgs after 0027 |
| F-11 admin-vs-admin | **Implemented as Owner-only in Phase 4, then reversed 2026-11-23** | Section 1.2 |
| F-12 successor eligibility | **Fixed** | Verified email, active, same org, verified MFA (D5) |
| F-13 billing before authz | **Fixed** | Authorization first |
| F-14 minor | **Fixed / accepted** | Fixed: secure-context UUID fallback (`crypto.randomUUID`), operation id persisted per intent, stale TTL docstrings. Accepted: no realtime Owner indicator, no mobile transfer flow (mobile has guards only), translations (8 non-English locales) need native review |

Decisions D1–D5 (cross-service freshness, recovery shape, notification channel, audit immutability, successor MFA) were approved for Phase 4 and implemented as described above; D2 resolved as "runbook now, super-admin flow as a follow-up".

### 7.2 Main files

auth-svc: `app/routes/rbac_policy.py`, `ownership.py`, `ownership_service.py`, `members_service.py`, `members.py`, `invites_service.py`, `org_lifecycle.py`, `mfa_challenge.py`, `app/authz_publish.py`, `audit_archive.py`, `org_delete_notices.py`, `jobs/purge_orgs.py`, `jobs/audit_reconcile.py`, `security/auth_dep.py`, `rate_limit.py`. Shared: `services/shared/authz_version/` (Python), `services/shared/authzver/` (Go), `shared/jwtauth`. notification-svc `internal/consumer/orgdelete.go`; email-worker `worker.py`, `templates.py`; ws-gateway `auth`, `hub`, `server/{handlews,renew,writeloop,…}`; alerts `infra/observability/prometheus/rules/authorization.yml`. Web: `features/member/TransferOwnershipDialog.tsx`, `MemberAdmin.tsx`, `features/DeleteOrgSection.tsx`, `routes/MemberDetail.tsx`, 9 locales (`members.json`, `org.json`); mobile `AdminTab.tsx` (guards only).

### 7.3 Test results (all executed in scratch environments, 2026-11-05)

| Suite | Result |
|---|---|
| auth-svc unit | 464 passed |
| auth-svc integration (excl. `test_admin_success_paths.py`, needs Docker/testcontainers) | **318 passed** (224 after Phase 3; +94 in Phase 4 incl. review fixes) |
| `shared/authz_version` (real Redis) | 11 passed |
| Per-service guard tests, task/billing/telemetry/integrations/sticky (real Redis, really-signed JWTs) | 5 × 5 passed |
| task / telemetry / integrations / sticky / billing unit suites | 216 / 189 (+2 skipped) / 176 / 58 / 40 passed |
| email-worker | 271 passed (9 new) |
| Go `shared/authzver` (real Redis) / `shared/jwtauth` | 11 / 4 passed |
| Go ws-gateway (all packages; server with real Redis) | passed, incl. 5 authorization e2e tests |
| notification-svc consumer (real Postgres) | 7 new tests pass |
| web member/org/notification/routes tests; shared vitest | pass; shared 295 passed (40 files) |
| `tsc --noEmit` packages/app, packages/shared, apps/mobile | clean |
| `check-locales` | OK (2793 keys, 8 locales vs English; 9 locales total) |
| `promtool check rules` | 8 rules OK |

What the Phase 3 integration tests prove: 24 raw-SQL/two-connection DB-invariant tests; 23 API tests (deletion/cancel matrix Owner/admin/member/former Owner, live-admin matrix, billing never called before authorization, 5xx during transfer still audited, rate limits); 37 transfer tests (success, validation, replay, concurrency, rollback); 7 migration tests on throwaway databases (legacy-data matrix: only a verified founder is assigned; the other seven situations stay ownerless and listed; re-run preserves decisions; a failing migration leaves nothing behind).

**Mutation testing** (disposable copies, fresh database per mutation; working tree never mutated): 73 mutants, all caught — 22 (Phase 3 M1–M22) + 3 (M23 variants) + 25 (F-11, MFA, authz triggers, publisher, notices, chain, archive) + 7 (shared Python guard) + 7 (post-review fixes R1–R7) + 9 (Go guard and ws wiring). First attempts that were invalid mutants were rebuilt; M23a/M23b survived until the two locking tests were written; none dropped. Tests and mutations were written by the same agent that wrote the fixes.

**Not run / failing, not caused by this work:** `test_admin_success_paths.py`; messaging-svc `internal/api` (2 tests "`leaveCall` is gone from calls.go"); notification-svc `TestGlobalFeedCarriesEveryProducersNotificationsInOneNewestFirstList`; web `CallRoom*`, `CallTile`, `CallSpeakerFilmstrip` (mock error), `telemetryQueue`, `useWhatsAppMediaForward`; mobile typecheck red at baseline. **Never tested:** a real Kafka broker (consumers tested at handler boundary), a real SMTP server, the production Redis/Postgres topology, TLS (`rediss://`) to Redis, a multi-node ws-gateway.

### 7.4 Independent review (Phase 4, read-only agent, ~67 min, 78 tool calls)

16 items. "Checked clean": every JWT verification site and both guard twins, `av` type handling, the Lua ratchet, the refresh/suspend race, lock order, SECURITY DEFINER search paths. **Not reached:** the rest of the recovery runbook, whether any Go route sits outside the JWT middleware, graph-gw, the internal-token trust boundary.

| # | Sev | Finding | Disposition |
|---|---|---|---|
| 1 | Med | Owner could switch own MFA off (`/auth/mfa/disable`) | **Fixed**: route refuses the Owner (409 `OWNER_MFA_REQUIRED`); trigger `users_owner_mfa_guard` |
| 2 | Med | `orgs.deleted_at` forgeable by the application role (also writes `delete_requested_at`/`purge_after`); `audit_purge_org` unchecked | **Open.** Fix: trigger fixing the grace window and refusing backdating; `audit_purge_org` verifies a tombstone (existing tests backdate these columns and would need a superuser helper) |
| 3 | Med | Application role owns guarded tables/triggers and can disable them | **Open.** Fix: NOLOGIN schema-owner role; migrations under a different role |
| 4 | Med | Admin invites survived issuer losing authority | **Fixed** (later superseded by the 2026-11-23 rule: accept requires the issuer to still be an active **admin**) |
| 5 | Med | `super_admin` producible from the `roles` table | **Fixed** |
| 6 | Med | Raw `UPDATE orgs SET owner_user_id` / `assign_org_owner` (callable by app role; "two people" = two strings) leave no evidence; founder exemption trusts `created_by` | **Open.** Fix: AFTER-UPDATE definer trigger always recording `session_user`; revoke EXECUTE from the application role |
| 7 | Med | Audit hash unkeyed; DB does not verify it; `audit_append` trusts caller-supplied `seq`/`prev_hash`/`entry_hash`/`at` | **Open.** Fix: compute hash and `at` inside the definer function with an HMAC key only `audit_owner` holds |
| 8 | Low–Med | Reconcile can never go green after a legitimate purge; archive keeps shredded orgs' IP/UA metadata | **Open.** Fix: archive-side purge tombstone |
| 9 | Low–Med | Exporter hole check covered only each batch's first row; archive writer has no chain guard; retention floor rests on a GUC | **Partly fixed** (every row in a batch must continue); writer chain trigger, conflict comparison, GUC floor **open** |
| 10 | Low–Med | Any authenticated member can drive audit-table scans and failure-audit writes via transfer | **Open** (index on operation id; Owner check before replay lookup; per-actor limit) |
| 11 | Low | Admin governance ran after billing call | **Fixed** |
| 12 | Low | Deletion/cancellation need no step-up | **Open** (recommend `verify_step_up`; needs a UI field) |
| 13 | Low | Owner email on Kafka via `user.created` | Documented |
| 14 | Low | Identity lockout usable against the Owner | **Open**, pre-existing design |
| 15 | Low | ≤20 s publish gap for transactions open >30 s; 90 s sentinel TTL makes an auth-svc outage platform-wide fail-closed for admins/writes; shared Redis password lets a compromised service write keys; forged Kafka messages can re-send notices; notices lost if email-worker lags >7 days; admins can still end other admins' sessions / revoke admin invites | Documented (the sentinel TTL is the designed trade) |
| 16 | Info | Joined LiveKit sessions and media grants outside authz versioning; super-admin tokens unversioned | Documented |

Items 2, 3, 6, 7 are one class — *the application's own database credentials are not a trust boundary for the Owner and audit guards* — and are why the verdict is not an unconditional GO.

---

## 8. Operational instructions

### 8.1 Deployment order (not executed anywhere)

Preconditions, all on a **restored copy**, never production: apply 0001–0031 and read `SELECT * FROM org_owner_review` (orgs that need an Owner decided); verify the Owner-selection result — the orgs that received an owner should be exactly those whose `created_by` is still an active admin; confirm Redis reachability from the nine services; confirm no external writer touches authdb `orgs`/`user_roles`/`users` (**Unknown** — not checkable from the repo).

1. **Redis**: confirm `noeviction`, AOF, password.
2. **Database backup.** [WRITE] on the real run.
3. **auth-svc first, both replicas one after the other, no long mixed window.** It applies 0026–0031 and starts minting `av`. Old replicas cannot create orgs after 0027 and cannot touch an Owner (the DB refuses them; the failure surfaces as a 500). Wait **≥ 5 minutes** (one access-token lifetime) so clients hold tokens with `av`; clients refresh transparently.
4. **Other services** (task, billing, telemetry, integrations, sticky, messaging, notification, ws-gateway), any order. They start rejecting tokens without `av`; step 3's wait makes that harmless.
5. **email-worker** (migration 0005; notice handler) and **notification-svc** (notice consumer), either order.
6. **Web/desktop client.** Mobile needs no release for safety.
7. **Provision audit privilege separation** (section 6.1 layer 2) and **the archive**, then schedule `audit_reconcile` daily.
8. **Post-deploy checks:** `SELECT count(*) FROM org_owner_review`; triggers exist in `pg_trigger`; on a test org: create, invite a second admin as Owner and as another admin (both OK), have one admin demote the other and watch the demoted admin's old token die on the next request, confirm an admin gets 403 `INSUFFICIENT_ROLE_PERMISSIONS` trying to demote/suspend/remove the Owner; a transfer with and without the successor's MFA (one `org.ownership_transferred` audit row); request and cancel a deletion and read both notifications; `/auth/org/delete` by a non-Owner returns 403 `OWNER_REQUIRED`; `curl` each service's `/metrics` for `authz_check_total{result="ok"}`; no alert in `authorization.yml` firing.
9. Work through the `org_owner_review` list: one `assign_org_owner()` call per org (section 8.4–8.5).

**Do not** run `scripts/wipe.sql` against any database with 0027.

### 8.2 Rollback

- Code rollback is safe against the schema (triggers only add refusals) **in this order: other services first, then auth-svc.** An auth-svc image that does not mint `av` while the other services run this code makes every non-super-admin token refused. An older image is not a security rollback (it cannot create orgs or assign owners). Older replicas also cannot write audit rows once privilege separation is applied.
- Audit privilege separation: `scripts/provision-audit-roles-revert.sql`; the archive database can simply be left unused.
- New columns (`authz_version`, `seq`, `delete_warned_at`) are harmless to older code. No down-migration exists; the column and tables can stay.
- Removing the guards is a deliberate manual, recorded act: `DROP TRIGGER` for `orgs_owner_guard`, `orgs_owner_insert_guard`, `orgs_deleted_guard` (orgs), `user_roles_owner_guard` (user_roles), `users_owner_guard`, `users_owner_mfa_guard` (users), `audit_log_append_only`, `audit_log_chain_guard` (audit_log), `org_owner_assignments_append_only`, plus the bump triggers `user_roles_authz_bump`, `users_authz_bump`, `orgs_authz_bump`. [WRITE]

### 8.3 Alerts (`infra/observability/prometheus/rules/authorization.yml`)

| Alert | Meaning | First look |
|---|---|---|
| `AuthzPublisherStalled` (critical) | auth-svc has not completed a reconcile pass for 90 s; sentinel about to expire, admins will fail closed | auth-svc logs `authz_reconcile_failed`; Redis health/memory |
| `AuthzPublishFailing` (critical) | writes to Redis failing; changes committed but possibly not enforced elsewhere | Redis `noeviction` + memory, connectivity |
| `AuthzFailClosed` (critical) | a service is returning 503 to administrators/writes | same; the designed safe state |
| `AuthzDegradedFallback` (warning) | member reads running on the documented fallback | Redis |
| `OwnerNoticeEmailDeadLettered` (warning) | email-worker gave up on a message | `SELECT * FROM email_consumed WHERE state='failed'` in emaildb; re-drive from topic `email-worker-dlq` (email-worker has no `/metrics`; DLQ is watched via kafka-exporter offset and the table) |
| `AuditArchiveNotConfigured` / `…ExportStalled` / `…AuthdbGap` | section 6 | `python -m app.jobs.audit_reconcile` |

8 rules, validated with `promtool check rules`. As of the 2026-11-05 audit none of these was loaded in production Prometheus (it had last loaded its config 2026-09-29); current state **Unknown**.

### 8.4 Owner recovery runbook (dead Owner)

> This procedure hands an organization to someone. It is not a way to make an admin more powerful, to help a customer locked out of their *own* account, or to resolve a dispute between admins. If the Owner can still sign in (or be put back by ordinary account recovery), use that and stop.

**When it applies — all must hold:**
1. The organization is live (not deleted, not past grace).
2. Either **no valid Owner on record** (`org_owner_review.problem = 'no_owner'` or `'invalid_owner'`: every org 0026 could not assign a founder to, or an Owner who is no longer an active admin), **or** a valid Owner who is permanently unreachable (left, died, lost every credential) **and** ordinary recovery was tried and failed (password reset to the registered address, then MFA backup codes; record both in the ticket).
3. A **legal authority** for the organization asks, out of band: a contract signatory or the billing/legal contact on the customer account — **not** an admin of the org.
4. The successor is an **existing, active admin of that org with verified MFA**. The DB refuses anyone else; if the right person has no MFA they enrol first.

Not eligible: an org with a deletion pending (cancel first, as the Owner; if no reachable Owner, escalate); a request arriving only through product chat/email/support form; a successor who is not already an admin; creating a new account to be Owner.

**Evidence (attach to the ticket before anything runs):**

| Evidence | Why |
|---|---|
| Requester's identity and authority, verified through a channel you did not receive the request on (call-back to a number already on the customer record) | proves the request is the organization's |
| Written statement naming the successor and why the Owner cannot act | the reason that goes in the audit record |
| Proof the Owner's own recovery was attempted, or why it cannot be (departed employee) | shows last resort |
| The successor's confirmation, from the verified channel, that they accept | prevents assigning someone unaware |
| Output of `SELECT * FROM org_owner_review WHERE org_id = '<org>'` | the system's view and the candidate admins |

**Two-person approval.** The *requester* gathers evidence and prepares the statement. The *approver* — a different person, not in the requester's reporting line for this ticket — reads it and approves in the ticket. Only then does anyone run SQL. `assign_org_owner()` takes both names and refuses if they are the same (case- and space-insensitive); it cannot prove they are different humans, only make "one person alone" unrecordable. Use individually attributable identities (`name@company`), never a shared account.

### 8.5 Execute [WRITE]

Superuser (or migration role) session on `authdb`. One transaction: if any step is refused, nothing is changed or recorded.

```sql
BEGIN;
SELECT set_config('app.bypass_rls', 'on', true);          -- tables are row-level secured

-- 1. Re-check the state and the candidate.
SELECT * FROM org_owner_review WHERE org_id = '<org uuid>';
SELECT id, username, status, user_has_verified_mfa(id) AS mfa
  FROM users WHERE id = '<successor uuid>' AND org_id = '<org uuid>';

-- 2. [WRITE] The assignment. Requester and approver are two different people.
SELECT assign_org_owner(
  '<org uuid>', '<successor uuid>',
  'requester@yourcompany', 'approver@yourcompany',
  'TICKET-1234: <one sentence: who asked, how verified, why the Owner cannot act>');

-- 3. Verify BEFORE committing.
SELECT owner_user_id FROM orgs WHERE id = '<org uuid>';                       -- = successor
SELECT * FROM org_owner_assignments WHERE org_id = '<org uuid>' ORDER BY assigned_at DESC LIMIT 1;
COMMIT;      -- [WRITE] or ROLLBACK; to abandon
```

| Refused | Because |
|---|---|
| Requester = approver | two-person rule |
| Successor is not an *active admin of this org* | `orgs_owner_guard` (0027) |
| Successor has no verified MFA (flag without a factor, or disabled) | `orgs_owner_guard` (0028) |
| Successor already the Owner | no duplicate records |
| Org unknown, already purged, or deletion pending | — |

On success, in the same transaction: moves `orgs.owner_user_id`; **revokes the former Owner's refresh tokens**; writes an append-only `org_owner_assignments` row (who asked, who approved, why, when); enqueues `org.ownership_recovered`. The authz-version trigger bumps both people, so every outstanding access token of the former and new Owner stops working everywhere within seconds. It does **not** change anyone's role — the former Owner, if they still exist, keeps their role; decide separately by the normal in-product rules (Owner and admins have equal member-management authority, section 1.2).

### 8.6 After the commit

1. New Owner signs in, sees the **Owner** badge on their own member page and can open *Transfer ownership*.
2. `SELECT count(*) FROM refresh_tokens WHERE user_id = '<former>' AND NOT revoked;` → 0.
3. Confirm the `org_owner_assignments` row and that `org.ownership_recovered` was published from the outbox.
4. Tell the customer's legal authority, through the verified channel, who is now the Owner.
5. If the archive is configured: `python -m app.jobs.audit_reconcile --org <uuid>` and attach the output.
6. Close the ticket with the evidence list.

### 8.7 If it goes wrong

| Symptom | Meaning | Do |
|---|---|---|
| `check_violation: ... must be an active org_admin` | successor not an active admin here | Do **not** promote them in this ticket; escalate; an admin must be created via the normal invite flow first |
| `check_violation: ... verified multi-factor authentication` | successor has no MFA | they enrol (Settings → Security); re-run |
| `... two different people` | requester = approver | get the second person |
| Statement hangs | another transaction holds the org row (a transfer in flight) | wait; after a minute find the blocker in `pg_stat_activity` and let it finish; the assignment then re-reads state |
| Committed to the wrong person | record is append-only; trigger won't allow anyone else without the same two-person step | run again with a new ticket naming the correct successor; both assignments remain in the record |
| Request looks fraudulent | — | `ROLLBACK` if open; otherwise recover the previous Owner by the same procedure, revoke the wrongly-assigned person's sessions, open a security incident |

**Escalation:** legal authority cannot be verified, or two approvers disagree → **stop**, the org stays as is. Successor and legal authority being the same admin is acceptable if the approver notes it in the ticket. Suspected account takeover of the current Owner → security incident, not this runbook; revoke sessions first — `UPDATE refresh_tokens SET revoked = true …` alone is not enough, the authorization version must also move: use the in-product *End session* or `SELECT authz_bump(ARRAY['<user>']::uuid[]);` [WRITE]

### 8.8 Planned (Not implemented): super-admin recovery with a 72-hour cooling-off

Documented so it is built to this shape rather than as an emergency endpoint:
1. A super-admin files a *recovery request* (org, successor, evidence); a **second** super-admin must approve (two-person, enforced by the API).
2. Approval starts a **72-hour cooling-off**. The current Owner (if any) and **every admin** are notified in-app and by email with requester, successor and a one-click *Cancel* available to the Owner and any admin.
3. A cancellation by the Owner ends the request permanently; by an admin it pauses it for review by a third person.
4. After 72 h without cancellation, completion runs the same function, same DB refusals, same session revocation and audit record.
5. Rate-limited per org (one open request; 30-day lockout after a cancelled one); every step an `audit_log` entry visible to org admins.

Needs: the request table and states, the notification fan-out (the `org.delete_*` consumers show the pattern), the super-admin UI, and a decision on who may be the second super-admin. Until then section 8.4–8.7 is the only path.

---

## 9. Analytics, project visibility and meeting-duration governance (2026-11-25)

All six requirements were implemented and tested in throwaway containers (Postgres, Python 3.13, Go 1.26, Node 22; removed afterwards; nothing was built or installed on the host). **No owner decision is outstanding**: requirement 4 turned out to need no backend change (the owner decision "members assigned to the project" matches the existing rule), and 5–6 are implemented with the owner-chosen mapping below. The caveat is verification depth (section 9.6). Present in the working tree (confirmed 2026-12-04: `tasks_analytics.py` with `allTime`, `messaging-svc/internal/api/meeting_limits.go`, migration `0048_call_ending_warning.sql`, `meetingEndingNotice.ts`); deployment state **Unknown** (not re-checked).

| # | Requirement | Status |
|---|---|---|
| 1 | Project Performance shows every project | Implemented / verified (task-svc tests) |
| 2 | "All time" analytics filter | Implemented / verified |
| 3 | Incomplete projects visible in every window | Implemented / verified |
| 4 | Completed projects visible to project members | Rule already correct; regression test + client refetch fix added |
| 5 | Meeting duration limits by plan | Implemented / verified (unit + DB tests) |
| 6 | 10-minute meeting-ending notice | Implemented / verified server + client; **not exercised end to end through Kafka/ws-gateway** |

### 9.1 Findings in the existing implementation
- Analytics: `task-svc/app/routes/tasks_analytics.py::workspace_overview`. The 10-project cap was backend-only (`ranked_ids[:10]`); projects were derived only from tasks whose `created_at` fell in the window; the page showed its empty state whenever the window had zero tasks. Project lifecycle is `ACTIVE | COMPLETED` only (no archive/delete; "not started" = ACTIVE with no tasks).
- Visibility: `projects_read.py::_AUTHORIZED_PROJECT` = creator OR sender/assignee of a task or schedule in the project; identical for ACTIVE and COMPLETED; there is no project-members table.
- Meetings (messaging-svc, Go): all schedule endpoints share `parseSchedule` (only bound 0..720 min). There is no meeting edit/reschedule endpoint; a series PATCH cannot change duration, so duration is set at creation. Entitlement source of truth is auth-svc `billing/entitlement.py` (`TRIAL | PAID | COMPLIMENTARY`); `orgs.plan` and the JWT `plan` claim are retired and **not** used.
- Real time: outbox → Kafka → ws-gateway (event-type allow-list) → client `queryBridge`; toasts are sonner.

### 9.2 Requirements 1–3 (analytics)
`tasks_analytics.py`: cap removed; `allTime=true` param (start = earliest task visible to the caller, empty previous-period baseline so deltas/trends are null); Project Performance = tasks created in window ∪ ACTIVE projects ∪ COMPLETED with `completed_at` in window, de-duplicated, non-admins limited by `_AUTHORIZED_PROJECT`. Projects included only by the incomplete/completed rule have no in-window tasks, so they show whole-history completed/total (not 0/0) and a null trend. KPIs, workload, activity and flow stay strictly window-bound. Ties order by name then id. Frontend: "All time" pill (workspace analytics only), `allTime` sent instead of `from`, empty state only when there are no tasks **and** no projects, Project Performance scrolls inside its card.

### 9.3 Requirement 4 (completed projects)
**Decision: "project member" = members assigned to that project.** That is what `_AUTHORIZED_PROJECT` already does; `test_completed_project_is_visible_to_every_assigned_member_but_nobody_else` proves it for the creator, a completed assignee, a LEFT assignee and an IGNORED assignee, with a non-member, another-org admin and a removed assignee denied (list and detail). A creator-only defect could not be reproduced in the backend. The real gap was client-side: completing a project invalidated only the completer's cache, so other members saw ACTIVE until the 60 s cache expired; opening Completed → Completed Projects now refetches. If a member still cannot see a completed project they are probably not assigned to anything in it (e.g. only a channel member). **Needed from the owner only if the report recurs:** a concrete project and user example.

### 9.4 Requirement 5 (meeting limits)
- Mapping: `PAID` / `COMPLIMENTARY` with access → **180 min**; `TRIAL`, no access, suspended, or auth-svc unreachable → **60** (`FreeMeetingMinutes`/`PaidMeetingMinutes` in `meeting_limits.go`). A paid org is briefly capped at 60 if auth-svc is unreachable; an unverifiable one is never granted 180.
- auth-svc `GET /internal/v1/orgs/{id}/entitlement` gains `subscriptionType` and `access` (additive; old messaging-svc ignores them).
- messaging-svc `api/meeting_limits.go`: cached lookup (60 s; failures cached 15 s), `limitSchedule` applied in channel-call, meeting (incl. recurring) and scheduled/timed direct-call creation. Explicit duration above the cap → **400 `meeting_duration_exceeds_plan`** (`details.maxMinutes`). "No end time" and "meet now" get `ends_at = start + plan maximum`, so the sweeper ends them. A plain one-to-one chat ring (no schedule, no duration) and ad-hoc conferences are not meetings and stay uncapped. Existing meetings untouched.
- `GET /api/v1/meetings/limits` feeds the UI: ScheduleCallDialog offers only allowed lengths (3 h on paid; "No end time" removed once the cap is known); NewMeetingDialog validates end − start with the plan message.
- Env: `MEETING_AUTH_URL` (default `http://auth-svc:8001`) and `MEETING_AUTH_INTERNAL_TOKEN`; falls back to `EXTMAIL_AUTH_*`, then `AUTH_INTERNAL_TOKEN` (already in `.env.prod`). If auth-svc cannot be reached every org reads as free.

### 9.5 Requirement 6 (10-minute notice)
- Migration messaging-svc `0048_call_ending_warning.sql`: `calls.ending_warned_for timestamptz` (idempotent).
- The 30 s call sweeper claims LIVE calls with `ends_at` within 10 min and `ending_warned_for IS DISTINCT FROM ends_at` (`FOR UPDATE SKIP LOCKED`, marks it in the same transaction), then emits **`call.ending_soon`** to everyone currently in the call through the outbox. A failed emit releases the claim so the next tick retries. Exactly once per end time across replicas; a moved end time re-arms for the NEW end only; ended/cancelled/not-live/no-end calls are never warned. Delivery is within the sweep interval (up to ~30 s after the 10-minute mark).
- ws-gateway allow-list (`internal/contract/contract.go`, and the not-yet-deployed Rust copy) gains the type; until ws-gateway is deployed `call.ending_soon` is dropped, harmlessly. The Rust messaging-svc port also references the event (`rust-services/messaging-svc/src/events.rs`, `calls_sweeper.rs`) — **not compiled or run** for this consolidation.
- Client: `queryBridge` → `meetingEndingNotice.ts` (sonner, top-right, 4.5 s, no close button, id = `callId:endsAt`, de-duplicated per page and across tabs through localStorage). `useMeetingEndingNotice` in `CallRoom` reconciles from the server `endsAt` for late joiners and reconnects (one notice, same key); never from the reconnect replay.

### 9.6 Tests (2026-11-25, throwaway containers)

| Suite | Result |
|---|---|
| task-svc `test_workspace_overview_analytics.py` + `test_project_completion.py` (real Postgres) | 38 passed (11 new) |
| auth-svc `test_internal_org_entitlement.py` | 13 passed |
| messaging-svc `go build ./...`, `go vet` (api, store, config, cmd) | clean |
| messaging-svc new limits unit tests + 5 new DB tests for the ending-soon claim | passed |
| messaging-svc `./internal/api` (full), `kafka`, `livekit`, `middleware`, `readcache`, `recurrence` | passed |
| ws-gateway `internal/contract`, notification-svc `internal/consumer` | passed |
| app `tsc --noEmit` | 1 pre-existing error (`InviteImportDialog.test.tsx`) |
| shared vitest | 303 passed |
| app vitest (full) | 2981 passed, 7 failed |
| `scripts/check-locales.mjs` | OK (9 locales) |

Failures not caused by this work: messaging-svc `TestChannelSeen*`, `TestChannelReadCursor*`, `TestMigrate_UpgradeFromProductionSchema` fail identically on unmodified `HEAD` (Go DB tests need non-superuser role `messaging_user`); `extmail/syncer` hung (10 min timeout); `internal/media` needs `packages/shared/fixtures` outside the mount. The 7 app failures (`adhocCall`, `client.staticMap`, `notification.kinds`, `Settings.theme`; four are jsdom/Node errors such as `URL must be of scheme file`, `object.stream is not a function`) are in untouched files and were not re-run against `HEAD`.
**Not verified:** sonner's per-toast `position: "top-right"` against the single bottom-right `<Toaster>` (pinned sonner ^1.7; not checked in a browser), the full Kafka → ws-gateway → client path, desktop (Electron) rendering, and Python/Go behaviour against a production-shaped database.

### 9.7 Deployment order (not executed)
1. auth-svc (new fields). 2. messaging-svc (migration 0048 at boot; without the auth-svc fields everyone is capped at 60). 3. ws-gateway (allow-list). 4. task-svc. 5. Web + desktop. Worker/service restarts only; no env change needed if `AUTH_INTERNAL_TOKEN` is in messaging-svc's env.

---

## 10. Known limitations, open decisions and verdict

**Open — found by the independent review (section 7.4 has the smallest fix for each):**
- The application role **owns** `orgs`, `users`, `user_roles` and their triggers, and migrations run as it; anyone with its credentials can disable/replace the Owner and authz triggers. Provisioning moves only `audit_log` to a separate owner. Fix: schema-owner role split.
- `orgs.deleted_at` is a one-way door guarded only by `delete_requested_at`/`purge_after`, which the application role can also write: a forged purge lifts the Owner/audit guards and `audit_purge_org()` (EXECUTE granted to the application role) can wipe an org's audit rows; the archive keeps its copy but reconcile then reports every purged org as `missing_in_authdb` until a purge tombstone exists.
- `audit_append()` trusts caller-supplied `seq`, `prev_hash`, `entry_hash`, `at`; the hash is unkeyed SHA-256 — a holder of the application role can append a self-consistent forged entry (fix: HMAC inside the `audit_owner` function).
- `assign_org_owner()` is executable by the application role and "two people" is two strings; a bare `UPDATE orgs SET owner_user_id` by an eligible admin passes the trigger and leaves no `org_owner_assignments` row.
- Organization deletion/cancellation need no step-up (transfer does).
- A failed step-up counts toward the identity lockout, so anyone who can submit wrong credentials for the Owner's identity can lock the Owner out for the lockout window (pre-existing).
- The archive writer role has no chain guard (a holder of auth-svc credentials could pre-insert a forged `(org, seq)` row and shadow the real one); its retention floor depends on a session setting only the admin role can set.
- Any authenticated member can make the transfer endpoint do an audit-table scan and write one failure audit row per attempt (rate-limited per IP only).
- `admin_audit_log` is not covered by the sequence/archive.
- The archive retains a purged org's audit entries for the retention period (and shredded orgs' IP/UA metadata) — needs a legal/retention decision.

**Accepted / by design:**
- Direct-SQL changes are enforced at the next reconcile (≤ ~20 s).
- No per-token denylist; member reads continue ≤ 300 s if Redis is down (one accepted fallback); Redis outage ⇒ members read-only, administrators 503.
- TOTP and backup codes are the only second factors (WebAuthn removed in migration 0020); an Owner with neither cannot transfer ownership.
- The expiry warning is sent by the nightly (05:00) purge job: 24–48 h ahead.
- Mobile has guards only; no transfer flow (use web/desktop).
- Superuser/table owner can disable triggers; `TRUNCATE` is not guarded.
- Email delivery status lives in `email_consumed`; pending admin invites follow the issuer-is-still-admin rule.
- Mixed-version: an old replica hitting a trigger refusal returns an internal error rather than a friendly message.
- Translations of the 8 non-English locales are unreviewed.

**Conditions the independent review set before anyone approves a production deployment (all still open as of the sources):**
1. Decide in writing whether the application's DB credentials are inside or outside the threat model for the Owner/audit guards. If outside: schema-owner split, `deleted_at` window, recorded Owner changes, keyed audit hash first. If inside: accept #2/#3/#6/#7 explicitly and keep the compensating controls (archive, alerts, off-host anchor).
2. Run the full ordered deployment on a restored copy of production data, including `org_owner_review`, and confirm every service reaches Redis.
3. Run the real Kafka → notification-svc/email-worker path and a real SMTP once on a scratch stack.
4. A second independent review of the post-review fixes (#1, #4, #5, #9, #11): tested and mutation-checked by the author only.
5. Confirm archive retention of purged orgs' audit metadata with legal.
6. Decide on step-up for organization deletion.

**Verdict history:** Phase 2 (static) NO-GO → Phase 3 NO-GO (F-06/F-09 open, no independent audit) → Phase 4 **CONDITIONAL GO — "ready for deployment review", not permission to deploy.** Unresolved questions about analytics/meetings: none blocking; verification gaps listed in 9.6.

## Related documentation

- Authentication and token model: `../architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md`; security posture: `../SECURITY.md`; alert catalogue: `../OBSERVABILITY-ALERTS.md`; deploy procedures: `../DEPLOY.md`, `DEPLOYMENT_AND_INFRASTRUCTURE.md`.
- Code comments that cite this document: `infra/postgres/audit/archive-init.sql`, `infra/observability/prometheus/rules/authorization.yml` (lines ~3, 60, 83), `services/auth-svc/tests/integration/test_audit_integrity.py`. Comments in `services/auth-svc/migrations/0026_org_owner.sql` (cites the former OWNER_RECOVERY runbook), `0027_owner_invariants.sql` and `tests/integration/test_ownership_transfer.py` (cite the former Phase 3 report) point at files merged into this one; repoint if desired (editing a migration comment changes its checksum).
- Merged from: `OWNER_GOVERNANCE.md` (operations guide, 2026-11-05, base of this document), `OWNER_RECOVERY.md` (runbook, 2026-11-05), `OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md` (incl. its merged Phase 2 audit, Phase 3 plan, Phase 3 validation and Phase 4 completion records), `ANALYTICS_PROJECT_VISIBILITY_MEETING_GOVERNANCE_2026-11-25.md`.

## Last verified

2026-12-04 — consolidated from 5 source documents (the 2026-11-05 governance/recovery/phase reports and the 2026-11-25 analytics/meeting report; the fifth, the Phase 5 documentation-retirement report, contributed no content here). Not re-verified against any live system and no tests were re-run. Cheap re-checks done in the tree on 2026-12-04: `rbac_policy.py` implements the equal-authority rule (F-11 reversal); the invite-accept check uses issuer-is-active-admin; endpoint paths, error-code constants, rate limits, migration files 0026–0031 and 0048, `meeting_limits.go` (60/180) and `allTime` in `tasks_analytics.py` exist; the four code comments citing governance docs are listed above.
