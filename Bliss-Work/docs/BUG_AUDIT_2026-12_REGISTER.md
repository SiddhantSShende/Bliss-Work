# Bug audit 2026-12: finding register

**Audience:** engineers and owners who need the status of a specific finding ID. **Purpose:** one register of every finding raised in the four-round bug audit of 2026-12-09, with its latest status, evidence tier and where the detail lives. Verdict, root causes, remediations, plans and test results are in [BUG_AUDIT_2026-12.md](BUG_AUDIT_2026-12.md).

Baseline: HEAD `e280d680` (branch `Prod-Sid`) plus other sessions' uncommitted work. Paths are relative to the inner `Bliss-Work/` directory. **Nothing in this register is verified in production**; "fixed" always means "fixed in the working tree, tested on disposable infrastructure, uncommitted and undeployed".

## 1. Vocabulary

**Evidence tiers** (never mixed):

| Tier | Meaning |
|---|---|
| **VERIFIED** | Traced by the auditor AND backed by a test or measurement: a regression test that fails on HEAD code and passes with the fix, a reproduction of HEAD behaviour, or a live read-only host check |
| **TRACED** | A read-only investigator traced it to file:line; not independently re-verified. Probable, not proven |
| **SUSPECTED** | Plausible, not traced end to end. Not a confirmed bug |

Severity follows the audit brief: P0 cross-tenant/auth bypass/corruption/critical vulnerability; P1 core workflow/billing/major authorization/integrity; P2; P3. **No P0 was confirmed by test.**

**Status words** (round 3/4): *fixed in tree / FIXED AND VERIFIED* (code in tree, tested in isolation, undeployed) · *FIXED, VERIFICATION INCOMPLETE* · *CONFIRMED, NOT FIXED* · *PROPOSED* (designed, not applied) · *implemented, unverified* · *verified in isolation* · *verified in production* (**none**) · *BLOCKED BY EXTERNAL DEPENDENCY* (needs something not visible or not providable from the audit host).

ID aliases used by the sources: DA-02 = TEN-01; PG-01 = "PG exposure" = PG-FW; OPS-01 = "Backups" = BK; DA-02h = DA-02 historical; GO-01db = GO-01 database layer.

## 2. Latest status of the audited items (after round 4)

| ID | Sev | Area | Latest status (round 4) | History / superseded statements | Detail |
|---|---|---|---|---|---|
| DA-01 | P1 | task-svc schedule worker | **Fixed in tree, VERIFIED** | round 1 | main doc §4.1, §5 |
| AU-01 | P1 | auth-svc multi-org login | **Fixed in tree, VERIFIED** | round 1 | §4.2 |
| AU-02 | P1 | auth-svc `switch_org` | **Fixed in tree, VERIFIED** | round 1 | §4.3 |
| AU-03 | P2 | auth-svc suspension allowlist | **Fixed in tree, VERIFIED** | round 1 | §5 |
| FE-01 | P1 | mobile bootstrap spinner | **Fixed in tree, PARTIALLY VERIFIED** (logic only; no device, no component test) | round 1 | §4.4 |
| DA-03 | P2 | sticky-svc withdrawn pin | Python **VERIFIED**; Rust edit **uncompiled, untested** | round 1 | §5 |
| DA-02 / TEN-01 | P1 (intra-tenant) | task-svc project filing | **FIXED AND VERIFIED** (isolation, undeployed) | round 1 "open P1" superseded by round 2 fix | §4.6 |
| DA-02h | P2 data cleanup | historical self-authorised memberships | **PROPOSED**; classifier hardened; no real data reviewed; nothing revoked | Round 3 counts (0 confirmed / 10 ambiguous / 27 legitimate, 16 projects) **superseded** by the corrected round 4 classifier | §7.4, §8.3 |
| GO-01 | P1 (confidentiality) | messaging meeting content (transcript, notes, recording) | **FIXED AND VERIFIED** (app layer round 2; DB layer migration `0053` round 3; boot path/role lab round 4); not deployed; release **BLOCKED BY EXTERNAL DEPENDENCY** (build host) | round 2 "fixed in tree" extended in round 3 | §4.7, §7.4, §8.4 |
| **GO-01b** | P1/P2 (metadata) | five org-scoped meeting metadata tables | **CONFIRMED, NOT FIXED**; owner decision A/B/C | new in round 4; **corrects** the round 3 statement that `call_participants` could not be tightened | §8.4 |
| SI-01 | **P1** | per-IP rate limits behind nginx-proxy + Caddy | **CONFIRMED, NOT FIXED, BLOCKED BY EXTERNAL DEPENDENCY** (collapse located upstream of nginx; Caddy patch alone insufficient) | round 2 "proposal only"; round 3 "possible upstream collapse"; round 4 decision HAProxy `send-proxy-v2` + dedicated nginx PROXY listener + Caddy patch | §7.1, §8.1 |
| PG-01 | P1 | Postgres published on `0.0.0.0:5432`, `DOCKER-USER` empty | **PROPOSED** (lab 58/0, not applied; upstream firewall unknown) | round 3 lab 25/25 superseded by round 4 58/0; `ExecStop` window bug fixed | §7.2, §8.2 |
| OPS-01 | P0/P1 operational | no production backups | **CONFIRMED, NOT FIXED, BLOCKED BY EXTERNAL DEPENDENCY** (self-test 45/0; installer dry-run 2 blocking warnings) | round 2 observation; round 3 plan + notifier | §7.3, [BACKUP_DEPLOYMENT_READINESS](bug-audit-2026-12/round4/BACKUP_DEPLOYMENT_READINESS.md) |
| RL-01 | P2 (unproven in prod) | Redis failure becomes HTTP 500 in rate-limited services | **FIXED, VERIFICATION INCOMPLETE** (shared `ResilientLimiter`, 5 services) | round 3 "observed, not mine, not fixed" **superseded** | §4.8 |

## 3. A. VERIFIED and fixed in tree (round 1, uncommitted)

| ID | Sev | Where | Trigger and actual behaviour | Fix | Evidence |
|---|---|---|---|---|---|
| DA-01 | P1 | `services/task-svc/app/schedule_worker.py` `first_occurrence` (~l.118), `_materialize` (~l.290) | MONTHLY `monthlyDay=31`, start Jan 30 (or "5th Monday" rule): next month lacks the day; `first_occurrence` returned `None`, `_materialize` rewrote the same `next_run_at` and returned `None`; the global worker `break`s on `None` and the row is the queue head on every poll. Every later due schedule in every org never materialises | Search up to 48 months; if no usable rule, park the row (rollback, `_park` 60 s, log `task_schedule_no_first_occurrence`) | HEAD function returns `None` for both inputs (reproduced); 5 new unit tests pass; task-svc 696 pass |
| AU-01 | P1 | `services/auth-svc/app/service.py` `default_membership`; caller `routes/auth.py` login | Multi-org user whose last-used org is suspended (non-admin) or pending deletion: login 403 for every org | Skip unusable memberships when another exists; keep the original choice if none usable (specific 403 preserved) | 2 new tests fail on HEAD, pass fixed; 3 control tests pass both ways; auth-svc 1898 pass |
| AU-02 | P1 | `routes/auth.py` `switch_org` | Valid (<=5 min) access token after logout can `POST /auth/orgs/{id}/switch` and mint a fresh 30-day refresh session (users without enrolled MFA) | Call existing `require_live_member` (checks `sid` family live, user active, org not deleted) | New test fails on HEAD, passes fixed |
| AU-03 | P2 | `services/auth-svc/app/billing/suspension.py:27` | Admin of a suspended org gets 403 on the org picker: allowlist named `GET /auth/orgs` (not a route; real `/auth/orgs/mine`); the test asserted the wrong path | Add `^/auth/orgs/mine$` (old entry kept) | New param case fails on HEAD, passes fixed |
| FE-01 | P1 | `apps/mobile/src/context/AppProviders.tsx`, `sessionBootstrapPolicy.ts` | Cold start with no valid refresh token: infinite spinner (server 401 `missing` is non-terminal; store stays `loading`; retry forever; `clear()` removed in commit `29fdfeb6`) | Use `refreshSessionDetailed`; `rejected`/`terminal` with no session clears the store and stops retrying (mirrors web) | **PARTIALLY VERIFIED:** 7 jest tests of the decision logic, `tsc --noEmit` clean; component wiring not covered, nothing run on a device |
| DA-03 | P2 | `services/sticky-svc/app/transitions.py`; Rust `rust-services/sticky-svc/src/domain.rs` | `task.withdrawn` not in `_HANDLED`: the pin stays OPEN forever, clicks 404 | Add `task.withdrawn -> WITHDRAWN` | Python: new param case, sticky 109 pass. **Rust edit source-only, NOT compiled/tested** (never build Rust on this VM) |

## 4. B. Round 2-4 audited items (detail)

| ID | Sev | Where | Summary |
|---|---|---|---|
| SI-01 | P1 | `infra/caddy/Caddyfile.internal:85`, `services/shared/client_ip/client_ip.py:54-72` | Behind the shared nginx-proxy every anonymous caller reaches auth-svc as `192.168.30.2`, so each per-IP limiter (login 10/min, forgot-password 3/min, refresh 30/min) is one global bucket; one caller can 429 everyone. Live evidence: the running auth-svc's `client_ip()` (`trusted_proxy_hops = 1`) resolved client A, client B and a spoofing client all to `192.168.30.2`. Not probed with traffic on prod (would lock real users out) |
| DA-02 (=TEN-01) | P1 (intra-tenant) | `services/task-svc/app/projects.py` (`require_project_access`), `routes/tasks_write.py`, `routes/projects_write.py`, `routes/projects_read.py` | Any org member could file a task into an existing private project by title / `newProjectName` / `projectId` / create-project name collision and be synced into its private channel. Fixed; 7 new integration tests |
| GO-01 | P1 | messaging `internal/store/call_transcript.go` (`callReaderSQL`), `call_recordings.go`, `internal/media/sign.go`, `api/recordings.go`, `api/call_transcript.go` | Any member of the hosting org could read any meeting's chat transcript, notes and recording. Fixed (roster / organizer / hosting-org `org_admin`) |
| GO-01b | P1/P2 | `call_participants`, `call_participant_stints`, `call_screenshares`, `call_invites`, `call_series` | An uninvolved same-org member reads 1 row of each (characterisation test): attendance and timing metadata. Not fixed |
| RL-01 | P2 | slowapi usage in auth, task, telemetry, integrations, sticky | `swallow_errors=True` leaves `request.state.view_rate_limit` unset; middleware raises `AttributeError` (HTTP 500) after the handler's side effects. Fixed in the shared limiter |

## 5. C. TRACED by investigators, not independently re-verified (open)

| ID | Sev | Where | Summary |
|---|---|---|---|
| GO-03 | P1/P2 | `ws-gateway/internal/revoke/consumer.go`, `cmd/ws-gateway/main.go:40,281-295` | Revoke consumer group id is per-process: a `session.revoked` published while the pod restarts is never applied; `MarkRevoked` errors swallowed. Bounded by access-token TTL |
| AU-04/05 | P2 | `billing/scheduler.py:63-80`, `billing/deletion.py:88-91,211` | Lifecycle tick and deletion executor `LIMIT 1000/50`, oldest first; never-paid expired trials are never purged, so head-of-line blocking once >=1000/>=50 such orgs exist |
| DA-05/07/08/09 | P2 | `tasks_analytics.py`, `projects_write.py` | totals vs list mismatch for zero-assignee tasks; UTC bucketing vs viewer-local contract; existing-project DTO leaked on name collision (the `POST /projects` collision branch is closed by DA-02); completed projects still accept tasks (SUSPECTED) |
| DA-06 | P2 | `messaging-svc/cmd/gc-attachments`, `store/attachments.go:548` | Blob unlink after commit without the per-blob lock: possible attachment row pointing at a deleted blob |
| FE-02 | P2 | `packages/shared/src/api/core.ts:337` | Wrong step-up password (401) triggers refresh + replay, so 2 failed attempts are counted; 4 wrong tries lock the identity (limit 8) |
| FE-03..05 | P2 | Composer / CommentsPanel / CallChat | No IME `isComposing` guard; failed send discards typed text; Search page has no input below `md` |
| SI-03/04/05/06 | P2 | `config.py:219` etc. | Captcha skippable via self-declared `clientPlatform`; super-admin login has no MFA/lockout/audit; bulk-invite XLSX import cannot reach doc-converter in prod compose; deploy workflow not pinned to the tested SHA |
| GO-02 | P3 | | REFRESH skips single-session claim (downgraded: only the user's own second device) |

One-line list of the remaining investigator findings (TRACED unless listed under SUSPECTED; details in the investigators' wording, never re-verified):

- **Go/messaging/ws:** GO-04 legacy WS path lacks `IsRevoked` (P3); GO-05 `?token=` in the query string (known; SEC-01 ticket work); GO-06/SI-10 presence query not org-scoped (known, cross-tenant presence oracle); GO-07 author deletes in a channel after removal; GO-08 no meeting participant cap; GO-09 chat attachments not virus-scanned (known); GO-11 notification-svc server has only `ReadHeaderTimeout`; GO-13 LiveKit webhook always 200 (a transient DB error loses state); GO-14 graph-gw token presence-only and a process-global circuit breaker.
- **task-svc/data:** DA-04 per-member reassign does not bump `reassign_count`: **documented parity with legacy SQL (Rust comment), left as is** (owner decision DA-04 open in the first verdict); DA-10 non-UUID path ids give 500 (PY-12 known); DA-11 consumer fan-out `LIMIT 100` without ORDER BY; DA-12 consumer drops after 8 failures, no DLQ; DA-13 membership events overwrite usernames with empty; DA-18 outbox payloads not purged with org; DA-20 re-adding a withdrawn member is a silent no-op; DA-22 attachment daily quota TOCTOU; DA-23 AES-GCM AAD is org only; DA-24 doc-converter slow-loris holds 1 of 2 slots.
- **auth:** AU-06 org delete / disable-MFA lack step-up (policy gap); AU-07 single invite wastes seats / case-sensitive; AU-08 invite `batchId` ignores payload; AU-09/SI-14 `Origin: null` accepted (SameSite=lax is the control); AU-10 no absolute session lifetime; AU-11 AEIV event retry backoff constant, no DLQ; AU-12 reset does not set `email_verified`; AU-13 password-only attacker can enrol own TOTP; AU-14 AEIV pull responses unsigned.
- **frontend:** FE-06 unknown `/admin/*` full load stuck on "Loading..."; FE-07 stacked dialogs all close on Esc; FE-08 `min` of datetime-local uses UTC; FE-09 JoinCallView redeems on every token refresh; FE-10 TOTP not whitespace-stripped; FE-11 `String(e)` in ~30 toasts; FE-12 Search has no loading/error state; FE-16 hard-coded English weekday labels, unclamped interval; FE-17 `ORG_PAGE_SIZE = 2`; FE-18 InviteAccept history/message; FE-19 placeholder-only inputs.
- **infra/security:** SI-02 audit register overstates; SI-07 deploy host key is TOFU; SI-11 Caddy log redaction only for `token` (not `t`, `ticket`, `code`, `state`); SI-13 Postgres published + optional TLS; SI-16 Redis password on the command line.
- **SUSPECTED (not bugs until proven):** GO-10, GO-15, AU-06 (policy gap), AU-10, AU-12..14, DA-09, DA-16/17/19, FE-13..15, FE-17, FE-20..22, SI-08, SI-09, SI-12, SI-15.

The "RESOLVED-SRC" items of `docs/production-readiness-audit/13_REMEDIATION_STATUS.md` (GO-02/05/06/07/08/09, SEC-A-03/04, ...) are patch-only (`~/projects/Bliss-Work-remediation.patch`); sampled items were still present in this tree, so that register overstates the tree.

## 6. D. Operational blockers carried into every round

- **OPS-01, no production-data backups** (P0/P1 operational): only the `dpkg-db-backup` timer exists; `/var/backups` holds no database dumps. See main doc §7.3.
- **PG-01, Postgres on `0.0.0.0:5432`** (`docker-compose.prod.yml:685`; P1): protected only by an off-repo allowlist that is not installed. See §7.2.

## 7. Round 3 findings table (as recorded, with later changes)

| ID | Sev | Round 3 status | Changed in round 4 |
|---|---|---|---|
| SI-01 | P1 | Confirmed, not fixed; patch validated (Docker lab, reload/rollback 10/10; 4 contract tests); blocked (external): captured traffic shows one client value upstream of Caddy | Collapse located upstream of nginx; decision in §8.1 |
| PG-01 | P1 | Confirmed, not fixed; `infra/host/db-docker-user-rules.sh` verified in a netns lab 25/25; not applied | 58/0 incl. IPv6, persistence, gapless; `ExecStop` removed |
| OPS-01 | P0/P1 | Confirmed, not fixed; notifier + freshness check verified in isolation (10/10); toolchain self-test; blocked (external): offsite target, key escrow incl. `DATA_MASTER_*`, alert webhook, RTO drill | Self-test 45/0; installer dry-run 2 blocking warnings; `OnFailure` drop-in proposed |
| DA-02h | P2 | Confirmed hole, fix in tree; history not cleaned; indicative 0/10/27 over 16 projects; tool tests 14 OK | Counts superseded; classifier hardened; 36 tests |
| GO-01db | P1 | Fixed in tree (migration `0053` + Go), verified in isolation under the app role; limitation `call_participants` stays org-scoped; blocked (external): image build | Limitation corrected (GO-01b) |
| RL-01 | P2 | Observed in isolation, `tests/test_rate_limit_stall.py` (another session's untracked test) fails deterministically: 500 instead of fail-open | **Fixed**, see §4.8 |
