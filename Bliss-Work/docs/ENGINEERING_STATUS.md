# Engineering status: blockers, verification state, debt and history

**Last verified:** 2026-12-05 — consolidated from 32 source reports (2026-11-30 to 2026-12-04) plus the Phase 6B final-completion, failure-injection, worker-metrics, WebSocket-load, gateway-stability, offline-PyPI and autonomous-programme reports (thirteen time-boxed passes, 2026-12-03 to 2026-12-05 ~06:02 UTC); not re-verified against a live system. Current-tree facts were re-checked with `ls`/`grep` on 2026-12-04 and 2026-12-05 and are marked **[tree]** (2026-12-05: lease-renewal/release-on-cancel code, claim-only advisory lock, migration `0051`, `auth-svc/tests/__init__.py`, `telemetryQueue.ts` `adoptAck`, harness scripts, `0046`/`0047` unmodified against HEAD). No tests, builds or containers were run for this document; every count below is carried from the reports with its date.

## Purpose

One place for the engineering state of the repository: what blocks verification, what was actually run and with what result, what debt is still open, which service runs by which deploy path, what code cleanup removed, and which dated technical changes explain current behaviour or unresolved risk.

## Scope and what lives elsewhere

| Topic | Where |
|---|---|
| Audit findings by domain (evidence, root cause, fix design) and the remediation programme | [TECHNICAL_AUDIT_AND_REMEDIATION.md](./TECHNICAL_AUDIT_AND_REMEDIATION.md) |
| Performance numbers (benchmarks, load results, baselines) | [performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md](./performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md) |
| Outbox design, lease protocol, publish paths | [architecture/OUTBOX_AND_EVENT_PUBLISHING.md](./architecture/OUTBOX_AND_EVENT_PUBLISHING.md) |
| Rust migration status, owner decisions | [migration/rust/MIGRATION_STATUS.md](./migration/rust/MIGRATION_STATUS.md), [migration/rust/OWNER_DECISIONS_REGISTER.md](./migration/rust/OWNER_DECISIONS_REGISTER.md) |
| Deploy / rollback procedures | [DEPLOY.md](./DEPLOY.md), [operations/DEPLOYMENT_AND_INFRASTRUCTURE.md](./operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) |
| Mixed Rust/legacy fleet and rollback | [architecture/rust-target/mixed_fleet_and_rollback_strategy.md](./architecture/rust-target/mixed_fleet_and_rollback_strategy.md) |
| Refresh-token replay and auth plan | [AUTH_AUTHZ_REMEDIATION_PLAN.md](./AUTH_AUTHZ_REMEDIATION_PLAN.md) |

Status vocabulary used here: **Implemented**, **Tested** (unit/focused tests passed), **Verified** (evidence recorded and the relevant regression passed), **Partially verified**, **Blocked**, **Not implemented**, **Unknown**. "Verified" never means deployed. **Nothing in this document is evidence that anything is deployed to production.**

## 1. Headline

| Question | Answer (2026-12-04) |
|---|---|
| Is the repository fully verified? | **No.** Rust and focused PostgreSQL controls are Verified in pinned containers; Python, Go, frontend, Kafka/PG cross-service, staging-security and deployment checks are partial, blocked, or failing (Section 4). |
| Phase 6B (programme) | **BLOCKED — CRITERION 10 NOT FULLY VERIFIED; Phase 7 not authorized** (state after the thirteenth pass, 2026-12-05; criteria **12 verified incl. historical evidence, 0 partially verified, 1 not asserted verified (10)**). No suite is known to be failing and no external dependency remains; criterion 10 ("all available suites green") is not asserted because the full matrix was not re-run end to end on the final tree in one pass. Section 3 is the authoritative merged record; the separate Phase 6B/autonomous-programme reports have been folded into Sections 2-6 and 10 and into the outbox/performance/observability documents. **This replaces the earlier "PARTIALLY COMPLETE, 8 of 13 criteria verified" wording (first cleanup) and the "BLOCKED — EXTERNAL DEPENDENCY REQUIRED" wording (eleventh pass); the thirteenth pass is newest and wins.** |
| Production-ready certification | **None given.** Release verification is **Blocked** (no authorised staging; fleet digests unknown). |
| Master Optimization | READY WITH CONDITIONS only for instrumented, independently verified slices; platform-wide NOT READY. |
| Master Code Cleanup | READY WITH CONDITIONS for isolated, evidence-backed removals only; broad cleanup NOT READY while custom outbox paths are inconsistent and integration verification incomplete. |
| Working tree | Branch `Prod-Sid`; remediation, outbox-lease, Phase 6B and cleanup changes are **uncommitted** (340 changed paths in `git status` at the time of writing) **[tree]**. Mobile (`apps/mobile`) deliberately untouched. |

## 2. Open blockers

### 2.1 Host environment and toolchain

| ID / name | Blocker | Impact | Needed to clear | Owner / decision |
|---|---|---|---|---|
| ENV-PY | Host Python is 3.14.4; CI is 3.13; no pytest on the host | **Worked around 2026-12-04**: `tools/dev/python-svc-sandbox.sh` runs each service's suite in a CPython 3.13 container with throwaway PG/Redis (2026-12-04: auth 685+624, billing 288, sticky 107, integrations 224, task 539 passed; latest 2026-12-05: billing 173, auth 1571 in one invocation; Docker-socket tests cannot run in it by design). Runner = connected `pip install --target` of each service's pinned requirements into `~/.cache/bliss-svc-site/<svc>-cp313` (pins only, **not hash-locked**), then tests on a Docker `--internal` network with throwaway PG 17 + Redis 7.4, repo mounted read-only, no Docker socket | Keep the runner; consider hash-locking its site dirs like the task-svc wheelhouse | Python CI / platform |
| ENV-GO | `go` not installed on host; containers (`golang:1.26`) need `PATH=/usr/local/go/bin` and the repo `packages/` tree mounted at `/packages` | Go tests run only in containers; CI `-race` matrix not re-run | Approved pinned Go runner or host toolchain | Platform |
| ENV-NPM | Host npm 9.2.0 rejects the root alias `deepmerge: npm:@stackline/deepmerge@^1.1.0` ("Invalid comparator"); npm is not pinned independently of Node; host `node_modules` is root-owned and incomplete | `npm ci`/`npm audit` on the host fail; clean checkout with npm 10.9.2 works | Record/pin the npm that ships with CI's Node 22.13.0 and test it in CI. Do **not** regenerate `package-lock.json` as a workaround | Frontend / CI |
| ENV-MEM | Test stacks run **on the production VM** (no swap, ballooned RAM). Repo memory guard requires `MemAvailable >= 12 GiB` | Guard was satisfied on 2026-12-04 (≈16 GiB) and never bypassed; Rust Redis/SCRAM/PG suites ran. Two hypervisor power-offs followed parallel work on 2026-11-27/28 | One heavy job at a time; never set `BLISS_NO_MEMGUARD` | Platform |
| ENV-BUILD | No non-prod build host | Images, parity runs and heavy suites share the prod VM | Provide a dev/build host | Owner |
| ENV-DOCKER | Testcontainers-based tests (auth-svc `test_admin_success_paths.py`, three task-svc integration files) need a Docker socket; the only reachable daemon is the **production** daemon and the repo rule forbids starting test containers through it | Sandbox runners deliberately mount no socket, so these tests error there (auth 1, task-svc 1) | **Resolved 2026-12-05 (twelfth pass) without using the production daemon:** a second, separate `dockerd` + its own `containerd` (own socket/root/state/bridge `br-disp0`, `--iptables=false`, own cgroup parent, enforced lifetime) under `~/.cache/bliss-disp-docker-0512/`, started with passwordless `sudo` **[AUTH]**, removed afterwards (data dir 156 MB deleted; no process/socket/interface left). Result: auth admin-success-paths 8/8; task-svc testcontainers group 5/5 after one stale-assertion fix (`014_task_reassignment.sql` sorts between 014 and 015; the test now asserts relative order). No rootless runtime possible (no `uidmap`/`rootlesskit`/`slirp4netns`; AppArmor restricts unprivileged user namespaces). **Incident, disclosed:** the first start omitted `--containerd` and attached to the production containerd for ~7 s (it listed 57 images and logged event errors for production container ids; it owned no containers and was SIGTERMed); the production container list was identical afterwards. Not a CI solution — CI needs a real Docker host | Platform / owner |
| ENV-REDIS-HARNESS | `redis:7.4-alpine` start wrapper needs `setresuid`; with `--cap-drop ALL` alone it exits (`setpriv: setresuid failed`) | Was blocking Redis-backed integration | **Worked around, test-only**: harness adds only `SETUID`/`SETGID`, keeps `--cap-drop ALL` and `no-new-privileges` (**[tree]** `rust-services/tools/dev/itest-infra.sh` has the `SETUID`/`SETGID` adds). Production Redis hardening unchanged | — (Implemented/Tested) |
| ENV-LEFTOVER | `services/messaging-svc/internal/extmail/syncer/worker.go.bak2` is an unexplained leftover that differs from HEAD **[tree: still present]** | Possible stale code; not cleaned because origin unknown | Owner to confirm and delete or restore | Messaging owner |

### 2.2 Verification gates not executable without authorisation

| Gate | Status | What is needed |
|---|---|---|
| Staging/production security: SEC-01 media-route negative tests (oversized, wrong MIME, unauthenticated, cross-tenant against attachment/media/recording routes that bypass Coraza), SEC-02 live `DOCKER-USER` rule + external port scan, SEC-04 Redis not published | **Blocked** (no authorised staging/prod access) | Authorised read-only inspection / negative tests; no production changes made |
| Live readiness and webhook behaviour under dependency failure | **Blocked** | Staging fault injection |
| Release manifest / image digests / mixed-fleet rollback under traffic | **Blocked** | Record each running image digest and `.deploy/rust-active` state before any performance comparison; staged rollback simulation |
| Full migration/RLS matrix on production-equivalent roles and all service schemas | **Blocked** (database) | Staging DB with transaction-local tenant context and pool reuse; fresh-DB cross-schema RLS test |
| Fresh vs existing DB migration comparison (duplicate-prefix pairs) | **Blocked** (runtime) | Fresh DB and existing DB migration run + checksum comparison |
| OAuth-dependent integration tests (BLK-007) | **Blocked — OAUTH CREDENTIALS PENDING** (permanent until the owner supplies authorised test credentials) | Owner |
| Production CPU/RAM/latency telemetry | **Unknown** (none available; no production probe authorised) | Authorised telemetry |

### 2.3 Phase 6B programme blockers (condensed; IDs from the autonomous blocker register, next free ID **BLK-013**; the register's own entry bodies for BLK-005/006/012 still read OPEN — the status lines below, from its later updates, win)

| ID | Item | Status |
|---|---|---|
| BLK-001 | task-svc Python deps unavailable on the internal Docker network (no PyPI egress) | Resolved by offline wheelhouse (`services/task-svc/scripts/wheelhouse.sh {build\|verify\|test}`, `services/task-svc/wheelhouse.lock.txt` **[tree]**); task-svc run reported 539 passed (see Section 4 for the 538/539 discrepancy) |
| BLK-002 | auth-svc PG tests: `auth-test` hostname unresolved (Docker DNS returned SERVFAIL via `.local` search domain) | Resolved: `--dns-search=.` added in `rust-services/tools/dev/cargo.sh` when `BLISS_DOCKER_NET` is set **[tree: line present]**; auth-svc PG suite later reported 146/146 |
| BLK-003 | Kafka SCRAM-SHA-512 test flaky (8/9) | **Resolved**: historically 3 consecutive runs 11/11; re-run 2026-12-04 11/11 (SCRAM-256 and -512 included) |
| BLK-004 | No isolated WS load environment | Resolved: `docker-compose.ws-load.yml` (since 2026-12-07 the `ws-load` profile of `docker-compose.yml`) + `rust-services/tools/ws-load/*` **[tree]**; 100/500/1000 clients executed (numbers: see the performance doc) |
| BLK-005 | Worker runtime metrics (`worker_queue_depth`, `worker_cpu_seconds`, `worker_rss_bytes`) not implemented | **Verified for outbox workers (2026-12-04)**: live scrapes of the real pollers in Python (task-svc), Go (messaging, notification) and Rust (`OutboxWorker`, billing-svc test). Other worker kinds have no queue-depth definition and are not instrumented by design |
| BLK-006 | Cross-system failure injection not executed | **Resolved (ninth pass, 2026-12-04; see BLK-012 and Section 3.5)**: live task-svc PG/Kafka cases, the four requested injections, frozen-broker runs for all five Python pollers, Go and Rust OS-process kills, network-level ack loss, isolated gateway runs. Not injected as separate processes: Go/Rust with a frozen broker (covered by OS-kill, stop-signal and renewal tests) |
| BLK-007 | OAuth credentials pending | **Open — permanent until credentials supplied** |
| BLK-008 | Mobile excluded from the programme | Constraint; verified `git status` for `Bliss-Work/apps/mobile` empty |
| BLK-009 | No production/staging access, deploy, or modification | Constraint |
| BLK-010 | Regression suites not green because of changes owned by others (criterion 10) | **No longer an open blocker with a known failing suite (thirteenth pass, 2026-12-05).** 78 baseline failures + telemetry: 76 test-infrastructure defects fixed (tenth pass), billing stub/auth basename/Docker-socket items closed (eleventh/twelfth), telemetry fixed under the owner-approved contract (thirteenth). Residual: one confirmatory full-matrix run on the final tree (Section 3.5). **No waiver was ever requested or approved** |
| BLK-011 | Shipped messaging migrations `0046`/`0047` edited in place (checksum mismatch refuses startup) | **Resolved 2026-12-04 (fifth pass)**: restored to HEAD bytes, remediation in new `0051_ext_mail_org_isolation_helper.sql`; upgrade of an already-migrated database verified (sixth pass). Owner still to confirm the `0051` number (see FUNC-07) |
| BLK-012 | OS-process failure injection for Go/Rust workers, network-level ack loss, frozen-broker injection of the four non-task Python pollers | **Resolved in the ninth pass** (Section 3.5) |

### 2.4 CI gaps (local verification is not equivalent to CI)

1. npm paired with Node 22.13.0 is not pinned or verified in CI (ENV-NPM).
2. CI Python integration jobs that import the Redis-backed authorisation guard have no declared Redis service/testcontainers (billing tests fail at setup without Redis).
3. CI Go matrix (messaging, notification, ws-gateway, shared Kafka/internal-auth) omits region-bridge, sticky-relay and shared authz/backoff/jwtauth modules; decide approved exclusion vs new matrix.
4. Go `-race` (a CI requirement) was not re-run after the ordinary test/vet matrix.
5. `npm run check:migration-backcompat` fails locally with `origin/main...HEAD: no merge base` (11-30; not re-run).
6. Python test assumptions must be explicit: task edge-contract tests need a path-bearing `VITE_TASK_BASE` (production contract is origin-relative `/api/tasks`; `.env.prod.example` carries no path prefix); invocation must use the service package root (`PYTHONPATH=.`), never `PYTHONPATH=app`, which shadows the installed shared `tracing` package.
7. Root ESLint formerly linted the excluded mobile workspace (fixed, Section 6); mobile's own missing `react-native/no-inline-styles` rule remains a mobile-scoped issue.

### 2.5 Owner decisions pending

| Decision | State |
|---|---|
| Rust auth/billing/task parity vs keep as approved legacy exceptions (timed recurring tasks; the donation state machine was removed with the donation feature on 2026-12-05) | Keep legacy; Rust enablement gated on differential tests (Section 7) |
| Python concurrent outbox publish default | **Decided (Phase 6B second pass): stays opt-in** `TASK_SVC_OUTBOX_CONCURRENT_PUBLISH=1`, default serial. Evidence: live Kafka-restart 20,000/20,000 ordered, 0 duplicates; 2-replica SIGKILL 6,000/6,000 ordered. Not enough to flip the default |
| Rust whole-cycle drain lock | **Decided: restored** as a session-level advisory lock on a dedicated connection (`bliss_db::Db::try_session_advisory_lock`; no transaction open across publish) in `bliss-outbox-worker`, auth-svc, sticky-svc, integrations-svc. PG-verified only for auth-svc; the other three compile-checked **[sources]** |
| Live delivery behind a failed replay hydrate | **Decided: no gateway change.** The "30 s stall" was a harness artefact (a legacy client is closed by design; a capable client gets retryable `replay.failed` in 0.22 s); 316 gateway tests pass against real Redis/Kafka |
| `ttf-parser` unmaintained (RUSTSEC-2026-0192, no fixed version) | Track; no confirmed vulnerability |
| Donation Rust parity vs retire the old AEIV hosted code in `rust-services/auth-svc` | **Closed 2026-12-05:** the donation feature and its Rust code were removed (no parity needed) |
| Shared assets/fixtures policy across language ports | Open (Section 8.3) |
| Whether non-outbox workers have a defined queue/depth measure before widening metrics coverage | Open |
| Telemetry client queue accounting contract (`packages/app/src/lib/telemetryQueue.ts`) | **Decided by the programme owner and implemented 2026-12-05 (thirteenth pass)**: (1) events and their active/idle time are accounted exactly once within the client queue; (2) a failed send retains the exact failed payload (event ids and time); (3) if a split batch fails, later batches return to the live queue without loss or duplication; (4) telemetry accrued while a retry is pending is never added to the frozen payload; (5) session close / pagehide / sign-out never silently discards pending telemetry; (6) server at-least-once + idempotency unchanged; (7) no exactly-once claim. Open product decision: whether to clamp a multi-day accrual gap (laptop sleep/clock jump) at accrual time instead of delivering it as many ≤24 h pieces |
| Messaging migration number `0051_ext_mail_org_isolation_helper.sql` (and the two `GRANDFATHERED_INLINE_RLS` entries in `scripts/check-migrations.mjs`) | Open — ext-mail owner to review/confirm (the number is also the next free one for concurrent work) |
| Written waiver for criterion 10 | **Never requested or approved**; no longer needed unless the confirmatory run fails |
| Confirmatory full-matrix run on the final tree (CI or a fresh agent) | Open — the only step between "no known failing suite" and asserting criterion 10 verified |

## 3. Phase 6B programme state

Programme guardrails held throughout (verified per pass): nothing committed, pushed, merged, tagged or deployed; `apps/mobile` untouched (0 changed paths); no production/staging container started, stopped, entered or modified (production containers only listed read-only; every run used its own throwaway containers on Docker `--internal` networks); no production signing key used; memory guards never bypassed. Evidence labels in the source reports: [NEW] executed in that pass, [HIST] earlier pass not repeated, [GAP] not done.

### 3.1 Task status (latest: 2026-12-05)

| Task | Status | Evidence / note |
|---|---|---|
| P0-1 task-svc offline PyPI | **Verified** (539 passed + 1 Docker-socket error, re-run 2026-12-04) | wheelhouse + real-PG poison/replica/lock tests |
| P0-2 auth-svc PG tests | **Verified** 146/146 (re-run 2026-12-04); **126/126 on the 2026-12-05 re-run** | `rust-services/auth-svc/tests/run-postgres-tests.sh`; the 146 includes 5 new multi-replica/lock tests. The drop of 20 tests between the two runs is not explained in the sources (billing Rust PG fell 14 → 9 in the same window, attributed to donation tests deleted by another change; the auth drop is plausibly the same removal — **Unknown**, unconfirmed) |
| P0-3 Kafka SCRAM | Historical 3 × 11/11; re-run 2026-12-04 11/11 (SCRAM-256/512) | |
| P1-1 WS gateway / load env | **Verified (local limits)**: no restart bug; routed mode fails fast by design; prod-key mount fixed; 10/10 clean starts; 100/500/1000 pass; no network/TLS, holds up to ~2 min | |
| P1-2 worker metrics | **Verified (outbox workers)** | live scrapes: Python, Go messaging-svc, Go notification-svc, Rust `OutboxWorker` (billing-svc PG test) |
| P1-3 failure injection | **Verified for the Phase 6 criteria (ninth pass, 2026-12-04)**; was Partially verified | four injections + frozen-broker for all five Python pollers + Go/Rust OS-process kills + network-level ack loss (Section 3.5, `OUTBOX_AND_EVENT_PUBLISHING.md` §6.8). Not done: consumer-lag backpressure, multi-node gateway, admin-token behaviour with Redis down, reconnect storms |

### 3.2 Next exact actions

1. **One confirmatory full-matrix run** on the final tree (CI or a fresh agent): not re-run in the thirteenth pass were `bliss-redis` (8/8, 2026-12-04), `bliss-kafka` broker (11/11, 2026-12-04), shared `outbox_dlq` (53), the Go suites (messaging 24 packages, notification 5 packages; last run tenth pass, no Go source changed since) and criteria 1-9/11-13 evidence from earlier passes. If green, criterion 10 can be asserted and Phase 6B closed; if anything fails, fix or obtain a written waiver.
2. Owner review of migration `0051` numbering (Section 2.5).
3. Not covered by the Phase 6B matrix: `rust-services/telemetry-svc` sources were modified by another developer after 13:00 on 2026-12-04.
4. Phase 7 stays blocked until item 1 closes. (Criteria 3 and 9 are closed: release-on-cancel and lease renewal exist everywhere; migration `0051` upgrade-verified 2026-12-04.)
Done in the third pass (2026-12-04): Python regressions (auth/billing/sticky/integrations/task/shared), the four failure injections, Rust Redis/SCRAM/PG suites, Go live scrapes, baseline separation for messaging/notification/app. Later passes: Section 3.5.

### 3.3 Phase 6 exit criteria (13) — current assessment

| # | Criterion | Current | Remaining |
|---|---|---|---|
| 1 | Concurrent Kafka publisher | Verified (historical; default stays serial) | Do not enable by default |
| 2 | task-svc PG poison/replica tests | Verified (539 passed + 1 Docker-socket error, re-run 2026-12-04) | — |
| 3 | Outbox crash-recovery matrix | **Verified** (7th pass) | four injections (integrity PASS); release-on-cancel and **lease renewal** in Go, Rust and all five Python pollers; Go OS-process kill; 50 s frozen-broker run keeps the lease ~29 s, 0 duplicates |
| 4 | Ownership fencing + consumer dedup | Verified (shared outbox + producer 50 passed on real PG; Rust SessionLock 6/6; auth-svc Rust PG 146/146 — 2026-12-04) | — |
| 5 | Kafka performance benchmarks | Verified (historical, not re-run) | — |
| 6 | WebSocket load 100/500/1000 | Verified (historical, local limits) | no network/TLS, no sustained multi-minute runs |
| 7 | Redis memory/OPS benchmarks | Verified (historical; `bliss-redis` live+bench 8/8 re-run 2026-12-04) | — |
| 8 | Worker CPU/RSS baselines | **Verified** (outbox workers; 4th pass) | other worker kinds intentionally uninstrumented; no overhead measurement |
| 9 | Cross-system reliability | **Verified** (9th pass) | frozen broker live for all five Python pollers (lease ~29 s at 40 s, SIGTERM ≈10 s, 0 leases, 600/600, 1 expected duplicate), Go + Rust OS-process kills, network-level ack loss, notification renewal tests, Rust stale-renewal test |
| 10 | Regression tests pass ("all available suites green"; wording never redefined) | **Not asserted verified** (was Failed through the twelfth pass; thirteenth pass 2026-12-05: **no known failing suite**) | Phase 6B itself introduced two regressions (Go claim race, notification stuck lease), both fixed and test-covered; the 72 messaging + 1 notification baseline failures, the telemetry double accrual, the auth basename collision and the Docker-socket tests are resolved (Section 3.5). Remaining: the confirmatory full-matrix run (Section 3.2) |
| 11 | No mobile changes | Verified | — |
| 12 | No prod/staging touched | Verified (third pass used only its own throwaway containers; earlier test stack shared the host) | keep tests isolated |
| 13 | Reports accurate | **Verified** (4th pass: this document audited, 12 stale statements corrected) | — |

### 3.4 Roadmap after Phase 7 (plan only; none started)

Gate: Phase 6B prerequisites satisfied (above). Phases 8-18 each depend on Phase 7 (Phase 17 security runs continuously; Phase 15 may run parallel to backend phases); Phase 19 needs all others.

| Phase | Scope |
|---|---|
| 7 | Complete task-svc/auth-svc PG matrices; WS load 100/500/1000; cross-system failure injection; worker CPU/RSS baselines; migrate auth-svc/integrations-svc to concurrent batch publish; production telemetry dashboards. **Lease renewal (scenario I) and worker shutdown (J) were done in Phase 6B (seventh pass)**; Phase 7 keeps only broader tuning (renewal metrics, per-service renewal-interval configuration). The roadmap still lists the PG matrices, WS load, failure injection and baselines as Phase 7 scope although local versions were executed in 6B — which of them remain is **Unknown** until Phase 7 is scoped |
| 8 | Backend execution/concurrency (blocking in async, pool exhaustion, global mutexes, cancellation, graceful shutdown) |
| 9 | PostgreSQL efficiency (pool multiplication, long tx, N+1, indexes, RLS overhead, migration safety, bloat) |
| 10 | Redis (pooling, pipelining, key/TTL design, stampedes, pub/sub fan-out) |
| 11 | Kafka (producer reuse, batching, acks, lag, rebalances, DLQ) |
| 12 | Outbox reliability (claiming, leases/fencing, ack ambiguity, ordering, mixed-version compatibility) |
| 13 | WebSocket gateway (lifecycle, replay, slow consumers, backpressure, shutdown) |
| 14 | Background workers (polling, CPU/RSS, retry storms, backlog recovery) |
| 15 | Frontend and Electron performance |
| 16 | API / inter-service communication (duplicate calls, timeouts, retry amplification, idempotency) |
| 17 | Security and tenant isolation (continuous) |
| 18 | Deployment and operational readiness (compose, health, rollback, migration ordering, CI release, runbooks) |
| 19 | Final programme verification and acceptance |

A phase is complete only when implementation, focused tests, regression tests, integration tests, benchmarks (where applicable), security review, diff review and documentation are all done and exit criteria are individually verified. Programme guardrails: never touch `apps/mobile` / Expo / React Native assets; never deploy to, restart, or modify production/staging (DBs, Redis, Kafka, DNS, firewall, credentials); never commit, push, tag or merge without approval; every important result needs evidence (paths, test names, commands, exit codes). Evidence classes: VERIFIED, IMPLEMENTED — NOT VERIFIED, PARTIALLY VERIFIED, BLOCKED, DEFERRED, NOT APPLICABLE, FAILED. Test layers: 1 static, 2 unit, 3 integration (real PG/Redis/Kafka/WS), 4 failure, 5 performance, 6 regression, 7 repository (diff review, no secrets, mobile excluded, no prod config change).

### 3.5 What the passes established (merged record, 2026-12-03 to 2026-12-05)

**Regressions introduced by the uncommitted Phase 6B outbox-lease work, found by live runs and fixed** (none open): Python lease SQL failed on asyncpg; a failed row left the rest of its claim leased 30 s (Python, Rust, and notification-svc `recordPublishFailure`); the single-drainer lock had been removed from the five Python pollers; `send_batch_and_wait` could reorder/duplicate; per-key order was violated after a SIGKILL (survivor published newer rows first; fixed by the live-key skip, whose first correlated form was quadratic — 42 s vs 0.6 s materialised); Go workers cancelled mid-publish held rows 30 s; the Go two-replica claim race (DEC-011). Details and the lease protocol: [architecture/OUTBOX_AND_EVENT_PUBLISHING.md](./architecture/OUTBOX_AND_EVENT_PUBLISHING.md) §1.2, §5.2, §6.8. Harness defects found in my own tooling and discarded (only re-runs count): zombie-blind liveness check (`kill -0` succeeds on an unreaped zombie), a leaking "hog" that invalidated the first pool-exhaustion run, `pgrep`/`pkill` absent in the slim image.

**Pass ladder (criteria verified / partial / failed):** 3rd (12-04) 8/4/1 → 4th: criteria 8 and 13 closed → 5th-6th 10/2/1 (migration restore, release-on-cancel) → 7th 11/1/1 (lease renewal: criterion 3) → 8th 11/1/1 (Rust OS-kill, ack loss) → 9th (12-04) **12/0/1** (criterion 9: frozen-broker runs for four pollers, notification renewal tests, Rust stale-renewal test) → 10th-13th (12-05) count unchanged 12/0/1 while criterion 10 went from 78 failing tests to none known.

**Criterion 10 closure.**
- *Tenth pass* — 76 of 78 baseline failures fixed, all test infrastructure, none attributable to Phase 6B, all reproduced at HEAD: 67 messaging `extmail` (harness replayed every migration raw; 0049 deliberately has no `IF NOT EXISTS` → now applies through the ledgered `Store.Migrate`; this also proves `Migrate` works on an empty database incl. 0050/0051); 4+4 channel-seen (fixtures never advanced `channels.seq_counter`, which `MarkChannelRead` correctly clamps to); 1 `TestInternalCallStints_RealFeed` (schema never migrated); 1 notification `TestGlobalFeed…` (expected `MEETING_INVITATION`; a direct ad-hoc `call.ring` is deliberately `CALL_ADDED`); flaky `TestSendMail_Mixed…` (one mail relays as one `mail.outbound` row per envelope address, unordered read; now selects `providerCopy='true'`); own `TestDrain_OSProcessKill…` scoped to its own 5 rows. Result: messaging-svc `./...` 24 packages ok, notification-svc `./...` 5 ok. No production code changed.
- *Eleventh* — billing untracked stub `test_worker_crash_recovery.py` gone (author removed it; billing 173 passed, 0 errors); auth duplicate basename `test_super_admin_login.py` fixed by adding an empty `services/auth-svc/tests/__init__.py` (`--import-mode=importlib` and `__init__.py` in both dirs each break 4 modules that `from conftest import …`): one-invocation auth suite 1571 passed / 7 skipped / 1 Docker-socket error in 408 s.
- *Twelfth* — Docker-socket tests executed in a disposable daemon (ENV-DOCKER): auth 8/8, task-svc 5/5.
- *Thirteenth* — telemetry (owner-approved contract, Section 2.5). Root cause A (`activitySpans.test.ts` "no double accrual", 1,800,000 vs 600,000 ms): the uncommitted queue moved "remove events + zero counters" to after a successful send while the failure path still froze the same payload as `pendingRetry`, so the live queue resent it. Root cause B (`telemetry.test.tsx`, ≈50.5 M ms × ~81 payloads): a test-ordering/clock defect, not flakiness — the file's `afterEach` restored real timers before Testing-Library unmounted the bridge, so the unmount compared real time (Dec 2026) with the fake-clock accrual start (Sep 2026) and banked 6,467,791,217 ms (75 days) of "active" time; at HEAD that was one swallowed beacon, with the new >24 h split it became 128 pieces leaking into the next test (reproduced 5/5). Fix: freeze payload and time at build, failed piece frozen, later pieces returned to the front of the queue in order, session-end sends the retry first then the live data, ack-driven session-id adoption (`adoptAck`) on split pieces, the developer's `MAX_BATCH_MS` 24 h split preserved; test `afterEach` calls RTL `cleanup()` while the fake clock is installed; +9 contract tests that discriminate (against the previous queue 6 fail; against HEAD's 6 fail). `docs/telemetry/BLISSWORK_PHASE6B_TELEMETRY_PROPOSED_FIX.diff` (evaluated, **not applied** as a file replacement, now superseded) fixed A only; it can be deleted when the owner agrees. Residual limits: at-least-once (a split piece whose ack is lost may be resent with the same `clientEventId`; server dedup); restored pieces can exceed `MAX_QUEUED` until the next `push()` trims the oldest. Also fixed: Rust `crates/bliss-db/tests/session_lock.rs` counted/terminated advisory locks cluster-wide so parallel tests killed each other's holders (2-3 of 6 failed per run); now database-scoped, 6/6 ×3.

**Left alone on purpose:** `services/messaging-svc/internal/extmail/syncer/worker.go.bak2` (pre-existing leftover), `.env.ws-load` (removed 2026-12-07; its variables were merged into `.env` / `.env.example`), `~/ws-load-test-keys/` (throwaway signing key, raw results; outside the repo), the untracked billing stub (since removed by its author).

**Operational incident (third pass, disclosed):** the agent deleted `bw-pysvc-auth-svc-825934-pg`/`-redis`, believing them its own leftovers; they belonged to another session's `tools/dev/python-svc-sandbox.sh auth-svc tests/integration` run started 11:16 UTC, which then failed and needed a re-run. Lesson: identify a resource by creation time and owning process, not by name pattern, before removing it; use PID files and exact container names. Scratch evidence (raw chaos JSON, Go logs) is not durable; the numbers live in this and the outbox document.

### 3.6 Measurement environment (all Phase 6B measurements)

WebSocket load, failure-injection timings and worker-metric scrapes ran on throwaway containers on the same VM that hosts production (22 GiB, no swap), over loopback, with throwaway test keys; they are **lower bounds and not production telemetry**. Full tables and method: WebSocket load and gateway stability in [architecture/OUTBOX_AND_EVENT_PUBLISHING.md](./architecture/OUTBOX_AND_EVENT_PUBLISHING.md) §6.3-6.4 and [performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md](./performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md) §3.6; worker metrics in [OBSERVABILITY-ALERTS.md](./OBSERVABILITY-ALERTS.md) "Worker metrics".

### 3.7 Decision log (DEC-001..016; next free ID DEC-017)

| ID (date) | Problem → decision (alternatives rejected) | Outcome |
|---|---|---|
| DEC-001 (12-03) | Phase 6B before Phase 7: the Phase 6 report names four hard prerequisites | Held; Phase 7 still not authorized |
| DEC-002 (12-03) | task-svc has no PyPI egress on the internal network → investigate, then offline wheel cache or authorised mirror (rejected: `--network=host` builds, opening egress) | Offline hash-locked wheelhouse (BLK-001); 539 passed |
| DEC-003 / DEC-009 (12-03) | `auth-test` unresolved → first "fix the network alias, it is the intended design"; then the actual cause: Docker's embedded DNS returns SERVFAIL for the `.local` search domain, so `auth-test.local` is tried first. Decision: `--dns-search=.` in `rust-services/tools/dev/cargo.sh` when `BLISS_DOCKER_NET` is set (rejected: IP addresses, `/etc/hosts`) | BLK-002 resolved; 139/141 then 141/141 then 146/146 (the 2 early failures were real outbox lease bugs, not DNS) |
| DEC-004 / DEC-010 (12-03) | Kafka SCRAM-SHA-512 flaky → first "add readiness checks"; then after the DNS fix just re-run (rejected: disabling SCRAM, a security regression) | 3 consecutive 11/11 (9 + 2 benchmarks); no test change; cause attributed to name resolution, not proven |
| DEC-005 (12-03) | WS load needs Redis + Kafka + JWKS → minimal dedicated `docker-compose.ws-load.yml` (now the `ws-load` profile of `docker-compose.yml`) (rejected: full compose, mocking gateway dependencies) | BLK-004 resolved; 100/500/1000 executed (Section 3.6) |
| DEC-006 (12-03) | Worker runtime metrics → implemented inside the workers on the existing metrics infrastructure (rejected: py-spy/perf external profiling), low cardinality, no tenant/user IDs | Verified for outbox workers (BLK-005); first implementation was invalid and reverted (OUTBOX §6.6) |
| DEC-007 (12-03) | Failure-injection scope → the Phase 6 critical combinations (Kafka down + Redis slow + PG overload + worker backlog); not all combinations, not single-component only | Executed in passes 2-9 |
| DEC-008 (12-03) | Mobile exclusion → documentation + final diff review (rejected: pre-commit hook) | `git status -- apps/mobile` empty at every check |
| DEC-011 (12-04) | With claim → lease → commit as separate round trips a second replica cannot see the first's uncommitted lease, so messaging-svc published a key out of order in 4 of 8 two-replica runs (HEAD 0/8). Decision: a **transaction-scoped `pg_advisory_xact_lock` around the claim only** in messaging-svc and notification-svc (rejected: whole-cycle drain lock as in Python/Rust, which also serialises publishing of different keys; accepting and fixing the test) | 16/16 runs, 0 inversions; notification ordering test fails 6/6 without the lock **[tree: lock present in both `outbox_drain.go` and `outbox.go`]**. Per-key order after the claim commits still depends on the live-lease filter |
| DEC-012 (12-04) | Python pollers could not stop with a frozen broker (SIGTERM not honoured in 45 s) and a forced stop left ≤100 rows leased ≤30 s → first recorded and deferred to Phase 7 (five services share the pattern) | **Superseded**: fixed in the fifth/sixth pass (release-on-cancel, bounded stop ≈10 s) and lease renewal in the seventh pass |
| DEC-013 (12-04) | `telemetryQueue.ts`, migrations 0046/0047 and stale fixtures belong to others → prove the cause with a HEAD comparison in scratch copies, report, do not edit; do not weaken tests or migration semantics | Held until the owner approved the telemetry contract (thirteenth pass); migrations fixed per DEC-015 |
| DEC-014 (12-04) | Separate baseline from regression → run each suite against `git archive HEAD` (`GOPG_ROOT`) and the working tree; only differences are regressions | Used for messaging, notification and app telemetry |
| DEC-015 (12-04) | In-place edits of shipped migrations 0046/0047 → restore committed bytes + new idempotent `0051_ext_mail_org_isolation_helper.sql` + two checker entries (rejected: keeping the edit, which breaks upgraded databases; making the runner tolerate drift, which weakens history protection) | Resolved; upgrade-verified (Section 3.5). The edited text exists only in a session scratchpad |
| DEC-016 (12-04) | Release-on-cancel applied first where live-verifiable (Rust shared worker, task-svc poller), recipe documented for the other four Python pollers | **Superseded**: applied to all five Python pollers in the sixth pass; renewal in the seventh |

Earlier summary decisions retained: never disable SCRAM to stabilise tests; no test-network egress or `--network=host`.

## 4. Verified test, regression and CI state

All results are from isolated containers (pinned images) or the host as stated; none touched production. "Supplied" = reported to the last pass as current status but not re-run in that pass.

### 4.1 Rust (pinned toolchain 1.100.0, `rust-services/tools/dev/cargo.sh`)

| Check | Result | Date / note |
|---|---|---|
| `cargo test --workspace --offline` | 1427 passed, 0 failed, 283 ignored (131 suites); `--lib --bins`: 1344 passed, 0 failed | 2026-11-30 audit baseline (pre-remediation); the cleanup report quotes the 1344 figure but it is not a post-cleanup run |
| `cargo audit --no-fetch` / `cargo deny check` | exit 0; one allowed warning (RUSTSEC-2026-0192); 23 deny warnings (22 duplicate-version, 1 license-not-encountered), no errors | 2026-11-30 |
| `fmt --check`, `check --workspace --all-targets --offline`, strict `clippy --all-targets -D warnings` | Failed 11-30/12-02 (auth-svc formatting; 3 test-only lints in `auth-svc/tests/postgres/{billing,common,complimentary}.rs`); **PASS** in the later full-regression pass after test-only fixes | Full-regression report is undated (after 2026-12-02) |
| auth-svc lib tests | 193 passed, 1 ignored | 2026-12-02 |
| Focused auth real-PG | 9 passed (replay rotation, replay grace, concurrent refresh, family revocation, RLS visibility, cross-tenant denial) | 2026-12-02 |
| auth-svc PG suite | 141/141 (full-regression pass); 146/146 (supplied, 2026-12-04, after lock tests added). Earlier 139/141 with 2 outbox-logic failures | PG 17, private Docker network, tmpfs, unprivileged non-BYPASSRLS role |
| Kafka broker suite (`crates/bliss-kafka/tests/run-broker-tests.sh`, Apache Kafka 3.9 KRaft) | 9/9 (readiness, unknown topic, wrong password, PLAINTEXT/SASL separation, PLAIN, SCRAM-256, SCRAM-512, partition ordering) + produce/consume smoke; historical 3 × 11/11 incl. 2 benchmarks; **re-run 2026-12-04 11/11**. Kafka producer 15/15 and shared outbox 35/35 (supplied) | Not re-run in the 2026-12-05 passes |
| Rust PostgreSQL suites, 2026-12-04 / 2026-12-05 (`{auth,sticky,integrations,billing}-svc/tests/run-postgres-tests.sh`, `crates/bliss-db/tests/run-db-tests.sh --test session_lock`) | 12-04: auth 146, sticky 1, integrations 33 (11+12+9+1), billing 14, session_lock 6. **12-05 fresh: auth 126, sticky 1, integrations 11+12+9+1, billing 9, session_lock 6 (×3)** | The billing 14 → 9 drop is attributed to donation tests deleted by another change; auth 146 → 126 unexplained (Section 3.1). The billing PG test binary also carries the live worker-metrics scrape, two-replica order, abort recovery, stop-signal, lease-renewal, OS-process SIGKILL and stale-renewal tests (the run script is not executable, forwards no filters; scratch copies added `--nocapture` and filters) |
| Rust Redis live (`crates/bliss-redis/tests/run-redis-tests.sh`) | 4/4 historical; **8/8 re-run 2026-12-04** (live + benchmark) | |
| sticky-svc Kafka/PG | 1/1 historical | |
| Rust units `bliss-kafka -p bliss-outbox -p bliss-outbox-worker` | 23/23 historical | |
| ws-gateway tests | 316 pass against real Redis/Kafka (Phase 6B second pass) | |

### 4.2 Python

| Suite | Result | Note |
|---|---|---|
| Source `compileall` (4 service `app/` trees) | pass | 2026-12-04, host |
| auth `pytest -m "not integration"` (3.13 container) | pass after the refresh-`reason` fix | Earlier 12-02 run failed `test_reason_is_additive_and_defaults_to_the_code`; fixed |
| task non-integration (3.13 + isolated Redis) | pass (46 focused + full set) after test accepts origin-relative or absolute `/api/tasks` | |
| billing non-integration (3.13 + isolated Redis) | pass, 1 existing skip | |
| task-svc with offline wheelhouse | **539 passed + 1 Docker-socket error** (third pass re-run, 2026-12-04; unchanged after the poller changes). The earlier **538 passed, 0 failed, 1 error** is the second-pass figure (first clean run 20 failed / 518 passed: 16 stale create-task fixtures needing `taskTitle` and `title`, 5 `test_authz_guard` needing Redis, 4-6 real outbox-lease regressions) — **resolved: two different dates, not a conflict; 539 is current.** The one error passes in the disposable daemon (5/5 task-svc testcontainers group, 2026-12-05) | `services/task-svc/scripts/wheelhouse.sh {build,verify,test}`; `wheelhouse.lock.txt` = 86 hash-locked third-party wheels (`locked=86 present=86 missing=0 hash_mismatch=0`); shared `shared_*` packages installed from source. Stale gitignored `build/`/`*.egg-info/` dirs in `services/shared/*` once made setuptools install an old `outbox_dlq.py` (script strips them in its working copy). Not wired: CI wheelhouse cache job |
| Shared outbox (`outbox_dlq`, `kafka_lazy_producer`) | 50 passed (third pass) → 51 (+`release_claim`, fifth) → **53** (+`renew_lease` tests, seventh); Go `workermetrics` 7/7 `-race` | Real PG 17 |
| Auth-svc Python, one invocation | **2026-12-05: 1571 passed, 7 skipped, 1 Docker-socket error** (408 s; earlier two invocations 685 + 624, and 746 + 791 + 1 in the seventh pass); billing **173** (was 288/289; donation tests removed by another change); sticky 108, integrations 225, task-svc 539 all pass in the thirteenth pass (`-q` doubled, counts not printed) | Sandbox runner |
| task-svc outbox lock | 2/2 historical | |
| integrations-svc, sticky, billing/auth Python integration suites | **Run 2026-12-04** via `tools/dev/python-svc-sandbox.sh`: 224 / 107 / 288 / (685+624) passed | untracked billing stub file (7 errors) and one Docker-socket test excluded |
| Cross-service Python Kafka/PG integration matrix | **Not run** as one matrix | |

### 4.3 Go

| Suite | Result | Note |
|---|---|---|
| `go test ./...` + `go vet ./...` per module (`golang:1.26`): messaging, notification, region-bridge, sticky-relay, ws-gateway, shared authz/backoff/internalauth/jwtauth/kafkaauth | pass | Messaging full run first failed for missing fixtures; passes with `/packages` mounted |
| `-race` matrix | **Unresolved**: the final-assessment report says the Go CI race matrix passed for the declared modules; the full-regression, CI-verification and integration-readiness reports say `-race` was not re-run. Treat as not re-run |
| Messaging PG | 34/34 historical; **2026-12-04 third pass:** working tree vs `git archive HEAD`, same runner: **72 failing tests are baseline** (67 `extmail` — harness re-applies migrations and 0049 has no `IF NOT EXISTS`; 4 channel-seen — fixtures bypass `channels.seq_counter`, which `MarkChannelRead` clamps to; 1 `TestInternalCallStints_RealFeed` — schema assumption). `TestSendMail_Mixed…` is order-dependent test fragility (passes with a deterministic `ORDER BY`). `internal/kafka` green after fixing a two-replica key-ordering regression in the lease rewrite (claim lock) | Classified in the third pass; **fixed in the tenth pass (2026-12-05): `scripts/go-pg-tests.sh messaging-svc './...'` 24 packages ok, 0 FAIL (store package 113 s)**; see Section 3.5. Method: `scripts/go-pg-tests.sh <svc> [pkg] [go test flags]` (throwaway PG 17, one fresh database per package); baseline = `git archive HEAD Bliss-Work/services Bliss-Work/packages/shared/fixtures \| tar -x -C <dir>` then `GOPG_ROOT=<dir>/Bliss-Work scripts/go-pg-tests.sh …` |
| Notification PG | 6/6 historical; third pass: all packages ok except `consumer` — `TestGlobalFeed…` fails identically at HEAD; new `outbox` tests 3/3 (cancellation, two-replica ordering, metrics), +2 renewal/stale-renewal tests in the ninth pass (package 5/5, 2.7 s; includes 0 sessions `idle in transaction` while the broker call is blocked); fixed: failed batch stayed leased 30 s. **Tenth pass: `notification-svc './...'` 5 packages ok, 0 FAIL** (consumer fixture now expects `CALL_ADDED` for a direct ring; the MEETING-kind ring still asserts `MEETING_INVITATION`) | |
| Go outbox lease tests (2026-12-04) | messaging store: `TestDrain_LeaseIsRenewedWhileAPublishIsInFlight`, `TestRenewLease_IsOwnerFencedAndStopsWhenTheClaimIsGone`, `TestDrain_OSProcessKillDuringPublishRecoversAfterLeaseExpiry` (test binary re-executes itself as a child worker, parent SIGKILLs it: rows stay leased 5/5, immediate replacement gets 0, replacement recovers all 5 in order **30.0 s** after the kill, written rows republished, 0 stuck leases); targeted re-runs (`-run` regex of Drain, Outbox, Interrupted, Lease and Poison tests) 15 pass; `internal/kafka` ok ×5 | |
| Go worker metrics live scrape | **Run 2026-12-04**: messaging-svc and notification-svc pollers scraped through `promhttp` (idle 0 → backlog 40/30 → recovered 0; CPU +0.41 s after a 0.4 s burn); shared package 7/7 `-race` | |

### 4.4 Frontend, desktop and repository checks

| Check | Result | Date |
|---|---|---|
| App Vitest, clean npm 10.9.2 checkout | 251 files / 2,767 tests passed (after fixing `Settings.theme` ordering test and the `getAllByText` type narrowing) | 2026-12-02 |
| Desktop Vitest | 45 files / 567 tests passed (after local test handler view; the `test` script bootstraps Electron via `node node_modules/electron/install.js` **[tree]**) | 2026-12-02 |
| Web build (`tsc -b && vite build`) and desktop `electron-vite build` | pass (size/Zod warnings only) | 2026-12-02 |
| Root ESLint (project-local), shared/ui/graph-gw/web/desktop typecheck | pass; mobile excluded by root config **[tree: `apps/mobile/**` ignore in `eslint.config.mjs`]** | 2026-12-02 |
| **Current** full app suite | **251 files, 2755 passed, 0 failed, `npx tsc --noEmit -p .` exit 0** (2026-12-05, thirteenth pass; telemetry trio 13 + 24 + 24 passed; `src/lib/` 86 files / 1099 tests). History: 2827 passed / 3 failed (2026-12-04, third pass: the two telemetry tests + a `CreateTaskDialog.test.tsx` timing flake, 50/50 ×3 isolated); 2744 passed / 2 failed (2026-12-05 eleventh pass). The total fell from 2830 to 2755 tests between 2026-12-04 and 2026-12-05; the sources do not say why (donation-feature removal by another change is plausible — **Unknown**). shared 326/326, ui 122/122 (2026-12-04) | 2026-12-05 |
| Focused `InviteImportDialog` + `MemberAnalytics` | 14/14; app typecheck pass (after narrow fixes to `MemberAnalyticsCharts.tsx` parse/type/render blockers) | 2026-12-04 |
| Phase 6B second pass TS counts | shared 326/326, ui 122/122, graph-gw 12/12, app 2807/2809 + 2 suites failing to transform | 2026-12-04 (older than the row above) |
| `npm run check:migrations` | pass (9 dirs; unique versions, consistent widths, no re-inlined RLS blocks, grandfather list closed) | 2026-12-02 |
| `bash scripts/ci/check-rust-first.sh` / `.test.sh` | OK: 13 services, 6 Rust defaults, 7 approved exceptions / 11 passed, 0 failed | 2026-12-02 |
| `npm run i18n:check` / `check:office-readers` | OK: 8 locales, 23 namespaces, 3208 keys/plural groups / OK | 2026-12-02 |
| `git diff --check`, `make -n prod-rollback` | pass (rollback dry-run parse only; nothing executed) | 2026-12-02 |
| `.env.ws-load` hygiene | **Closed 2026-12-07:** file removed; `WS_LOAD_KEYS_DIR` moved to `.env` (and documented in `.env.example`), `WS_GATEWAY_PORT` already existed there with the same value, and its dev-token literal had no consumer (the gateway token is hard-coded in the isolated stack) | 2026-12-04 |

### 4.5 Could not run

CI `-race` matrix for the declared Go modules, full cross-service Python Kafka/PG matrix as one run, one end-to-end confirmatory run of every suite on the final tree (Section 3.2), frozen-broker injection as separate processes for Go and Rust workers, consumer-lag backpressure, multi-node gateway, staging-only checks (Section 2.2), OAuth-dependent tests, production telemetry. (Live-process injection of the five Python pollers, Rust and Go OS-process kills and network-level Kafka ack loss were executed — Section 3.5; the frontend telemetry failures are fixed.)

## 5. Reproducing verification (read-only on the repo; creates throwaway containers)

Use per-service working directories (CI does) and never run from the repo root or read-only mounts (local path packages such as `../shared/kafka_security` write build metadata).

```sh
# Rust (pinned 1.100.0 image; honours the memory guard)
cd Bliss-Work/rust-services
./tools/dev/cargo.sh fmt --check
./tools/dev/cargo.sh check --workspace --all-targets --offline
./tools/dev/cargo.sh test -p auth-svc --lib --offline
auth-svc/tests/run-postgres-tests.sh          # isolated PG 17 harness

# Python (per service, isolated)
docker run --rm -v "$PWD/Bliss-Work:/src:ro" python:3.13-slim bash -lc '
  cp -a /src/services /work-services && cd /work-services/auth-svc
  python -m pip install --no-cache-dir -r requirements.txt -r requirements-dev.txt
  python -m compileall -q app && pytest -m "not integration"'
# Redis-dependent suites (task, billing) need an isolated Redis (tools/dev/itest-infra.sh up)
# task-svc offline: services/task-svc/scripts/wheelhouse.sh {build|verify|test}

# Go (per module)
docker run --rm -v "$PWD/Bliss-Work:/src:ro" golang:1.26 bash -lc '
  export PATH=/usr/local/go/bin:$PATH
  cp -a /src/services /work-services && mkdir -p /packages && cp -a /src/packages/. /packages/
  cd /work-services/messaging-svc && go test ./... && go vet ./...'

# Frontend: clean writable checkout, npm 10.9.2
npm ci --no-audit --no-fund
npm run typecheck --workspaces --if-present; npm run lint --workspaces --if-present
npm test --workspaces --if-present;          npm run build --workspaces --if-present

# WS load environment (isolated project ws-load-test; test-only key, outside the repo in ~/ws-load-test-keys/)
python3 rust-services/tools/ws-load/gen-test-keys.py
make ws-load-up     # [WRITE: starts containers]  ==  docker compose -p ws-load-test --profile ws-load up -d --build ws-load-gateway ws-load-messaging-stub ws-load-postgres
make ws-load-down   # [WRITE: stops them]
# rust-services/tools/ws-load/{startup-cycles.sh,handshake-check.py,ws-load-run.py,failure-injection.py}
# Shared Python outbox tests: python:3.13-slim + throwaway postgres:17-alpine with OUTBOX_PG_DSN=...
```

Regression suites that must stay green (command → expected): Rust Kafka `cargo test -p bliss-kafka --test broker --locked -- --ignored --test-threads=1` → 9/9; `cargo test -p sticky-svc --test postgres --locked -- --ignored` → 1/1; `cargo test -p bliss-redis --test live --locked -- --ignored` → 4/4; `python -m pytest services/task-svc/tests/test_outbox_lock_release.py -v` → 2/2; auth-svc PG → 146/146 on 2026-12-04, **126/126 on 2026-12-05** (use the current number); messaging PG `go test ./... -v -run Postgres` → 34/34 historical (the full messaging suite is 24 packages ok since 2026-12-05); notification PG → 6/6 (5 packages ok); `cargo test -p bliss-kafka -p bliss-outbox -p bliss-outbox-worker --locked` → 23/23.

Phase 6B harness commands (each creates and removes its own throwaway containers on a Docker `--internal` network — **[WRITE]**; never against production):

```sh
# Python service suites (CPython 3.13, PG 17 + Redis 7.4, repo read-only, no Docker socket)
tools/dev/python-svc-sandbox.sh <svc> tests -p no:cacheprovider
#   shared packages: tools/dev/python-svc-sandbox.sh task-svc ../shared/outbox_dlq/tests ../shared/kafka_lazy_producer/tests -o asyncio_mode=auto
# task-svc offline: services/task-svc/scripts/wheelhouse.sh test tests
# Go on throwaway PG: scripts/go-pg-tests.sh <messaging-svc|notification-svc> [pkg] [go test flags]
# Rust PG/Redis/Kafka: rust-services/{auth,sticky,integrations,billing}-svc/tests/run-postgres-tests.sh;
#   crates/bliss-db/tests/run-db-tests.sh --test session_lock; crates/bliss-redis/tests/run-redis-tests.sh;
#   sticky-svc/tests/run-redis-tests.sh; crates/bliss-kafka/tests/run-broker-tests.sh
# Outbox failure injection (real OutboxPoller as OS processes, real PG 17 + Kafka 3.9, containers chaos-*):
python3 services/task-svc/scripts/outbox-chaos.py <scenario...>   # kafka_restart pg_restart worker_kill pg_connection_exhaustion
#   ack_ambiguity pool_exhaustion_inprocess sigterm_mid_batch_healthy sigterm_broker_paused delayed_delivery_short
#   delayed_delivery_long ack_loss_network (CHAOS_PROXY=1) frozen_broker_renewal_and_shutdown (CHAOS_SVC=billing|sticky|integrations|auth)
# TypeScript: npx vitest run ; npx tsc --noEmit -p .   (in packages/app)
```
Python note: auth-svc needed two invocations before `tests/__init__.py` was added (2026-12-05); it now runs in one.

CI alignment today:

| Area | CI declaration | Local | Alignment |
|---|---|---|---|
| Rust | `rust-toolchain.toml` 1.100.0 | Docker wrapper 1.100.0 | Aligned |
| Python | 3.13, installs per service dir | `python:3.13-slim`, service-local dirs | Aligned for install |
| Go | `GO_VERSION: 1.26` | `golang:1.26`, PATH must be exported | Version aligned |
| Node | 22.13.0; engine >=22.13 | 22.22.1 | Compatible; exact CI image to be recorded |
| npm | not pinned | 10.9.2 works; 9.2.0 fails | **Not aligned** |
| Python integration | testcontainers for selected services | needs explicit isolated Redis | Incomplete |

No workflow, Dockerfile, lockfile ranges, Compose file or production config was weakened to obtain green results.

## 6. Verification-status table

| Area | Status | Basis |
|---|---|---|
| Rust fmt/check/strict clippy | Verified | pinned-container run (undated, after 12-02) |
| Refresh `reason` contract (FUNC-04), Python + Rust | Verified | Rust always emits `reason`; auth tests + `test_refresh_rejection.py` |
| Refresh replay claim `replay_granted_at` (FUNC-05), Python + Rust | Verified (focused real PG: replay grace, second replay revokes family, concurrent refresh) | migration `services/auth-svc/migrations/0039_refresh_replay_grant.sql` **[tree]**. Full 8-way burst against both implementations: Unknown (originally Blocked) |
| Centralised RLS helper migrations (FUNC-07) | Verified locally; Blocked for full DB matrix | `check:migrations` pass; focused RLS PG pass |
| Rust direct-webhook flag `RAZORPAY_DIRECT_WEBHOOK_ENABLED` (FUNC-02) | Tested locally; staging Blocked | config tests; **[tree]** present in `rust-services/billing-svc/src/config.rs`. Rust billing is not a production default |
| Rollback drain (FUNC-06) | Implemented; dry-run only | Makefile `rust_drain`; real mixed-fleet drain needs staging |
| Dirty-deploy override (SEC-03) | Implemented; static check only | requires integrity-checked release manifest + SHA-256 (`Makefile` ~l.737) |
| CI rust-first path filter (FUNC-08) | Verified | `check-rust-first.test.sh` in both push and PR filters **[tree]**; self-test 11/11 |
| Kafka metadata off the async path + partition-concurrent publish | Verified (unit + real broker) | `spawn_blocking` around `fetch_metadata` **[tree]** |
| Argon2 admission control (PERF-05) | Verified functionally; load unmeasured | semaphore `ARGON2_SLOTS` in `auth-svc/src/password.rs` **[tree]** |
| Authz publish lock reduction (PERF-04) | Implemented, not fully verified | source/compile only |
| Task-discussion batching (PERF-18), availability memoisation (PERF-21) | Implemented, not fully verified | frontend lint/typecheck; client batches of 200 **[tree]**; server-side id cap not confirmed |
| Shared Rust outbox leases | Implemented, **verified** | session lock 6/6 and auth-svc PG 146/146 (2026-12-04); `OutboxWorker` live-process injection (two replicas ordered; abort → leases recover in ~30 s) |
| Python lease pollers | Implemented, **verified** (ninth pass, 2026-12-04) | all five Python pollers release their claim on cancellation, bound the producer stop and **renew their lease** during a publish; shared PG tests 53; live frozen-broker runs for billing, sticky, integrations and auth (lease ≈29 s left at t=40 s, SIGTERM exit ≈10 s, 0 leases, 600/600, 1 expected duplicate each, order intact) and the 50 s run on task-svc; suites green 2026-12-05 (Section 4.2) |
| Go notification lease | Implemented, **verified** at PG level | `internal/outbox` 5/5 (cancellation, two-replica ordering ×200 events, metrics scrape, renewal while blocked, stale-worker renewal); package suite 5 ok (2026-12-05) |
| Go messaging outbox; Rust auth/integrations/sticky outboxes | Implemented as committed-lease/fenced in later passes (the 12-02 matrix still listed them Not implemented). Rust auth: Verified on PG (126/126, 2026-12-05); sticky 1/1 and integrations 33 on PG (2026-12-05); Go messaging: full suite 24 packages ok (2026-12-05). Rust messaging-svc `outbox_poller.rs` has no per-key live-lease skip (**Unverified**, OUTBOX §8) | See OUTBOX doc |
| Worker metrics | **Verified for outbox workers** | live scrapes of the real pollers: Python task-svc, Go messaging-svc and notification-svc, Rust `OutboxWorker` (billing-svc PG test); other worker kinds uninstrumented by design (see OBSERVABILITY-ALERTS) |
| Failure injection | **Verified** for the Phase 6 criteria (ninth pass) | Section 3.5; gaps listed in Section 3.1 P1-3 |
| WS gateway stability and load 100/500/1000 | Verified (local limits) | |
| Frontend app suite | Verified | 2755/0, tsc clean (2026-12-05); telemetry queue follows the owner-approved contract |
| Desktop suite / builds | Verified | 12-02 numbers |
| OAuth integrations | Blocked | no credentials |
| Staging security / media / webhook / firewall / digests | Blocked | no authorised access |
| Production performance and capacity | Blocked / Unknown | no telemetry |
| Deployed fleet composition | Unknown | no `docker ps`/digest evidence |
| Rust recurring deadlines (FUNC-03) | Not implemented (501 until IANA resolver + D-T1 decision) | task-svc stays legacy |
| Rust AEIV subscription receiver rules (the donation part of FUNC-01 was removed 2026-12-05) | Not implemented in Rust | auth/billing stay legacy |

## 7. Remaining technical debt and unresolved remediation

Detailed evidence (file:line, root cause, fix design) is in [TECHNICAL_AUDIT_AND_REMEDIATION.md](./TECHNICAL_AUDIT_AND_REMEDIATION.md). Counts: 41 original findings (24 PERF, 9 FUNC, 4 SEC, 4 CLEAN). Dispositions below follow the 2026-12-02 remediation and verification reports, not the stale 2026-12-04 "technical debt remaining" list, which still showed already-fixed items as open. Complexity/regression-risk (S/M/L, L/M/H) from the audit.

### 7.1 Functional, security and cleanup findings

| ID | Finding | Current disposition | What closes it |
|---|---|---|---|
| FUNC-01 | Rust auth/billing implemented the retired AEIV hosted donation design; the modern Razorpay donation state machine existed only in Python (L/H) | **Closed 2026-12-05 by removal of the donation feature** (Rust and Python donation code deleted). The Rust AEIV subscription receiver still lacks the Python payment-evidence/lifecycle rules, so Rust auth/billing stay approved legacy exceptions | Port the subscription rules, if ever wanted, with mocked-AEIV differential tests |
| FUNC-02 | Rust always exposed the direct Razorpay webhook | Fixed in source (flag + fail-closed secret + 404 when disabled); staging readiness verification Blocked | Flag-on/off contract tests against Python vectors; staging |
| FUNC-03 | Rust task-svc timed recurring deadlines return 501 (`create.rs:16-21`, `deferred.rs:667-672`, D-T1) | **Open** (partially fixed: no UTC substitution, 501 kept) | Choose/validate IANA timezone implementation; scheduler PG tests; multi-timezone differential |
| FUNC-04 | Refresh rejection omitted `reason` | Fixed and Verified | — |
| FUNC-05 | Refresh-token reuse race (Rust burst: 3 successes of 8) | Fixed; focused PG Verified; full 8-way both-implementation burst not re-run | Differential 8-way burst + family-state assertions. Design: [AUTH_AUTHZ_REMEDIATION_PLAN.md](./AUTH_AUTHZ_REMEDIATION_PLAN.md) |
| FUNC-06 | Rollback could leave a mixed Rust/legacy fleet (rate-limiter models incompatible, up to 2x allowance) | Fixed (drain before restore); staging simulation not run | Staged rollout/rollback with rate-limit counters |
| FUNC-07 | Three migrations inlined RLS policies (`0032_invite_batches`, messaging `0046_ext_mail`, `0047_ext_mail_hardening`) | Fixed and Verified (`apply_org_isolation()`); fresh-DB cross-tenant test not run. **Hazard resolved 2026-12-04 (fifth pass):** the in-place edit of 0046/0047 was reverted to the committed bytes and the remediation moved to new `0051_ext_mail_org_isolation_helper.sql` (idempotent `apply_org_isolation()` calls); `check:migrations` passes with two explicit checker entries; upgrade of an already-migrated database verified 2026-12-04 (sixth pass) | Fresh-DB RLS cross-schema test |
| FUNC-08 | CI path filter omitted rust-first self-test | Fixed and Verified | — |
| FUNC-09 | Duplicate migration numbers (messaging 0014/0022/0029/0034; task 003/014) | **Not reproducible as a defect; retained.** Runners use filename+checksum ledgers and lexical order; renaming applied migrations would re-run and strand them. `scripts/check-migrations.mjs` enforces a closed grandfather list and rejects new collisions | Fresh vs existing DB comparison (Blocked) |
| SEC-01 | Messaging media/attachment/recording routes bypass Coraza (`infra/caddy/Caddyfile.internal` ~l.144-167) for large bodies and HMAC query strings | **Requires production verification.** Handler code has auth, ownership, MIME and size controls but edge-to-service negative tests not run. Do not reorder the WAF | Authorised oversized/wrong-MIME/unauthenticated/cross-tenant requests |
| SEC-02 | Postgres published on `0.0.0.0:5432`, protected only by the `infra/host/db-allowlist.sh` DOCKER-USER rule | **Requires production verification**; no infra change made | Inspect `iptables -S DOCKER-USER`; external scan; prefer private-interface bind |
| SEC-03 | `DEPLOY_ALLOW_DIRTY=1` could deploy unreviewed tree | Fixed in source (requires integrity-checked manifest + SHA-256); no deploy attempted | Dirty-tree and reviewed-digest dry runs on a release host |
| SEC-04 | Redis password-only (no TLS) on private network; ws-gateway private-CA verification blocker | **Accepted residual risk (P3)** | Confirm no published Redis port; managed TLS Redis with public CA or private-CA support in ws-gateway |
| CLEAN-01 | Obsolete artifacts | Removed 2026-12-04 (Section 8) | — |
| CLEAN-02 | (Rust AEIV donation code removed 2026-12-05); stale migration docs; duplicated assets/fixtures; complex functions | **Open** (owner decisions, Section 8.3) | |
| CLEAN-03 | Must-retain items | Fixed and Verified (retained) | — |
| CLEAN-04 | Dependency hygiene | Partially fixed | Section 8.3 |

### 7.2 Performance findings (all open unless noted; numbers in the performance doc)

Original disposition (2026-12-02): "not fixed — need measurement and larger designs"; PERF-01 partially fixed. Later passes implemented some items (Section 6). First step is measurement and fleet verification, not a rewrite.

| ID | Sev | Finding | Status |
|---|---|---|---|
| PERF-01 | P1 | Two deploy paths can run different implementations | Partially fixed (release manifests, state/digest rollback); live fleet verification Unknown |
| PERF-02 | P1 | DB tx / advisory locks / `FOR UPDATE` held across Kafka publish (`bliss-outbox-worker`, auth/integrations/sticky/messaging pollers) | Addressed by committed leases + fencing + renewal (Section 6); live crash/frozen-broker/OS-kill evidence now exists for the Python, Go and Rust pollers (Section 3.5; 2026-12-04, local isolated stack, uncommitted source, not deployed); legacy transaction-across-publish may remain in paths not re-checked (earliest matrix). See OUTBOX doc |
| PERF-03 | P1 | Kafka metadata fetch blocking async; one ack per record | Addressed (metadata via `spawn_blocking`, partition-concurrent publish; Rust throughput 3.29x historical) |
| PERF-04 | P1 | auth authz-publish mutex across `scan()` + `publish()` | Implemented, not fully verified |
| PERF-05 | P1 | Argon2 bursts exhaust blocking threads | Implemented (semaphore); load unmeasured |
| PERF-06 | P1 | FX no single-flight; tx held across `compute_quote()` | Open |
| PERF-07 | P2 | `RearmOnReject` authz fail-fast keeps 503ing after Redis recovery (`bliss-authz`) | Open (default policy constant `ProbeAfterWindow` exists; per-service use not re-checked) |
| PERF-08 | P2 | JWKS state mutex across network fetch | Open |
| PERF-09 | P2 | Redis reconnect mutex across 250 ms connect | Open |
| PERF-10 | P2 | task-svc messaging HTTP (5 s) inside DB tx | Open |
| PERF-11 | P2 | notification push queue 2048 / 4 workers with `try_send` drops; token mutex across OAuth | Open |
| PERF-12 | P2 | ws-gateway global hub mutex + per-connection payload copy | Open |
| PERF-13 | P2 | up to ~1500 sequential statements for 500-assignee add | Open (set-based writes implemented later, compile/Go-check verified only, no PG benchmark) |
| PERF-14 | P2 | audit batch holds tx/org lock across ~400-500 statements | Open |
| PERF-15 | P2 | one roles query per membership | Open |
| PERF-16 | P2 | rate limiter 1-3 Redis commands/request; TTL-less key crash window; Rust/Python models incompatible | Open |
| PERF-17 | P2 | whole-keyspace `SCAN orgsusp:*` every 1-2 s | Open |
| PERF-18 | P2 | task-discussion URL up to ~74 KB; wide refetch | Client batching in place; server cap and refetch invalidation Unknown |
| PERF-19 | P2 | WS replay causes whole-array cache rewrites outside invalidation coalescer | Open |
| PERF-20 | P2 | mobile hooks return new arrays each render | Open — **out of scope** (mobile excluded) |
| PERF-21 | P2 | `useAvailability` recomputes maps/sets each render | Implemented (memoised), not fully verified |
| PERF-22 | P2 | Single-host SPOFs (Postgres, Redis, one Kafka, one ws-gateway); `memory.low` reservations, no limits; pool budget 68/replica set | Open; needs capacity tests |
| PERF-23 | P3 | Go services lack `statement_timeout` (Rust uses 30 s) | Open |
| PERF-24 | P3 | bounded N+1s, meeting-limit stampede, small blocking fs per poll | Open |

Dominant causes (not "Rust is slow"): two deploy paths; synchronous coupling across DB/lock/network; Kafka publish blocking; frontend cache amplification. No Rust-vs-Go/Python latency comparison exists.

### 7.3 Other debt

| Item | Status |
|---|---|
| Dependency hygiene: `cargo deny` 23 warnings (duplicate versions), `ttf-parser` RUSTSEC-2026-0192 | Open, low |
| `npm audit` cannot run on host (alias comparator; ENV-NPM) | Open |
| Complexity hot spots (cyclomatic): `services/auth-svc/app/admin/routes.py` `overview` 52, `task-svc/app/routes/tasks_analytics.py` `workspace_overview` 45, `telemetry-svc/app/routes/analytics_dto.py` 43, `billing-svc/app/donation_events.py` 39 (since removed), `task-svc/app/schedule_worker.py` 33, `billing-svc/app/donation_service.py` 31/26 (since removed) | Refactor only under test coverage |
| Four custom outbox paths vs shared protocol; duplicate outbox helper logic | Consolidate only after protocol migration and rollback gates |
| Stale migration/deploy docs said auth/billing/task/notification are Rust defaults; actual defaults are six (Section 9) | Doc alignment pending fleet verification (this document's Section 9 is current) |
| Messaging/notification PG baseline failures and two app telemetry failures | **Closed 2026-12-05** (Section 3.5); only the confirmatory run remains |
| `crates/bliss-db` session-lock tests formerly interfered across parallel tests | Fixed 2026-12-05 (database-scoped queries) |
| Per-service `services/shared/**` copies, duplicated fonts/fixtures/`kafkacarrier.go` | Retained (Dockerfiles install local paths); policy undecided |

## 8. Code-cleanup outcomes (2026-12-04)

### 8.1 Removed (uncommitted deletions in the working tree **[tree: all eight confirmed absent]**)

| Removed | Why / classification | Anything still referencing it? |
|---|---|---|
| `Bliss-Work/.npmrc` (0-byte tracked) | Safe: no manifest/script/CI reference | No |
| `docker-compose.prod.yml.bak.20261113053126` (~85 KB) | Historical backup; not in any runbook/CI/rollback | `docs/architecture/rust-target/README.md` l.88 mentions it as pre-existing state (prose only) **[tree]** |
| `infra/caddy/Caddyfile.waf.bak.20261113053126` (~29 KB) | Historical backup | Same prose mention |
| `loadtest/k6/tokens.json` (0-byte) | k6 scripts use `/tokens.json` via mount or `LT_TOKENS` (`websockets.js:27`, `ws-step.sh`, `mint-tokens.sh`); exact path never referenced | No. (`loadtest/tokens.json` stays gitignored) |
| `loadtest/results_prodlimits/rate-1000.json`, `rate-1200.json`, `rate-1500.json` | Orphaned results; no script/doc/CI reference; not gitignored | No references; the now-empty directory remains **[tree]** |
| `services/auth-svc/app/billing/donation.py` (767 B) | Retired AEIV hand-over module; only remembered `LEGACY_EVENT_TYPES`; no importer | `docs/operations/BLISSWORK_DONATION_AUTHSVC_NOTES.md` still mentions `LEGACY_EVENT_TYPES` (doc only) **[tree: sole hit]** |

Verification was static (`git grep`/ripgrep for imports and references, route/DI checks). No post-removal build or test run is recorded; the "1344 passed" figure in the cleanup report is the 2026-11-30 baseline. No services were restarted, nothing deployed, no schema changed. Historical `billing_events` `donation.*` rows and `billing_handover_tokens` rows of purpose `donation` (migration 0036) are history and left untouched.

### 8.2 Deliberately retained (must retain unless an architectural change is approved)

410 donation compatibility shim `services/auth-svc/app/routes/billing_donation.py` (since deleted with the donation feature, 2026-12-05); dynamic frontend routes `packages/app/src/App.tsx` ~l.72-96; Rust `#[path]`/cfg-gated tests (`rust-services/auth-svc/tests/postgres.rs`, `messaging-svc/tests/meeting_pg.rs`); config-driven deploy artifacts (`Makefile` Rust defaults, `scripts/ci/check-rust-first.sh`, `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt`, `docker-compose.rust.d/*.yml`); `apps/desktop/build/**` (gitignore exception); `apps/mobile/ios_backup/**` and the Android debug keystore; `loadtest/pprof_profiles/**` (genuine ws-gateway baselines, largest tracked file ~5.3 MB); migration evidence under `docs/migration/rust/evidence/` and `analysis/` (incl. the hand-edited corrupt `Cargo.lock` evidence and `AUDIT_SOURCE_MANIFEST.sha256`); per-service `services/shared/**` copies; duplicate dev requirements/test helpers; OAuth credential-dependent code paths; migration history/checksums; RLS, authz, retry, dead-letter and consumer-dedup logic; durable email relay and WebSocket delivery protocols (not automatically outboxes).

### 8.3 Candidates still open

| Candidate | Condition |
|---|---|
| Rust AEIV hosted donation code (`rust-services/auth-svc/src/donation.rs`, `routes/billing.rs`) | **Removed 2026-12-05** |
| `donation_hints.py` duplication of `billing-svc/app/donation_contract.py` | **Stale:** `donation_hints.py` is no longer in `services/auth-svc/app/billing/` **[tree]**; the former test reference was rewritten 2026-12-05 (the file now tests that `donation.*` events are recorded as `stale`) |
| Overlapping donation working papers in `docs/operations/` | Superseded: consolidated, then archived as history under `docs/billing/DONATION/` when the feature was removed |
| `bliss-crypto` `decrypt_batch_cached` (`crates/bliss-crypto/src/cryptor.rs`) | No production caller found (tests/docs/error text only); low impact, safe after verification |
| Duplicated fonts/fixtures/`kafkacarrier.go` across ports | Shared-asset policy decision |
| `worker.go.bak2` leftover | Section 2.1 |
| Superseded legacy outbox implementations; duplicate outbox helpers | After replacements are deployed, fenced and rollback-compatible |
| Complexity refactors | Under test coverage only |

Cleanup order (guardrails: do not delete on missing direct imports alone; preserve exceptions, OAuth paths, migrations, RLS, retries, dead-letter; run the affected regression matrix after each batch): confirmed-unused/generated artifacts → duplicate outbox implementations (after protocol migration + rollback gates) → legacy compatibility (after fleet verification and owner approval) → dependency/config (no lockfile or security-gate bypass) → complexity in tested paths → documentation alignment. Only step 1 is conditionally ready. No unused crate, TS module or endpoint was proven in the audit (most scanner hits were false positives: type-only imports, dynamic routes); 32 duplicate blob groups, 29 of them empty `__init__.py`.

## 9. Deployment path matrix

Selection rules **[tree: Makefile]**:

- Host-build `make prod-deploy` defaults to Rust for `RUST_DEFAULT_SERVICES := doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker` (Makefile ~l.461). `RUST_SERVICES="a b"` selects explicitly (order = rollout order); `RUST_SERVICES=none` means all Go/Python; `.deploy/rust-disabled` pins services to legacy persistently.
- Registry/preloaded release deploys force legacy images (`DEPLOY_RUST_SERVICES` is empty when `REGISTRY` or `PRELOADED` is set); release manifests and image digests are authoritative there (`scripts/ci/deploy-release.sh`).
- `.deploy/rust-active` records the last successful host-build Rust set and controls Compose overlays (`docker-compose.rust.d/<svc>.yml`) on later `make prod` runs. Its current content on this host is the six defaults **[tree]**; that file does not certify what is running.
- `docker-compose.prod.yml` uses `${IMAGE_TAG}`; the release path supplies digest overrides via generated release Compose config.
- Rollback now stops (drains) configured Rust/legacy-sensitive services before restoring the legacy Compose state (`rust_drain`).
- `scripts/ci/check-rust-first.sh` fails CI for a service that is neither a Rust default (with an overlay) nor listed in `RUST_APPROVED_EXCEPTIONS.txt`, and fails any exception past its review-by date (all current ones: 2026-12-31).

| Service | Rust impl | Legacy impl | Host-build default | Registry/preloaded | Approved-exception reason (review by 2026-12-31) | Deployed version |
|---|---|---|---|---|---|---|
| doc-converter | `rust-services/doc-converter` | `services/doc-converter` | Rust | Legacy | — | Unknown |
| integrations-svc | yes | `services/integrations-svc` | Rust | Legacy | — | Unknown |
| telemetry-svc | yes | `services/telemetry-svc` | Rust | Legacy | — | Unknown |
| sticky-svc | yes | `services/sticky-svc` | Rust | Legacy | — | Unknown |
| sticky-relay | yes | `services/sticky-relay` | Rust | Legacy | — | Unknown |
| email-worker | yes | `services/email-worker` | Rust | Legacy | — | Unknown |
| auth-svc | yes | `services/auth-svc` (Python) | Legacy exception | Legacy | AEIV signed-event receiver with payment-evidence/lifecycle/deletion rules only in Python; the donation flow no longer exists in either language | Unknown |
| billing-svc | yes | `services/billing-svc` (Python) | Legacy exception | Legacy | credit purchases and the shared Razorpay client only; donations were removed 2026-12-05 (historical tables kept) | Unknown |
| task-svc | yes | `services/task-svc` (Python) | Legacy exception | Legacy | No clean differential run; port not parity validated; opt-in via `RUST_SERVICES` | Unknown |
| notification-svc | yes | `services/notification-svc` (Go) | Legacy exception | Legacy | No clean differential run; opt-in via `RUST_SERVICES` | Unknown |
| messaging-svc | yes | `services/messaging-svc` (Go) | Legacy exception | Legacy | Rust build refuses `EXTMAIL_ENABLED=true`, which prod sets; external-mail port in progress | Unknown |
| ws-gateway | yes | `services/ws-gateway` (Go singleton) | Legacy exception | Legacy | Singleton with live sockets; new command compiled but not run in a container; opt-in | Unknown |
| graph-gw | `rust-services/graph-gw` (no Rust image yet) | `services/graph-gw` (Node) | Legacy exception | Legacy | Owner decision 2026-11-27: migrate with async-graphql; port in progress | Unknown |

Source facts: 13 application services = 6 Rust defaults + 7 approved exceptions (CI check output). Rust health-check overlays are not completed migrations. The source makes the two paths deterministic for a given invocation, but the live fleet cannot be certified from source: before any performance comparison or mixed-fleet conclusion, record each running image digest and the `.deploy/rust-active` state (**Unknown** until done; no `docker ps`, registry or deployment host was accessed). Rate-limiter models differ between Python and Rust, so a mixed fleet can allow up to double the intended rate.

## 10. Significant technical changes (explain current behaviour or unresolved risk)

| Date | Change |
|---|---|
| 2026-11-27/28 | Hypervisor powered the prod VM off twice after parallel Rust work; `cargo.sh` memory guard (12 GiB `MemAvailable`) now blocks heavy runs |
| 2026-11-30 | Read-only audit: 41 findings, no P0; baseline Rust tests 1427 pass; frontend/Go/Python blocked by toolchains |
| 2026-12-02 | Refresh rejection always includes `reason` (Rust and Python) |
| 2026-12-02 | Migration `0039_refresh_replay_grant.sql`: nullable `refresh_tokens.replay_granted_at` claimed under the presented-token row lock in Python and Rust (stale-token replay allows at most one ordinary rotation plus one grace sibling; later replay revokes the family) |
| 2026-12-02 | Rust billing: `RAZORPAY_DIRECT_WEBHOOK_ENABLED` flag (default off; secret required only when on; 404 when off), matching Python |
| 2026-12-02 | RLS: `0032_invite_batches`, `0046_ext_mail`, `0047_ext_mail_hardening` call schema-qualified `apply_org_isolation()` instead of inline policies; migration checksum registry updated |
| 2026-12-02 | `make prod-rollback` drains configured Rust services before restoring legacy state; `DEPLOY_ALLOW_DIRTY=1` requires an integrity-checked release manifest + SHA-256 |
| 2026-12-02 | `rust-services.yml` path filters include `check-rust-first.test.sh` (push and PR) |
| 2026-12-02 | npm alias fix: `deepmerge` made a direct root dependency, invalid `overrides` entry removed, lockfile gains `@electron-internal/extract-zip` entry; desktop `test` script bootstraps Electron (`node node_modules/electron/install.js`); root ESLint ignores `apps/mobile/**` |
| 2026-12-02 | Test fixes only: `_refresh_rejected` defaults `reason` to `code`; task edge-contract test accepts origin-relative `/api/tasks`; Settings contact row before Theme; desktop test handler view; three Rust test-only clippy lints + rustfmt of two PG test files; test-only Redis `SETUID`/`SETGID` capability add |
| 2026-12-03 | Outbox publish leases with owner fencing across stacks (migrations `0040`/`0013`/`0023`/`0050`/`021`, shared code); per-key order guard (claim skips keys with a live foreign lease) and Go workers release leases on cancellation — all **uncommitted** |
| 2026-12-03 | `--dns-search=.` in `cargo.sh` on internal networks (fixes `auth-test` resolution) |
| 2026-12-03 | Offline task-svc wheelhouse; `docker-compose.ws-load.yml` isolated load stack (now the `ws-load` profile of `docker-compose.yml`) |
| 2026-12-04 | Rust whole-cycle session advisory lock restored in outbox workers; Python concurrent publisher kept opt-in |
| 2026-12-04 | Cleanup: eight obsolete files removed (Section 8) |
| 2026-12-04 | `MemberAnalyticsCharts.tsx` parse/type/render blockers fixed narrowly; two telemetry test failures left to owners |
| 2026-12-04 | Outbox lease hardening (fifth to ninth pass, uncommitted): release-on-cancel in Rust, Go and all five Python pollers; **owner-fenced lease renewal** every 10 s (a third of the 30 s lease; own short statement/transaction; stops on claim loss and after 300 s) in Python, Rust and Go; claim-only advisory lock in the Go services; messaging `0046`/`0047` restored to HEAD bytes + new `0051_ext_mail_org_isolation_helper.sql` |
| 2026-12-05 | Criterion-10 remediation: test-harness/fixture fixes in messaging-svc and notification-svc (no production code), `services/auth-svc/tests/__init__.py`, stale task-svc migration-order assertion, `telemetryQueue.ts` accounting contract (+9 tests, `afterEach` cleanup order), `session_lock.rs` database scoping |

## Related documentation

- [TECHNICAL_AUDIT_AND_REMEDIATION.md](./TECHNICAL_AUDIT_AND_REMEDIATION.md), [performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md](./performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md), [architecture/OUTBOX_AND_EVENT_PUBLISHING.md](./architecture/OUTBOX_AND_EVENT_PUBLISHING.md), [migration/rust/MIGRATION_STATUS.md](./migration/rust/MIGRATION_STATUS.md), [PERFORMANCE_REMEDIATION_STATUS.md](./PERFORMANCE_REMEDIATION_STATUS.md), [DEPLOY.md](./DEPLOY.md).
- Merged into this document (no links): BLISSWORK_AUTONOMOUS_{BLOCKERS,DECISION_LOG,EXECUTION_STATE,PROGRAMME_ROADMAP,VERIFICATION_MATRIX}, BLISSWORK_BLOCKER_RESOLUTION, BUG_AND_SECURITY_AUDIT, CI_ALIGNMENT, CI_VERIFICATION, CODE_CLEANUP_{FINAL_REPORT,READINESS,REPORT}, COMPLETE_CODEBASE_AUDIT (status/inventory parts), DEPLOYMENT_PATH_MATRIX, ENVIRONMENT_{BLOCKERS,READINESS}, FINAL_ENGINEERING_ASSESSMENT, FULL_REGRESSION_REPORT, INTEGRATION_READINESS, MASTER_CODE_CLEANUP_{BACKLOG,ROADMAP}, NEXT_PHASE_READINESS, POST_REMEDIATION_VERIFICATION, REMEDIATION_{REPORT,TEST_RESULTS,UNRESOLVED,VERIFICATION_MATRIX}, REMOVED_CODE_INVENTORY, TECHNICAL_DEBT_REMAINING, TOOLCHAIN_RESTORATION, VERIFICATION_{BLOCKERS,MATRIX}. The Phase 6B final-completion, failure-injection, worker-metrics, WebSocket-load, gateway-stability and offline-PyPI reports and the autonomous blocker/decision/state/roadmap/verification-matrix files (2026-12-03 to 2026-12-05) are merged into Sections 1-6 and 10 here, [architecture/OUTBOX_AND_EVENT_PUBLISHING.md](./architecture/OUTBOX_AND_EVENT_PUBLISHING.md) §6, [performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md](./performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md) §3.6 and [OBSERVABILITY-ALERTS.md](./OBSERVABILITY-ALERTS.md) (worker metrics). Tenth to thirteenth-pass summaries that were appended here are folded into Section 3.5.
