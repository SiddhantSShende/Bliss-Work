# Bug audit 2026-12 (four rounds, 2026-12-09)

**Audience:** engineering leads and the infrastructure/data owners who must decide or act on the open items. **Purpose:** the single record of the multi-round bug audit of 2026-12-09: final production-readiness verdict, root causes, remediations, regression results, the plans and procedures for the open security and recovery items, and the owner decisions still outstanding. The finding-by-finding register (IDs, severity, status, evidence tier) is in [BUG_AUDIT_2026-12_REGISTER.md](BUG_AUDIT_2026-12_REGISTER.md). Paths below are relative to the inner `Bliss-Work/` directory unless they start with `docs/`.

**Read this first:** every code fix described here is an **uncommitted working-tree change, tested only on disposable infrastructure, and undeployed**. "Verified in production": **none**. "Fixed" means exactly that. Statuses use the vocabulary defined in the register.

Related documents (content that already lives elsewhere is linked, not repeated): [ENGINEERING_STATUS.md](ENGINEERING_STATUS.md) (blockers, verification matrix) · [TECHNICAL_AUDIT_AND_REMEDIATION.md](TECHNICAL_AUDIT_AND_REMEDIATION.md) (earlier audit programme; its production-edge checklist is §7) · [BACKUPS.md](BACKUPS.md) (backup, restore-verification and PITR runbooks; the owning document for backup procedure) · [SECURITY.md](SECURITY.md) · [operations/DEPLOYMENT_AND_INFRASTRUCTURE.md](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) · [operations/INCIDENTS_AND_HARDENING.md](operations/INCIDENTS_AND_HARDENING.md) · [architecture/WEBSOCKET_ARCHITECTURE.md](architecture/WEBSOCKET_ARCHITECTURE.md) · [architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md](architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md) · [architecture/WS_TICKET_FINAL_DESIGN.md](architecture/WS_TICKET_FINAL_DESIGN.md). Backup deployment readiness (round 4, kept as its own file because live infra cites its path): [bug-audit-2026-12/round4/BACKUP_DEPLOYMENT_READINESS.md](bug-audit-2026-12/round4/BACKUP_DEPLOYMENT_READINESS.md). Lab scripts and the Caddy patch stay in `docs/bug-audit-2026-12/proposals/` (cited by path below).

## 1. Verdict and status per round

### Final verdict (round 4): **NOT READY**

Unchanged in every round and deliberately not softened. The brief's final rule holds: critical security vulnerabilities and production recovery blockers remain unresolved, and laboratory results are not production verification. No P0 was *proven* (no cross-tenant data read, no auth bypass beyond AU-02's session extension, no data corruption demonstrated).

| Critical requirement | Round 4 state | Why it still blocks |
|---|---|---|
| Backups / recovery (OPS-01) | **No production backup exists.** Toolchain self-test 45/0 in isolation; installer dry-run has 2 blocking warnings (encryption key, offsite SSH key); RTO unmeasured | Data loss is unrecoverable; offsite target, key escrow (incl. `DATA_MASTER_*`) and alert route are external/owner items. BLOCKED BY EXTERNAL DEPENDENCY |
| Per-client rate limiting (SI-01) | Collapse located **upstream of nginx**; Caddy patch alone cannot fix it; HAProxy/nginx proposal written | Needs two infrastructure owners. BLOCKED BY EXTERNAL DEPENDENCY |
| Postgres exposure (PG-01) | Rules/unit lab-verified 58/0 (IPv4+IPv6, persistence, gapless); **not applied**; upstream firewall unknown | Port still published on `0.0.0.0:5432`. PROPOSED |
| GO-01 content / DA-02 app fix | Verified in isolation; **not deployed** | Release (code + migration `0053`) needs a build host and a snapshot rehearsal |
| GO-01b metadata exposure | **New, confirmed, not fixed** | Owner decision A/B/C |
| DA-02h historical memberships | Procedure + hardened classifier; **no real data reviewed** | Owner review |
| RL-01 | FIXED, VERIFICATION INCOMPLETE (5 services, full suites green in sandbox) | Not deployed; production Redis config not inspected |

### Status by round

| Round | Scope | Outcome | Superseded by later rounds |
|---|---|---|---|
| 1 | Static audit by five read-only investigators (frontend; auth/billing; Go services; task-svc/DB/Kafka/files; security/infra/Rust parity) plus the auditor's own re-verification of the highest-impact claims; fixes with regression tests | 6 fixes (DA-01, AU-01, AU-02, AU-03, FE-01, DA-03). Verdict NOT READY. 4 P1s found in a "hardened" code base in one pass, so the long tail is not exhausted | Reason 1 of the round 1 verdict (DA-02 open) was superseded by round 2 |
| 2 | Decision task: SI-01, DA-02, GO-01, GRC scope, Postgres exposure, backups | SI-01 **confirmed live**, fix proposal only; DA-02 and GO-01 fixed in tree; GRC modules absent; PG exposure and no-backups confirmed (read-only) | SI-01 "static evidence only" and "needs nginx check" superseded by rounds 3-4 |
| 3 | Hardening: SI-01 patch lab, Postgres firewall lab, backup notifier, DA-02 historical tooling, GO-01 database layer (`0053`); four plans | Plans 1-4 written (section 7); nothing applied. RL-01 observed | DA-02h counts; "`call_participants` cannot be tightened"; RL-01 "not fixed"; firewall lab 25/25 |
| 4 | Final validation and blocker closure | RL-01 fixed; SI-01 collapse located upstream; firewall lab 58/0; DA-02 classifier hardened; GO-01 matrix and role lab; new GO-01b | Final |

### What would move this to CONDITIONALLY READY

Each is a separate, individually authorised production operation:

1. Plan 3 gates G1-G5 (first prod backup, signed restore test, independent decrypt, offsite copy, one scheduled cycle + failure drill) and a measured RTO (section 7.3).
2. SI-01: edge changes (HAProxy, nginx listener, firewall), then the Caddy patch, verified with two real sources (sections 7.1, 8.1).
3. Plan 2 (Postgres) applied and proven from an outside address with two independent views: iptables and an outside probe (sections 7.2, 8.2).
4. Release of the GO-01 migration + code from a build host, DA-02 owner review, GO-01b decision.
5. Commit/review of all uncommitted work, compile/test the Rust edit, a two-org browser E2E on a non-prod host (no suite exists; `packages/app` tests cannot run here because `react-router-dom` is not installed).
6. Apply or re-verify the "RESOLVED-SRC" patch items; the earlier register overstates the tree.
7. (Round 1/2, now resolved) Provide the GRC code or confirm it is out of scope: confirmed out of scope (section 2).

## 2. Context, coverage and limits

### Headline facts

1. **The GRC modules do not exist in this repository.** Searched: table names across all migrations/models, HTTP routes in every service, UI routes, compose files, Kafka topics and docs. No Asset, Asset Link, Risk, Control, Framework, TPRM, Evidence, Incident, Change, Process, Policy, GRC-Audit, Entity Hierarchy/My Departments or Data Catalog code (look-alikes `audit_log`, `activity_*`, `rbac_policy.py` are unrelated). "GRC" appears only as a customer-organisation (tenant) name in test fixtures. Conclusion: this repository is the complete intended BlissWork product (communication/task/meeting platform with AEIV-billed subscriptions); the 15 GRC modules and GRC workflows of the brief (Phase 4) **could not be tested**. Limit: only this host and repo were inspectable; a separate GRC repository cannot be disproven, only shown to be unreferenced here. Meetings/LiveKit exist (messaging-svc Go + LiveKit SFU + `packages/app` call UI).
2. Prior remediation status is unreliable: the "RESOLVED-SRC" items in `docs/production-readiness-audit/13_REMEDIATION_STATUS.md` are patch-only; sampled items (SEC-A-03/04, GO-02/05/06/09) are still present in this tree.
3. Code quality in the hardened areas is high. **Checked and found sound:** AEIV webhook auth/idempotency (constant-time HMAC, +/-300 s, dedup); refresh-token rotation and reuse-family revocation (persisted outside the rolled-back tx); internal-token compare; JWKS/JWT verification parity (Py/Go/Rust, EdDSA only); LiveKit token minting (a non-member cannot mint for another org's room); invite redeem/revoke; export caps and XLSX string cells; messaging MIME sniff/download headers; no `dangerouslySetInnerHTML`; SQL parameterised everywhere inspected; extmail SSRF netguard; outbox lease/dead-letter logic; Rust workspace denies `unwrap/expect` outside tests.

### Service map and documentation discrepancies

Compose HEAD + code: auth-svc x2 (Py 8001, authdb), task-svc x2 (Py 8002, taskdb), notification-svc x2 (Go 8003), messaging-svc x2 (Go 8004, LiveKit API, doc-converter, clamav), integrations / telemetry / sticky-svc / sticky-relay / email-worker / doc-converter (Rust in prod; doc-converter on the `internal` network only), ws-gateway x1 (Go 8080, singleton), graph-gw x2 (Node 8007), edge Caddy+Coraza :80/:443 and :8088 behind the off-repo shared nginx-proxy, data Postgres 17 (published `0.0.0.0:5432`), Redis 7.4, Kafka 3.9 KRaft RF=1 PLAINTEXT. billing-svc is decommissioned (absent from compose HEAD; billingdb kept). See [architecture/SERVICE_ARCHITECTURE.md](architecture/SERVICE_ARCHITECTURE.md) for the maintained map.

Doc-vs-reality discrepancies found: billing-svc listed as running; 8 compose files cited (now 2 + `docker-compose.rust.d`); `.deploy/rust-active` not visible; `/ws-ticket` exists in ws-gateway but Caddy has no route and no client calls it (`WS_TICKET_KEYS` unset, so `?token=` remains the live path); clamav + extmail env still deploy though external mail is deferred; HAProxy and nginx-proxy configuration are off-repo.

### Phase coverage (honest)

| Phase | Done | Not done / limitation |
|---|---|---|
| 1 Discovery | Compose, Caddy, services, Kafka topology read | Off-repo nginx-proxy/firewall unreadable |
| 2 Frontend | Static trace of app/shared/ui/mobile (22 findings); mobile jest policy test + `tsc` | No browser/E2E (no Playwright config); most vitest/jest suites not run in round 1; no a11y tooling |
| 3 Backend | Static trace Go/Py/Rust; task-svc 696 / auth-svc 1898 / sticky-svc 109 tests in sandbox | Go tests DB-gated and `-race` unsafe on the prod VM in round 1; Rust never built on this VM |
| 4 GRC modules | Existence check: absent | Everything else N/A |
| 5 Auth/multi-tenancy | Static + auth-svc suite incl. RLS, refresh reuse, org isolation; 2 P1 fixed | No two-org live HTTP test through the real edge; no pen-test |
| 6 DB/Redis/Kafka | Migrations/consumers/outbox read; sandbox PG+Redis suites | No Kafka run (no broker in sandbox), no lag/DLQ measurement, no prod DB access (denied by rule) |
| 7 Payments | AEIV webhook/entitlement code + existing mocked AEIV suites | No real Razorpay/AEIV; no refund-path live test |
| 8 Files/reports | Static (MIME, path, export caps, CSV/XLSX) | No upload/PDF/ClamAV runtime test |
| 9 Real-time | Static WS/LiveKit | No network-interruption/reconnect test, no live meeting |
| 10 Performance | None new | No load test (rule: none on prod); no before/after claims |
| 11 Security | Static OWASP sweep, infra config | No scanners installed (pip-audit/govulncheck/cargo-audit/trivy absent); no dynamic testing |

Host constraint: the production VM (32 CPU, ~26 GB, no swap) was previously powered off by build load, so every run was one container set at a time, network-isolated, and another session's concurrent containers were left alone.

## 3. Round-by-round record

### Round 1 (baseline HEAD `e280d680`, 59 dirty paths from other sessions, preserved)

Method as in section 1. Investigator-only findings are not presented as proven (tiers in the register). Six fixes (section 5). Re-checked read-only on the host: no DB backups, Postgres on `0.0.0.0:5432`, "RESOLVED-SRC" items not in tree.

### Round 2: decision and remediation task

Scope rules held: no commit/push/deploy, no production container restarted or recreated (the 28 `task-board-prod-*` containers kept identical names and creation times), no production DB or credential, no firewall/Caddy/nginx change, no backup created on production.

- **SI-01 confirmed live (read-only).** Path: client -> shared off-repo nginx-proxy (`192.168.30.2`) -> Caddy (`:8088`, `trusted_proxies static 192.168.30.2`) -> auth-svc. auth-svc keys limiters on `authrl:{method}:{path}:{ip}` with `ip = parts[-1]` of `X-Forwarded-For` (`TRUSTED_PROXY_HOPS=1`). The running auth-svc's own `client_ip()` executed in the container resolved real client A, real client B and a spoofing client all to `192.168.30.2`. Isolated reproduction with the production Caddy image and a prod-shaped config: current config forwards `[<client>, <proxy>]` / `[<spoof>, <client>, <proxy>]`; the proposed change forwards exactly `[<client>]` and a spoofed prefix is discarded. Impact: one anonymous caller exhausting login (10/min), forgot-password (3/min) or refresh (30/min) gets 429 for everyone. Proposal `docs/bug-audit-2026-12/proposals/SI-01_caddy_xff.patch` (global `servers { trusted_proxies_strict }` plus `header_up X-Forwarded-For {client_ip}` in the upstream snippet; `git apply --check --directory=Bliss-Work` clean, `caddy validate` passes). **Do not "fix" this by raising `TRUSTED_PROXY_HOPS` to 2: that makes the limiter key attacker-controllable.**
- **DA-02 fixed in tree** (section 4.6). Decision: filing into an *existing* project is allowed to its creator, an `org_admin`, or a member already authorised by the predicate (`AUTHORIZED_PROJECT_SQL`, used for list/detail/analytics; org admins bypass); anyone else gets **403** `PROJECT_ACCESS_DENIED` and nothing is written (no task, assignee or channel sync). Creating a NEW project is unchanged. Enforced in `require_project_access` (`services/task-svc/app/projects.py`) for `POST /tasks` legacy title, `newProjectName` collision, `projectId`, scheduled tasks and the `POST /projects` name-collision branch. Downstream surfaces (comments, attachments, notifications, channel membership) are closed transitively and were not separately tested. Residual: members who already filed their way in remain authorised and remain in synced channels; the project creator or any authorised member can still assign others (intended).
- **GO-01 fixed in tree** (section 4.7). Decision: transcript chat, shared notes and recording (link + playback) require **roster** (including a cross-org guest who attended), **organizer** (`calls.created_by`, even if no longer on the roster), or **`org_admin` of the hosting org** (the flag counts only when the caller's org is the call's host). Other hosting-org members are refused; refusals are indistinguishable from not-found (403 transcript, 404 "no recording"). One shared predicate `callReaderSQL` in the messaging store, layered on the unchanged RLS; playback re-checks on every hit; the signed link carries an `adm` flag inside the MAC (old tokens verify as non-admin). Writes were already roster-only. Residual: the admin claim is read from the JWT (<=5 min stale) and from the link (short TTL); `GetCall` metadata, call lists and the RLS policies still admitted the whole org; recording UI for non-participants not checked.
- **GRC scope:** section 2.
- **PostgreSQL exposure (read-only):** see section 7.2. **Backups (read-only):** see section 7.3.

### Round 3: security remediation and production hardening

Scope: SI-01, PostgreSQL exposure, production backups, DA-02 historical access, GO-01 database-level authorization. No commit, push, deployment, production change, production credential or production database read. Four reviewable plans were written (section 7). New this round: GO-01 database layer migration `0053_call_content_authz.sql`, SI-01 evidence and its upstream caveat, lab-verified firewall change, backup failure-notification path, read-only DA-02 historical classifier. Passes in isolation do not make the platform ready.

### Round 4: validation and blocker closure

Re-validated the open items in isolation; fixed RL-01; located the SI-01 collapse; hardened the firewall unit and DA-02 classifier; added GO-01b. Decisions and procedures are in section 8; results in section 6. New findings: (1) RL-01's root cause is library-level, not Redis-specific; (2) a frozen Redis costs one socket timeout per breaker window with the new limiter, and services without a socket timeout (telemetry, integrations, sticky) now have 0.25 s bounds; (3) the firewall unit bug (section 4.9); (4) backup readiness gaps (installer does not wire `OnFailure=`, offsite key and `/etc/blisswork/backup.key` absent); (5) DA-02 classifier gaps (section 8.3); (6) GO-01 `call_participants` can be tightened (section 8.4); (7) unrelated pre-existing problems seen and not touched: `packages/app` cannot run in this checkout (`react-router-dom` declared but not installed; 138 suites cannot load) and `noOfficeReaders.test.ts` fails on `docs/security/npm-remediation/final/probes/exceljs-zip.cjs` (committed in `0489be81`).

## 4. Root-cause analyses

### 4.1 DA-01: schedule-worker head-of-line starvation (P1, fixed)
- **Chain:** `first_occurrence` (task-svc `schedule_worker.py`) runs once per recurring schedule on first materialisation. For MONTHLY it tried only month+1. If that month lacks the day (31st; 5th weekday) it returned `None`. `_materialize` then executed `UPDATE ... SET next_run_at = run_at or row.next_run_at` (the old value), committed, and returned `None`. `run_due_schedules_once` treats `None` as nothing-more-to-do and `break`s. `_claim_due_schedule` orders by `next_run_at, id LIMIT 1`, so the unchanged row heads the queue on every ~1 s poll.
- **Why it escaped:** the sibling `next_occurrence` loops over months; the parking mechanism (`_park`) wraps only *exceptions*, and the `None` path was a silent success. No test covered an API-accepted rule (`monthlyDay` 1-31 is independent of the start date, `schemas.py:93`).
- **Blast radius:** the worker is global, so one tenant's rule starves every tenant's scheduled/recurring tasks silently at 1 Hz CPU/DB cost.
- **Fix:** bounded forward search (48 months); `None` after that = unusable rule, rollback, park 60 s, log error.

### 4.2 AU-01: multi-org lock-out (P1, fixed)
- **Chain:** `login()` -> `default_membership` picks `last_user_id` if still `active` (status only, not entitlement) -> `build_session` -> `org_pending_deletion` / `org_subscription_blocks` raise 403 -> the transaction rolls back so `touch_last_user` never moves -> the next login picks the same org. `LoginRequest` has no org hint; without a session `/auth/orgs/{id}/switch` is unreachable.
- **Why it persists:** never-paid trial orgs are never purged (`billing/deletion.py:211`), so "suspended" can be permanent.
- **Fix:** selection filters on usability when >1 membership exists; falls back to the old pick so single-org users and all-blocked users get the same specific 403.

### 4.3 AU-02: access token -> new 30-day session (P1, fixed)
- **Chain:** `switch_org` authenticated with `get_principal` (signature + `av`). `logout` revokes the refresh family but does not call `bump_authz` (only `revoke_family_by_id`/`revoke_all` do), so the token stays valid for its TTL. `membership_in_org` resolves the caller's own org, `mfa_gate` is "not required" for non-enrolled users, `build_session` mints a new family + cookie.
- **Fix:** `require_live_member` (existing helper used by admin endpoints) checks the token's `sid` family is live.
- **Residual:** a live session's token can still switch (by design). Logout still does not bump `authz_version`, so endpoints that do not check `sid` accept a signed-out token for <=TTL (design decision, unchanged).

### 4.4 FE-01: mobile infinite spinner (P1, fixed, partially verified)
- **Chain:** auth-svc answers an absent refresh token with 401 code `missing` (`routes/auth.py:443`), not in `TERMINAL_CODES`, so `refreshSession` returns null without clearing the store (deliberate for blips); mobile `SessionBootstrap` (since `29fdfeb6`) no longer clears on null and retries forever; the store's initial `status` is `loading`; `AppProviders` and `RootNavigator` both gate on `loading`.
- **Fix:** decision extracted to `isDecidedNoSession`. Not verified on a device; no component test.

### 4.5 SI-01: rate-limit bucket collapse (P1, confirmed, not fixed)
- **Round 2/3 chain (TRACED, reproduced with the real `client_ip()` and middleware):** Caddy trusts the shared nginx-proxy and *appends* its own peer address to `X-Forwarded-For`; auth-svc, configured for one proxy hop, takes the **last** entry, which is therefore always the proxy (`192.168.30.2`). Two assumptions that are each reasonable alone (Caddy appends; the limiter reads the last hop) are wrong together once a second proxy sits in front. Each hop is configured correctly for what it believes its neighbours do; no test or document states the end-to-end contract "the service receives exactly one verified client address". The contract tests (`services/auth-svc/tests/test_si01_edge_header_contract.py`) now encode it.
- **Round 4 finding:** the information is destroyed at a hop nobody on this VM owns (a passthrough proxy before nginx). Downstream layers can only preserve what they receive. The fix belongs at the hop that sees the TCP source (PROXY protocol). Evidence and decision: section 8.1.

### 4.6 DA-02 / TEN-01: filing into a private project (P1 intra-tenant, fixed)
The authorisation predicate counted "sender or assignee of a task in the project". The create-task path resolved a project by name/id with **no** check, then created the task, so the act being authorised produced the credential that authorised it. Fix: check *before* resolving into an existing project; the creator becomes authorised only by creating the project. Root cause class: historic state was never reconciled after the rule changed (section 8.3).

### 4.7 GO-01: meeting content readable by the whole org (P1 confidentiality, fixed)
The `calls` RLS policy answered "may I see this meeting exists" (whole org + roster) and was reused as the gate for content (transcript, notes, recording) because content reads relied on RLS alone. Content now has its own narrower predicate (roster / organizer / hosting-org admin) at the application layer (round 2) **and** the database layer (round 3, migration `0053`). Root cause class: policy enforced in one layer only. **GO-01b:** authorization was tightened on the content tables but the same org-wide policy shape persists on five metadata tables (section 8.4).

### 4.8 RL-01: Redis failure becomes HTTP 500 (fixed, verification incomplete)
- **Chain (VERIFIED by reading and running slowapi 0.1.9 / limits 5.8 / redis-py 5.2.1):** slowapi's `__evaluate_limits` assigns `request.state.view_rate_limit` only after `limiter.hit()` succeeds. With `swallow_errors=True` a storage exception is logged ("Failed to rate limit. Swallowing error") and swallowed, so the attribute is never set. `SlowAPIMiddleware.dispatch`, when `headers_enabled=True`, then reads it: `AttributeError`, HTTP **500, after the route handler has already run its side effects**. "Swallow errors" did not fail open; it turned an infrastructure fault into a server error with committed side effects. Aggravators: redis-py defaults have no socket timeout, so one stalled Redis blocks each request as long as the client waits; a `key_func` is only handed the request when its parameter is literally named `request`.
- **Reproduction before the fix:** `services/{auth,task}-svc/tests/test_rate_limit_stall.py` (another session's untracked test) failed deterministically: with Redis frozen, the first request after the stall returned 500. All five services using the pattern (auth, task, telemetry, integrations, sticky) were affected. Root cause class: a safety option implemented by skipping an assignment that later code depends on.
- **Fix:** section 5 (round 4). Behaviour change on purpose: while Redis is down each *process* enforces limits alone, so the effective global limit is N x budget for N replicas; stricter than no limiting; per-process state is lost on restart.
- **Not verified:** production Redis availability/config, real partition behaviour on the production network, load behaviour. Verification stays incomplete until deployed to a non-production environment with a real Redis outage drill.

### 4.9 Operational root causes
- **PG-01, published on all interfaces:** convenience protected by an optional step. The publish exists for admin tools; its only protection is a host script run by hand and not part of the deployment (`DOCKER-USER` is empty). A security control outside the repo's deploy path, verified by nobody. Secondary: the existing script scopes by interface, leaving other Docker bridges open (lab-proven). **Round 4 unit defect:** a cleanup `ExecStop=remove` written for tidiness opened an unprotected window on `systemctl restart`; found only because the lab tested the unit lifecycle, not just the ruleset.
- **OPS-01, no backups:** a complete, tested toolchain with no operator. It depends on four things only an owner can supply (offsite target, key escrow, alert path, an installed timer), and nothing alarmed when they were missing. The missing `OnFailure`/freshness wiring meant even a configured backup could fail silently. Root cause: no operator-owned backup job was ever installed on this host.
- **DA-02 classifier gaps:** inference from a snapshot (current admins) about a past state; fixed by using history where it exists and saying so where it does not.

## 5. Remediations made (all uncommitted, nothing deployed)

### Round 1

| # | Bug | File(s) changed | Change | Tests added | Status |
|---|---|---|---|---|---|
| 1 | DA-01 P1 | `services/task-svc/app/schedule_worker.py` | `first_occurrence` searches up to 48 months; `_materialize` parks a row with no computable occurrence | `tests/test_schedule_worker.py` +5 (dates, no-rule, parked-not-queue-head via fake DB) | Verified (HEAD reproduction + suite) |
| 2 | AU-01 P1 | `services/auth-svc/app/service.py` (`default_membership`) | Prefer a usable membership; fall back when none usable or only one | `tests/integration/test_multi_org_login_and_switch.py` (5 login cases) | Verified (fails on HEAD) |
| 3 | AU-02 P1 | `services/auth-svc/app/routes/auth.py` | `switch_org` calls `require_live_member` | same file, 1 case | Verified (fails on HEAD) |
| 4 | AU-03 P2 | `services/auth-svc/app/billing/suspension.py` | Allowlist `GET ^/auth/orgs/mine$` (old entry kept) | `tests/test_suspension_middleware.py` param + route list | Verified (fails on HEAD) |
| 5 | FE-01 P1 | `apps/mobile/src/context/AppProviders.tsx`, `sessionBootstrapPolicy.ts` | `refreshSessionDetailed`; clear store + stop retry on a server-decided "no session" | `__tests__/sessionBootstrapPolicy.test.ts` +3 | Logic verified; wiring/device not |
| 6 | DA-03 P2 | `services/sticky-svc/app/transitions.py`; `rust-services/sticky-svc/src/domain.rs` | `task.withdrawn` -> `WITHDRAWN` | `tests/test_transitions.py` param; Rust test list extended | Python verified; Rust uncompiled |

Side effects to review before merging: AU-01 adds up to 2 queries per usable-org check for multi-org users at login (none for single-org); AU-02 can reject a switch where `sid` is present but the family is revoked/expired (intended; tokens without `sid` unaffected); DA-01 rows with an unusable rule log `task_schedule_no_first_occurrence` every 60 s while parked (previously silent starvation); the Rust change must be compiled and tested on a non-prod host.

Deliberately not fixed in round 1: SI-01 (needs a Caddy recreate, prohibited; delivered as a proposal); DA-04 reassign counter (documented parity with legacy SQL); GO-03, AU-04/05, DA-05..09, FE-02..05 etc. (investigator-only, not verified, so no code changed); Postgres exposure / no backups (host operations).

### Round 2

| # | Item | Files changed | Change | Tests | Status |
|---|---|---|---|---|---|
| 7 | DA-02 P1 | `task-svc/app/projects.py`, `routes/tasks_write.py`, `routes/projects_write.py`, `routes/projects_read.py` | `require_project_access` (creator / org_admin / already-authorised) enforced before filing into an existing project at every entry point; predicate moved verbatim into `projects.py`; 403 `PROJECT_ACCESS_DENIED`, nothing written | new `tests/integration/test_project_filing_authorization.py` (7); `test_create_task_mixed_targets.py` idempotency test now uses an `org_admin` second sender | Verified |
| 8 | GO-01 P1 | `messaging-svc/internal/store/call_transcript.go`, `call_recordings.go`, `channels_roles.go` (`IsOrgAdmin`), `internal/media/sign.go` (`Grant.Admin`), `internal/api/recordings.go`, `call_transcript.go` | `callReaderSQL`: roster OR organizer OR (admin AND hosting org) on chat, notes, recording link and playback; admin flag in the signed link | new `store/go01_meeting_content_db_test.go` (4 tests, 6 matrix cases), `media/sign_test.go` +1; 2 existing tests that asserted org-wide read now assert refusal | Verified |
| 9 | SI-01 | `proposals/SI-01_caddy_xff.patch` + two test Caddyfiles | Proposal only | `caddy validate` + isolated reproduction | **Not applied** |

Behaviour changes to communicate: a plain member who names an existing project they are not part of now gets 403 (previously silently added); plain members never in a meeting can no longer open its transcript/notes/recording (organizer and org admins can); memberships created through the old DA-02 hole and existing project-channel members are **not** cleaned up.

### Round 3

| # | Item | Files | Status |
|---|---|---|---|
| 10 | GO-01 DB level | `messaging-svc/migrations/0053_call_content_authz.sql`, `rollback/0053_call_content_authz_down.sql`, `internal/store/{store,calls,calls_lobby,call_transcript,call_recordings}.go`, `internal/api/{calls,calls_token}.go`, tests `go01_rls_roles_db_test.go` | Fixed in tree; verified in isolation (app role); not deployed |
| 11 | SI-01 | `proposals/SI-01_repro.sh`, `SI-01_reload_test.sh`, `auth-svc/tests/test_si01_edge_header_contract.py` (patch unchanged) | Proposed; validated in isolation; not applied; external blocker |
| 12 | Postgres exposure | `infra/host/db-docker-user-rules.sh`, `infra/host/tests/db-firewall-netns-test.sh`, `infra/systemd/blisswork-db-firewall.service` | Proposed; netns lab; not applied |
| 13 | Backups | `scripts/backup-notify.sh`, `scripts/test-backup-notify.sh`, `infra/systemd/blisswork-backup-notify@.service`, `blisswork-backup-freshness.{service,timer}` | Implemented; verified in isolation (10/10); not installed; no prod backup exists |
| 14 | DA-02 history | `tools/da02-historical-access/{da02_classify.py,da02_extract_readonly.sh,tests/}` | Tool verified in isolation; not run on production; nothing revoked |

Behaviour changes to communicate: after the `0053` migration unrelated members of a hosting org can no longer read a meeting's call row or content even by direct SQL (participants, organizers and hosting-org admins unaffected; channel members still see their channel call's row); the DB firewall, when applied, blocks all non-allow-listed external clients of 5432 (admins use an SSH tunnel).

### Round 4

| Change | Files |
|---|---|
| RL-01 shared fail-open limiter with breaker + in-process fallback; five services switched; 0.25 s Redis socket bounds | `services/shared/resilience/resilient_limiter.py` (+pyproject), `services/{auth,task,telemetry,integrations,sticky}-svc/app/rate_limit.py`; tests `shared/resilience/tests/test_resilient_limiter.py`, `services/*/tests/test_rate_limit_failopen_wiring.py`, edited `test_rate_limit_stall.py` (auth, task) |
| Firewall: IPv6, gapless swap, error trap, unit without `ExecStop` | `infra/host/db-docker-user-rules.sh`, `infra/systemd/blisswork-db-firewall.service`, `infra/host/tests/db-firewall-netns-test.sh` |
| Backup failure notification drop-in (proposed) | `infra/systemd/blisswork-onfailure.conf` |
| DA-02 classifier + extractor (role-change history), tests | `tools/da02-historical-access/{da02_classify.py,da02_extract_readonly.sh,tests/}` |
| GO-01 characterisation + boot-path tests; role lab; probe | `services/messaging-svc/internal/store/go01_rls_roles_db_test.go`, `scripts/ci/pg-role-isolation-lab.sh`, `docs/bug-audit-2026-12/proposals/GO-01_call_participants_probe.sh` |
| Plan corrections | Plan 2 (`ExecStop`, IPv6) and Plan 3 (installer path), folded into section 7 |

**RL-01 design (`services/shared/resilience/resilient_limiter.py`, no new hard dependencies):** `FailOpenStrategy(primary, fallback, open_seconds=5.0)` wraps the storage strategy. On `StorageError`, `RedisError` or `OSError` it records a trip, opens a breaker for 5 s and serves the hit from an in-process `MemoryStorage` fallback (limits keep working per process, not unlimited); a frozen Redis costs one timeout per window instead of one per request; exactly one caller probes Redis after the window; a failed probe re-opens, a successful one closes. `ResilientLimiter(Limiter)` forces `swallow_errors=False` and installs the strategy. Any *other* exception (programming error, bad key function) is **not** caught and surfaces before the handler runs. Authentication is untouched (a test asserts a failed-open limiter still requires valid credentials). Services use `from resilient_limiter import ResilientLimiter`; `swallow_errors=True` removed; `socket_timeout`/`socket_connect_timeout` = 0.25 s on the storage options.
**Disclosed edit to a test owned by another session:** `test_rate_limit_stall.py` (auth, task): `_limited_app` builds a `ResilientLimiter`, and the frozen-phase assertions changed from "five 200s" to `codes_frozen[:3] == [200, 200, 200]` and `set(codes_frozen) <= {200, 429}`, because the old expectation described unlimited fail-open while the new design keeps enforcing the 3/min budget from the local fallback. Recovery assertions unchanged.

### Rollback summary
Code fixes: revert the working-tree edits (nothing is committed). `0053`: run `services/messaging-svc/rollback/0053_call_content_authz_down.sql` before or with rolling back to an image without the GUC, then redeploy the previous image. Caddy: restore the pre-change copy into the same inode and `caddy reload` (section 7.1). Firewall: `db-docker-user-rules.sh remove --ipv6` and `systemctl disable --now blisswork-db-firewall` (section 7.2). Backups: delete newly created files, `systemctl disable --now` units, `backup-notify.sh --clear` (section 7.3). DA-02h revocation: re-add the channel membership (section 7.4).

## 6. Regression results

All Python runs: `tools/dev/python-svc-sandbox.sh <svc> ...` (Docker `--internal` network, throwaway Postgres 17 + Redis, repo mounted read-only; no prod credentials or network). Go DB tests: `scripts/go-pg-tests.sh` (disposable PG, non-superuser role). One heavy job at a time. No test was edited to make it pass (single disclosed exception: section 5 round 4).

### Round 1
| Suite | Result |
|---|---|
| task-svc full (incl. integration) | 696 passed, 1 error, 0 failed (error: `integration/test_idempotency_migration_compat.py`, testcontainers needs a Docker socket the sandbox denies) |
| auth-svc full (incl. integration, AEIV mocked, RLS) | 1898 passed, 7 skipped, 0 failed (skips pre-existing, not inspected) |
| sticky-svc | 109 passed |
| auth-svc targeted (new + suspension/refresh/lockout) | 38 passed |
| mobile jest `sessionBootstrapPolicy.test.ts` (`logic` project; cache dir in scratchpad because repo `node_modules` is root-owned) | 7 passed; mobile `tsc --noEmit` clean |

**Proof the new tests catch the bugs:** a scratch copy of `services/auth-svc` + `shared` with `service.py`, `routes/auth.py`, `billing/suspension.py` restored to HEAD failed 4 tests (AU-01 x2, AU-02 x1, AU-03 x1); the 3 control tests pass either way. DA-01: the HEAD `first_occurrence` returned `None` for both inputs. Caveat: HEAD copies lack other sessions' uncommitted edits to those files.

**Not run in round 1:** Go suites (DB-gated, `-race` unsafe on the prod VM; no Go code changed then); Rust build/tests (the one Rust edit is uncompiled); frontend vitest (`packages/app` ~270 files, `shared`, `ui`, desktop, rest of mobile jest); browser E2E (none configured), load/perf, Kafka runtime, LiveKit/WS reconnect, real payments, ClamAV, dependency/secret scanners. No whole-suite pre-change baseline: "no regressions" is shown by suites passing now, not by a before/after diff.
**Coverage gaps worth closing:** mobile `AppProviders` bootstrap component; Composer IME handling; Search page; Modal stacking; `SessionBootstrap` admin-route path; Go DB tests that skip without `*_TEST_DATABASE_URL` (TEST-01); `apps/web` has tests but no `test` script (TEST-09).

### Round 2
| Suite | Command | Result |
|---|---|---|
| task-svc new DA-02 tests | `tools/dev/python-svc-sandbox.sh task-svc tests/integration/test_project_filing_authorization.py` | 7 passed (first run: 2 failed because the *tests* were wrong, an error-body key and a single-assignee `newProjectName` the allocator ignores; corrected, code unchanged) |
| task-svc full | `tools/dev/python-svc-sandbox.sh task-svc` | 702 passed, 2 failed, 1 error (counted from progress output; the runner prints no summary line). Failure 1: `test_create_task_mixed_targets.py::test_legacy_idempotency_primary_key_rejects_other_sender`, a real consequence of DA-02 (second sender now gets 403 before the 409); adapted to an `org_admin` second sender, file rerun 30 passed. Failure 2: `tests/test_rate_limit_stall.py` frozen case (RL-01), not run on HEAD so "pre-existing" was an inference. Error: environmental (Docker socket) |
| messaging-svc Go | `scripts/go-pg-tests.sh messaging-svc "./internal/store/ ./internal/media/ ./internal/api/" -count=1` | `ok store 107.98s`, `ok media`, `ok api 19.84s` |
| GO-01 tests verbose | `-run 'TestMeetingContentAccess\|TestOrganizerOffRoster\|TestPlaybackReauthorizes\|TestCallTranscriptReadAndWriteAuthority\|TestReadTranscriptPropagates\|TestGrantAdminFlag'` | all PASS: organizer-on-roster, cross-org guest, hosting-org admin allowed; ordinary member, other-org admin, other-org member refused (chat, notes, recording link, playback); organizer removed from roster still reads; playback refused after roster seat removed; admin flag round-trips and a forged flag fails the MAC |
| Backup/restore self-test | `bash scripts/ci/backup-restore-selftest.sh` | `EXIT=0`, 45 ok lines incl. 9 negative cases (missing DB, disk-full-style write failure, corrupt artifact, wrong key, missing roles, orphan FK rows all correctly FAIL); no leftover `bwbkst*` |
| SI-01 | isolated Caddy reproduction + `caddy validate` | current vs proposed captured (section 3) |

Caveats: Go runner pulled `golang:1.26-alpine` on first use; no `-race`, no Rust build, no browser E2E, no UI check of the recording flow. The new DA-02/GO-01 tests were not run against reverted code (no fails-on-HEAD proof; for GO-01 the two changed pre-existing tests serve as evidence).

### Round 3
| Area | Command | Result |
|---|---|---|
| auth-svc full (incl. 4 new SI-01 contract tests) | `tools/dev/python-svc-sandbox.sh auth-svc` | 1902 passed, 7 skipped, 1 failed (`tests/test_rate_limit_stall.py::test_requests_fail_open_quickly_while_redis_is_frozen_and_limits_return_after_recovery`, RL-01) |
| SI-01 contract + stall, alone | `... auth-svc tests/test_rate_limit_stall.py tests/test_si01_edge_header_contract.py -rA` | SI-01 4 passed (per-client budgets under proposed shape; collapse under current shape; rotating spoofed prefix cannot escape; missing header falls back to peer); stall file 2 passed, 1 failed (deterministic) |
| task-svc full | `tools/dev/python-svc-sandbox.sh task-svc` | 703 passed, 1 failed (same stall test), 1 error (Docker socket) |
| messaging Go under the app role (`messaging_user`, NOSUPERUSER NOBYPASSRLS; tests refuse a role that would skip RLS) | `scripts/go-pg-tests.sh messaging-svc "./internal/store/ ./internal/media/ ./internal/api/" -count=1` | `ok store 113.6s`, `ok media`, `ok api 19.8s` |
| GO-01 app + DB, verbose, none skipped | same runner, `-v -run 'TestGO01_\|TestMigration0053\|TestMeetingContentAccess\|TestOrganizerOffRoster'` | all PASS: `TestMeetingContentAccess` (6 subtests), `TestOrganizerOffRosterStillReadsMeetingContent`, `TestGO01_RLS_SelectMatrix` (8 actors), `...AdminFlagOnlyCountsForTheHostingOrg`, `...WritesAreNarrow`, `...ApplicationSurfaces`, `...AdminCanStartACallTheyAreNotOn`, `TestMigration0053IsIdempotentAndItsRollbackRestoresThePreviousState` |
| Firewall lab | `sudo -n bash infra/host/tests/db-firewall-netns-test.sh` | pass=25 fail=0 |
| SI-01 Caddy | `bash docs/bug-audit-2026-12/proposals/SI-01_repro.sh` | CURRENT: all clients (and a spoofing attacker) keyed to the proxy address in both nginx modes; PROPOSED: each keyed to its own address, forged prefix discarded, both modes |
| SI-01 reload/rollback | `bash docs/bug-audit-2026-12/proposals/SI-01_reload_test.sh` | pass=10 fail=0 (in-place edit, validate, reload, broken config refused, rollback, container never restarted) |
| Backup/restore | `bash scripts/ci/backup-restore-selftest.sh` | 45 passed, 0 failed |
| Backup notify | `bash scripts/test-backup-notify.sh` | pass=10 fail=0 |
| DA-02 classifier | `python3 -B -m unittest discover -s tests` in `tools/da02-historical-access` | Ran 14 tests, OK |

Coverage not achieved in round 3: RLS tests ran only under `messaging_user` (other roles audited statically); no test of `0053` against a restored production snapshot (no backup exists); the firewall lab emulates Docker's DNAT with namespaces, not Docker's real ruleset; the Caddy lab uses the real Caddy 2.11.4 image but not the production Caddyfile/Coraza stack end to end; backup self-test says nothing about production data, offsite storage or key custody; no Rust build, frontend suites, browser E2E or load test.

### Round 4 (final)
| Area | Command / lab | Result | Class |
|---|---|---|---|
| RL-01 limiter | `services/shared/resilience/tests` | 30 passed (new `test_resilient_limiter.py`) | genuine |
| RL-01 wiring x5 | `tests/test_rate_limit_failopen_wiring.py` per service | pass inside each full run | genuine |
| auth-svc | full sandbox run | 1905 passed, 7 skipped, 0 failed | genuine |
| task-svc | full sandbox run | 706 passed, 0 failed, 1 error (`test_idempotency_migration_compat`, Docker socket) | infrastructure limitation |
| sticky / integrations / telemetry | full sandbox runs | 111 / 227 / 219 passed, 0 failed | genuine |
| messaging Go | `go-pg-tests.sh messaging-svc "./internal/store/ ./internal/media/ ./internal/api/" -count=1` | store ok (118 s), media ok, api ok, exit 0 | genuine |
| `packages/shared` vitest | | 321 passed | genuine |
| `packages/ui` vitest | | 6 files / 122 passed | genuine |
| `packages/app` vitest | | 270 files: 130 passed, **140 could not run**; tests 1832 passed / **3 failed** | infrastructure: `react-router-dom` declared in `packages/app/package.json` but not installed (138 suites + 2 `CallRoomChunk` tests); unrelated pre-existing failure `noOfficeReaders.test.ts` (flags `docs/security/npm-remediation/final/probes/exceljs-zip.cjs`, committed in `0489be81`). Not modified for a clean result |
| Backup/restore self-test | `scripts/ci/backup-restore-selftest.sh` | 45 passed, 0 failed | lab |
| Firewall lab | `sudo -n bash infra/host/tests/db-firewall-netns-test.sh` | 58 passed, 0 failed (R0-R8) | lab |
| DB role isolation | `scripts/ci/pg-role-isolation-lab.sh` | 100 passed, 0 failed (9 service roles x 9 DBs, PUBLIC, attributes) | lab |
| `call_participants` probe | `docs/bug-audit-2026-12/proposals/GO-01_call_participants_probe.sh` | 12 passed | lab |
| DA-02 | `tools/da02-historical-access/tests` | 36 OK; real-schema pipeline 15 rows / 0 mismatches | lab, synthetic data |

The RL-01 failure recorded in round 3 is resolved (both stall tests pass). **Not run in round 4:** browser E2E (no suite configured; no full stack available: Rust/LiveKit/Kafka), mobile jest, load tests, Rust builds, anything against production.

## 7. Plans for the open items (all PROPOSED; nothing applied to production)

Four separately authorised change sets; do not combine them.

### 7.1 Plan 1: SI-01 per-client rate limits behind nginx-proxy + Caddy

Scope: one production change (a Caddyfile edit + `caddy reload`); touches no database, app container or other service. **Round 4 correction: this is step 3 of 3, not the whole fix** (section 8.1).

Request path observed read-only (tcpdump on :8088, header values hashed, never stored):

```
browser --TLS--> [upstream edge/passthrough, not visible] --> nginx-proxy 192.168.30.2 --HTTP :8088--> Caddy+Coraza (task-board-prod-caddy) --> auth-svc / task-svc / ...
                                                                                        trusted_proxies static 192.168.30.2
```

| Hop | What it sends |
|---|---|
| nginx-proxy -> Caddy | exactly one `X-Forwarded-For` value, plus `X-Real-IP` (identical) and `X-Forwarded-Proto` |
| Caddy -> service (today) | `X-Forwarded-For: <value from nginx>, 192.168.30.2` (Caddy appends the proxy's own address) |
| service `client_ip()`, `TRUSTED_PROXY_HOPS=1` | last entry, always `192.168.30.2` |

Consequences (each VERIFIED with the real `client_ip()` and `SensitiveRateLimitMiddleware`): every anonymous caller shares one bucket per limiter (login, password reset, registration); a client-supplied XFF prefix cannot escape the limit today (collapse, not bypass); Caddy trusts only `192.168.30.2`, so a request arriving directly on :8088 from elsewhere is not believed (whether :8088 is reachable by anything but nginx is an off-repo firewall fact not inspected).

The change (`docs/bug-audit-2026-12/proposals/SI-01_caddy_xff.patch`): add `trusted_proxies_strict` (walk XFF right-to-left past trusted proxies; `{client_ip}` = real caller) and, in the `(upstream)` snippet, `header_up X-Forwarded-For {client_ip}` so services get exactly one value; any attacker-injected prefix is discarded.

Validation (isolated): Docker lab, real Caddy 2.11.4, nginx modelled as *set* and as *append*, clients A, B and an attacker with a forged XFF (`SI-01_repro.sh`): current -> all clients land on the proxy address; proposed -> each sees its own address, forged prefixes dropped. `caddy validate` with the prod `coraza/` + `/srv/blisswork` mounts: valid. In-place edit + `caddy reload`: valid config swaps, broken config refused (old config keeps serving), rollback restores, container never restarted: **10/10** (`SI-01_reload_test.sh`). 4 contract tests on the real middleware. Not testable off-host: real nginx-proxy behaviour with production config; production Caddy.

**Apply procedure [WRITE][AUTH]** (in place, not recreated: the Caddyfile is a single-file bind mount, so a rewrite that changes the inode leaves the container reading the old file, and a recreate re-triggers the known IMAGE_TAG/DOMAIN/probe pitfalls):
1. `cp -p infra/caddy/Caddyfile.internal /root/Caddyfile.internal.pre-si01` (rollback copy, outside the repo).
2. Write the patched content into the **same inode** (`cat patched > infra/caddy/Caddyfile.internal`, not `mv`/`sed -i`); verify `stat -c %i` before/after identical.
3. `docker exec task-board-prod-caddy caddy validate --config /etc/caddy/Caddyfile`; stop on any error.
4. `docker exec task-board-prod-caddy caddy reload --config /etc/caddy/Caddyfile` (graceful, refuses invalid config). No connection drops, no restart.
Recreate fallback only if the in-place write is impossible and separately approved: `docker compose -f docker-compose.prod.yml up -d --no-deps --force-recreate caddy` with `IMAGE_TAG` and `DOMAIN` exported exactly as the running container has them (`docker inspect` first), then confirm the health probe; briefly drops :8088 and 443.

**Post-apply verification (independent):** `docker exec task-board-prod-caddy caddy adapt` shows `trusted_proxies_strict` and `header_up X-Forwarded-For`; from two different sources, wrong-password `POST /auth/login` x N against a **test** account (never a real user): each reaches its own 429 independently while the other still gets 401, confirming the keyed address service-side; a forged `X-Forwarded-For: 1.2.3.4` is ignored; `/ws` upgrade, file upload and long-poll still work; watch 5xx and Coraza audit log 15 minutes.
**Rollback (<=1 min, no restart):** `cat /root/Caddyfile.internal.pre-si01 > infra/caddy/Caddyfile.internal` (same inode), `docker exec task-board-prod-caddy caddy reload --config /etc/caddy/Caddyfile`, confirm `caddy adapt` no longer has the two lines.
**Residual risk:** if nginx *appends* (`$proxy_add_x_forwarded_for`) a client prefix reaches Caddy as `fake, real`; `trusted_proxies_strict` takes the right-most untrusted entry, safe for one proxy hop; a second trusted hop must be added to `trusted_proxies`. Lockout of a shared NAT/office remains per-address by design. Rate-limit state is per-process in memory unless the Redis limiter is enabled.

### 7.2 Plan 2: PostgreSQL published on `0.0.0.0:5432`

Scope: one host-level change (an iptables chain + a systemd unit); no container restart, no compose change in step A. Rating **P1** (not P0: no evidence of reachability from the public internet) until `nmap -Pn -p 5432 <public address>` from outside shows it closed.

**Evidence (read-only, round 2/3):**
| Fact | Evidence | Tier |
|---|---|---|
| Published on all IPv4 interfaces, deliberately ("so you can point psql / DBeaver / pgAdmin at this box") | `docker-compose.prod.yml:685` (postgres service ~l.670-686) `0.0.0.0:5432:5432`; `ss -ltn` and `docker port` confirm | VERIFIED |
| Only protection is a source-IP allowlist in `DOCKER-USER` installed by `infra/host/db-allowlist.sh`; **not installed here** | `iptables -S DOCKER-USER` shows only `-N DOCKER-USER`; `INPUT` policy ACCEPT; only 5432 rules are Docker's own DNAT/ACCEPT; ufw inactive (and ufw would not filter published Docker ports) | VERIFIED |
| Reachable at host level from a non-allowlisted source | from a container on the default bridge, TCP connect to `<host LAN IP>:5432` succeeded and the server answered a bare `SSLRequest` with `S`; no credentials sent | VERIFIED (does not prove Internet reachability) |
| Apps do not use the published port | services use `postgres:5432` on the internal `taskboard` network | VERIFIED (repo) |
| Upstream firewall (cloud SG, router, hypervisor) may already block 5432 | not visible from the VM | **UNKNOWN, BLOCKED BY EXTERNAL DEPENDENCY** |
| Mitigations in place | password authentication; per-service roles + a `taskboard` admin (`infra/postgres/init/02-create-roles.sh`); `sslmode=require` on the exporter DSN. Redis and Kafka are not published | VERIFIED (repo) |

**Why a replacement for `db-allowlist.sh`:** scoped to the external interface, it leaves a container on *another Docker bridge* able to reach the DB through the published port (lab case R1 "the gap": OPEN). Matching on the original destination port closes it. `--ctdir ORIGINAL` is required in the new rule, or replies of an allowed connection are dropped (found while building the lab). The new script keeps its rules in their own chain so `remove` is exact.

**Step A, filter at the host (recommended first; no restart; reversible in seconds).** `infra/host/db-docker-user-rules.sh apply [--allow CIDR ...] [--ipv6]` creates chain `BW-DB-5432`, referenced as rule #1 of `DOCKER-USER`:
```
-p tcp -m conntrack --ctstate DNAT --ctdir ORIGINAL --ctorigdstport 5432 -s <allowed> -j RETURN   (one per --allow)
-p tcp -m conntrack --ctstate DNAT --ctdir ORIGINAL --ctorigdstport 5432 -j DROP
-j RETURN
```
Matches any DNATed flow to 5432 whatever the interface/bridge. Container-to-container traffic on `taskboard` (`postgres:5432`) is not DNATed and is untouched, so all services keep connectivity. The chain is built under a temp name (`BW-DB-5432-new`) and swapped by rename: gapless (0 of the probes sent during a 6 s apply loop got through); an error trap drops the temp jump so a failed apply cannot leave a half-built gate. **Recommended allow-list: empty** (admins use `ssh -L 5432:localhost:5432 host`; a host-local connect is not a DNATed flow from outside). Add `--allow` only for named admin addresses the owner supplies. Persistence: `infra/systemd/blisswork-db-firewall.service` (template with `REPO_DIR` placeholder; `DB_ALLOW` read from `/etc/blisswork-db-firewall.env`; runs `apply --ipv6`), orders after `docker.service`; needed because Docker recreates its chains empty on restart (lab R7). **The unit has no `ExecStop`** (round 4: a stop/restart opened an unprotected window); removal is an explicit operator action only.

**Step B, remove the exposure at the source (separate window).** Change compose to `127.0.0.1:5432:5432` and recreate only the postgres container. Needs a maintenance window (every service reconnects) and must respect "never start Postgres against an empty volume" and the IMAGE_TAG/DOMAIN pitfalls. Step A makes B non-urgent; B removes the dependence on firewall state. Decide after A is verified.

**Apply procedure [WRITE][AUTH]:**
1. Pre-checks (record output): `sudo iptables -S DOCKER-USER; sudo ip6tables -S DOCKER-USER`, `ss -ltn | grep 5432`, `iptables --version` (nft vs legacy), `docker ps` count (28 prod containers), **your admin source address** (SSH is not affected by this rule). Also check `pg_stat_activity.client_addr` for non-bridge addresses for a day (read-only query by an authorised DBA; not run by the auditor) to find hidden consumers.
2. `sudo infra/host/db-docker-user-rules.sh apply --dry-run [--allow ...] --ipv6`, read the commands.
3. From a second SSH session kept open: `sudo infra/host/db-docker-user-rules.sh apply [--allow ...] --ipv6`.
4. Independent verification, two views: firewall (`sudo iptables -S DOCKER-USER` shows the jump; `sudo iptables -nvL BW-DB-5432` counters); outside-in (from a non-allow-listed machine `nc -vz -w3 <host> 5432` times out and the DROP counter increments; from an allowed one TCP opens); inside (service health endpoints, `docker logs --since 5m` of auth/task/messaging show no DB errors, `pg_stat_activity` counts by role unchanged +/- noise); container bypass (`docker run --rm --network <other bridge> alpine nc -vz -w3 <host-bridge-gateway> 5432` is dropped).
5. Install the unit only after step 4 passes: `systemctl daemon-reload && systemctl enable --now blisswork-db-firewall`. Persistence test = restart `docker` in a maintenance window and re-check; reboot survival is a separate window check.
**Rollback:** `sudo infra/host/db-docker-user-rules.sh remove --ipv6` (exact: deletes only the jump and `BW-DB-5432`; leaves unrelated rules intact); `sudo systemctl disable --now blisswork-db-firewall`. Instantaneous; affects only newly blocked external connections.
**Risks:** locking out a legitimate remote admin tool (mitigated by `--allow`, dry run, one-command rollback); hidden consumer of the published port (none in repo); Docker restart flushes `DOCKER-USER` (persistence unit). A rule inserted *above* the gate in `DOCKER-USER` would defeat it (known property; re-apply restores position 1).
Lab validation results and what it cannot show: section 8.2.

### 7.3 Plan 3: production backups (install, verify, monitor)

**No production backup exists today and nothing in this plan has been installed or run against production data. The sentence "backups exist" may not be written before gate G5.** The owning runbooks are in [BACKUPS.md](BACKUPS.md); this section records the audit's state and the plan.

**Current state (read-only, this host, VERIFIED):** `systemctl list-timers` shows only `dpkg-db-backup`; `/var/backups` has no database dumps; no `/etc/blisswork/backup-signing/` key, no offsite key, no `BACKUP_REMOTE`; no Prometheus/Alertmanager on this VM so the 14 rules in `infra/observability/prometheus/rules/backup.yml` cannot fire; WAL archiving/PITR (pgBackRest) is documented but not active. The only existing dump set is `~/rnr-backups/dst-20261125T094737Z` (2026-11-25, taken for the RNR GRC org migration **before** data was loaded, so essentially empty): its SHA256SUMS verify and all nine databases `pg_restore` cleanly (rc=0, 0 errors) into a network-less scratch Postgres, so the mechanics restore but it holds no current data. It sits on the same disk (`/dev/sda1`) as the production DB volume, so it is not independent; no offsite/object-store mount was found; no retention is configured on this host. Exposure: any data loss on this VM (disk failure, the 2026-11-20 disk-full incident, a hypervisor power-off) is unrecoverable today.

**Existing toolchain (reused, not rewritten):**
| Need | Component |
|---|---|
| Daily logical backup of all nine DBs + cluster globals + chat media archive | `scripts/backup-db.sh` (AES-256-CBC streamed, no plaintext on disk) |
| Snapshots | per-database `pg_dump` (a consistent snapshot per DB; **not** cross-database, so skew <= total dump duration, to be measured) |
| Signed manifest + per-artifact SHA-256 | `bk-<ts>-<id>.manifest.json` + `.sig` (Ed25519) |
| Offsite replication, no `--delete` | `scripts/backup-offsite.sh` (rsync over SSH, ciphertext only) |
| Restore automation + proof | `scripts/restore-db.sh`, `scripts/restore-test.sh` (disposable `--network none` Postgres, restores all 9 DBs + media, org-recovery rehearsal, signed result) |
| Timers | `infra/systemd/blisswork-backup.{service,timer}`, `blisswork-restore-test.*`, installer `infra/systemd/install-backup-timers.sh` (dry-run by default; `--apply` needs root). Plan 3 originally named `scripts/install-backup-timers.sh`, which does not exist (corrected) |
| Failure notification (round 3) | `scripts/backup-notify.sh` + `infra/systemd/blisswork-backup-notify@.service`, `blisswork-backup-freshness.{service,timer}`; installer does **not** wire `OnFailure=`; proposed drop-in `infra/systemd/blisswork-onfailure.conf` (not installed) |

**Targets:** RPO <= 24 h + backup duration (nightly logical dumps; no WAL archiving), freshness check fails at 26 h. **RTO unmeasured**; proposed acceptance <= 4 h for current volume, measured by wall-clock of `restore-test.sh` on a scratch host sized like prod plus ~30 min compose bring-up. Retention: local `BACKUP_KEEP_DAYS` default 14 (prunes only `*.sql.enc`/`*.tar.enc` older than that from the dir it writes); offsite proposed 30 daily + 12 monthly pruned on the target, never by `rsync --delete`. Integrity: every set verified (size + SHA-256 + signature) before offsite; nightly restore-test result signed (`<id>.restore-test.json` status `success`). Notification: failure raises journal CRIT, flag file and optional webhook within 1 minute; absence of backups caught by the freshness timer within 26 h (`scripts/test-backup-notify.sh` 10/10 isolated; production end to end not exercised). Better RPO (phase 2, optional): minutes via pgBackRest WAL archiving, needs a separate repo/target.

**Needed from the owner (BLOCKED BY EXTERNAL DEPENDENCY):**
1. A second machine / object storage for offsite in a different failure domain from this VM and its hypervisor: `BACKUP_REMOTE=user@host:/path`; dedicated key `/root/.ssh/blisswork-backup` restricted on the target (`rrsync`/forced command, append-only dir).
2. Local storage: size = (dumps + full media tar) x 14; measure `du` of the media volume first (the media tar is a full copy nightly); keep it on a different volume from `pgdata`/`kafkadata` (disk-full incident 2026-11-20). `backup-db.sh` does **not** appear to refuse to start when free space is low (it only exports `blisswork_backup_dir_free_bytes`, l.61, and rejects implausibly small dumps): add a pre-flight `df` check in S0/S2 (open item).
3. Key custody: `BACKUP_ENCRYPTION_KEY` (`scripts/backup-keygen.sh`; `/etc/blisswork/backup.key` 0600 root) must also exist **off this VM** (secret manager + sealed paper copy); the Ed25519 manifest-signing key (`/etc/blisswork/backup-signing/manifest-ed25519.pem`; public key stored off-host); **`DATA_MASTER_PASSPHRASE` / `DATA_MASTER_SALT`** (the `*_enc` columns stay ciphertext in dumps, so a restore without them is unreadable; location and escrow state not inspected / unknown; at least two custodians).
4. `BACKUP_ALERT_WEBHOOK` in a root-only env file (`/etc/blisswork-backup.env` per the readiness checklist; Plan 3 named `/etc/blisswork/backup-notify.env`; confirm which when installing); without it only journal/flag file are produced.
5. A drill host (4+ GB VM, or this VM off-peak with the `--network none` container) to measure RTO.
6. Decisions: retention periods, off-peak schedule (defaults: backup 02:30 UTC +<=5 min, restore-test 03:30 UTC, both `Persistent=true`).

**Install plan (separately authorised steps, each reversible) [WRITE][AUTH]:**
| Step | Action | Production impact | Rollback |
|---|---|---|---|
| S0 | Pre-flight (read-only): free space on backup volume vs estimate, `docker exec postgres pg_isready`, load; confirm owner items 1-4 | none | n/a |
| S1 | Create `/etc/blisswork/` (0700 root), generate keys with `backup-keygen.sh`, **copy keys off-host, then verify the off-host copy decrypts a test blob** | none | delete dir |
| S2 | Run `scripts/ci/backup-restore-selftest.sh` and `scripts/test-backup-notify.sh` on this host (disposable containers only) | CPU/RAM burst; one container at a time | n/a |
| S3 | Manual first backup `sudo scripts/backup-db.sh` off-peak with `nice`/`ionice`, watch `iostat`/Postgres load (`pg_dump` takes ACCESS SHARE locks, does not block ordinary reads/writes, can delay DDL/migrations) | read I/O for the dump duration | `rm` the new files |
| S4 | `restore-test.sh` on that set gives a signed `success` record. Independent verification: an operator decrypts one dump with the off-host key copy and compares row counts of 3 tables with live | scratch container only | n/a |
| S5 | `scripts/backup-offsite.sh` once by hand; verify on the target (`sha256sum` vs manifest) | outbound bandwidth | remove remote files |
| S6 | `infra/systemd/install-backup-timers.sh --apply`; run it from a **release copy, not the live working tree** (the installer renders `WorkingDirectory` from the checkout it runs from; units must not execute whatever is checked out). Install notify + freshness units; add `OnFailure=blisswork-backup-notify@%n.service` drop-ins (from `blisswork-onfailure.conf`) to backup/offsite/restore-test services | timers only | `systemctl disable --now` units |
| S7 | Failure drill: point offsite at a bad host in a **test** run, confirm CRIT + flag + webhook; clear the flag | none | `backup-notify.sh --clear` |
| S8 | RTO drill on the drill host from the **offsite copy** with only the escrowed keys; record wall-clock | none on prod | n/a |

**Gates before "backups exist" may be written:** G1 first dump on prod exists and its manifest signature verifies; G2 `restore-test.sh` signed success on that set; G3 independent decrypt/compare by a human with the off-host key; G4 offsite copy present and hash-verified on the target; G5 one full **scheduled** cycle (timer-driven, not manual) observed plus the failure drill S7. Until G5 the register entry stays *confirmed, not fixed*.
**Risks:** dump I/O on a 1-core VM previously powered off under load (off-peak, one job at a time); disk-full (backup volume must not share the DB volume); signing/encryption passphrases must never be placed in unit files (use `EnvironmentFile=` 0600). Logical dumps do not capture Kafka, Redis or LiveKit state; the media archive is the only non-DB state included.
**Readiness checklist, installer dry-run, DR scenarios:** [bug-audit-2026-12/round4/BACKUP_DEPLOYMENT_READINESS.md](bug-audit-2026-12/round4/BACKUP_DEPLOYMENT_READINESS.md). Round 4 dry-run of the installer: 0 problems, 2 warnings that would block `--apply` (`/etc/blisswork/backup.key` missing; `/root/.ssh/blisswork-backup` missing); units render host-correct (no `/home/ubuntu`, no snap paths), `systemd-analyze verify` clean; offsite target shown is the placeholder `backup@offsite.invalid:/srv/blisswork`.

### 7.4 Plan 4: DA-02 historical access (4A) and GO-01 database authorization (4B)

**4A, DA-02 memberships created through the pre-fix hole.** Before the fix any org member could file a task into an existing private project; creating that task made them "authorised" and synced them into the private channel. The fix stops new cases; historical rows remain. Tools (all read-only, nothing run against production): `tools/da02-historical-access/da02_extract_readonly.sh` (ids and timestamps only, no names/titles/bodies/encrypted columns, from `taskdb`, `authdb`, `messagingdb` inside `default_transaction_read_only=on` transactions as the admin role, to a 0600 JSON file the operator deletes afterwards) and `da02_classify.py` (replays each project's history in time order; classes in section 8.3). Round 3 indicative counts (earlier classifier, extract deleted, cannot be tied to production): 0 confirmed unauthorized, 10 ambiguous, 27 legitimate across 16 projects. **Superseded by round 4.** Business records need no change in any outcome (the route in *is* a task).
Decision process (no action until approved): owner runs the extract on the production host and the classifier; reviews AMBIGUOUS rows with the project owners; for each: keep (record approver), revoke, or defer. Revocation is the narrowest action: remove the person from the project's private channel membership (and the project-member list if the product has one), through the application path so an audit event is written, never raw SQL, and never deleting the person's tasks, comments or audit rows. Rollback: re-add the channel member; keep the pre-change extract (encrypted, restricted) until the review is closed. Full operator procedure: section 8.3.

**4B, GO-01 database-level authorization of meeting content.** The round 2 fix narrowed the application predicate; the database still held org-wide policies (migrations 0015/0024/0029), so direct SQL under the application role or a future code path that forgot the predicate would return the whole org's meeting content. `services/messaging-svc/migrations/0053_call_content_authz.sql` (+ `rollback/0053_call_content_authz_down.sql`):

| Table | SELECT | INSERT | UPDATE | DELETE |
|---|---|---|---|---|
| `calls` | reader, or member of the call's channel (channel calls) | org-scoped | reader (USING) / org (WITH CHECK) | reader |
| `call_recordings` | reader (organizer via `calls`) | bypass only | bypass only | bypass only |
| `call_chat_messages`, `call_notes` | reader | own line on roster, or bypass | bypass only | bypass only |

"reader" = `bw_call_reader(call, host_org, organizer)`: bypass GUC **or** organizer **or** (`app.org_admin='on'` **and** call org = `app.org_id`) **or** on the roster. `app.org_admin` is set only by trusted server code from verified JWT roles (`withCallerAdmin`/`withCallerRoles`, `GetCallAs`). An unrelated member of the hosting org is denied. Direct-SQL audit: every store function touching these tables was reviewed; only `OnCallUserIDs` ran under org scope and was moved to bypass-with-org-filter; only `StartCall`, `AuthorizeCallAccess` and `GetCall` needed the admin GUC. Not examined: the Rust re-implementations in `rust-services/`; full `go test ./...` for all Go services under real roles beyond messaging.
**Deployment constraints (important):** messaging-svc runs `st.Migrate()` at **boot** (`cmd/server/main.go:100`), so the migration ships inside the same image as the code that sets `app.org_admin`: code and policy change together; there is no safe "migration first" window. **Do not hand-apply `0053` against the old image** (org admins would lose content access; fails closed but breaks the admin feature). Rollback ordering is the reverse: run the down migration before or with rolling back to an image without the GUC; the new image tolerates the old policies. The image cannot be built on this VM (messaging/auth-svc images not rebuildable from this tree; no build host), BLOCKED BY EXTERNAL DEPENDENCY. The migration is idempotent (drop-by-name then create inside one `DO` block; tested up, up, down). Pre-deploy gate: run the `go01_*` DB tests against a restore of a production snapshot (the Plan 3 backups would provide one; none exist). Watch messaging 5xx and `403 forbidden` rates for call/recording/transcript endpoints for 30 minutes after release: expect unchanged for participants and organizers, 403/404 for previously over-privileged org members. Communicate the behaviour change before release.
**Rollback:** the down migration restores the original policies verbatim, drops `bw_call_reader`, and removes the `schema_migrations` row (exercised by the idempotency/rollback test); then redeploy the previous image.

## 8. Round 4 decisions and procedures

### 8.1 SI-01: where the client address is lost, and the decision

**Evidence (passive tcpdump on the nginx -> Caddy hop, header values hashed, never stored; classification run offline):** 54 requests this round, all with TCP peer `192.168.30.2`; **1** distinct `X-Forwarded-For` value (private-range address) and 5 distinct User-Agents; earlier captures 160 requests (20 min) and 61 requests (8 min, 4 UAs) also had exactly 1 distinct value (about 275 requests over three captures). The single value does not equal this VM's default gateway, a local subnet address or the nginx peer. Headers on the hop: `X-Real-IP` (identical to XFF), `X-Forwarded-For`, `X-Forwarded-Proto`, UA; no `Forwarded`, no PROXY-protocol artefacts. Five user agents sharing one forwarded address is not what real internet clients look like: **the client address is already collapsed before nginx-proxy**, so the Round 3 Caddy patch cannot by itself restore per-client addresses.

**Chain and where information is lost:**
```
Internet client -> OPNsense 192.168.30.1 (NAT/port-forward)
  -> 192.168.10.2   the single private value upstream sees; most probably an L4 TCP/SNI passthrough proxy
                    (HAProxy-style): source IP replaced by its own, no PROXY protocol   [INFERENCE: owner must confirm]
  -> nginx-proxy 192.168.30.2 (shared, TLS terminates here; appends XFF with $proxy_add_x_forwarded_for)
  -> Caddy :8088 (trusted_proxies static 192.168.30.2)
  -> services (last XFF entry, TRUSTED_PROXY_HOPS=1)
```
TRACED: nginx -> Caddy carries one value; Caddy -> service appends the nginx address; services take the last entry. INFERRED: the single upstream value is the address of the hop before nginx (192.168.10.2), deduced from the capture and the addressing plan, not observed on that device. Not observable from this VM: configuration of 192.168.10.2, OPNsense and nginx-proxy. `communication.rnrtechs.com` is an IPv6-only VPS unreachable from here and plays no part in this path. The original client address is recoverable only at the hop that sees the TCP source; no log on this VM contains it.

**Trusted headers and spoofing.** Today a forged XFF prefix cannot escape a limit (proxy address is last): a collapse, not a bypass; one anonymous caller can exhaust the shared login/reset/registration bucket for everyone. After the change only the PROXY-protocol header from 192.168.10.2 is believed by nginx, only 192.168.30.2 by Caddy, and services receive one value. Close explicitly: (a) nginx `set_real_ip_from` must list only `192.168.10.2`, never a range; (b) the PROXY-protocol listener must be reachable only from 192.168.10.2 (otherwise anyone could send a forged PROXY header and choose their own "client" address; enforce with the host firewall and `set_real_ip_from`); (c) nginx must **overwrite**, not append, once the real address is trusted.

**Proposal (do not apply from this VM; applied by the two infrastructure owners):**
- **4.1 Hop 192.168.10.2 (HAProxy syntax; equivalent in other L4 proxies):**
  ```
  backend nginx_proxy_tls
      mode tcp
      server nginx 192.168.30.2:8443 send-proxy-v2      # NEW dedicated PROXY-protocol port
  ```
  Leave the existing `:443` upstream unchanged until the new path is verified (rollback = delete the new backend).
- **4.2 nginx-proxy 192.168.30.2: a dedicated listener, because the nginx is shared** (adding `proxy_protocol` to the existing `listen 443` would break every other site):
  ```
  server {
      listen 8443 ssl proxy_protocol;                  # only 192.168.10.2 may reach it (host firewall)
      server_name app.blissworknetwork.com;
      # ssl_certificate / ssl_certificate_key / locations: copy from the existing server block
      set_real_ip_from 192.168.10.2;                   # exactly one address
      real_ip_header   proxy_protocol;
      proxy_set_header X-Real-IP       $remote_addr;   # $remote_addr is now the real client
      proxy_set_header X-Forwarded-For $remote_addr;   # OVERWRITE, not $proxy_add_x_forwarded_for
  }
  ```
  Verify `nginx -t` then `nginx -s reload` (graceful). Rollback: remove the new server block and reload. (Earlier check: `nginx -T | grep -n -i forwarded` on 192.168.30.2 shows whether nginx sets or appends XFF.)
- **4.3 Caddy (this VM), only after 4.1/4.2 are verified:** apply the patch exactly as in section 7.1.

| Order | Step | If it goes wrong |
|---|---|---|
| 1 | nginx new listener (4.2), unused until 4.1 | no effect on traffic |
| 2 | Host firewall: allow 8443 only from 192.168.10.2 | no effect on traffic |
| 3 | Passthrough proxy: add backend/ACL for a test SNI or test port first | revert the backend |
| 4 | Switch the production SNI to the new backend | revert (single line) |
| 5 | Caddy patch (section 7.1) | rollback copy + reload, no restart |

Scenarios: (A) the passthrough proxy is not HAProxy-style or cannot send PROXY protocol: use an L7 terminate-and-forward there and set `X-Forwarded-For $remote_addr` (overwrite) with `set_real_ip_from 192.168.10.2; real_ip_header X-Forwarded-For;`. (B) 192.168.10.2 turns out not to be the collapsing hop: run `tcpdump`/log analysis on it with the same method; 4.2-4.3 unchanged. (C) The owner cannot change the edge: compensating control below.
**Verification after approval (independent):** two real source addresses against a *test* account (never a real user): each reaches its own 429 independently while the other still gets 401; a forged `X-Forwarded-For: 1.2.3.4` and a forged PROXY header from a third host are ignored/refused; `/ws`, upload and long-poll still work; 5xx and Coraza audit watched for 15 minutes.
**Compensating control if the edge cannot change:** per-**identity** controls do not depend on the address: account lockout (per username/e-mail), Argon2 ticket queue and overload guard are already in tree. Raising per-account lockout severity and keeping per-IP budgets generous avoids "one caller locks out everyone" while the edge is unchanged. This does not close SI-01 (no per-source brute-force defence across accounts).
**Decision:** adopt 4.1 -> 4.2 -> 4.3, applied by the two infrastructure owners; the Caddy patch alone is insufficient and must not be presented as the fix. Questions to send: (1) What is 192.168.10.2 and how does it forward 443? (2) Can it send PROXY protocol v2 to a new port? (3) Will you add the dedicated listener on nginx-proxy and restrict it by source? Classification: BLOCKED BY EXTERNAL DEPENDENCY.

### 8.2 Postgres firewall validation (round 4)

Status PROPOSED: network-namespace lab **58 passed, 0 failed** (re-run at the end of round 4); not applied; no production firewall, OPNsense or Docker setting changed. Run: `sudo -n bash infra/host/tests/db-firewall-netns-test.sh` (namespaces and veth/bridges only; the host's own chains are untouched).

Design: `BW-DB-5432` is rule #1 of `DOCKER-USER` matching `-m conntrack --ctstate DNAT --ctdir ORIGINAL --ctorigdstport 5432`; allowed: loopback/host-local, the allow-list (`DB_ALLOW`, may be empty) and Docker-internal traffic that never goes through DNAT; everything else DNATed to 5432 is dropped; a second pass with `--ipv6` does the same in `ip6tables`.

| Question | Result (lab case) |
|---|---|
| Docker bridge behaviour | app -> db over the internal network unaffected (R2, R3, R5, R6: OPEN), not DNATed |
| Why `db-allowlist.sh` is insufficient | scoped to the external interface, a container on another bridge reaches the published port (R1 "the gap": OPEN); the new match closes it (R2/R3: BLOCKED) |
| `DOCKER-USER` ordering | gate first beats a broader earlier ACCEPT (R4); a rule above the gate would defeat it; re-apply restores position 1; `remove` leaves unrelated rules intact |
| SSH tunnel | external client direct BLOCKED; via sshd on the host (host-local connect) OPEN (R5); with an empty allow-list admins use the tunnel (R2') |
| Monitoring / backup access | host-local connections (backup/restore scripts, `docker exec`/`psql`) and any container on the db network OPEN (R5); a monitoring exporter *outside* the host needs a `DB_ALLOW` entry |
| IPv4 / IPv6 | an IPv4-only gate leaves IPv6 **open** (R6); with `--ipv6`: v6 other client BLOCKED, v6/v4 allow-listed OPEN, other bridge over v6 BLOCKED; malformed v6 CIDR refused; v6 CIDR without `--ipv6` refused; a host with no v6 `DOCKER-USER` is reported, not fatal |
| Docker restart / reboot | Docker re-creates its chains empty (R7: port OPEN until the unit runs); the unit orders after `docker.service` and re-applies; `systemd-analyze verify` clean |
| Rollback | `remove` restores exactly R0 (other client OPEN, app -> db OPEN, no chain left; v4 and v6) |
| Re-apply safety | idempotent (one jump after repeated applies); gapless swap (R8) |

Defects found by the lab and fixed: (1) `ExecStop=remove` opened a window on restart (removed; section 4.9); (2) no IPv6 coverage (added `--ipv6`, IPv6 CIDR validation via Python `ipaddress`, `IP6TABLES` override; unit runs `apply --ipv6`); (3) re-apply was not gapless (temp-name chain + swap, error trap); (4) lab bug: the `app` namespace lacked an IPv6 default route (R6 now 58/58). The round 3 lab (25/25) also covered R0 production-today, malformed CIDR `/99` refused, `--dry-run`, and cleanup of a half-built `-new` chain.
**Lab cannot show:** the real host's Docker version, `iptables-nft` vs `iptables-legacy` and the existing empty `DOCKER-USER` are the lab's assumptions (confirm with `iptables -S DOCKER-USER` / `iptables --version`); the upstream firewall (OPNsense) and cloud/hypervisor filtering are unknown, so "unreachable from the internet" stays **unproven** (verification must be an outside probe plus the host rules); real DNAT on production; connection-pool burst effects; reboot persistence of the unit.
Approval-gated apply steps: section 7.2 (with `--ipv6`).

### 8.3 DA-02 historical review: procedure and classifier validation

App-layer hole: FIXED AND VERIFIED (isolation, undeployed). Historical memberships: **PROPOSED**; tool validated on synthetic data only; no production data read, nothing revoked. Round 3 counts are superseded: the corrected classifier will produce different numbers on real data.

Classes (`tools/da02-historical-access/da02_classify.py`, replays each project in time order):
| Class | Meaning |
|---|---|
| LEGITIMATE | project creator; assigned by someone already authorised at that time; filed while an `org_admin` |
| CONFIRMED_UNAUTHORIZED | first route in was filing a task into it themselves; not creator, not `org_admin` at that moment, not previously authorised (exactly the DA-02 hole) |
| AMBIGUOUS | a human must decide; `reason` is one of `channel_member_without_task_evidence`, `channel_member_before_filing`, `admin_time_unknown`, `derived_from_unauthorized` |

Validation (synthetic): legitimate invitations, owner-created projects, admin filing (admin at the time; also *former* admin; also admin only *later*: LEGITIMATE when history proves it, CONFIRMED when history proves they were not yet admin, AMBIGUOUS `admin_time_unknown` with no history), unauthorized self-filing, channel-only ambiguity, chains (`derived_from_unauthorized`), properties (ordering independence, determinism, no row dropped). Totals: **36 unit/synthetic tests OK**; real-schema pipeline: two disposable Postgres databases built with the actual `taskdb`/`authdb`/`messagingdb` DDL, 15 hand-labelled rows through the real `da02_extract_readonly.sh` then the classifier: **15 rows, 0 mismatches** (7 LEGITIMATE, 4 CONFIRMED_UNAUTHORIZED, 4 AMBIGUOUS).
Defects fixed in the classifier: (1) a current `org_admin` who became admin after filing was indistinguishable from one who was admin at filing; added `role_changes` from authdb `audit_log` (action `member.role_changed`) -> `derive_admin_history` / `was_admin_at`; (2) history saying "not an admin at filing" was overridden by the bare current-admin snapshot (found by the e2e run, user `erin`); history now takes precedence; (3) new channel-only ambiguous class; every output carries `limitations` and a `caveat` that depends on whether history was supplied.
Limits that remain (printed by the tool): `user_roles` has no timestamps, so a grant not covered by `audit_log` (older than the trail, or a direct DB edit) has unknown time and is AMBIGUOUS, never silently LEGITIMATE; a deleted task leaves no evidence; channel membership has no inviter; the tool never revokes.

**Operator procedure for production [AUTH]** (a human on the host, with written approval from the data owner, permission to `docker exec` into the postgres container, a 0700 working directory on an encrypted disk; the extract holds pseudonymous user ids and timestamps, never names/titles/bodies/encrypted columns, but is still personal data):
1. **Extract (read-only):** `tools/da02-historical-access/da02_extract_readonly.sh /secure/da02.json` (each query under `default_transaction_read_only=on`; file `0600`). Check the byte count is plausible and `role_changes` is non-empty (empty means expect many `admin_time_unknown`).
2. **Classify:** `python3 -I tools/da02-historical-access/da02_classify.py /secure/da02.json > /secure/da02-result.json`; look first only at counts (`--counts-only`).
3. **Cross-check every CONFIRMED row** against the org's role history in the admin UI/audit log (a former admin the audit trail cannot see is the one way the tool can over-report); record the check per row.
4. **Human review of every AMBIGUOUS row** by someone who knows the project: ask the project owner, look at the private channel history through the application path with the owner's consent; decide keep / remove; record decision, decider, date.
5. **Act only through the application:** a removal is a normal channel-member/project-access change by an authorised admin in the product (audited, notifies correctly). Never `DELETE`/`UPDATE` rows in the database. Batches of <=10, confirm each.
6. **Do not delete the evidence early:** keep the result file until the review is signed off, then securely delete both JSON files and record the deletion.
7. **Before step 1 check that the DA-02 fix is deployed**, otherwise new unauthorised memberships can appear during the review.
Outstanding: owner review of real rows (BLOCKED BY EXTERNAL DEPENDENCY: production data access and a reviewer); decision on channel memberships that pre-date any task evidence.

### 8.4 GO-01 authorization matrix and GO-01b

Content (recordings, transcript lines, notes): FIXED AND VERIFIED in isolation (app + DB layer, `0053`), not deployed. Metadata tables (GO-01b): CONFIRMED, NOT FIXED. All results from a disposable Postgres with the real migrations, queried as a **non-superuser, non-BYPASSRLS** role (`messaging_user` is `NOSUPERUSER NOBYPASSRLS`, asserted by the role lab) with the session settings the service sets (`app.org_id`, `app.user_id`, `app.org_admin`). Nothing was run against production; no membership was revoked.

Rows visible per actor (one seeded row per table; `TestGO01_RLS_SelectMatrix`):

| Actor | calls (meeting) | calls (channel call) | call_recordings | call_chat_messages (transcript) | call_notes |
|---|---|---|---|---|---|
| host (roster HOST, creator of the channel call) | 1 | 1 | 1 | 1 | 1 |
| guest (cross-org roster guest) | 1 | 0 | 1 | 1 | 1 |
| organizerOff (organizer without a roster seat) | 1 | 0 | 1 | 1 | 1 |
| admin (`org_admin` of the hosting org) | 1 | 1 | 1 | 1 | 1 |
| **colleague (same org, uninvolved: the reported GO-01 case)** | **0** | 0 | **0** | **0** | **0** |
| foreignAdmin (admin of a different org) | 0 | 0 | 0 | 0 | 0 |
| foreignUser (other org, no relation) | 0 | 0 | 0 | 0 | 0 |
| chanMember (channel member only) | 0 | 1 | 0 | 0 | 0 |

Further passing cases: the admin flag counts only for the **hosting** org and only when `app.org_admin` is set (same user without the flag sees 0; a forged flag with the wrong org sees 0); writes are narrow (INSERT/UPDATE/DELETE on content tables server-only, except a roster member's own transcript line, unchanged 0029 rule); application surfaces (transcript/notes/recording-list/playback/signing) agree with the DB layer; an admin can still start a call they are not on; playback re-authorises when a roster seat is removed; an organizer without a seat still reads content. Every case is a direct `SELECT` under the actor's settings, so a code path that forgets the application check is still denied by RLS.
**Boot path (`TestMigrate0053_BootPath...`):** `Store.Migrate` runs all pending migrations **in one transaction** under a **PG advisory lock** with a checksum ledger; a checksum change on an already-applied file **aborts** boot (so `0053` must never be edited after release). On a database shaped like an existing deployment: `0053` applies once; two replicas booting concurrently are serialised (ledger holds `0053` exactly once with the right checksum); the colleague sees 0 recordings afterwards; pre-existing rows survive; a third boot is a no-op. Pre-existing limitation, unchanged: `Store.Migrate` cannot bootstrap an *empty* database in this harness (fresh-install provisioning not examined). Roles: only `messaging_user` may connect to `messagingdb` (role lab 100 passed; PUBLIC has no CONNECT on any service DB; only the admin role is superuser/bypass).

**GO-01b, remaining org-scoped meeting metadata (confirmed, not fixed).** `TestGO01_RemainingOrgScopedMeetingMetadata_Characterisation` documents ("EXPOSURE (documented, not fixed)") that an uninvolved same-org member can read one row of each:
| Table | What it reveals |
|---|---|
| `call_participants` | who was invited/attended a meeting they are not part of |
| `call_participant_stints` | join/leave times per person |
| `call_screenshares` | who shared a screen, when |
| `call_invites` | who was invited by whom |
| `call_series` | recurrence definition of other people's meetings |
No transcript, note or recording content leaks through these, but attendance and timing are metadata-sensitive (e.g. a confidential HR meeting reveals its attendees). `GetCall`/call lists also remain org-wide at the API layer (round 2 residual).
**`call_participants`, corrected round 3 statement:** it *can* be tightened (probe `docs/bug-audit-2026-12/proposals/GO-01_call_participants_probe.sh`, 12/12):
| Option | Mechanism | Verdict |
|---|---|---|
| A | SECURITY DEFINER helper (`bw_call_reader()` style) used in the policy | Works; **fragile**: relies on uuid `=` being *leakproof* so the planner does not recurse into the policy; a Postgres major upgrade could change the plan; cheapest to ship |
| B | Helper owned by a role with `BYPASSRLS` that the app role lacks | Robust, most defensible; **needs a DBA** to create the role (external dependency) |
| C | Leave org-scoped; document as accepted metadata exposure | No change; owner decision |
Not implemented: it changes a policy on a table the product's own roster queries read, so it needs the owner's A/B/C decision and a staging rehearsal.

### 8.5 Backup deployment readiness
See [bug-audit-2026-12/round4/BACKUP_DEPLOYMENT_READINESS.md](bug-audit-2026-12/round4/BACKUP_DEPLOYMENT_READINESS.md) (checklist of 12 items, installer dry-run, DR scenarios). Plan and gates: section 7.3.

## 9. WebSocket "connection failed" and telemetry 401 (resolution)

Local, uncommitted, not deployed. **Verdict: PARTIALLY COMPLETE.** The WebSocket defect is fixed in code and covered by tests that fail without the fix; the telemetry 401 has **no server or client defect to fix** (the server is correct and the client already recovers with one refresh + replay); what remains is one unavoidable console line per token-staleness event.

**Common trigger (read-only container logs, 2026-12-09, tokens masked; one user, two tabs):**
| Time (UTC) | Source | Event |
|---|---|---|
| 10:34:32.58 | auth-svc-2 | `session_revoked ... by: self` (`DELETE /auth/sessions/<id>`): the user revoked a session from Settings |
| 10:34:32.59 | ws-gateway | `closed socket(s): authorization changed  version=7  sockets=2` |
| 10:34:33.29 -> 10:34:44.96 | ws-gateway | 6x `ws auth rejected: stale_authorization` at 0.2, 1.2, 1.9, 4.9, 11.7 s after the first (the 0.2 s one is the second tab); matches the client's 1->2->4->8 s backoff |
| 10:34:37.28 | telemetry-svc-2 | `401 stale_version` |
| 10:34:37.33 | auth-svc-1 | `POST /auth/refresh 200`; first socket reconnects 10:34:38.36 |
| 10:35:00.51 / .57 | telemetry-svc-1 | `401 stale_version` x2 (second tab, never learned its token was stale) |
| 10:35:00.56 / .69 | auth-svc | `POST /auth/refresh 200` -> `ws connected` 10:35:00.64 |

Revoking a session, a role/standing/ownership change and similar events call `authz_bump()`, raising `users.authz_version`; every access token minted earlier carries an older `av` claim, still inside its `exp`, and the shared `authz_version` guard rejects it with 401 (`stale_authorization` / `stale_version`) at ws-gateway, telemetry-svc and every other service. Intended, security-relevant, **not changed**. A rarer second cause: a genuinely expired token (`"exp" not satisfied` / `Signature has expired` at 2026-12-09 04:07:07 and 2026-12-08 13:05), already covered by the pre-flight in `ensureFreshSession` and `WsClient`.

**Root cause, Error 1 (`wss://.../ws?token=<JWT>` "WebSocket connection failed").** Not a proxy, upgrade-header, origin or JWT-validation fault. Checked: nginx (host) -> Caddy `@ws path /ws /ws/*` -> ws-gateway passes the upgrade (unauthenticated probes get the gateway's own 401 without token and 403 for a foreign Origin; prod logs show successful `ws connected` handshakes minutes apart); `authenticateWS` in `services/ws-gateway/internal/server/handle_wsticket.go` behaves as designed; no duplicate-connection bug (`queryBridge.tsx` calls `connect()` once per org key and `connect()` is idempotent; the repeated dials were one client per tab retrying). **Actual cause:** `WsClient` (`packages/shared/src/ws-client/WsClient.ts`) refreshed its token only when `exp` was near (`isExpiredJwt`). The gateway closes a socket whose authorization changed with code 1008 / reason `"authorization changed"`, but `onclose` ignored the close event, so the client redialled with the same stale, unexpired token; each dial was refused at the handshake (the browser reports only "WebSocket connection failed"), repeating at every backoff step until an unrelated REST 401 -> refresh updated the token. In the incident one tab took ~5 s and the other ~28 s: 6 console errors and 6 rejected handshakes instead of 0.

**Root cause, Error 2 (`POST /api/telemetry/telemetry/beacon` 401).** The URL is correct (`telemetryBase` is `.../api/telemetry`, route `/telemetry/beacon`, Caddy `handle_path /api/telemetry/*` strips the first segment). Authentication is required and correct (org and user come from the verified token, never the body: `routes/ingest.py` / `rust-services/telemetry-svc`); it must not be relaxed. No credential-propagation bug: `CoreTransport.req` attaches `Authorization: Bearer` to every call including `keepalive` ones. Cause: the same stale token (the beacon timer fires while the tab still holds a pre-bump token). The client already does exactly one refresh + one replay on a 401 and the replay succeeded (`/auth/refresh 200` within 50 ms). The remaining console line is the browser's own record of the first refused attempt; it cannot be suppressed from JS and should not be hidden. The missing piece was upstream: a tab learned its token was stale only when one of its own requests 401'd; the WebSocket close was the first reliable signal and was discarded (Error 1).

**Fix** (single file, client side only, used by web, Electron's ws-process and mobile): `packages/shared/src/ws-client/WsClient.ts` (+49/-2): `onclose` records whether the socket ever opened and the close reason (`noteClose`); an open socket closed as `"authorization changed"` makes the next dial refresh first (`refreshBeforeDial`) through the host's existing single-flight, circuit-broken `refreshToken`; a socket that never opened (handshake refused) triggers **one** refresh per run of failures (`handshakeRefreshSpent`), reset when a socket opens, so a down gateway costs one refresh per outage; if the refresh fails it falls back to the token in hand; if it reveals a dead session the existing `isDead` check parks the client. No change to backoff, replay, renewal, ping or origin logic; no new dependency; no token logged. Deliberately **not** changed: backend auth in ws-gateway/telemetry-svc, Caddy/nginx, the authz-version contract, `CoreTransport`'s retry.

| File | Change |
|---|---|
| `packages/shared/src/ws-client/WsClient.ts` | the fix |
| `packages/shared/src/ws-client/WsClient.test.ts` | `FakeSocket` carries a close reason; new `describe("WsClient refresh after a refused token")` (6 tests) |
| `packages/shared/src/api/client.beacon.test.ts` | new; 2 tests pinning the telemetry stale-token contract |

(`packages/app/src/App.tsx` and other modified files in `git status` belong to other sessions.)

**Verification:** the 6 new WsClient tests against the original `WsClient.ts`: **6 of 6 fail**; with the fix 6/6 pass. `packages/shared` full suite (`vitest run`): 44 files, 321 tests pass. `tsc --noEmit` (packages/shared) exit 0; eslint on the 3 touched files clean; `apps/desktop` `src/main/ws*` tests (Electron host of `WsClient`) 9/9 pass; 38 pre-existing reconnect-loop, token-renewal, replay and replacement tests still pass; ordinary network drops add no extra refresh. `client.beacon.test.ts`: stale token -> exactly 1 refresh, replay with the new bearer, URL `.../api/telemetry/telemetry/beacon`, `keepalive` kept; refresh impossible -> no loop, 401 surfaces. Prod routing probe (read-only, no token): beacon without token -> 401; garbage bearer -> 401 `malformed token` (envelope intact); `/ws` upgrade with correct Origin and no token -> gateway 401; foreign Origin -> gateway 403. Prod handshake health from logs: `ws connected` for this user at 10:34:38 and 10:35:00; the only rejections in 48 h are the stale/expired ones above.
New tests cover: refresh before redial after `authorization changed`; dial uses the refreshed (not stale) token; no refresh on an ordinary close; one refresh per run of refused handshakes; allowance returns after a socket opens; refresh failure falls back to the existing token; dead session -> no dial.

**Remaining issues:** (1) not deployed: until `packages/shared` is rebuilt and released the console behaviour is unchanged (web reloads on deploy; Electron and mobile pick it up with their next release). (2) One console 401 can still occur per staleness event if a beacon fires in the ~1 s between the server bump and the WS-close-triggered refresh, or on a tab with no open socket. (3) Cannot run here: `packages/app` component tests (`telemetry.test.tsx`, `queryBridge*.test.tsx`, ..., 22 files) fail to import `react-router-dom` (repo `node_modules` root-owned and incomplete); the other 1165 app tests pass; `noOfficeReaders.test.ts` fails on a file from another session; Go is not installed on this host so the ws-gateway suite was not run (gateway untouched); no browser E2E; no real token used. (4) Expired-token path (04:07 / 12-08 13:05) not changed: likely a machine waking from sleep or non-gated senders (`useAttachmentActivity`, `ScreenshotNotice`, mobile `ScreenSecurityHost` call `sendBeacon` without the readiness gate); it self-heals through the same refresh-and-replay. (5) Adjacent, left alone: `/ws-ticket` has no Caddy route or client (`?token=` remains the live path); the token-in-URL concern is the known SEC-01 item (see [architecture/WS_TICKET_FINAL_DESIGN.md](architecture/WS_TICKET_FINAL_DESIGN.md)). **Suggested staging check:** two tabs signed in, revoke a different session from Settings -> Sessions; expect 0 rejected handshakes in ws-gateway logs (previously 6) and at most one 401 from telemetry-svc.

## 10. Open owner decisions and next actions

| # | Item | Owner decision / action | Gate |
|---|---|---|---|
| 1 | SI-01 | Edge-proxy owner (192.168.10.2) and nginx-proxy owner answer the three questions (section 8.1); then steps 4.1 -> 4.2 -> firewall -> Caddy patch; verify with two sources | BLOCKED BY EXTERNAL DEPENDENCY |
| 2 | PG-01 | Approve the allow-list (recommended: empty + SSH tunnel); apply Plan 2 step A with `--ipv6`; prove from outside; decide on step B (`127.0.0.1` bind) | approval + root |
| 3 | OPS-01 | Supply offsite target + key, `BACKUP_ENCRYPTION_KEY` custody, `DATA_MASTER_*` escrow, manifest-signing key, alert webhook; run S0-S8; pass G1-G5; measure RTO | owner inputs |
| 4 | GO-01 release | Build host; snapshot rehearsal of `0053`; release code + migration together; communicate the behaviour change | build host + backups |
| 5 | GO-01b | Choose A / B / C for `call_participants` and the other four tables; rehearse in staging | owner decision (B needs a DBA) |
| 6 | DA-02h | Owner runs the extract/classifier on production and reviews AMBIGUOUS rows (section 8.3); confirm the DA-02 fix is deployed first | production data access + reviewer |
| 7 | DA-02 behaviour | Announce: plain members naming an existing project now get 403; existing self-authorised memberships not cleaned up | communication |
| 8 | DA-04 reassign counter | Decide whether to keep legacy-SQL parity (currently left as is) | owner decision |
| 9 | RL-01 | Deploy to a non-production environment and run a real Redis outage drill; inspect production Redis/limiter configuration | non-prod host |
| 10 | Uncommitted work | Review + commit all fixes; compile/test the Rust edit (DA-03 `domain.rs`); Rust parity for the GO-01 GUC was not examined; run Go and frontend suites and a two-org browser E2E on a non-prod host (install `react-router-dom`; resolve `noOfficeReaders` failure) | non-prod host |
| 11 | WS/telemetry fix | Rebuild/release `packages/shared`; run the staging check in section 9 | release |
| 12 | Plan 3 open item | Add a free-space pre-flight check to `backup-db.sh` flow (S0/S2) | engineering |
| 13 | "RESOLVED-SRC" items | Apply or re-verify the patch items; correct `docs/production-readiness-audit/13_REMEDIATION_STATUS.md` | engineering |

Every production operation above is individually authorised and uses the apply/verify/rollback procedures in sections 7-8; none was performed by the audit.

## 11. Integrity, limitations and last verified

**Integrity (verified at the end of round 4):** HEAD is still `e280d6808bc452788956f0fcc692e4add294f3c1`; no commits, pushes or stashes in any round. `git status` differs from the round 3 baseline (`status0.txt`) only by additions (34 new entries in round 4: documentation, tests, tools or round 4 edits listed in section 5); limitation: `git status` cannot show whether the *content* of an already-modified file changed beyond the listed edits. The 28 `task-board-prod-*` containers have identical name/created/started values to the baseline (none restarted). Host IPv4 `DOCKER-USER` is still empty. No production credential, production database, nginx/Caddy apply or firewall change was used or made; no new env files; `.env`/`.env.prod` never opened; no secret read or printed (the backup webhook URL is referenced only by variable name); no leftover `bwlab*` namespaces/containers, `bw-pysvc*` containers/networks, `bwbkst*` containers or capture processes. Ignored `__pycache__` directories from earlier test runs may exist.

**Known limitations of this audit:** most investigator findings are static traces that were not reproduced; nothing is verified in production; the upstream firewall, nginx-proxy, HAProxy/passthrough hop and OPNsense are not inspectable from this VM; the 192.168.10.2 role is an inference; no browser E2E, load, Kafka/LiveKit/WS runtime, Rust build or dynamic security testing was possible; investigator-reported DA-02h counts were indicative and are superseded.

**Last verified:** 2026-12-09, against the working tree at HEAD `e280d680` plus uncommitted changes, using the isolated runs listed in section 6. This document consolidates the former `docs/bug-audit-2026-12/` report set (master audit, register, verdict, regression report, remediation report, root-cause analysis, WebSocket/telemetry report, round 3 plans 1-4, round 4 findings and decision documents); `round4/BACKUP_DEPLOYMENT_READINESS.md` (cited by path from live infra) and `proposals/` (scripts and the Caddy patch cited by path from code and tests) are intentionally kept where they are.
