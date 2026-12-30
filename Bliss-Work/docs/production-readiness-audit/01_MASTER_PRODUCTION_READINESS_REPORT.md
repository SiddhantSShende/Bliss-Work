# 01 — Master Production Readiness Report

**Audience:** engineering leads, operators and security reviewers deciding whether and how to release BlissWork. **Purpose:** the audit verdict, the 14 P1 findings, the production release checklist (§ Production release checklist) and the dependency-ordered remediation roadmap (§ Remediation roadmap).

> **Point-in-time record (audit 2026-12-05, remediation 2026-12-07).** Statements about production, the tree and the remediation patch describe those dates. Consolidated 2026-12-30: the former docs 10 and 11 were folded into this report. Location note (2026-12-30): the remediation patch and validation logs now live in `~/archive/projects/` (see doc 13); host artifacts named here such as `scripts/ops/install-host-timers.sh`, `scripts/ops/preflight-donation-rows.sh`, `scripts/ops/check-backup-freshness.sh`, `docker-compose.kafka-sasl.yml`, `sasl-bootstrap.sh` and `docs/operations/HOST_RUNBOOK_AUDIT_2026-12.md` exist **only inside that patch**, not in the working tree (checked 2026-12-30). Several later source changes (billing-svc decommission, compose consolidation) postdate this audit; the current state of each subject is in its owning document under `docs/`.

_Audit 2026-12-05 → remediation 2026-12-07 · audited commit `56f4525a` · remediation base `aa98ba6f` · static inspection + read-only host inspection; **nothing was compiled, run or deployed**._

## Final recommendation

# **1. NOT READY FOR PRODUCTION**

No P0 was found: there is no confirmed unauthenticated path to the data, no confirmed cross-organisation read/write, and the authentication core is sound. The recommendation is nevertheless *not ready* because production **cannot recover from data loss** (no database backups, no WAL archive), **cannot alert anyone** (no monitoring stack runs), and **deploys by pushing to the production branch, compiling on the production host, with no pre-migration backup** — and that mechanism already failed once during this audit (see *Incident* below). Every one of these is an operational control that source edits alone cannot supply; they need host actions listed in the runbook and re-verification afterwards.

## Findings

**196 findings** from 12 investigators and 2 independent reviewers (plus reviewer-found defects in the remediation edits and cleanup items, tracked separately in doc 13).

| Severity | Count | Resolved in source | Mitigated | Prepared (host step) | Partial | Needs decision | No action |
|---|---|---|---|---|---|---|---|
| P0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| P1 | 14 | 4 | 4 | 6 | 0 | 0 | 0 |
| P2 | 68 | 27 | 8 | 11 | 11 | 9 | 2 |
| P3 | 100 | 47 | 7 | 4 | 26 | 16 | 0 |
| INFO | 14 | 4 | 0 | 0 | 6 | 1 | 3 |
| **Total** | **196** | 82 | 19 | 21 | 43 | 26 | 5 |

*"Resolved in source" means the defect is removed in the remediation patch (docs 13) — it is **not applied to the live checkout, not built, not tested, not deployed**. Until those three things happen the production posture is unchanged.*

## Incident during the audit (OBS-01)

At 2026-12-05 07:21 UTC the deploy of `56f4525a` (the audited tree) failed its health gate and was auto-rolled back (`git reset --hard 3d28c0ce`, images restored). Root cause: billing migration 0014 refuses to run while `support_donations` holds rows, and production holds 2 never-archived pending rows — exactly finding **PY-01/DB-02**, raised by static analysis before the deploy. The rollback left `authdb` migrated to 0043 under old images (validating **OPS-04**: rollback does not revert schema). `origin/Prod-Sid` still points at `56f4525a`, so a push or `make prod-deploy` repeats the failure until a fix (`aa98ba6f`, local) is pushed. The audited and remediated code therefore corresponds to a commit that is **not running in production**; production runs the 2026-11-25 build `3d28c0ce`.

## Posture by area

| Area | Posture | Basis |
|---|---|---|
| Security | **Moderate** — no P0; sound core, weak blast-radius controls | JWT/refresh/RLS/webhooks/XSS verified OK. Open: every container held every secret (SEC-A-01/B-03/ARCH-01), plaintext unauthenticated Kafka driving destructive consumers (SEC-A-02), Postgres published on all interfaces (OPS-07), CAPTCHA bypass (SEC-A-04), client-IP rate-limit collapse (SEC-A-03/B-04), one intra-org authorization P1 (TEN-01). |
| Data integrity | **Weak (recoverability)** | No backups/PITR/retention jobs installed (OPS-01, DB-01, DB-03); fail-closed donation migration blocked a deploy; RLS fail-closed with FORCE on all tenant tables except billing (no exploit found). |
| Reliability | **Moderate** | Healthy, 2-replica services; singleton ws-gateway; auth-svc/Redis are hidden SPOFs (ARCH-03/04); outbox/consumer semantics mostly sound; no alerting to notice failures (OPS-02). |
| Performance / scalability | **Not measured** | Static risks only (no benchmark run). Connection budget fine (~200–220 of 1000). WS caps unlimited; unbounded list queries; Python schedule worker held locks across HTTP. |
| Architecture | **Acceptable, with coupling debt** | Acyclic HTTP graph; hand-duplicated event contracts across 4 languages; 2 dropped/missing events (ARCH-05/06); Rust port partial and untested in CI. |
| Testing | **Weak** | ~480 Go DB tests silently skip, one CI job runs zero tests, one never goes green, no coverage thresholds, Rust not gated (TEST-01…09). No suite was run in this audit. |
| Deployment | **Unsafe** | Push-triggered deploy builds on the prod VM (hypervisor has powered it off twice), deploys branch tip not the tested SHA, no pre-migration backup, rollback does not revert schema, desktop installers auto-publish unsigned (OPS-03…06, APP-01…03). |
| Operations | **Weak** | No Prometheus/Alertmanager/Grafana/Loki running; 66 GB Rust build cache on the prod disk; env files mode 0664; no log rotation on stateful containers. |

## P1 findings (all 14) and their state after remediation

| ID | Title | State | What remains |
|---|---|---|---|
| ARCH-01 | Every container receives every secret (single shared env_file), including internet-facing graph-gw a | RESOLVED-SRC | See SEC-A-01: internet-facing graph-gw and ws-gateway no longer get every secret (graph-gw none; ws-gateway only own tokens/Redis). Rust overlays inherit the same lists;  |
| ARCH-02 | None of the BlissWork maintenance / backup / data-lifecycle timers are installed on the production h | PREPARED | All maintenance, backup, purge and lifecycle timers are covered by one installer with dry-run default, rendered host-agnostic units and a runbook of every human step. Not |
| DB-01 | No scheduled backups exist on the production host and there is no PITR; RPO is "unbounded" | PREPARED | Backup + restore-test + freshness timers, off-host copy and signed manifests prepared via the installer; no PITR/WAL archiving (RPO = backup interval). Nothing installed  |
| OPS-01 | Production has no database backups, no WAL archiving, and none of the retention/maintenance timers a | PREPARED | Same as DB-01/SEC-B-01: timers, backup, restore-test, freshness and off-host copy prepared in one installer; a human must run it (runbook steps 1-3). Nothing installed. |
| OPS-02 | The observability/alerting stack is not running in production; no alert can reach anyone | PREPARED | Observability services behind profile 'observability' (--profile observability); node-exporter added; HostDiskFillingUp uses real node_filesystem_* metrics with a promtoo |
| OPS-03 | Push-triggered auto-deploy compiles every image on the production VM with no resource guard | MITIGATED | Resource guard before any build on the production host (RAM/PSI/load/disk), wired into prod-deploy; static-tested only (DEPLOY_LIB bash -n). Compiling on prod is still po |
| OPS-04 | The next auto-deploy applies a flagged backward-incompatible migration; the backcompat gate is skipp | MITIGATED | Backcompat gate now runs in the deploy path against the DEPLOYED commit (last-deployed-sha), also on push in CI; verified pre-migration backup is mandatory; rollback prin |
| OPS-05 | Signed desktop release is published to the live auto-update feed on every push, with no CI gate | MITIGATED | Desktop publish requires CI success for the commit (gate job) and the desktop-release environment; approval needs reviewers configured by a human. Auto-publish on push st |
| PY-01 | Deploying HEAD runs fail-closed donation-drop migrations in billing-svc and auth-svc; prod data stat | MITIGATED | Migrations stay fail-closed. New read-only preflight (scripts/ops/preflight-donation-rows.sh) blocks prod-deploy when donation rows exist or the count cannot be determine |
| SEC-A-01 | One merged .env.prod hands every internal token, DB credential and KEK secret to every service conta | RESOLVED-SRC | env_file removed everywhere; each service lists its own vars (x-env-* groups). graph-gw gets no secrets, ws-gateway only its tokens, *_DB_PASSWORD only postgres. Config r |
| SEC-A-02 | Kafka is PLAINTEXT with no auth/ACL and consumers act on unsigned events (forgeable `org.deleted`) | PREPARED | Opt-in docker-compose.kafka-sasl.yml (SASL/SCRAM, per-service principals, deny-by-default authorizer) + sasl-bootstrap.sh (users, ACLs; only auth-svc writes auth.events)  |
| SEC-B-01 | Scheduled backup, retention, purge and secret-redaction timers are not installed on the production h | PREPARED | One idempotent installer (dry-run default) renders host-agnostic backup/retention/purge/redaction/freshness units and enables them; nothing installed. Host steps listed i |
| TEN-01 | Any org member can add themselves (or anyone) to a locked/private project channel via POST /tasks | RESOLVED-SRC | task-svc requires project-channel membership (org_admin only for immediate tasks) before using an EXISTING project (legacy+derived+by-name); messaging internal add-member |
| TEST-01 | ~480 Go tests for prod services (messaging-svc, notification-svc) need a Postgres URL that no pipeli | RESOLVED-SRC | New test-go-pg job runs messaging-svc and notification-svc against real Postgres 17 (NOSUPERUSER NOBYPASSRLS role, fresh DB per package) and fails on any missing-DB skip. |

## Major production blockers (consolidated)

1. **No recoverability** — install backup + restore-test + retention timers, take and *restore-test* a first backup, confirm/enable hypervisor snapshots (OPS-01, DB-01, DB-03, SEC-B-01, ARCH-02). Artifacts prepared: `scripts/ops/install-host-timers.sh`, runbook.
2. **No alerting** — enable the observability profile and choose an alert receiver (OPS-02). Prepared, not running.
3. **Unsafe deploy path** — build off-host or behind the memory guard; deploy the CI-verified SHA; pre-migration backup; do not recreate stateful containers during app rollouts (OPS-03/04/06/11). Source changes made; first deploy deliberately stops until host prerequisites exist.
4. **Secret blast radius and plaintext Kafka** — per-service environments (source-only, needs a staged compose recreate), Kafka SASL/ACL overlay (opt-in, never run against a broker) (SEC-A-01/02).
5. **Billing migration/donation rows** — owner decision on archiving the 2 donation rows; `aa98ba6f` defers 0014 safely (PY-01/DB-02).
6. **CI that does not gate** — wire Postgres-backed Go tests, fix the zero-test job, make the Python leg runnable, gate Rust (TEST-01…09). New jobs have never run on a runner.
7. **Intra-org authorization hole TEN-01** — fixed in source in task-svc and messaging; Rust task-svc/auth-svc do **not** carry the fix and are guarded off.

## Blocked / unverified checks (these are NOT passing)

| Check | Why blocked |
|---|---|
| Hypervisor snapshots / external backups | no access; decides whether OPS-01 is P0 |
| `/var/backups/blisswork` contents, root crontab, iptables/ufw, DOCKER-USER | root-only |
| Upstream firewall in front of 5432 | outside the host |
| Production DB contents (row counts, ledger drift, audit_log ownership) | prod DB read denied |
| Live Kafka topics/ACLs, Redis keys (client-IP bucket), Caddy placeholder behaviour | `docker exec` denied / not tried |
| All unit/integration/e2e suites (Go, Python, Rust, TS, Kotlin), lint, typecheck | production host; build load has powered the VM off; **no test result exists for any remediation edit** |
| Dependency CVE scans for Python, Go, Rust; secret scanning; container image scanning | `pip-audit`, `govulncheck`, `cargo-audit`, `trivy`, `gitleaks` not installed; installing modifies the host |
| GitHub-side settings (branch protection, secrets, environments), CI runs | no GitHub access |
| Real-device checks (release APK with R8, desktop IPC layer, Linux keyring behaviour) | no build host / devices |
| Load/performance numbers | not run; `loadtest/ci-gate.sh` pointed at nonexistent files (TEST-13) |

Executed and passing (exact commands in doc 08): `check-migrations`, `check-migrations-policy`, `check-locales`, `check-no-office-readers`, `check-bundle-parity`; static syntax checks over every changed file. `check-migration-backcompat` **exits 1** on this host (no `origin/main`; the repo's default branch is `Prod-Sid`) and **blocks** migrations auth 0043/billing 0014 when given a real base. `npm audit --omit=dev`: 26 advisories (1 critical, 4 high) — all in dev tooling or unreachable code paths for a Vite SPA; see doc 03.

## Exit criteria to move to *Controlled production release*

All must be evidenced, not asserted: (1) a restored backup verified; (2) alerts firing to a real receiver in a drill; (3) the remediation patch applied on a **non-production build host**, built, and the full test matrix green including the previously skipped Go DB tests, the new CI jobs and Rust per-service suites; (4) a staged deploy rehearsal on a copy of production data (donation rows, drifted ledgers) exercising migration + rollback; (5) per-service environment isolation validated against each service's boot on staging; (6) owner decisions closed (doc 13, *Needs decision*); (7) P1s above closed with verification, not a source change alone.

## Reading order

02 register (all evidence) · 13 remediation status (what changed, risk, host steps) · the checklist and roadmap below · 03–09 domain reports · 12 inventory · 14 isolated validation.

## Production release checklist

_(Former `10_PRODUCTION_RELEASE_CHECKLIST.md`; content unchanged.)_

Status values: **PASS** verified · **FAIL** requirement not met on the host today · **BLOCKED** cannot be checked here · **SOURCE-FIXED** fixed in the patch but not applied/tested/deployed · others as in doc 13. A row is only PASS when verified on the running system.

| # | Requirement | Status | Evidence | Severity | Required action | Verification criteria | Findings | Patch state |
|---|---|---|---|---|---|---|---|---|
| 1 | Database backed up on a schedule, off-host, encrypted | FAIL | No backup timers installed (`systemctl list-timers`); `/var/backups/blisswork` mtime 2026-10-27; `archive_mode=off` | P1 | Run `scripts/ops/install-host-timers.sh` (dry-run first); set backup key + offsite target | A backup file < 24 h old exists offsite; `scripts/ops/check-backup-freshness.sh` exits 0 | OPS-01, DB-01, SEC-B-01, ARCH-02 | PREPARED |
| 2 | Restore verified end to end | FAIL | `restore-test` timer not installed; no restore evidence | P1 | Restore latest backup into a scratch DB; run migration + smoke queries | Restore test timer last-success < 7 d; row counts match | OPS-01, DB-16 | PREPARED |
| 3 | Point-in-time recovery / hypervisor snapshot | BLOCKED | Cannot inspect hypervisor; WAL archiving off | P1 (P0 if no snapshots) | Confirm snapshot schedule or enable WAL archiving | Snapshot list shows daily restorable points | DB-01 | PREPARED |
| 4 | Retention/pruning jobs running (refresh tokens, outbox, events, telemetry) | FAIL | timers absent; scripts called `python -m app.jobs.*` inside Rust images | P2 | Install timers (fixed scripts) | Table sizes stable over a week | DB-03, DB-04, GO-01, DB-14 | PREPARED |
| 5 | Monitoring and alerting running | FAIL | No prometheus/alertmanager/grafana/loki containers | P1 | Enable observability profile; choose receiver; fix Redis alert | Drill: stop Kafka → alert received | OPS-02, OPS-09 | PREPARED |
| 6 | Log rotation / disk growth bounded | PARTIAL | Stateful containers unrotated; 66 GB build cache on prod disk | P2 | daemon.json log-opts; delete `rust-services/target`; build off-host | `df` < 70 %; no container log > limit | OPS-09, RS-05, OPS-12 | PREPARED |
| 7 | Deploys are reproducible and tested-SHA only | SOURCE-FIXED | deploy used branch tip; `workflow_run.head_sha` now used | P2 | Apply patch; keep checkout detached at the deployed SHA | Deploy log prints the SHA == CI-green SHA | OPS-06, OBS-01 | RESOLVED-SRC |
| 8 | Builds do not run on the production host | SOURCE-FIXED/PREPARED | memory guard added; registry/off-host path documented; hypervisor power-offs on record | P1 | Move builds to a build host / registry | `make prod-deploy` on a prod host refuses to compile | OPS-03, RS-03, RS-04 | MITIGATED |
| 9 | Pre-migration backup and back-compat gate on every deploy | SOURCE-FIXED | gate ran only on PRs; now in deploy path vs deployed SHA | P1 | Apply patch; provide backup key for first deploy | Deploy aborts without a verified backup | OPS-04 | MITIGATED |
| 10 | Rollback is schema-aware | PARTIAL | rollback restores images only; authdb already at 0043 under old images | P1 | Add expand/contract discipline; document per-migration down plan | Rehearsed rollback on staging with migrated DB | OPS-04, OBS-01 | MITIGATED |
| 11 | Stateful containers not recreated by app rollouts | SOURCE-FIXED | explicit service list; `DEPLOY_RECREATE_STATEFUL=1` window | P2 | Apply patch | `docker ps` created-times of postgres/redis/kafka unchanged after app deploy | OPS-11, OPS-16 | RESOLVED-SRC |
| 12 | Secrets scoped per service | SOURCE-FIXED (untested) | all containers received all secrets via one env_file | P1 | Stage the compose recreate; confirm required host vars | `docker exec <graph-gw> env` lists no Postgres superuser/KEK | SEC-A-01, SEC-B-03, ARCH-01 | RESOLVED-SRC |
| 13 | Secret files not world-readable | PREPARED | `.env.prod`/`.env` mode 0664; CA key world-readable | P2 | chmod 600 / move `ca.key` off host (runbook) | `stat -c %a` = 600 | OPS-08, SEC-B-15, DB-17 | PREPARED |
| 14 | Postgres not reachable from the internet | PARTIAL | published 0.0.0.0:5432; DOCKER-USER empty; ufw inactive; upstream unknown | P2 | Default now 127.0.0.1; apply firewall allowlist | External port scan shows 5432 closed | OPS-07, SEC-B-02, DB-06 | PARTIAL |
| 15 | Kafka authenticated and ACL'd | PREPARED | PLAINTEXT, no ACL, consumers purge tenants on `org.deleted` | P1 | Adopt SASL overlay on staging then prod | Unauthenticated producer is refused | SEC-A-02, SEC-B-05, ARCH-07 | PREPARED |
| 16 | Real client IP reaches rate limiters | PARTIAL | XFF chain via shared nginx; Caddy placeholder untried | P2 | Live check after recreate (runbook §3) | Two source IPs get separate limiter keys in Redis | SEC-A-03, SEC-B-04, SEC-A-07 | PREPARED |
| 17 | Login abuse controls (CAPTCHA, lockout, rate limit) | SOURCE-FIXED | CAPTCHA skippable by `clientPlatform=macos/ios` | P2 | Apply patch; keep `CAPTCHA_EXEMPT_PLATFORMS` empty | Login with spoofed platform is challenged | SEC-A-04, FE-01 | RESOLVED-SRC |
| 18 | Tenant isolation (cross-org) | PASS (static) | RLS FORCE on tenant tables; handler tracing found no cross-org path | — | Add runtime cross-org write tests (TEST-12) | e2e suite green incl. negative writes | TEN-03, TEN-05, DB-11, DB-13 | NEEDS-DECISION |
| 19 | Intra-org authorization on project channels | SOURCE-FIXED | any member could join a locked project via `POST /tasks` (TEN-01) | P1 | Deploy task-svc + messaging together; keep Rust task-svc off | Non-member `POST /tasks` to a locked project → 403 | TEN-01 | RESOLVED-SRC |
| 20 | Call recordings/notes scoped to participants | NEEDS-DECISION | readable by any org member with the call UUID (deliberate) | P2 | Owner decides; opt-in flag exists | Flag on → non-participant gets 403 | TEN-02 | NEEDS-DECISION |
| 21 | WebSocket auth without token in URL | PARTIAL | `?token=` still accepted; tickets disabled in prod | P3 | Route `/ws-ticket` in Caddy, enable tickets, flip `WS_ALLOW_QUERY_TOKEN` | Access logs contain no `token=` | SEC-A-09, SEC-B-09, GO-04, FE-04 | PARTIAL |
| 22 | Presence not an oracle across orgs | SOURCE-FIXED | `/presence/query` unscoped | P3 | Apply patch | Foreign user id returns offline | SEC-A-10, SEC-B-11, GO-06 | RESOLVED-SRC |
| 23 | Payments/entitlements correct | PARTIAL | webhook signature/replay/Decimal verified OK; reconciliation starvation, FX bounds, tx scope fixed in source; credit system unwired; refunds absent | P2 | Owner decisions on wiring/refunds before enabling Razorpay | Sandbox purchase→webhook→credit→reconcile run | PY-02, PY-03, PY-04, PY-05, PY-06, PY-25 | NEEDS-DECISION |
| 24 | Donation data handled | NEEDS-DECISION | 2 un-archived rows in prod billingdb; 0014 deferred (`aa98ba6f`) | P1 | Archive/retain per owner policy via `tools/donation-archive` | `remove --execute` succeeds on a prod copy | PY-01, DB-02 | NEEDS-DECISION |
| 25 | Migrations safe to boot | SOURCE-FIXED | single big boot transaction, no lock_timeout; edited migrations re-ran | P2 | Check prod ledgers for drift before strict mode | Concurrent two-replica boot on staging | DB-09, DB-10, PY-22 | RESOLVED-SRC |
| 26 | CI is green and actually gates | FAIL | integrations leg lacks pytest-cov; presence job runs zero tests; ~480 Go DB tests skip; Rust ungated | P1/P2 | Apply patch; run CI; tune pins | All jobs green with non-zero test counts | TEST-01, TEST-02, TEST-03, TEST-04, TEST-05, RS-02 | PARTIAL |
| 27 | Coverage thresholds enforced | NEEDS-DECISION | none anywhere | P2 | Measure first, then set floors | CI fails below floor | TEST-08 | NEEDS-DECISION |
| 28 | Post-deploy smoke test is real | SOURCE-FIXED | exited 0 without playwright | P2 | Apply patch | Break the web build → smoke fails | TEST-11 | MITIGATED |
| 29 | Performance gate exists | FAIL | `loadtest/ci-gate.sh` references missing files; no results | P2 | Run k6 on staging; gate on result | Baseline stored; regression fails CI | TEST-13 | PARTIAL |
| 30 | Dependency vulnerabilities reviewed | PARTIAL | npm audit run (26, dev-tool/unreachable); Python/Go/Rust scanners not installed | P3 | Run scanners on a build host | Zero reachable high/critical | SEC-B-17, SEC-B-18, OPS-15 | PREPARED |
| 31 | Container base images supported | SOURCE-FIXED | alpine:3.20 EOL for 5 Go images | P2 | Rebuild on supported tag | `docker image inspect` shows 3.21+ | SEC-B-08, OPS-17 | PARTIAL |
| 32 | Desktop release trustworthy | PARTIAL | unsigned Windows installer; mirror unprovisioned; publish on every push | P2 | Obtain certificate; provision mirror; manual approval for publish | Installer signature valid; mirror manifest matches | APP-01, APP-02, APP-03, OPS-05 | PARTIAL |
| 33 | IPC sender validation works at runtime | MITIGATED (unverified) | layer 'NEVER COMPILED, NEVER RUN' | P2 | Packaged-app smoke test | All windows can call their channels; others denied | APP-04, APP-05, APP-06 | MITIGATED |
| 34 | Mobile release pipeline | FAIL/OUT OF SCOPE | no build/sign pipeline; R8 rules untested | P3 | Build + smoke on device if mobile ships | Signed release APK passes smoke | APP-10, APP-11 | PARTIAL |
| 35 | Event contracts consistent | PARTIAL | missing topic `billing.pricing_changed.v1`; `call.declined` dropped | P2 | Create topic; route events (done in source) | Consume path observed end-to-end | ARCH-05, ARCH-06, ARCH-15 | NEEDS-DECISION |
| 36 | Auth outage tolerance | NEEDS-DECISION | JWKS stale-if-error added; sentinel TTL 90 s unchanged | P2 | Security sign-off on longer TTL | auth-svc stopped 10 min → reads continue | ARCH-03, ARCH-04 | NEEDS-DECISION |
| 37 | Documentation matches reality | PARTIAL | drift corrected in updated docs; some comments remain | P3 | Apply patch docs | docs claims grep-verifiable | SEC-A-12, DB-19, PY-26, OPS-14 | PARTIAL |

## Remediation roadmap

_(Former `11_REMEDIATION_ROADMAP.md`; headings demoted one level, content unchanged. Items referring to `docs/architecture/EVENT_CONTRACT_PROPOSAL.md` and `docs/operations/TEST_HYGIENE_PLAN.md` refer to files that exist only inside the remediation patch, not the working tree, as of 2026-12-30.)_

Dependency-aware. **Gate** = must be true before the next phase begins. Phase 0 is new: the audited commit is not what runs in production, so first decide how the work reaches the live tree.

### Phase 0 — Establish a safe path (before anything else)

1. Decide where remediation lands: the live checkout is on `Prod-Sid`@`aa98ba6f`; the patch (doc 13) is made against it. Create a branch/PR from the patch rather than editing the production checkout.
2. **Do not push to `Prod-Sid`** until Phase 1 host steps are done: a push auto-deploys (OPS-03), and `origin/Prod-Sid` is still `56f4525a`, the commit that failed (OBS-01).
3. Provide a **non-production build host** (any VM with Docker, Go, Rust, Node, Python). Everything below that says "build/test" runs there.

Gate: build host exists; branch created from the patch.

### Phase 1 — Critical production blockers (data safety and visibility)

| Step | Findings | Depends on |
|---|---|---|
| 1.1 Confirm hypervisor snapshots exist (decides P0 vs P1) | OPS-01, DB-01 | access |
| 1.2 Run `install-host-timers.sh --dry-run`, review, install; set backup key + offsite target | OPS-01, DB-01, DB-03, DB-04, GO-01, SEC-B-01, ARCH-02 | 1.1 |
| 1.3 Take a backup, **restore it into a scratch DB**, record the evidence | OPS-01, DB-16 | 1.2 |
| 1.4 Enable observability profile, choose receiver, drill an alert | OPS-02, OPS-09 | — |
| 1.5 Decide donation rows (archive/retain), then `donation_archive.py remove --execute` on a prod copy first | PY-01, DB-02 | owner decision |
| 1.6 chmod 600 env files/keys; firewall allowlist for 5432; log-opts; delete the 66 GB build cache | OPS-07, OPS-08, SEC-B-15, DB-17, OPS-09, RS-05 | — |

Gate: restore proven; alert received; no unsafe-by-default host exposure.

### Phase 2 — Security and data integrity (on the build host, then staging)

1. Build and test the patch: `go test`, `pytest` (sandbox runner), `vitest`, `cargo build --locked` + tests, frontend typecheck/lint; fix what the **never-run** edits break (compile-risk list in doc 13: `Cargo.lock` edit, `liveness.rs`, Redis refactor, shutdown `select!`, `store.go` Migrate).
2. Stage the per-service environment change (SEC-A-01): recreate on staging, boot every service, then production in a window with `DEPLOY_RECREATE_STATEFUL=1`.
3. Kafka SASL/ACL overlay on staging, then prod (SEC-A-02, SEC-B-05).
4. Verify client-IP chain with two source IPs (SEC-A-03/B-04); keep CAPTCHA exemption empty (SEC-A-04).
5. Deploy TEN-01 (task-svc + messaging together); keep Rust task-svc/auth-svc off (parity guard).
6. Close owner decisions: call-content scope (TEN-02), billing RLS and GUC hardening (TEN-03/05, DB-11/13), org-delete step-up (SEC-A-05), KEK provider (SEC-B-06).
7. Enable WS tickets: Caddy `/ws-ticket` route, enable, then `WS_ALLOW_QUERY_TOKEN=false` (SEC-A-09 family).

Gate: full suites green on the build host; staging rehearsal incl. donation rows and drifted ledgers.

### Phase 3 — Reliability and performance

1. First real deploy through the new path (needs the pre-migration backup); then Rust image rebuild from the tested tree (RS-01).
2. Decide ARCH-03 (sentinel TTL) with security sign-off; confirm JWKS stale-if-error behaviour by stopping auth-svc on staging.
3. Run k6/load tests; set coverage floors from measured values (TEST-08, TEST-13); WS caps: change the explicit `WS_MAX_*=0` in `.env.prod` after sizing (GO-03).
4. Singleton ws-gateway: decide scaling approach (ARCH-13); Redis memory policy with the owner (ARCH-14).
5. Billing: owner decisions on credit wiring and refunds before enabling Razorpay (PY-02, PY-04, PY-25).

### Phase 4 — Architecture and code quality

Event-contract single source + codegen (proposal in docs/architecture/EVENT_CONTRACT_PROPOSAL.md, ARCH-15); API versioning/client negotiation (ARCH-16); Rust parity for task/auth/billing before any Rust-first promotion; test-hygiene plan (docs/operations/TEST_HYGIENE_PLAN.md: TEST-17/18/22); frontend virtualization and ESLint tightening (FE-09/10); desktop signing + mirror (APP-01/02); mobile pipeline if mobile ships.

### Phase 5 — Final regression and release verification

1. Re-run this audit's checks against the deployed commit (the release checklist above): every row PASS with evidence.
2. Re-run `check-migration-backcompat` with a real base; re-run all gates; restore drill repeated; alert drill repeated.
3. Verify blocked checks that became possible (snapshots, scanners, live Kafka/Redis, Caddy IP placeholder).
4. Only then reconsider the recommendation.

## Former documents

| Removed path (inner repo) | Recovery |
|---|---|
| `docs/production-readiness-audit/10_PRODUCTION_RELEASE_CHECKLIST.md` | `git show 275ae9a5:Bliss-Work/docs/production-readiness-audit/10_PRODUCTION_RELEASE_CHECKLIST.md` (outer-repo path; tracked) |
| `docs/production-readiness-audit/11_REMEDIATION_ROADMAP.md` | `git show 275ae9a5:Bliss-Work/docs/production-readiness-audit/11_REMEDIATION_ROADMAP.md` |

Last verified: 2026-12-30 (structure and file references re-checked against the working tree; audit findings themselves are not re-audited).
