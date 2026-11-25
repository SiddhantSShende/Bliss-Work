# Owner governance — operations guide

**Audience:** whoever deploys, monitors or recovers the platform.
**Last verified:** 2026-11-05 against the working tree (migrations 0026–0031, auth-svc, the five other Python services, messaging-svc, notification-svc, ws-gateway, email-worker). Everything here was exercised on scratch databases and a scratch Redis; **nothing has been deployed**.
**Related:** [OWNER_RECOVERY.md](OWNER_RECOVERY.md) (dead-Owner procedure), `../OWNER_GOVERNANCE_PHASE_3_IMPLEMENTATION_REPORT.md` (findings, test evidence, Phase 4 results).

## 1. What the system now guarantees

| Rule | Enforced by |
|---|---|
| Every live org has at most one **Owner**; the Owner is an *active admin* with *verified MFA* and cannot switch it off | `orgs.owner_user_id` + triggers on `orgs`, `user_roles`, `users` (0027, 0028) — hold for the application, older replicas and ordinary SQL sessions. **They do not hold against the table owner**: the application's database role owns these tables and can `DISABLE TRIGGER`/`CREATE OR REPLACE` (see §8) |
| Only the Owner can **delete** the org, cancel the deletion, or **transfer** ownership | API (`require_live_owner`), re-checked from the database inside the transaction |
| Transfer needs the successor's **verified MFA** and the Owner's **fresh step-up** (password + TOTP/backup code) | API; the successor rule is also a database trigger |
| Owner and admins hold **the same member-management authority**: either may promote, demote, suspend, reactivate or remove any other admin or member, and invite with any role (changed 2026-11-23; the earlier "Owner-only admin governance" rule is gone). The one exception is the Owner as a *target*: nobody but an ownership transfer can demote, suspend, remove or otherwise change them, and the Owner cannot do it to themself either | `rbac_policy.assert_member_mutation_allowed` (self → `OWNER_TRANSFER_REQUIRED` / `SELF_ROLE_MODIFICATION_NOT_ALLOWED`; target = Owner → `INSUFFICIENT_ROLE_PERMISSIONS`) in `members_service` (role, suspend, reactivate, remove), plus the DB triggers of 0027. Admin invites are honoured at acceptance only while the issuer is still an active admin (`invites_service.accept_invite_tx`). Admin-to-admin actions are audited with `meta.targetRole = org_admin` |
| A role/standing/ownership change takes effect **everywhere immediately** | `users.authz_version` bumped by triggers (0029); tokens carry it (`av`); every service checks it against Redis |
| The audit trail has a gapless per-org sequence and cannot be forked | chain-guard trigger + `audit_append()` (0031); optional privilege separation + external archive |
| The Owner is told when deletion is requested, cancelled, or about to take effect | `org.delete_*` events → notification-svc (in-app) and email-worker (email) |

## 2. Configuration

| Setting | Where | Required | Notes |
|---|---|---|---|
| `REDIS_URL` (or `AUTHZ_REDIS_URL` to override) | auth-svc, task, billing, telemetry, integrations, sticky, messaging, notification, ws-gateway | **Production: yes — the service refuses to start without it** | Already in `.env.prod` and inherited through `x-svc-defaults`. **billing-svc and notification-svc did not use Redis before.** Check each can reach it. |
| `TB_ENV=production` | all | yes | Selects the fail-to-start behaviour above. Without it a missing URL silently disables the check (dev only). |
| Redis `maxmemory-policy noeviction`, AOF on | the bundled Redis | **yes** | Already so in `docker-compose.prod.yml`. An evicting policy could drop a revocation key while the sentinel stays. |
| `AUDIT_ARCHIVE_DATABASE_URL` | auth-svc | recommended | `postgresql://audit_archive_writer:…@host/auditarchivedb`. Unset = no independent copy; the `AuditArchiveNotConfigured` alert fires after 1 h. |
| (none) | notification-svc / email-worker | — | They reuse `auth.events`, `AUTH_INTERNAL_BASE/TOKEN` and `WEB_ORIGIN` already configured. |

No new secrets other than the archive database's two role passwords.

## 3. How stale authorization is rejected (F-06)

```
 DB change ──trigger──► users.authz_version++          (role, status, ownership; plus explicit bumps)
      │
      └─► mutating request returns only after auth-svc has written the new version to Redis
          (503 AUTHZ_PROPAGATION_PENDING if it could not — the change is committed, retry is safe)

 token  = { …roles…, av: <version at mint> }
 verify = signature ✔ → GET authz:ready, authz:v:<user> from Redis → reject if av < stored
```

Redis keys (written only by auth-svc): `authz:v:{userId}` (latest version, 2 h TTL), `authz:ready` (sentinel, 90 s TTL). auth-svc re-publishes every user changed in the last 15 minutes and **then** refreshes the sentinel every ~20 s, so a flushed or replaced Redis loses the sentinel and **cannot** silently re-validate a revoked token.

| Situation | Administrator token (`org_admin`) | Any non-GET request | Ordinary member token, GET/HEAD/OPTIONS |
|---|---|---|---|
| Healthy | version checked | version checked | version checked |
| Redis unreachable, or sentinel missing | **503 `authorization_unavailable` (fails closed)** | **503** | **allowed** (the single fallback, bounded by the token's own ≤300 s lifetime, counted in `authz_check_total{result="degraded_allow_*"}`) |
| Token without `av` (non-super-admin) | 401 | 401 | 401 |

Clients treat the 401 like any expired token (silent refresh → a token with the current version). `super_admin` tokens belong to no `users` row and carry no version.

**WebSockets (ws-gateway):** checked at the handshake, on `auth.renew`, and every ping tick (20 s); in addition auth-svc publishes `authz:changed` (`<userId>:<version>`) and every gateway node closes that user's older sockets immediately. An administrator's socket is dropped when Redis cannot vouch for it; a member's socket falls back like a member's read.

**What is *not* instant:** a change made by direct SQL (no request, so no publish-on-reply) is enforced at the next reconcile — **up to ~20 s**. Ordinary single-session *logout* deliberately does not bump the version (it would only force the user's other devices through a refresh); admin-ended sessions, sign-out-everywhere, password change/reset and a deletion request's mass sign-out do.

## 4. Coordinated deployment order

Preconditions (all on a **restored copy**, never production): apply 0001–0031 and read `SELECT * FROM org_owner_review` (orgs that need an Owner decided — an org with no Owner is still administered normally by its admins, but has nobody the Owner protections apply to and nobody who can transfer or delete it in-product); confirm Redis reachability from the nine services.

1. **Redis**: confirm `noeviction`, AOF, password; nothing to change if the compose file is current.
2. **Database backup.**
3. **auth-svc first, both replicas, one after the other with no long mixed window.** It applies 0026–0031 and starts minting `av`. *Old replicas cannot create orgs after 0027 and cannot touch an Owner (the database refuses them).* Wait **≥ 5 minutes** (one access-token lifetime) so tokens carrying `av` are what clients hold; clients refresh transparently.
4. **The other services** (task, billing, telemetry, integrations, sticky, messaging, notification, ws-gateway), in any order. They start rejecting tokens without `av`; step 3's wait is what makes that harmless.
5. **email-worker** (migration 0005; adds the notice handler) and **notification-svc** (adds the notice consumer). Either order.
6. **Web/desktop client.** Mobile needs no release for safety (guards only); its admin controls follow the server.
7. **Provision audit privilege separation** (§6) and **the archive**, then schedule the reconcile job.
8. **Post-deploy checks:** `SELECT count(*) FROM org_owner_review`; a test org: create, invite a second admin as Owner (OK) and as another admin (OK), have one admin demote the other and watch the demoted admin's old token die on the next request, and confirm an admin gets 403 `INSUFFICIENT_ROLE_PERMISSIONS` trying to demote, suspend or remove the Owner; a transfer with and without the successor's MFA; request and cancel a deletion and read both notifications; `curl` each service's `/metrics` for `authz_check_total{result="ok"}`; confirm no alert in `authorization.yml` is firing.

**Do not** roll back auth-svc to an image that does not mint `av` while the other services run this code: every non-super-admin token would be refused. Roll the **verifiers back first**, then auth-svc. Rolling the code back is otherwise safe against the schema (the triggers only add refusals).

## 5. Alerts (`infra/observability/prometheus/rules/authorization.yml`)

| Alert | Meaning | First look |
|---|---|---|
| `AuthzPublisherStalled` (critical) | auth-svc has not completed a reconcile pass for 90 s — the sentinel is about to expire and admins will fail closed | auth-svc logs `authz_reconcile_failed`; Redis health/memory |
| `AuthzPublishFailing` (critical) | writes to Redis are failing; changes are committed but possibly not enforced elsewhere | Redis `noeviction` + memory, connectivity |
| `AuthzFailClosed` (critical) | a service is returning 503 to administrators/writes | same; the designed safe state |
| `AuthzDegradedFallback` (warning) | member reads are running on the documented fallback | Redis |
| `OwnerNoticeEmailDeadLettered` (warning) | email-worker gave up on a message | `SELECT * FROM email_consumed WHERE state='failed'` in emaildb; re-drive from `email-worker-dlq` |
| `AuditArchiveNotConfigured` / `…ExportStalled` / `…AuthdbGap` | see §6 | `python -m app.jobs.audit_reconcile` |

## 6. Audit integrity

**Layers, in order of strength**

1. *Chain + sequence (0031).* Each new row has `seq` 1,2,3,… per org and an `entry_hash` that covers it. A trigger refuses any row that does not continue the sequence from the previous hash — for every inserter. Verification (`service.verify_audit_chain`, `GET /internal/…` audit verify) now reports a missing, reordered, renumbered or altered entry. A deleted **tail** is invisible to this layer alone.
2. *Privilege separation (`scripts/provision-audit-roles.sql`, run once by a DB superuser).* `audit_log` and its functions move to the NOLOGIN role `audit_owner`; `auth_user` keeps `SELECT` and `EXECUTE audit_append()/audit_purge_org()` and loses insert/update/delete/truncate/alter/trigger rights. Re-runnable and reversible (`provision-audit-roles-revert.sql`). Consequences: a *future* migration that alters `audit_log` must be run by an operator; `scripts/wipe.sql` is blocked.
3. *External archive (`infra/postgres/audit/archive-init.sql`, `app/audit_archive.py`).* A second database under different roles; `audit_archive_writer` can only INSERT/SELECT, retention (`audit_archive_prune`) is admin-only with a 365-day floor. auth-svc ships new entries every 30 s (idempotent, resumable), **refuses to archive over a hole in authdb**, and `python -m app.jobs.audit_reconcile` reports every disagreement: entry deleted from authdb, entry altered, chain broken on either side, sequence hole. Entries not yet shipped are *lag*, never a failure. Run it daily and after any incident; it exits 1 on tampering evidence, 2 if unconfigured.
4. *Anchor (operator practice, not code).* `audit_reconcile --anchor` prints the newest archived `entry_hash` per org. Ship that digest daily to storage the database operators cannot write (object-lock bucket, security mailbox, ticket system). It is the only defence against the threat below.

**Remaining threat model — stated plainly.** A Postgres **superuser** (or anyone who can become `audit_owner` / `audit_archive_admin`) on the cluster that holds both databases can rewrite both copies consistently. Triggers, roles and the archive's separate credentials do not stop that, and nothing in this repository claims they do. Truncating the tail of *both* copies is detected only by the off-host anchor. Entries of a purged org are deleted from authdb (by design, via `audit_purge_org`) but **retained in the archive** for the retention period — a data-retention decision to confirm with legal. `admin_audit_log` (super-admin actions) has its own chain and is not covered by 0031 or the archive yet.

## 7. Locking architecture (why the "redundant" locks stay)

Investigation of the mutation that removed the transfer's per-org advisory lock and survived (M23); full results in the implementation report.

| Layer | What it actually guarantees |
|---|---|
| **DB triggers with `FOR SHARE`** on the candidate's `users`/`user_roles` rows (`orgs_owner_guard`), and BEFORE-ROW guards on `user_roles`/`users` (they lock the tuple, *then* run, so they read the committed owner) | **The invariant itself.** Whatever interleaving, the Owner is never left without admin/active/MFA. Sufficient on its own for *safety* — proved by the two-connection race tests in both orders. |
| **Per-org advisory lock `org_admins:{org}`** (`_lock_org_admins`) taken first by every writer | Orders the *application's* check-then-act decisions (policy checks, last-admin counts, replay lookup) so the loser gets a clean domain error instead of a trigger exception, and so two admin mutations cannot both pass a "not the last admin" count. **Required** — removing it makes a role change interleave with a transfer (caught by `test_a_role_change_waits_for_an_in_flight_transfer…`). |
| **`orgs … FOR UPDATE` in the transfer** | Serializes the transfer against writers that do **not** take the advisory lock — an operator running `assign_org_owner()`, another service — and makes transfer-vs-transfer exact. Removing it lets a transfer silently overwrite a concurrent operator assignment (caught by `test_a_transfer_waits_for_an_operators_in_flight_assignment…`). |
| Lock order | identity → org_admins → orgs row → users → user_roles → audit chain. Pinned by `test_every_writer_of_roles_or_standing_takes_the_org_lock_before_its_first_write`. The only inversion is the authorization-version trigger updating `users` from a `user_roles` trigger; it is inside transactions already serialized by the org lock, and no deadlock appeared in the 13 race tests repeated 12 times (156 runs). |
| Removing **both** locks | Caught (`test_concurrent_transfers_to_different_successors…`): two concurrent transfers both succeed. The invariant still holds (the triggers) but the history is wrong. |

Conclusion: **both locks are load-bearing for different reasons; neither is removable.** M23a (advisory lock only) and M23b (row lock only) are each now caught by a dedicated test; M23c (both) by the existing ones.

## 8. Known limitations

**Found by the independent review and left open (see the implementation report §P4.9 for the full list and the smallest fix for each):**

- The application role **owns** `orgs`, `users`, `user_roles` and their triggers, and migrations run as it. Anyone holding its credentials can disable or replace the Owner/authz triggers. Provisioning moves only `audit_log` to a separate owner. A schema-owner role split (migrations under one role, the application with DML only) is the fix.
- `orgs.deleted_at` is a one-way door guarded only by `delete_requested_at`/`purge_after`, which the application role can also write — so, with those credentials, a forged purge lifts the Owner and audit guards and `audit_purge_org()` (EXECUTE granted to the application role) can wipe an org's audit rows. The archive keeps its copy, but reconcile then reports every purged org as `missing_in_authdb` (it cannot tell a legitimate purge from a forged one until the purge job writes an archive-side tombstone).
- `audit_append()` takes `seq`, `prev_hash`, `entry_hash` and `at` from the caller and the hash is unkeyed SHA-256: a holder of the application role can append a self-consistent forged entry. An HMAC computed inside the `audit_owner` function would close this.
- `assign_org_owner()` is executable by the application role and "two people" is two strings; a bare `UPDATE orgs SET owner_user_id` by an eligible admin passes the trigger and leaves no `org_owner_assignments` row.
- Organization deletion and its cancellation need only the Owner's session, not a step-up (transfer does).
- A failed step-up counts toward the identity lockout, so anyone who can submit wrong credentials for the Owner's identity can lock the Owner out for the lockout window (pre-existing design).
- The archive writer role has no chain guard of its own (a holder of auth-svc credentials could pre-insert a forged `(org, seq)` row and permanently shadow the real one), and its retention floor depends on a session setting only the admin role can set.
- Any authenticated member can make the transfer endpoint do an audit-table scan and write one failure audit row per attempt (rate-limited per IP only).
- The Owner's email address is not on Kafka via the `org.delete_*` events, but it is, as for every member, on `user.created`.

**Accepted / by design:**

- Direct-SQL changes are enforced at the next reconcile (≤ ~20 s), not instantly.
- A forged or replayed access token is rejected only for the *user* it names; there is no per-token (`jti`) denylist.
- Member reads continue for ≤ 300 s if Redis is down (the one accepted fallback). A member's *writes* and every administrator request fail closed — so a Redis outage makes the product read-only for members.
- TOTP and backup codes are the only second factors (WebAuthn was removed in 0020); an Owner who has neither cannot transfer ownership.
- The expiry warning is sent by the nightly purge job (05:00): an owner is warned 24–48 h ahead, or at the next run if the grace period is shorter.
- Mobile has guards only; it has no transfer flow.
- Pending admin invites are honoured at acceptance while their issuer is still an active admin; one whose issuer was demoted, suspended or removed in the meantime is refused like an expired invite.
