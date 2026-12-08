# 01 — Master Production Readiness Report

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

02 register (all evidence) · 13 remediation status (what changed, risk, host steps) · 10 checklist · 11 roadmap · 03–09 domain reports · 12 inventory.
