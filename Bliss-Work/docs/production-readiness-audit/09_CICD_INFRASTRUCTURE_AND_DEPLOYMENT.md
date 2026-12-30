# 09 — CI/CD, Infrastructure and Deployment

_Audit date: 2026-12-05 · Branch `Prod-Sid` · Baseline commit `56f4525a` · Method: static inspection plus read-only host inspection; no builds, no test suites, no production database access._ **Audience:** engineers, security auditors and operators. **Purpose:** CI/CD, deployment, host, desktop/mobile release and operations findings, incl. the OBS-01 deploy incident. **Point-in-time record, 2026-12-05/07 — historical; do not read as current state (see docs/README.md and the owning documents).**

Scope: GitHub Actions (10 workflows at the git root, one level above the app root — paths verified to resolve), Jenkinsfile, Makefile, Dockerfiles, compose, systemd, observability, release/signing, rollback.

Production runs images tagged `3d28c0ce` built 2026-11-25/26 — **older than the audited tree** — so the next deploy will ship all post-Nov-26 changes at once (RS-01, PY triage notes).

**39 findings in scope:** P0 0 · P1 6 · P2 19 · P3 13 · INFO 1



## Findings

### ARCH-02 — None of the BlissWork maintenance / backup / data-lifecycle timers are installed on the production host
- Severity: P1 | Status: Confirmed (host state); effect on data = Probable | Platform: infra | Component: infra/systemd, scripts/*
- Location: `infra/systemd/*.timer` (templates); host: `systemctl list-unit-files | grep -i bliss` shows only `blisswork-vm-memory.{service,timer}`; no user timers; `/etc/cron.d` has only e2scrub_all; no crontab.
- Explanation: The repo defines 12 timers: backup 02:30, restore-test 03:30, gc-attachments 04:00, org-purge 05:00, prune-event-tables 02:05, redact-expired-secrets */15, refresh-token-prune hourly :17, telemetry-prune 04:30, telemetry-rollup 01:30, billing-sync */15, billing-reconciliation-staging, media-disk hourly. Only vm-memory is installed. Additionally the unit templates hard-code `/home/ubuntu/BlissWork/Bliss-Work/...` (snap docker) whereas this host is user `blisswork`, repo at /home/blisswork/projects/Bliss-Work/Bliss-Work (the README itself says to use `install-backup-timers.sh`, which renders paths). `/home/ubuntu/BlissWork` contains only Bliss-Website/downloads. No Makefile/Jenkinsfile target installs timers (grep for install-backup-timers/OnCalendar in Makefile, Jenkinsfile, scripts/ci: no hits). Nothing runs these jobs in-process either (auth-svc lifespan starts only poller, routing consumer, capacity reporter, authz publisher, audit archive; the telemetry rollup IS in-process).
- Root cause: timers were never installed/rendered for this host after the VM move.
- Impact (if no external scheduler exists, which I could not see): (a) no automated DB backups or restore tests (data-loss exposure); (b) `outbox`, `consumed_events`, `idempotency_keys` tables never pruned (scripts/prune-event-tables.sh header: nothing else ever deletes them) -> unbounded growth on a disk that already filled once; (c) raw single-use password-reset/verify/invite URLs stay readable in `authdb.outbox.payload` indefinitely (redact_expired_secrets docstring); (d) expired refresh tokens accumulate; (e) scheduled org deletion (purge-orgs) never executes; (f) telemetry prune never runs; (g) orphaned attachment blobs never GC'd.
- Verification: `systemctl list-timers --all --no-pager`; `systemctl list-unit-files | grep -i bliss`; `crontab -l`; `ls /etc/cron.d`. Backups in /var/backups/blisswork could not be listed (permission denied) so a manual/other-scheduler backup is Not verified.
- Remediation: run `infra/systemd/install-backup-timers.sh` / install-reconcile-timers.sh for this host's paths; add an alert on timer last-success age; add an install step to the deploy runbook/Makefile; make the jobs idempotent under `compose exec` into a specific replica (they exec into whichever auth-svc replica `compose exec` picks).
- Prerequisites: confirm no external scheduler (Jenkins/host elsewhere) is doing these.
- Complexity: S
- Evidence: ```systemctl list-unit-files | grep -i bliss  ->  blisswork-vm-memory.service / blisswork-vm-memory.timer```
- **Remediation status:** PREPARED — All maintenance, backup, purge and lifecycle timers are covered by one installer with dry-run default, rendered host-agnostic units and a runbook of every human step. Nothing installed.

### OPS-01 — Production has no database backups, no WAL archiving, and none of the retention/maintenance timers are installed
- Severity: P1 | Status: Confirmed | Platform: infra | Component: backup / systemd / postgres
- Location: `infra/systemd/*.timer` (not installed); `docker-compose.prod.yml:512-560` (postgres command has no archive settings); host `/etc/systemd/system`
- Explanation: On this VM only `blisswork-vm-memory.timer` is installed. `systemctl list-timers --all` and `systemctl list-unit-files | grep -i bliss` show no `blisswork-backup`, `restore-test`, `refresh-token-prune`, `telemetry-prune/rollup`, `org-purge`, `gc-attachments`, `prune-event-tables`, `redact-expired-secrets`, `billing-sync`, `media-disk` units. There is no user/root crontab. `/var/backups/blisswork` (root-only) contains only `postgres/recovery-20261027T061725Z/` holding a 2147-byte `cluster.sql` from 2026-10-27; no `*.sql.enc` or `bk-*.manifest.json` exists anywhere on the filesystem (`find / -xdev`). Live Postgres reports `archive_mode=off`, `wal_level=replica`. The data lives only in the local Docker volume `task-board-prod_pgdata` on a single disk.
- Root cause: The VM was migrated from the original VPS; the units were never re-installed. The templates are host-specific (see OPS-14) so a plain copy would fail. The `*-prune`, `gc-attachments`, `org-purge`, `redact-expired-secrets` and `billing-sync` jobs are application-correctness/retention jobs that also do not run.
- Impact: Any disk/VM loss, operator error, or a bad migration (see OPS-04) on the production DB is unrecoverable (RPO = infinity). Token/telemetry/event tables grow unbounded; expired-secret redaction and org purge never run. If there is a hypervisor-level snapshot policy it is not visible from the guest (Not verified) — treat as P0 if none exists.
- Verification: `systemctl list-timers --all --no-pager | grep -i bliss` -> only vm-memory; `sudo find /var/backups/blisswork -maxdepth 3` -> one 2 KB file; `docker exec task-board-prod-postgres-1 psql ... -c "show archive_mode"` -> `off`.
- Remediation: Run `infra/systemd/install-backup-timers.sh --offsite-remote ... --apply` (renders host-correct units) plus `install-reconcile-timers.sh`; create the backup key and manifest-signing key and store a copy off-host; enable WAL archiving (pgBackRest per `infra/postgres/Dockerfile` notes) in a maintenance window; take and restore-test one backup BEFORE the next deploy; add a pre-migration dump to `prod-deploy` (OPS-04).
- Prerequisites: owner-provided off-host target and key custody
- Complexity: M
- Evidence: ```$ systemctl list-unit-files | grep -i bliss  ->  blisswork-vm-memory.service / blisswork-vm-memory.timer only
$ sudo ls -la /var/backups/blisswork/postgres/recovery-20261027T061725Z/cluster.sql -> 2147 bytes
show archive_mode -> off```
- **Remediation status:** PREPARED — Same as DB-01/SEC-B-01: timers, backup, restore-test, freshness and off-host copy prepared in one installer; a human must run it (runbook steps 1-3). Nothing installed.

### OPS-02 — The observability/alerting stack is not running in production; no alert can reach anyone
- Severity: P1 | Status: Confirmed | Platform: infra | Component: prometheus / alertmanager / grafana / loki / exporters
- Location: `docker-compose.prod.yml:1431-1640` (stack defined, no `profiles:`, excluded from deploy by `Makefile:408-415` comment/`DEPLOY_CORE_SERVICES`); `infra/observability/prometheus/rules/*.yml` (about 130 alerts, defined only in git)
- Explanation: `docker ps -a` lists no prometheus, alertmanager, grafana, loki, tempo, otel-collector, pushgateway, postgres/redis/kafka-exporter or cadvisor container. `make prod-deploy` deliberately never starts them (`DEPLOY_CORE_SERVICES` excludes them), so they only exist if an operator started them by hand. Therefore none of the alerts for Kafka lag (`KafkaConsumerLagHigh`), disk (`HostDiskFillingUp`), DB connections, 5xx (`ServiceHigh5xxErrorRate`), `CoreServiceDown`, `BackupFailed/BackupStale`, Redis, outbox, or VM memory can fire. The one running monitor, `blisswork-vm-memory.timer`, writes to syslog (`logger`) and to `/var/lib/blisswork-alerts/vm_memory.prom`; there is no node_exporter/textfile consumer and no `ALERT_COMMAND` configured, so nobody is notified. Docs (`docs/OBSERVABILITY-ALERTS.md`, DEPLOYMENT_AND_INFRASTRUCTURE.md §5) describe a Prometheus that ran on the old VPS; they say alert delivery was also a dev sink with a non-URL webhook secret there.
- Root cause: The stack was left out of the deploy path and never started on the migrated VM.
- Impact: Silent outages: DB down, Kafka stuck, disk full (the 2026-11-20 incident class), cert/edge failure, 5xx storms and failed/absent backups are all unobserved. Only the 60 s deploy-time health gate and Docker HEALTHCHECK restart/mark exist.
- Verification: `docker ps -a --format '{{.Names}}'` (no observability names); `grep -n 'DEPLOY_CORE_SERVICES' Makefile` shows the exclusion; `ls /etc/default/blisswork-vm-memory` shows thresholds only.
- Remediation: Start the stack (with ALERTMANAGER_WEBHOOK_URL_FILE pointing at a real https receiver; run `scripts/preflight-alertmanager-webhook.mjs`), add a node_exporter with the textfile directory, add an external uptime probe (HTTPS + cert expiry; there is no blackbox/cert-expiry rule at all), and an alert route for backup/disk that does not depend on the host being healthy.
- Prerequisites: owner decision on receiver; OPS-01 for backup alerts to have a source
- Complexity: M
- Evidence: ```# Makefile: "Deliberately EXCLUDES the observability stack (otel-collector, prometheus, ... grafana)"
docker ps -a | grep -Ei 'prometheus|alertmanager|grafana|loki' -> (no match)```
- **Remediation status:** PREPARED — Observability services behind profile 'observability' (--profile observability); node-exporter added; HostDiskFillingUp uses real node_filesystem_* metrics with a promtool test. Needs alert receiver (owner), Grafana password, disk headroom; nothing started.

### OPS-03 — Push-triggered auto-deploy compiles every image on the production VM with no resource guard
- Severity: P1 | Status: Probable | Platform: ci/infra | Component: deploy-prod.yml / Makefile prod-deploy
- Location: `GH:deploy-prod.yml:97-104` (ssh `make prod-deploy`); `Makefile:919-966` (`deploy_build_or_pull_images`: `compose build` of Go/Python/Rust images on this host); `Makefile:1061-1068` (`npm ci` + vite build in `web-builder`); `docker-compose.prod.yml:171-172` ("No per-service PID/CPU/memory limits (the VM is the boundary)")
- Explanation: Each push to Prod-Sid that passes CI makes GitHub SSH into this production VM and run `make prod-deploy`, which builds every changed image locally (13 service images, Rust `cargo build --release` with `CARGO_BUILD_JOBS=3`, `npm ci` + Vite). Container caps were removed 2026-11-26, the VM has 29 GiB RAM, no swap, and the memory monitor only logs. The deploy has no `MemAvailable`/PSI guard (grep for MemAvailable/memguard in `Makefile` finds nothing; guards exist only in `scripts/go-pg-tests.sh`), and its lock is a `/tmp` flock that does not serialize against other builds on the same Docker daemon (ad-hoc sessions, `bliss-itest-*`, `ws-load-test-*` containers coexist on it). Repo docs record the hypervisor powering the prod VM off twice after parallel Rust work (docs/operations/INCIDENTS_AND_HARDENING.md, memory-reservations.md).
- Root cause: Build and run share one host; "pull mode" (`REGISTRY`/`PRELOADED`, Jenkins) exists but is not what the workflow uses.
- Impact: A routine push can saturate RAM/IO and take the whole production stack (postgres, kafka, ws-gateway) down mid-rollout; the ERR-trap rollback itself needs memory and may not finish. Static risk; prior incident evidence is documentary.
- Verification: read the cited lines; `docker system df` shows 23 GB build cache and 66 images on the prod daemon.
- Remediation: Build elsewhere (Jenkinsfile/registry path is already implemented: `RELEASE_MANIFEST` digest deploys) and make the workflow call the pull-mode deploy; or add an abort-if `MemAvailable < N GiB` check and `nice/ionice`/BuildKit parallelism limits to `deploy_build_or_pull_images`; disable the auto-trigger until then.
- Prerequisites: build host (memory notes say none exists)
- Complexity: M
- Evidence: ```ssh -T -i ~/.ssh/id_deploy -o StrictHostKeyChecking=yes "$VPS_USER@$VPS_HOST" "$REMOTE_CMD"   # REMOTE_CMD = make -C ... prod-deploy
log "Building service images"; compose build "${legacy[@]}"```
- **Remediation status:** MITIGATED — Resource guard before any build on the production host (RAM/PSI/load/disk), wired into prod-deploy; static-tested only (DEPLOY_LIB bash -n). Compiling on prod is still possible by override.

### OPS-04 — The next auto-deploy applies a flagged backward-incompatible migration; the backcompat gate is skipped on push, there is no pre-migration backup, and rollback does not revert schema
- Severity: P1 | Status: Confirmed (the rollback left authdb on migrations 0040-0043 while old images ran) | Platform: ci/backend | Component: ci.yml migration-backcompat, Makefile deploy_core/deploy_rollback
- Location: `GH:ci.yml:178-181` (`if: github.event_name == 'pull_request'`); `Makefile:1021-1022` ("each service runs its migrations at boot"), `Makefile:1319-1450` (`deploy_rollback` restores images only); `services/auth-svc/migrations/0043_remove_donation_schema.sql`, `services/billing-svc/migrations/0014_remove_donation_schema.sql`
- Explanation: The backcompat lint only runs for pull requests, but this repo deploys by direct push to Prod-Sid, so on the path that actually ships it never runs. Running it by hand against the deployed baseline (`BASE_REF=3d28c0ce node scripts/check-migration-backcompat.mjs`, read-only) reports `BLOCKING services/auth-svc/migrations/0043_remove_donation_schema.sql line 45: DROP COLUMN`, no `ACKNOWLEDGE-BREAKING` marker present. `0014` drops six `support_donation*` tables (guarded: it raises if any row exists). The pending range 3d28c0ce..HEAD is 5 commits / 876 files / 19 migration files. During the rollout old and new replicas coexist (2 replicas per service); after a post-migration failure `deploy_rollback` recreates the OLD images against the already-migrated DB. `prod-deploy` contains no pg_dump/backup step (grep for `pg_dump|backup-db` in Makefile: none), and OPS-01 shows no backup exists.
- Root cause: Gate scoped to `pull_request`; migrations run as a side effect of container boot rather than as a gated step; rollback is image-only.
- Impact: A failed or partially failed deploy leaves production on old code with a schema it cannot use (dropped `billing_handover_tokens.donation_id`, dropped donation tables) and with no backup to restore from.
- Verification: command above; `grep -n "pull_request" .github/workflows/ci.yml` line 181.
- Remediation: Run the backcompat lint on push too (diff against `github.event.before`) and make it a deploy precondition; either add `ACKNOWLEDGE-BREAKING` with justification or split the drop into a later release; add a mandatory verified pre-deploy dump to `prod-deploy` and refuse to deploy with new migrations if the last good backup is older than N hours; document that rollback past a migration needs a restore.
- Prerequisites: OPS-01
- Complexity: M
- Evidence: ```ci.yml:181:    if: github.event_name == 'pull_request'
BLOCKING  services/auth-svc/migrations/0043_remove_donation_schema.sql  line 45: DROP COLUMN```
- **Remediation status:** MITIGATED — Backcompat gate now runs in the deploy path against the DEPLOYED commit (last-deployed-sha), also on push in CI; verified pre-migration backup is mandatory; rollback prints that schema was NOT reverted. Cannot undo schema.

### OPS-05 — Signed desktop release is published to the live auto-update feed on every push, with no CI gate
- Severity: P1 | Status: Confirmed | Platform: ci/desktop | Component: release.yml
- Location: `GH:release.yml:81-90` (triggers: `push: branches: [Prod-Sid]`), header comment lines 45-54; publish steps `release.yml:575-715`
- Explanation: `release.yml` runs on every push to Prod-Sid (and v* tags), builds installers (Windows on a self-hosted runner, mac/Linux hosted), signs (SSL.com eSigner, Apple Developer ID notarization when secrets exist) and rsyncs them plus the `latest*.yml` manifests to the downloads directory the desktop updater polls. The comment states the `workflow_run: CI` gate was deliberately removed. The workflow's own jobs include some artifact checks, but unit tests, lint, Trivy, gitleaks and the e2e suite are not prerequisites.
- Root cause: Release decoupled from CI because of version-numbering concerns.
- Impact: A commit that fails CI (or a malicious/bad commit by anyone with push rights) is signed with the company certificate and pushed to every installed desktop client by auto-update; rollback of an update feed does not downgrade installed clients.
- Verification: read lines 81-90 and the `needs:` graph (no dependency on CI).
- Remediation: Trigger on `workflow_run` for CI (using `head_sha` for checkout, which the version job already supports via `needs.version.outputs.sha`) or require a protected `v*` tag created after green CI; add an `environment:` with required reviewers for the signing/publish job.
- Prerequisites: none
- Complexity: S
- Evidence: ```on:
  push:
    branches: [Prod-Sid]
    tags: ["v*"]```
- **Remediation status:** MITIGATED — Desktop publish requires CI success for the commit (gate job) and the desktop-release environment; approval needs reviewers configured by a human. Auto-publish on push still exists behind that approval.

### APP-03 — Every push to `Prod-Sid` auto-publishes desktop installers to the live auto-update feed; clients poll every 3 minutes and install on quit
- Severity: P2 | Status: Confirmed | Platform: ci / desktop | Component: `release.yml`, `updater.ts`
- Location: `GIT/.github/workflows/release.yml:81-86` (triggers), `apps/desktop/src/main/updater.ts:51-52,126` (`autoInstallOnAppQuit = true`, `UPDATE_CHECK_INTERVAL_MS = 3*60*1000`)
- Explanation: The release workflow runs on every push to the production branch with no CI gate (the header explains `workflow_run` gating was deliberately dropped), publishes to the VPS feed, and installed clients re-check every 3 minutes and install on quit. A bad commit (see APP-04) or a compromised GitHub push credential reaches all users within minutes. There is no rollback target (docs: "no Makefile target for rollback"; `publish-desktop.sh` refuses downgrades), and installed clients never downgrade.
- Root cause: Release-by-push design without a gate, staged rollout or kill-switch.
- Impact: Blast radius of any bad desktop commit is the whole install base; recovery is manual.
- Verification: read `release.yml:81-86`; `grep -n UPDATE_CHECK_INTERVAL_MS apps/desktop/src/main/updater.ts`.
- Remediation: Trigger releases only on `v*` tags (or manual dispatch) behind a protected environment with required reviewers; require CI success; add `stagingPercentage` / rollout channel in the feed.
- Prerequisites: none
- Complexity: S
- Evidence: ```on:\n  push:\n    branches: [Prod-Sid]``` / ```const UPDATE_CHECK_INTERVAL_MS = 3 * 60 * 1000;```
- **Remediation status:** MITIGATED — release.yml waits for CI success on the exact commit and publishes from the desktop-release environment (add required reviewers = human step). Tags-only / staged rollout is an owner decision (default: keep push trigger behind approval).

### DB-04 — Maintenance scripts call `python -m app.jobs.*` inside containers that are Rust images in prod (telemetry, integrations, sticky)
- Severity: P2 | Status: Confirmed | Platform: infra | Component: scripts/prune-event-tables.sh, telemetry-prune.sh, telemetry-rollup.sh
- Location: `scripts/prune-event-tables.sh:68-69`, `scripts/telemetry-prune.sh:44`, `scripts/telemetry-rollup.sh:54`
- Explanation: Prod runs `integrations-svc-rust`, `sticky-svc-rust`, `telemetry-svc-rust` (docker ps). The Rust runtime images have no python. The scripts hardcode `python -m app.jobs.prune_event_tables` (integrations, sticky — sticky only if `PRUNE_STICKY_SVC_COMMAND` is set, nowhere set) and `python -m app.jobs.prune|rollup` (telemetry). The Rust binaries already expose the replacements (`integrations-svc prune-event-tables`, rust-services/integrations-svc/src/main.rs:254; `sticky-svc prune-event-tables`, sticky-svc/src/main.rs:219; `telemetry-svc prune`, telemetry-svc/src/main.rs:301). prune-event-tables.sh continues past a failing service and exits 1, telemetry-prune.sh exits non-zero — so once timers are installed, three services' retention fails every night. Telemetry's raw-partition DROP (90-day retention) in particular would never happen.
- Root cause: Rust-first deploy overlay (docker-compose.rust.d/) was not mirrored into the job scripts.
- Impact: Retention silently ineffective for the Rust-served services even after DB-01/03 are fixed.
- Verification: `docker ps --format '{{.Image}}'` (rust images); read the three script lines; `grep -rn PRUNE_STICKY_SVC_COMMAND .` finds only the script and a doc.
- Remediation: Select the command per running image (e.g. probe `command -v python` or read the deploy manifest), or point to the Rust subcommands.
- Prerequisites: none
- Complexity: S
- Evidence: ```"integrations-svc:python -m app.jobs.prune_event_tables"
"sticky-svc:${PRUNE_STICKY_SVC_COMMAND:-python -m app.jobs.prune_event_tables}"
compose exec -T telemetry-svc python -m app.jobs.prune```
- **Remediation status:** RESOLVED-SRC — Maintenance scripts use svc_job_exec: python -m app.jobs.* in Python images, /app/<svc> <subcommand> in Rust images (probe, not assumed). Untested here; no container exec was allowed.

### GO-01 — Event-table retention job is not installed on the prod host; outbox keeps plaintext message bodies indefinitely
- Severity: P2 | Status: Confirmed (job absent on host) / Potential (resulting table size not measured, DB read not permitted) | Platform: infra/backend | Component: messaging-svc + notification-svc outbox / consumed_events / idempotency_keys
- Location: `infra/systemd/blisswork-prune-event-tables.{service,timer}`, `scripts/prune-event-tables.sh`, `services/messaging-svc/cmd/prune-event-tables/main.go:1-60`, `services/messaging-svc/internal/events/events.go:143,353` (`Body string json:"body"`), `services/messaging-svc/internal/store/outbox_write.go:19-30` (`insertOutbox`)
- Explanation: Nothing in the running system deletes published outbox rows, `consumed_events*` or `idempotency_keys`. The only deleter is a systemd timer whose unit files live in the repo and whose ExecStart points at `/home/ubuntu/BlissWork/Bliss-Work/scripts/prune-event-tables.sh`. On this host the units are not installed, and neither the Makefile nor docker-compose.prod.yml installs or runs the prune tool. The outbox payload is the full event JSON, including the message body in plaintext (`Body` in `MessageCreated` / `ChannelMessageCreated`), while `messages.body_enc` holds the encrypted copy. The retention window therefore also defeats the column encryption for the copy that outlives the original.
- Root cause: A scheduled retention job exists only as an uninstalled repo artifact; no deploy step installs it and the compose stack has no sidecar for it.
- Impact: Unbounded growth of `outbox` (with payloads), `consumed_events`, `consumed_events_inbox_tasks`, `idempotency_keys` on the single prod Postgres (disk-full already killed Kafka once). Slower backups/restores and autovacuum. A plaintext copy of every chat message persists in the DB beyond the encrypted columns' protection and beyond org deletion (PurgeOrg reach into outbox not verified).
- Verification: `systemctl list-unit-files | grep -i 'prune\|bliss'` returns only `blisswork-vm-memory.{service,timer}`; `crontab -l` empty; `/etc/cron.d` has only e2scrub_all; `grep -n 'prune-event\|systemd' Makefile` returns nothing; no container named prune/cron. Row counts were not measured.
- Remediation: Install and enable the timer on this host (adjust the ExecStart path from /home/ubuntu/... to the real repo path), or run the prune binary as a compose service with `restart: unless-stopped` and a loop. Dry-run first (`PRUNE_DRY_RUN=1`). Add a Prometheus alert on oldest published outbox row age or table size. Decide whether outbox payloads should carry the body at all.
- Prerequisites: prod access to install the unit.
- Complexity: S
- Evidence: ```systemctl list-unit-files → blisswork-vm-memory.service / blisswork-vm-memory.timer only
infra/systemd/blisswork-prune-event-tables.service:11: ExecStart=/home/ubuntu/BlissWork/Bliss-Work/scripts/prune-event-tables.sh```
- **Remediation status:** PREPARED — prune-event-tables job runs via the installer's timer and now probes Python vs Rust image (svc_job_exec); billing-svc added as optional job. Timer not installed here.

### OBS-01 — The production checkout was hard-reset and the whole stack recreated mid-audit by another session; the live tree no longer matches the audited commit
- Severity: P2 | Status: Confirmed | Platform: ci/infra | Component: production checkout / deploy process
- Location: `.git` reflog of the production checkout (`git reflog`: `HEAD@{2026-12-05 07:21:01}: reset: moving to 3d28c0ce…`); `docker ps` creation times 2026-12-05 07:21 UTC
- Explanation: At 07:21:01 UTC a session ran `git reset --hard 3d28c0ce` on branch `Prod-Sid`, discarding commits dd0a302e, e4eda653 and 56f4525a (donation removal, heatmap timezone fix, hardening, the "deployment error" fixes) from the checked-out tree, and every prod container was recreated at 07:21 from images tagged `3d28c0ce`. The cause (recorded by the session that performed the rollback, and consistent with finding PY-01/DB-02) was that billing-svc migration 0014 refused to run because production `support_donations` holds 2 un-archived pending rows: both billing replicas exited at boot and the deploy's health gate failed, triggering `deploy_rollback` (`git reset --hard 3d28c0ce` + restore of 3d28c0ce images). A follow-up commit `aa98ba6f` (local, not pushed) defers 0014 to `migrations-deferred/`. The commits remain reachable only via the reflog and the origin remote.
- Root cause: the production checkout is the working tree for both deploy builds and day-to-day development; there is no separation between "what is deployed", "what is being developed" and "what is under audit", and no record of the rollback decision in the repo.
- Impact: (1) Any audit or review of `HEAD` on this host can silently examine different code than a minute earlier. (2) A hard reset destroys uncommitted work by any concurrent session. (3) The next push to `Prod-Sid` will auto-deploy (OPS-03) 5 commits of unreviewed-in-production change on top of a rolled-back stack — the same change set that just failed to deploy. (4) `origin/Prod-Sid` is still at 56f4525a, so any push, CI-triggered deploy or `make prod-deploy` re-deploys the change set that just failed, until aa98ba6f (or equivalent) is pushed — the auto-deploy has no memory of a failed rollout. (5) authdb DID apply migrations 0040–0043 before the rollback, so the old auth image is running on a newer schema (it works, per the session that rolled back, but it validates OPS-04: rollback does not revert schema).
- Verification: `git reflog -12 --date=iso`; `docker ps --format '{{.Names}} {{.Image}} {{.CreatedAt}}'`; `git log --oneline 3d28c0ce..56f4525a`.
- Remediation: keep the production checkout detached at the deployed SHA and do development in separate working copies/worktrees; record each rollback as a commit/tag; require the deploy to refuse when the checkout HEAD differs from the CI-verified SHA (see OPS-06); investigate why 56f4525a failed to deploy before the next push.
- Prerequisites: owner decision on the deploy flow
- Complexity: M
- Evidence: ```HEAD@{2026-12-05 07:21:01 +0000}: reset: moving to 3d28c0ce4d265bbba970e45baa10920a8ce2ea82```
- **Remediation status:** NO-ACTION — Process event recorded in ENGINEERING_STATUS s11 + DEPLOY.md (do not reset prod checkout). Cause per aa98ba6f: billing 0014 vs 2 donation rows; 0014 now deferred, docs (DONATIONS/DEPLOY/runbook) updated.

### OPS-06 — deploy-prod deploys the branch tip, not the CI-verified SHA; only the "CI" workflow gates it
- Severity: P2 | Status: Confirmed | Platform: ci | Component: deploy-prod.yml
- Location: `GH:deploy-prod.yml:40-44, 60-64, 73, 97-104`; `Makefile:905-917` (`deploy_fetch`: `git fetch` + `git merge --ff-only origin/<branch>`)
- Explanation: The workflow logs `workflow_run.head_sha` but never passes it to the host; the remote `prod-deploy` fast-forwards to whatever `origin/Prod-Sid` is at that moment. If push B lands while CI for A is finishing (ci.yml `cancel-in-progress` only cancels runs on the same ref still running), A's success triggers a deploy of B before B's CI finishes (and B's CI result can later be red). The trigger filters only `branches: [Prod-Sid]` and `conclusion == 'success'`; it does not check `workflow_run.event == 'push'` or `head_repository` (a fork PR whose head branch is literally named Prod-Sid would also trigger a deploy of origin's tip; low practicality on a private repo). Other gates (`Security`, `Rust services`, `Infra policy`, CodeQL) are separate workflows and do not gate the deploy, so the Rust images that make up 6 of the prod services are deployed without `rust-services.yml` having to pass (that workflow's own header says it has not yet run on GitHub).
- Root cause: deploy is "current HEAD" by design (see comment in release.yml 49-52).
- Impact: Deploys unverified commits; gitleaks/Rust failures do not block production.
- Verification: read the cited lines.
- Remediation: Pass `HEAD_SHA` to the host and have `deploy_fetch` check out exactly that SHA (fail if `origin/Prod-Sid` has moved or the SHA is not an ancestor); add `github.event.workflow_run.event == 'push'` and `head_repository.full_name == github.repository`; make the Security/Rust workflows required via a single aggregate CI job or `needs`.
- Prerequisites: none
- Complexity: S
- Evidence: ```echo "commit: ${{ github.event.workflow_run.head_sha || github.sha }}"   # logged only
REMOTE_CMD="make -C '$VPS_REPO_DIR' prod-deploy"```
- **Remediation status:** RESOLVED-SRC — deploy-prod.yml verifies CI (+Security, Infra policy when they ran) for the exact SHA and passes DEPLOY_SHA to make; host fast-forwards to that commit and refuses non-ancestors. Untested in Actions.

### OPS-07 — Postgres is published on 0.0.0.0:5432 and the documented source-IP allowlist is not applied (DOCKER-USER empty, ufw inactive)
- Severity: P2 | Status: Confirmed (control absent); external reachability Not verified | Platform: infra | Component: postgres / host firewall
- Location: `docker-compose.prod.yml:610-611` (`ports: "0.0.0.0:5432:5432"`); `infra/host/db-allowlist.sh`; host
- Explanation: The compose comment says the port is only safe once `infra/host/db-allowlist.sh` has been run, and that it MUST run before the container is created. On this host `iptables -S DOCKER-USER` is just `-N DOCKER-USER` (no rules), `ufw status` is `inactive`, `ss -ltn` shows `0.0.0.0:5432`, `docker port` confirms the mapping. The host NIC is 192.168.30.200/24, so the real exposure depends on the upstream gateway/Proxmox firewall, which I cannot see.
- Root cause: Host hardening scripts were not run on the migrated VM.
- Impact: Every host on the LAN (and anything the gateway forwards) can attempt connections to the production database (scram + verify-full TLS still apply, but the port should not be reachable).
- Verification: `sudo iptables -S DOCKER-USER`, `sudo ufw status`, `ss -ltn | grep 5432`.
- Remediation: Run `infra/host/db-allowlist.sh` with the allowed admin IP(s), or bind to `127.0.0.1:5432` and use an SSH tunnel; run `infra/host/harden-host.sh` review; confirm the upstream firewall.
- Prerequisites: owner choice of allowed source IPs
- Complexity: S
- Evidence: ```-N DOCKER-USER                      (iptables -S DOCKER-USER)
LISTEN 0 4096  0.0.0.0:5432  0.0.0.0:*```
- **Remediation status:** PARTIAL — Host exposure removed in source (loopback default). The DOCKER-USER allowlist is a host step (W2; handoff written, incl. db-allowlist.sh header drift). Takes effect when postgres is recreated.

### OPS-08 — `.env.prod` and `.env` (all production secrets) are world-readable (mode 0664)
- Severity: P2 | Status: Confirmed | Platform: infra | Component: secret files
- Location: `/home/blisswork/projects/Bliss-Work/Bliss-Work/.env.prod`, `.env`; `Makefile:~870-885` (`deploy_ensure_grafana_password` chmods 600 only when it generates a value)
- Explanation: `stat -c '%a'` reports 664 for both files; any local account on the VM can read DB, JWT-adjacent, Razorpay/AEIV and internal-token secrets. The directory is under a home directory with default perms, which mitigates only if the home is 0750 (it is `drwxr-x---` for `/home/blisswork`, so practical exposure is the group `blisswork` only). `keys/` is group `systemd-journal` with 0710, an odd group for key material.
- Root cause: No deploy preflight enforces secret-file mode (the preflight checks only the JWT private key and PG server key).
- Impact: Defence-in-depth gap; any process/user in the group can read all secrets, and backups/tarballs copy the loose mode.
- Verification: `stat -c '%a %U' .env.prod .env` -> `664 blisswork` twice.
- Remediation: `chmod 600`, add a mode/owner check to `deploy_preflight`, and change `keys/` group.
- Prerequisites: none
- Complexity: S
- Evidence: ```664 blisswork   .env.prod
664 blisswork   .env```
- **Remediation status:** PREPARED — Installer tightens world/group-readable .env, .env.prod and .env.ws-load to 0600 (dry-run default; owner unchanged). A human must run it with --apply.

### OPS-09 — Stateful containers have no log rotation; logs are never shipped; app logs rotate at 30 MB per container
- Severity: P2 | Status: Confirmed | Platform: infra | Component: docker logging
- Location: `docker-compose.prod.yml:122-148` (comment explains postgres/redis/kafka/livekit/coturn are intentionally excluded), absent `/etc/docker/daemon.json`
- Explanation: Live `docker inspect` shows `LogConfig {json-file, {}}` (no max-size) for postgres, redis, kafka, livekit, coturn and clamav; app services/caddy have `max-size=10m, max-file=3`. There is no daemon-wide `log-opts`. Kafka's json log is already 14 MB after 3 days. The repo's own 2026-11-04 incident was 4.6 GB of logs on a 97 % disk. In the other direction, every app container keeps at most 30 MB, there is no Loki/promtail (nothing running, see OPS-02), so post-incident forensics lose most history within hours on busy services.
- Root cause: Avoided recreating the stateful tier for a log setting.
- Impact: Slow unbounded growth of postgres/kafka logs; no central retention/audit trail.
- Verification: `docker inspect -f '{{json .HostConfig.LogConfig}}' task-board-prod-kafka-1` -> `{"Type":"json-file","Config":{}}`; `cat /etc/docker/daemon.json` -> not found.
- Remediation: Set `log-driver/log-opts` in `/etc/docker/daemon.json` (applies on next recreate) and ship logs (journald or Loki) with a retention policy.
- Prerequisites: Docker daemon restart window (live-restore decision)
- Complexity: S
- Evidence: ```task-board-prod-kafka-1: json-file {} ... task-board-prod-auth-svc-1: json-file {"max-file":"3","max-size":"10m"}```
- **Remediation status:** PARTIAL — json-file rotation added to postgres/redis/coturn (recreated anyway). kafka/livekit/clamav untouched (recreate cost); daemon.json log-opts is a host step (snippet in runbook); log shipping only via the observability profile (loki).

### OPS-10 — CI deploy credential is an unrestricted shell on a NOPASSWD-sudo account; host key is not actually pinned
- Severity: P2 | Status: Confirmed (facts); exploit Potential | Platform: ci/infra | Component: deploy-prod.yml, deploy-site.yml, release.yml, sshd
- Location: `GH:deploy-prod.yml:80-90`, `GH:deploy-site.yml:73-82`, `GH:release.yml:190-198, 585-590`; `~/.ssh/authorized_keys` on the host
- Explanation: The workflows ssh as the host's `blisswork` user. That user has `(ALL) NOPASSWD: ALL`. `authorized_keys` holds 10 keys, none with `command=`/`restrict`, so the GitHub secret `VPS_SSH_KEY` (if one of them) is a full root shell. Host key "pinning" is `ssh-keyscan -H "$VPS_HOST" >> known_hosts` at run time, i.e. trust-on-first-use every run, so `StrictHostKeyChecking=yes` provides no authentication of the server (comment claims it does).
- Impact: A leaked repository secret, a malicious workflow edit on Prod-Sid (no environment protection/required reviewers), or a MITM on the runner->host path gives root on production. The host is also the Docker host, so containers' secrets are exposed.
- Verification: `sudo -n -l` shows NOPASSWD ALL; `grep -c 'command=\|restrict' ~/.ssh/authorized_keys` -> 0 of 10.
- Remediation: Dedicated deploy user with a forced command (`command="make -C ... prod-deploy",restrict`) and only the docker/make rights it needs; store the host's public key in a secret/variable and write it to known_hosts instead of scanning; put deploy jobs in a GitHub `environment` with reviewers and branch protection on Prod-Sid.
- Prerequisites: owner access to GitHub settings
- Complexity: M
- Evidence: ```ssh-keyscan -H "$VPS_HOST" >> ~/.ssh/known_hosts 2>/dev/null    # deploy-prod.yml:87
(ALL) NOPASSWD: ALL```
- **Remediation status:** PREPARED — Host key now pinned from VPS_HOST_KEY secret in all three workflows (fail closed). Forced-command wrapper and authorized_keys template prepared; installing a new key and removing sudo are human steps.

### OPS-11 — The next deploy will recreate every stateful container (postgres, redis, kafka, livekit, coturn) in the same rollout as the app, under a 60 s health ceiling
- Severity: P2 | Status: Probable | Platform: infra | Component: Makefile deploy_core
- Location: `Makefile:1021-1031` (`compose up -d ... "${CORE_SERVICES[@]}"` includes postgres redis kafka livekit coturn clamav); `Makefile:380-382, 1192-1200` (health ceiling 60 s, clamped, cannot be raised); `docker-compose.prod.yml` postgres/redis command and `oom_score_adj`/reservation diffs
- Explanation: The running containers predate the compose changes of 2026-11-26 and 2026-12-05 (e.g. live postgres `max_connections=200` vs source `1000`; live redis `maxmemory=2147483648` vs source removed; `oom_score_adj: -300` and memory reservations not applied; `HostConfig.Memory=0`). `compose up -d` over the whole core set will therefore recreate postgres, redis and kafka (and probably livekit/coturn) at once, which the compose header explicitly says was avoided. A Postgres recreate with a heavier config and a cold cache must become healthy inside the hard 60 s gate or the ERR trap triggers a rollback (which rolls images back but not the already-applied migrations, OPS-04). Compose comments are also stale (`6144M limit` / `~4GB of cache`, lines 556-562, but no limit exists).
- Root cause: Config drift between source and running prod (several source-only edits since 3d28c0ce).
- Impact: Unplanned brief outage of DB/Redis/Kafka (WebSocket drop, outbox stalls) during an unattended push-triggered deploy.
- Verification: `docker exec ... psql -c "show max_connections"` -> 200 vs compose 1000; `redis-cli config get maxmemory` -> 2147483648.
- Remediation: Do a planned, attended first deploy; stage stateful-tier changes in a maintenance window; make the health ceiling configurable per service (DB/Kafka need more) while keeping rollback.
- Prerequisites: none
- Complexity: S
- Evidence: ```postgres:  -c max_connections=1000   (source)   vs   live: 200
redis: --maxmemory removed (source)   vs   live: 2147483648```
- **Remediation status:** RESOLVED-SRC — App services start with --no-deps and postgres/redis/kafka/livekit/coturn use --no-recreate, so deploys no longer restart stateful containers; DEPLOY_RECREATE_STATEFUL=1 opts in. Static-tested only.

### OPS-12 — Memory/CPU/pids are unlimited for every service except doc-converter; no swap; test and load-test workloads share the prod Docker daemon
- Severity: P2 | Status: Confirmed (facts); failure Potential | Platform: infra | Component: resource management
- Location: `docker-compose.prod.yml:171-172`; host `free -h` (Swap 0B), `docker ps -a`
- Explanation: Container memory shows `HostConfig.Memory=0` and no ulimits/pids limit on all inspected prod containers. FD limits are fine (ws-gateway/kafka/caddy soft 524287-524288, redis 10032, postgres soft 1024/hard 524288, `fs.file-max` effectively unlimited; ws-gateway currently has 135 fds). RAM 29 GiB total, ~21 GiB "available" mostly page cache, no swap, hypervisor balloon in use. `oom_score_adj` and `memory.low` reservations are in source only (not applied). The same Docker daemon hosts `test-pg`, `bliss-itest-kafka/redis/pg` (still running), and exited `ws-load-test-*` containers; 783 local volumes (40.5 GB, 89 % reclaimable) and 23.4 GB of build cache accumulate. Root disk is 70 % used (200 G of 290 G, 90 G free), so disk is not currently critical.
- Impact: One runaway service/build/test kills a random process (OOM killer) on a no-swap host; ws-gateway FD exhaustion is not bounded by anything but the VM.
- Verification: `docker inspect -f '{{.HostConfig.Memory}} {{json .HostConfig.Ulimits}}' task-board-prod-*`; `/proc/<pid>/limits`; `docker system df`.
- Remediation: Keep a global safety net: apply the already-written `oom_score_adj`/reservations via the deploy; give build/test workloads a separate Docker context or cgroup slice with a memory cap; prune unused volumes/build cache on a schedule (carefully; check creation time first); add a swap file or zram.
- Prerequisites: owner decision (limits were removed deliberately 2026-11-26)
- Complexity: M
- Evidence: ```task-board-prod-postgres-1: mem=0 ulimits=null pids=<nil>
Mem: 29Gi total, Swap: 0B```
- **Remediation status:** NEEDS-DECISION — Owner removed limits on purpose and CI forbids them in the deploy set, so none added. Opt-in docker-compose.pids-limit.yml (APP_PIDS_LIMIT, pids only) is not layered by deploy tooling. Recommend leaving off; cap pids only after measuring.

### RS-02 — No CI executes any Rust gate; ~278 DB/Kafka/Redis-backed tests are `#[ignore]`d by default
- Severity: P2 | Status: Confirmed | Platform: ci | Component: Jenkinsfile, rust-services/tools/dev
- Location: `Jenkinsfile` (0 matches for `rust|cargo`); `rust-services/tools/dev/{cargo.sh,audit.sh,itest-infra.sh}`; ignore reasons e.g. `rust-services/sticky-svc/tests/postgres.rs`
- Explanation: `grep -c -i 'rust\|cargo' Jenkinsfile` = 0; no `.github/workflows`, no `.gitlab-ci`. fmt/clippy (`unwrap_used` etc. are only `warn`, workspace Cargo.toml:97-99), `cargo deny`, `cargo audit` and the tests live only as local helper scripts. Ignored tests total 278 (deployed svcs: sticky-svc 3, telemetry-svc 24, integrations-svc 33, email-worker 5; source-only: auth 128, task 37, billing 10, notification 7, messaging 1, ws-gateway 2; crates: kafka 15, redis 9, others 4). Top reasons: `"needs PostgreSQL"` (131), `"requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"` (92), throwaway Redis/Kafka (≈19). So even a plain `cargo test` in CI would skip every DB/consumer/outbox/RLS test.
- Root cause: Rust was added outside the Jenkins release pipeline; infra-backed tests need a runner nobody schedules.
- Impact: the clippy `unwrap_used`/`expect_used`/`panic` lints are `warn` not `deny`, so nothing prevents a regression into crash-on-input code from merging; advisory/licence/yanked checks (deny.toml) never run automatically; security-critical paths (RLS tenancy, outbox, consumer commit) are untested unless a human runs them.
- Verification: `grep -c -i 'rust\|cargo' Jenkinsfile`; `grep -rhn '#\[ignore' --include=*.rs rust-services | sort | uniq -c`.
- Remediation: add a Jenkins (or other) stage on a non-prod builder: `cargo fmt --check`, `clippy -D warnings`, `cargo test`, `tests/run-postgres-tests.sh`/`run-redis-tests.sh` with `--include-ignored`, `cargo deny check`, `cargo audit`; promote `unwrap_used`/`expect_used`/`panic` to `deny` for non-test code (already satisfied today, so free).
- Prerequisites: a build host separate from prod
- Complexity: M
- Evidence: ```$ grep -c -i 'rust\|cargo' Jenkinsfile → 0   |  #[ignore = "needs PostgreSQL"] ×131```
- **Remediation status:** PARTIAL — rust-services.yml gained a service-suites matrix running the 13 per-service run-*.sh (DB/Redis/Kafka) so #[ignore] tests execute; real job, never run on a runner, not deploy-gating unless DEPLOY_REQUIRE_RUST_GATE=true. Differential runners not wired.

### RS-03 — `make prod-deploy` compiles Rust (librdkafka + vendored OpenSSL, 6 images) on the production host and drains replicas
- Severity: P2 | Status: Confirmed | Platform: infra | Component: Makefile, rust-services/*/Dockerfile
- Location: `Makefile:459-460,481-482`; `rust-services/sticky-svc/Dockerfile` (`ARG CARGO_BUILD_JOBS=3`, `cargo build --release --locked`), `doc-converter/Dockerfile` (`CARGO_BUILD_JOBS=6`)
- Explanation: Rust images are built by `docker compose ... build` on the deploy host (`RUST_DEFAULT_SERVICES := doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker`). Each build compiles the full dependency tree (rdkafka `cmake-build`+`ssl-vendored`, sqlx, lettre, reqwest). `RUST_DRAIN_SERVICES ?= auth-svc task-svc telemetry-svc integrations-svc sticky-svc notification-svc` makes the rollout STOP all running replicas of those services before starting the other implementation (documented as "a short per-service outage").
- Root cause: no registry/build host; the Rust path only exists when `REGISTRY`/`PRELOADED` are unset (`Makefile:482`).
- Impact: build load on the prod VM (project memory records the hypervisor powering the VM off twice after parallel Rust work); a build failure mid-rollout hits the per-service fallback path; telemetry/integrations/sticky each take a full outage during deploy. Static risk (not measured).
- Verification: read Makefile 422-482 and the Dockerfiles; `grep -n 'cargo build' rust-services/*/Dockerfile`.
- Remediation: build images off-host, push by digest, deploy with `PRELOADED`/registry flow; make the Rust services part of that flow (see RS-04).
- Prerequisites: build host / registry
- Complexity: L
- Evidence: ```DEPLOY_RUST_SERVICES := $(if $(or $(REGISTRY),$(PRELOADED)),,$(filter-out none,$(RUST_SERVICES)))```
- **Remediation status:** MITIGATED — Build-mode deploy now runs a resource guard (RAM, memory PSI, load, disk) before compiling on the production VM; override is explicit. Registry/build-host deploys remain the real fix (owner decision).

### RS-04 — Registry/PRELOADED (Jenkins) release path excludes Rust services but the compose layering still names Rust images
- Severity: P2 | Status: Potential | Platform: infra/ci | Component: Makefile, docker-compose.rust.d/*
- Location: `Makefile:85-91` (`RUST_ACTIVE_NOW` read from `.deploy/rust-active`, layers `-f docker-compose.rust.d/<svc>.yml`), `Makefile:482`; `docker-compose.rust.d/sticky-svc.yml` (`image: ${REGISTRY_PREFIX}/sticky-svc-rust:${IMAGE_TAG}` + `build:`)
- Explanation: With `REGISTRY` or `PRELOADED` set, `DEPLOY_RUST_SERVICES` is empty, so a digest-based release builds/deploys no Rust image, yet the compose command line still layers the rust.d override for every service listed in `.deploy/rust-active` (present, 6 names). The override points at `<prefix>/<svc>-rust:<tag>` which the release manifest does not produce.
- Root cause: Rust-first fallback logic and the Jenkins immutable-release flow were built independently.
- Impact (unverified, not executed): a Jenkins/registry deploy either fails to resolve the `-rust` image for six services or silently re-activates a stale locally cached Rust image; neither is a controlled outcome. I did not run `make` (read-only).
- Verification: static reading only.
- Remediation: make the release manifest include Rust service digests, or have the registry path clear `RUST_ACTIVE_NOW` and pin legacy explicitly; add a CI check that the compose command for each mode resolves.
- Prerequisites: RS-03
- Complexity: M
- Evidence: ```RUST_ACTIVE_NOW := $(shell cat .deploy/rust-active 2>/dev/null) ... $(foreach s,$(RUST_ACTIVE_NOW), -f docker-compose.rust.d/$(s).yml)```
- **Remediation status:** MITIGATED — Registry/PRELOADED release is refused on a host running Rust services unless RELEASE_LEGACY_ACK=1 (Makefile, deploy-release.sh pass-through, Jenkins parameter). Release manifest still carries no Rust digests.

### RS-05 — 66 GB Cargo debug build cache lives on the production disk
- Severity: P2 | Status: Confirmed | Platform: infra | Component: rust-services/target
- Location: `rust-services/target` (git-ignored via `rust-services/.gitignore:2 /target/`; not tracked)
- Explanation: `du -sh target` = 67G (`target/debug` 66G, `target/release` 244M), modified as recently as 2026-12-05 05:55. `/` is 290G with 201G used / 90G free (70%). The 2026-11-20 Kafka outage was caused by this disk filling (project memory).
- Root cause: compiling/testing the workspace directly on the prod VM with a persistent target dir.
- Impact: 33% of used space is regenerable build output; a further full build/test run can add tens of GB and recreate the disk-full condition that killed Kafka. Not a repo-state problem (untracked, ignored; `git status` clean).
- Verification: `du -sh rust-services/target/*`, `df -h /home`, `git check-ignore -v target`.
- Remediation: delete `target/debug` (read-only audit: not done), build on a separate host, or set `CARGO_TARGET_DIR` on a dedicated volume with a quota.
- Prerequisites: none
- Complexity: S
- Evidence: ```66G target/debug ; /dev/sda1 290G 201G 90G 70% /```
- **Remediation status:** PREPARED — scripts/ops/clean-cargo-target.sh reports sizes (dry-run default) and removes only rust-services/target/debug with --apply; refuses while cargo runs. Nothing deleted.

### SEC-B-07 — web-builder runs `npm ci/build` on the production host with the entire repository (incl. .env.prod, keys/, TLS private keys) mounted read-write and all secrets in its environment
- Severity: P2 | Status: Confirmed | Platform: infra/ci | Component: docker-compose.prod.yml web-builder
- Location: `docker-compose.prod.yml:190-215` (env_file `.env.prod` at :198-199, volume `./:/workspace` at :209, command `npm ci --ignore-scripts && npx --no-install patch-package && npm run build`)
- Explanation: The builder container executes third-party code (vite, tailwind, swc plugins, patch-package) from a 1700-package lockfile while having every secret in env and the whole working tree, including `.env`, `.env.prod`, `keys/` (JWT private key is 0600 uid 10001 so protected), `infra/postgres/certs/*.key` and the Docker build contexts, bind-mounted read-write. `--ignore-scripts` removes install-script execution but not build-time plugin code; the lockfile is the only guard (and see SEC-B-17).
- Impact: A compromised or malicious npm dependency (or a hijacked build plugin) can exfiltrate every production secret and plant files in the repo/infra configs that the next `compose up` mounts (Caddyfile, nginx conf, init SQL). It is the weakest supply-chain link into production secrets.
- Verification: Read compose lines; the container is `restart: "no"` and not currently running, so impact is per-deploy.
- Remediation: Build the web bundle in CI/Jenkins (apps/web/Dockerfile already exists and does not need secrets) and ship the image; if kept, mount only `apps/`, `packages/`, lockfile read-only, pass only `VITE_*` variables, no env_file.
- Prerequisites: none.
- Complexity: S
- Evidence: ```env_file:
      - path: .env.prod
    volumes:
      - ./:/workspace```
- **Remediation status:** RESOLVED-SRC — web-builder: no env_file, no repo mount; read-only /src copied to a throwaway /workspace by an entrypoint on every run; dist kept in new volume web_build_dist so Makefile build/publish still work; only VITE_* passed. UNTESTED (no Docker run).

### SEC-B-08 — Five Go service images run on alpine:3.20, which reached end of life in April 2026
- Severity: P2 | Status: Confirmed (version) / Probable (EOL date from release schedule) | Platform: infra | Component: Dockerfiles of ws-gateway, messaging-svc, notification-svc, sticky-relay, region-bridge
- Location: `services/ws-gateway/Dockerfile:51`, `services/messaging-svc/Dockerfile:51`, `services/notification-svc/Dockerfile:45`, `services/sticky-relay/Dockerfile:33`, `services/region-bridge/Dockerfile:34`
- Explanation: Runtime stage is `alpine:3.20@sha256:d9e853...` (digest-pinned; no automatic updates). Alpine 3.20 was supported through 2026-04-01; today is 2026-12-05, so musl/openssl/busybox/ca-certificates in the running ws-gateway, messaging-svc and notification-svc (the internet-facing realtime/chat tier) no longer receive security fixes. Digest pins everywhere (python:3.13-slim, node:22-alpine, nginx 1.27, postgres, redis) also mean no automatic patching: there is no scheduled rebuild/bump process in the repo (Jenkinsfile only scans at build time).
- Impact: Known-CVE exposure in base OS packages accumulates; static binaries limit but do not remove it (ca-certificates, busybox wget used by healthchecks).
- Verification: grep of FROM lines; compare with Alpine release schedule (not verified online).
- Remediation: Move to alpine:3.22+/distroless static, add a Renovate/Dependabot-style digest bump job and a periodic rebuild.
- Prerequisites: rebuild (not on prod host).
- Complexity: S
- Evidence: ```FROM alpine:3.20@sha256:d9e853e87e55526f6b2917df91a2115c36dd7c696a35be12163d44e6e2a4b6bc```
- **Remediation status:** MITIGATED — Five Go Dockerfiles: EOL alpine:3.20@sha -> alpine:3.22 (tag only; no digest verifiable offline). Needs rebuild; add the digest on the build host (command in the Dockerfile comment). Not built.

### TEST-04 — Deploy gate is only the "CI" workflow; Rust, security, infra-policy and CodeQL workflows do not gate deploy, and `rust-services.yml` self-declares "never executed"
- Severity: P2 | Status: Confirmed | Platform: ci | Component: .github/workflows
- Location: `../.github/workflows/deploy-prod.yml:38-63` (`workflow_run: workflows: ["CI"]`, `conclusion == 'success'`); `../.github/workflows/rust-services.yml:9-10`
- Explanation: deploy-prod waits on the `CI` workflow only. `rust-services.yml` (fmt/clippy/cargo test/deny/audit + shared-crate DB/Kafka/Redis + parity jobs), `security-extra.yml` (gitleaks, semgrep, SBOM), `infra-policy.yml`, `codeql.yml` run as independent workflows: their failure does not block deploy. Six Rust images run in prod (sticky-svc, sticky-relay, telemetry-svc, integrations-svc, email-worker, doc-converter) and `rust-services.yml` states "written alongside the code and NOT yet executed on GitHub runners". `workflow_dispatch` on deploy-prod also bypasses CI entirely. `make prod-deploy` itself runs no tests (only health + smoke). Also path-filtered: Rust workflow only runs on Rust/shared paths.
- Root cause: separate workflows, `workflow_run` bound to one name.
- Impact: Rust production images can be built/deployed without any automated Rust test passing; secret-scan failures do not stop a deploy.
- Verification: `sed -n 38,65p ../.github/workflows/deploy-prod.yml`; `grep -n workflow_run ../.github/workflows/*.yml`.
- Remediation: use branch protection required checks for all workflows, or list them in `workflow_run.workflows` and require all success; make deploy-prod verify the head SHA's check-runs.
- Prerequisites: GitHub repo settings access
- Complexity: M
- Evidence: ```workflow_run:\n    workflows: ["CI"]``` / ```# STATUS: written alongside the code and NOT yet executed on GitHub runners.```
- **Remediation status:** MITIGATED — deploy-prod verify checks CI, Security, Infra policy (success-if-present) and Rust/CodeQL when they ran or when the repo variables make them mandatory, for the exact SHA; dispatch no longer bypasses CI. Untested in Actions.

### TEST-15 — Desktop release workflow is not gated on tests and runs none
- Severity: P2 | Status: Confirmed | Platform: ci/desktop | Component: release.yml
- Location: `../.github/workflows/release.yml:40-52,169-170`; also release-macos.yml, build-msix.yml, deploy-site.yml (no test steps: grep for `npm test|vitest|pytest|go test` in them returns nothing)
- Explanation: release.yml triggers on push to Prod-Sid / tags / dispatch; the former `workflow_run: ["CI"]` gate was deliberately removed. Installers are signed and published to the update feed without any test job. (The only gate is `preflight` — secrets/config checks — and `check-*.mjs` build-artifact checks.) apps/desktop's own `test` script runs `node node_modules/electron/install.js && vitest run --passWithNoTests`.
- Impact: auto-updating clients can receive a build whose tests failed in CI.
- Verification: `grep -nE "npm test|vitest|jest" ../.github/workflows/release*.yml` (none).
- Remediation: add `needs`/`workflow_run` on CI for the same SHA or run `npm test -w @taskboard/desktop -w @taskboard/app` in `preflight`.
- Prerequisites: none
- Complexity: S
- Evidence: ```# This used to be `workflow_run: workflows: ["CI"]`, gated on CI passing first.```
- **Remediation status:** RESOLVED-SRC — release.yml gate job requires the CI workflow (which runs the JS/Go/Python tests) to succeed for the exact commit before builds with signing credentials and before publishing.

### APP-10 — Mobile has no reproducible build/sign/distribution pipeline and release metadata is inconsistent
- Severity: P3 | Status: Confirmed | Platform: mobile | Component: `android/app/build.gradle`, `eas.json`, `app.json`
- Location: `apps/mobile/android/app/build.gradle:104-106` (`versionCode 1`, `versionName "0.1.0"`), `apps/mobile/eas.json:3` (`appVersionSource: remote`), `apps/mobile/android/app/build.gradle:9-17` (google-services optional), `GIT/.github/workflows/` (no mobile build workflow)
- Explanation: No workflow builds or signs the Android/iOS app (only workspace `typecheck`/`jest` touch it). `android/app/google-services.json` is absent from the tree, so a build from this checkout "CANNOT receive push notifications while the app is closed" (the gradle warning says so). `versionCode 1` is hard-coded while `eas.json` uses remote version source + `autoIncrement`, which conflict for bare-workflow Gradle builds. Package/bundle id and URL scheme embed a personal identifier (`com.mayank2109.blissworkmobile`), which becomes permanent once published. Release signing is correctly env-supplied and fails closed (Verified-OK).
- Root cause: App not yet on a release track.
- Impact: Not shippable as-is; first store build risks wrong id / no push / version collisions.
- Verification: `ls apps/mobile/android/app/google-services.json` (absent); `grep -rn mobile GIT/.github/workflows/*.yml` shows only workspace-wide steps.
- Remediation: Decide final applicationId before first upload; add an EAS/Gradle workflow with signing from secrets and google-services.json injected; remove the `versionCode` duplication.
- Prerequisites: Release decision.
- Complexity: M
- Evidence: ```versionCode 1\n        versionName "0.1.0"```
- **Remediation status:** PARTIAL — Added apps/mobile/RELEASE.md runbook; unified versions (app.json version, eas appVersionSource local) + jest consistency test. Open: no CI workflow, google-services.json, final application id (personal id com.mayank2109...) is an owner decision.

### ARCH-12 — `.env.prod.example` omits variables production needs; many code-read variables are declared nowhere
- Severity: P3 | Status: Confirmed | Platform: infra | Component: configuration
- Location: `.env.prod.example` vs `.env.prod` (names only).
- Explanation: Present in `.env.prod` but absent from `.env.prod.example`: DATA_BLIND_INDEX_KEY (load-bearing: email login lookup; only in the dev `.env.example:148`), BILLING_DB_PASSWORD, INTEGRATIONS_DATABASE_URL, INTEGRATIONS_DB_PASSWORD, INTEGRATIONS_PORT, STICKY_DATABASE_URL, STICKY_DB_PASSWORD, STICKY_INTERNAL_BASE, TB_STICKY_BASE, VITE_STICKY_BASE, EXTMAIL_ENABLED/_AUTH_URL/_FREE_PROVIDERS/_OAUTH_REDIRECT_BASE/_WEB_BASE, EMAIL_PROVIDER, INVITE_BASE_URL, WEB_ORIGIN, DEPLOY_PUBLIC_IPS, BACKUP_RETENTION, DRY_RUN, STALE_AFTER_S, SWEEP_BATCH_LIMIT, SWEEP_INTERVAL_S, TELEMETRY_RAW_RETENTION_DAYS. A DR rebuild from the template leaves integrations-svc/sticky-svc without DB URLs and generates a different blind-index key (user lookups break). Variables read by deployed code but declared in none of compose/.env.prod/.env.prod.example (from a regex scan; some have safe defaults): auth-svc AUDIT_ARCHIVE_DATABASE_URL, AUTHZ_REDIS_URL, AUTH_SVC_DOC_CONVERTER_URL, ALERTMANAGER_URL, PROMETHEUS_URL, GRAFANA_PUBLIC_URL, JWT_KID_PREVIOUS, JWT_PUBLIC_KEY_PATH_PREVIOUS, AEIV_FEED_LOOKBACK_MINUTES, AEIV_MAX_SEATS, AEIV_PAYMENT_REFERENCE_PATTERN, AEIV_REQUIRE_PAYMENT_EVIDENCE, BILLING_BACKUP_* (4), BILLING_AEIV_NOTICE_MAX_ATTEMPTS, BILLING_DELETION_EXECUTE; messaging-svc DATA_KEK_PROVIDER/VERSION, DATA_KMS_BACKEND/KEY_ID, VAULT_ADDR/TOKEN, EXTMAIL_ALLOW_PRIVATE_HOSTS, EXTMAIL_CONNECT_PER_HOUR, PREVIEW_* (9), MEETING_PLAN_CACHE_SECONDS, CALL_RECONNECT_GRACE_SECONDS, CALL_PRESENCE_RECONCILE, GC_*; ws-gateway WS_TICKET_KEYS, WS_ALLOW_QUERY_TOKEN, REDIS_CA_CERT, REDIS_TLS_SKIP_VERIFY, TB_MESSAGING_INTERNAL_BASE, DELIVERY_PORT; email-worker EMAIL_DLQ_TOPIC, POISON_MAX_FAILURES, RELAY_MAX_CONCURRENCY, OFFLINE_THRESHOLD_SECONDS; task-svc TASK_SVC_OUTBOX_CONCURRENT_PUBLISH; Rust telemetry-svc (19 tuning vars), rust auth-svc (33 incl. SITE_ID, SITE_ENDPOINTS, SUPER_ADMIN_EMAIL, SUPER_ADMIN_PASSWORD_HASH, ORG_DELETE_GRACE_DAYS ...), region-bridge BRIDGE_* / NATS_*. Declared in `.env.prod.example` but unused by .env.prod (so defaulting): AEIV_API_BASE, AEIV_API_SECRETS, AEIV_EVENT_SECRETS, MEDIA_S3_*, OUTBOX_LISTEN, OUTBOX_POLL_INTERVAL_MS, WS_FANOUT_MODE, WS_ADVERTISE_ADDR, WS_FANOUT_PARK_*, TRUSTED_PROXY_HOPS, RAZORPAY_* (flags default off), FCM_SERVICE_ACCOUNT_JSON.
- Impact: undocumented knobs; non-reproducible environment; ws ticket feature is off in prod simply because WS_TICKET_KEYS is undeclared (running image predates it anyway).
- Verification: scan script output kept at /tmp/claude-1000/s/669172312203/scratchpad/env_missing.json (regex based: pydantic fields with implicit env names are not captured, so a few may be false positives).
- Remediation: generate .env.prod.example from the config schemas (single source), add a CI diff of code-read vs documented names.
- Prerequisites: none.
- Complexity: S
- Evidence: ```comm -23 .env.prod-names .env.prod.example-names -> DATA_BLIND_INDEX_KEY ... STICKY_DATABASE_URL ...```
- **Remediation status:** PARTIAL — Every variable wired in the compose files is declared in .env.prod.example (required ones as CHANGE_ME placeholders, tunables commented with meaning); CAPTCHA_EXEMPT_PLATFORMS now empty. Variables read by code but not wired in compose are not enumerated.

### DB-16 — Backup design weaknesses (when it is installed): unauthenticated AES-CBC, per-DB non-atomic dumps, local pruning not tied to offsite, plain-format serial restore
- Severity: P3 | Status: Confirmed | Platform: infra | Component: scripts/backup-db.sh, backup-offsite.sh, restore-db.sh
- Location: `scripts/backup-db.sh:98-99,147,197` (openssl enc -aes-256-cbc -pbkdf2, no MAC), `:253-260` (local prune by mtime), `scripts/backup-offsite.sh`, `scripts/restore-db.sh`
- Explanation: (1) `openssl enc -aes-256-cbc` provides no integrity; tampering is only caught by the SHA-256 in the Ed25519-signed manifest (good, but restore-db.sh itself does not verify the manifest — it pipes straight into psql). (2) Each database is dumped by a separate `pg_dump`, so the nine dumps are not a single consistent snapshot across services (cross-service ids can dangle after restore; restore-test checks FK-sat only within DBs). (3) Local retention deletes sets older than KEEP_DAYS (14) after a successful local run regardless of whether offsite succeeded (offsite is a separate ExecStart; a failed offsite does not stop local pruning, and the remote has no retention/immutability). (4) Plain-format dumps restore serially via `psql --single-transaction` into an existing (must-be-empty) DB — slow RTO at scale; no guard against restoring over a populated DB beyond ON_ERROR_STOP. (5) Crypto-shred caveat: the backup header says shredded orgs stay unreadable "even from a backup", but backups taken before the shred (up to 14 days + offsite copies) contain the org_keys row. Memory use is not a concern: dumps stream container→openssl→file (no buffering). The restore-test design (isolated `--network none` container, signed evidence; scripts/restore-test.sh:1-30) is good but unproven on this host.
- Remediation: use `age`/`openssl enc -aead`-style or gpg AEAD; `pg_dump --snapshot`/quiesce or accept per-DB RPO and document; make restore-db.sh verify manifest; use `-Fc` + `pg_restore -j`.
- Prerequisites: DB-01
- Complexity: M
- Evidence: ```openssl enc -aes-256-cbc -pbkdf2 -salt -pass env:BACKUP_ENCRYPTION_KEY```
- **Remediation status:** PARTIAL — Backups now GnuPG AES-256 with integrity check, verified before restore, legacy files still restorable, prune tied to confirmed off-host copy, signed manifest with checksums, globals dump kept. Per-DB (non-atomic) dumps and serial restore remain.

### OPS-13 — Production runs the Rust migration partially: CI for those images is not executed on GitHub and is not a deploy gate
- Severity: P3 | Status: Confirmed | Platform: ci | Component: rust-services.yml
- Location: `GH:rust-services.yml:8-10` (header: "NOT yet executed on GitHub runners"); `Makefile:497-499` (`RUST_DEFAULT_SERVICES`); `GH:deploy-prod.yml:40-43`
- Explanation: The six services prod runs from Rust (doc-converter, integrations-svc, telemetry-svc, sticky-svc, sticky-relay, email-worker; `.deploy/rust-active`) are built on the prod host from `rust-services/*/Dockerfile`. Their fmt/clippy/test/parity jobs live in a separate path-filtered workflow that the deploy does not wait on. Makefile comments state none of the Rust services is parity validated and fallback only covers build/health failure. Rust toolchain consistency: `rust-toolchain.toml` 1.100.0, toolchain Dockerfile base `rust:trixie@sha256:0b0e...` documented as 1.100.0 (not re-verified), Go 1.26 consistent across go.mod/CI/Dockerfile, Python 3.13 and Node 22(.13.0) consistent.
- Impact: Behavioural regressions in Rust services reach production without a green parity run.
- Remediation: Make `rust-services.yml` jobs required for the deploy (single aggregate gate) or run them in the existing CI workflow.
- Prerequisites: OPS-06
- Complexity: S
- Evidence: ```# STATUS: written alongside the code and NOT yet executed on GitHub runners.```
- **Remediation status:** MITIGATED — deploy-prod verify requires the Rust workflow to have succeeded whenever it ran for the SHA, mandatory with DEPLOY_REQUIRE_RUST_GATE=true; added per-service Rust suites. Rust workflows remain unexecuted on runners.

### OPS-14 — Systemd unit templates and docs describe a different host (documentation drift); a verbatim install would fail
- Severity: P3 | Status: Confirmed | Platform: infra/docs | Component: infra/systemd, docs
- Location: `infra/systemd/blisswork-backup.service:3-8,27,30` (`/home/ubuntu/BlissWork/...`, `Requires=snap.docker.dockerd.service`); `infra/systemd/README.md:3` ("Units installed on the production VPS"); `docker-compose.prod.yml:260` ("Caddy is the ONLY service that publishes host ports" while postgres publishes 5432, livekit 7880/7881 and coturn publish too); `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md:551` ("per-service memory/CPU limits that track real usage"); `docs/OBSERVABILITY-ALERTS.md:7` (Prometheus "loaded 32 rules"); `docker-compose.prod.yml:556-562` (6144M limit)
- Explanation: On this VM the checkout is `/home/blisswork/projects/Bliss-Work/Bliss-Work`, Docker is the apt `docker.service` (snap unit inactive/absent), and the downloads/nginx mount path `/home/ubuntu/BlissWork/downloads` is root-owned. `Requires=snap.docker.dockerd.service` makes the unit unstartable here (installers `install-backup-timers.sh`/`install-reconcile-timers.sh` rewrite this, but have not been run, see OPS-01). The listed docs describe the old VPS or removed limits as current state.
- Impact: Operators following the docs conclude backups/alerts exist when they do not.
- Remediation: Mark the docs as host-specific with a dated "verified on" line; add a `make prod-verify-host` that checks timers/containers/firewall and fails loudly; fix the stale comments.
- Prerequisites: none
- Complexity: S
- Evidence: ```Requires=snap.docker.dockerd.service   (blisswork-backup.service:7)
Units installed on the production VPS.   (infra/systemd/README.md:3)```
- **Remediation status:** RESOLVED-SRC — Systemd units are templates (@REPO@, @BACKUP_KEY_FILE@), use docker.service, snap references removed; the installer renders and rejects /home/ubuntu, snap and unsubstituted placeholders. systemd-analyze not run.

### OPS-15 — CI coverage and supply-chain gaps (lower severity)
- Severity: P3 | Status: Confirmed | Platform: ci | Component: ci.yml
- Location: `GH:ci.yml:80-90, 364-376` (Go lint/test matrices omit `sticky-relay` and `region-bridge`; `security-go` includes them); `ci.yml:607-641` (Trivy image scan `exit-code: "0"`, matrix omits telemetry-svc, sticky-svc, graph-gw and all Rust images); `ci.yml:657` (`go install ...govulncheck@latest`); `ci.yml:448-455` (`minio/minio:latest`, `minio/mc:latest`); `ci.yml:68` (`ruff format --check` non-blocking); no image signing/provenance (cosign) in Jenkinsfile or release flow
- Explanation: Verified from the files. A deployed Go service (sticky-relay is still the legacy image option) has vulnerability scan but no test/lint job; image CVEs are informational only.
- Impact: Regressions and base-image CVEs can ship; floating scanner/test image tags make CI non-reproducible.
- Remediation: Add the missing services to the matrices, make Trivy image scan blocking at CRITICAL for deployed images, pin `govulncheck`, MinIO and mc by version/digest.
- Prerequisites: none
- Complexity: S
- Evidence: ```matrix: service: [notification-svc, messaging-svc, ws-gateway, shared/kafkaauth, shared/internalauth]   # lint-go / test-go
exit-code: "0"   # Trivy image scan```
- **Remediation status:** PARTIAL — Added sticky-relay, region-bridge, shared Go modules; CRITICAL image scan blocks; govulncheck, MinIO and mc pinned; sticky-svc/telemetry-svc scanned. No cosign/provenance; ruff-format still non-blocking (owner decision).

### OPS-16 — Hard 60-second health ceiling plus migrations at container boot can turn a slow migration into a failed deploy and rollback
- Severity: P3 | Status: Potential | Platform: backend/ci | Component: Makefile deploy_wait_healthy
- Location: `Makefile:381-383` (`HEALTH_TIMEOUT_MAX := 60`), `Makefile:1192-1200`, `Makefile:1022`
- Explanation: Each replica applies its pending migrations before reporting healthy; any migration (index build, backfill, e.g. telemetry `0015_rec_by_slot`) exceeding the clamp fails the gate even though it is progressing, and the rollback then runs against a half-migrated schema. The clamp cannot be raised by operators (`HEALTH_TIMEOUT` clamped down to 60).
- Remediation: Run migrations as a separate pre-roll step (one-off job, advisory-locked, with its own timeout and backup) and keep the 60 s gate for readiness only.
- Prerequisites: OPS-04
- Complexity: M
- Evidence: ```HEALTH_TIMEOUT_MAX   := 60```
- **Remediation status:** RESOLVED-SRC — Health ceiling is configurable: default 180 s, cap HEALTH_TIMEOUT_MAX=900 (was fixed 60 s); documented. Static-tested only.

### OPS-17 — Floating or tag-only third-party images; `:latest` defaults in compose
- Severity: P3 | Status: Confirmed | Platform: infra | Component: docker-compose
- Location: `docker-compose.extmail.yml:30` (`clamav/clamav:stable`, running in prod, ~1 GB RSS); `docker-compose.prod.yml:1433-1618` (otel-collector, prometheus, pushgateway, redis-exporter, kafka-exporter, alertmanager, tempo, loki, grafana pinned by version tag but no digest); every app image uses `${IMAGE_TAG:-latest}`
- Explanation: Core infra images (postgres, redis, kafka, caddy base, nginx, livekit, coturn, node) are digest-pinned, which is good; the clamav image is mutable (signature updates are handled in-container, but the engine can change on any pull) and `:latest` is the fallback if `IMAGE_TAG` is unset outside the Makefile (the Makefile errors when `.deploy/last-good` is absent, so this only bites manual `docker compose` use).
- Remediation: pin clamav and observability images by digest; drop the `:-latest` defaults (use `:?`).
- Prerequisites: none
- Complexity: S
- Evidence: ```image: clamav/clamav:stable```

---
- **Remediation status:** PARTIAL — clamav digest-pinned; alpine tag bumped. Observability images still tag-only; first-party ${IMAGE_TAG:-latest} default kept (deploy tooling sets IMAGE_TAG; a ':?' would break ad-hoc runs).

### RS-11 — Rust auth-svc promotion guard exists only in the Makefile; not in the binary and not wired into Jenkins
- Severity: P3 | Status: Confirmed | Platform: ci/infra | Component: Makefile, scripts/ci/check-rust-first.sh, docker-compose.rust.d/auth-svc.yml
- Location: `Makefile:461-473`; `scripts/ci/check-rust-first.sh`; `docker-compose.rust.d/auth-svc.yml`; `Jenkinsfile` (no reference)
- Explanation: the Makefile `$(error ...)` at parse time blocks auth-svc as Rust until `docs/migration/rust/RUST_AUTH_SVC_PARITY_APPROVAL.txt` exists. `grep RUST_AUTH rust-services/auth-svc/src` finds nothing, and `check-rust-first.sh` is referenced by the Makefile comment and its own test but not by `Jenkinsfile`. The Rust auth-svc does reproduce much legacy behaviour (35k lines, 298 tests) but its own guard doc says it lacks AEIV subscription lifecycle/deletion safety.
- Impact: `docker compose -f docker-compose.prod.yml -f docker-compose.rust.d/auth-svc.yml up` (manual) bypasses the guard and swaps in an auth service that "would GRANT ACCESS Python denies" per the Makefile note (doc claim, not verified by me). Process control only, no exploit path from outside.
- Verification: `grep -rn 'RUST_AUTH' rust-services/auth-svc/src` → none; `grep -n check-rust-first Jenkinsfile` → none.
- Remediation: make the Rust auth-svc binary refuse to start in production without an explicit approval env/flag; run `check-rust-first.sh` in the Jenkins pipeline.
- Prerequisites: none
- Complexity: S
- Evidence: ```ifneq ($(filter $(RUST_BLOCKED_SERVICES),$(RUST_SERVICES) $(RUST_DEFAULT_SERVICES) $(RUST_ACTIVE_NOW)),) $(error RUST AUTH-SVC GUARD: ...```
- **Remediation status:** PARTIAL — check-rust-first.sh (auth-svc promotion guard) and its self-test now run in Jenkins and ci.yml. The Rust binary refusing to start without approval is Rust-owner work, not done.

### SEC-B-12 — Infrastructure/edge containers run with default privileges: Caddy (internet edge) as root with all capabilities and writable rootfs; `no-new-privileges` is not used anywhere
- Severity: P3 | Status: Confirmed | Platform: infra | Component: caddy, postgres, redis, nginx, livekit, coturn, kafka, clamav
- Location: live `docker inspect` of running containers; compose `docker-compose.prod.yml:269-372` (caddy), `:164-173` (comment justifying no `no-new-privileges`); `docker-compose.extmail.yml:30`
- Explanation: All 15 app containers are non-root, `cap_drop: ALL`, `read_only: true` (verified live). The edge/infra tier is not: caddy `user=` (root), ro=false, no cap_drop; postgres, redis, nginx, livekit (host network, root), clamav, kafka (appuser but writable, no cap_drop). coturn and livekit use `network_mode: host`. `clamav/clamav:stable` is a floating tag, unlike the digest-pinned images.
- Impact: A memory-safety bug in the Caddy/Coraza binary (internet-facing, parses all untrusted HTTP) gives root-in-container with CAP_NET_RAW/SETUID etc.; livekit on host network widens that to the host network namespace.
- Verification: `docker ps ... | while read n; docker inspect $n --format 'user={{.Config.User}} ro={{.HostConfig.ReadonlyRootfs}} capdrop={{.HostConfig.CapDrop}}'` output recorded: only the app services and doc-converter are hardened.
- Remediation: Add `cap_drop: [ALL]` + `cap_add: [NET_BIND_SERVICE]` and `read_only` with tmpfs/volumes for caddy; `user:` for livekit; pin clamav by digest; revisit `no-new-privileges` (the stated overlayfs incompatibility applies to specific binaries only).
- Prerequisites: recreate window.
- Complexity: M
- Evidence: ```caddy-1 user= ro=false capdrop=[]``` (docker inspect output)
- **Remediation status:** PARTIAL — Caddy: cap_drop ALL + NET_BIND_SERVICE, read_only, tmpfs /tmp (rollback comment inline); clamav digest-pinned. nginx/redis/postgres/kafka/livekit/coturn hardening not attempted (untestable here). Caddy start with these flags UNTESTED.

### SEC-B-13 — cAdvisor (declared in prod compose, not currently running) mounts `/var/run` including docker.sock, and `/` read-only, as root
- Severity: P3 | Status: Confirmed | Platform: infra | Component: cadvisor
- Location: `docker-compose.prod.yml:1557-1570` (`- /var/run:/var/run:ro` at :1565)
- Explanation: A read-only bind of `/var/run` does not stop a process from connecting to the Docker socket, so a cAdvisor compromise is host-root. The container has no `cap_drop`/`read_only`/user. `docker ps` shows the whole observability stack (prometheus, grafana, alertmanager, loki, cadvisor, exporters) is declared but not running on this host (declared-vs-live drift); images such as prom/prometheus:v3.1.0, grafana 11.4.0, otel 0.115.1 are tag-pinned only, not digest-pinned.
- Impact: Potential host takeover path when the monitoring stack is started.
- Verification: Read compose; `docker ps --format '{{.Names}}' | grep -E 'prom|grafana|cadvisor'` -> none.
- Remediation: Mount only `/var/run/docker.sock`-free paths (cadvisor works with `/var/lib/docker` + `/sys` + `/rootfs`) or use a socket proxy; set `read_only` and drop caps.
- Prerequisites: none.
- Complexity: S
- Evidence: ```- /var/run:/var/run:ro```
- **Remediation status:** MITIGATED — cAdvisor moved to its own opt-in profile, mounts only /var/run/docker.sock:ro (not all of /var/run); node-exporter added so host alerts do not need it. Docker-API socket risk remains if the profile is enabled.

### SEC-B-17 — Supply-chain: `deepmerge` is aliased at the repo root to a third-party fork, with phantom root dependencies
- Severity: P3 | Status: Confirmed (config) / Not verified (package provenance) | Platform: ci/web | Component: package.json, package-lock.json
- Location: `package.json:102` (`"deepmerge": "npm:@stackline/deepmerge@^1.1.0"`), root `dependencies` (`cookie`, `deepmerge`, `set-cookie-parser`), lockfile entry `node_modules/deepmerge` -> `@stackline/deepmerge 1.1.0`
- Explanation: Commit 99f39326 replaced the ubiquitous `deepmerge` with a single-publisher scoped package that advertises itself as a "drop-in replacement ... CVE fixed". The installed `node_modules/deepmerge` IS that package; dependents (`@expo/config`, `@react-native-community/cli*`, `jest-config`) declare `^4.x` and now silently run the fork. Nothing in app source imports `cookie`/`set-cookie-parser`/`deepmerge` (grep), so these root dependencies exist only to force resolution. Lockfile otherwise clean: v3, all 1726 `resolved` URLs on registry.npmjs.org, 7 entries without integrity are the local workspaces.
- Impact: A compromise of that one scoped package would execute inside the dev/build toolchain and in web-builder (SEC-B-07). Mainly build-time for mobile/jest, but trust in an unknown single maintainer replaces trust in a vetted project.
- Verification: `python3` read of package-lock.json; `git log -S` for introduction.
- Remediation: Prefer upstream-patched versions or `overrides` to a pinned version of the original package; if the fork is kept, vet its maintainer/provenance and pin exact version with integrity (already integrity-pinned in the lock).
- Prerequisites: none.
- Complexity: S
- Evidence: ```"deepmerge": "npm:@stackline/deepmerge@^1.1.0",```
- **Remediation status:** PREPARED — Not applied in the patch: manifest edit without a regenerated package-lock.json would break `npm ci`. Steps: replace the "deepmerge": "npm:@stackline/deepmerge@^1.1.0" dependency with overrides "deepmerge": "4.3.1", run `npm install --package-lock-only`, review the lock diff, commit both together.

### SEC-B-18 — Reproducibility gaps in dependency manifests (Python hashes, mobile native lockfiles, floating image tags)
- Severity: P3 | Status: Confirmed | Platform: ci | Component: services/*/requirements*.txt, apps/mobile, compose overlays
- Location: `services/*/requirements.txt` (no `--hash`), `apps/mobile/Gemfile`/`ios/Podfile` (no Gemfile.lock/Podfile.lock tracked), `docker-compose.extmail.yml:30` (`clamav/clamav:stable`), `docker-compose.yml:119` (`mailpit:latest`, dev), `docker-compose.prod.yml:1441-1620` (observability images tag-only)
- Explanation: Python requirements are exact `==` pins (good) but none uses `--require-hashes`, so a compromised index/mirror at build time is not detected; local path requirements point at `../shared/*`. iOS/Ruby dependencies resolve fresh on each mobile build. Go (go.sum for all modules with deps), Rust (Cargo.lock + deny.toml, all registry sources) and npm (lockfile v3) are properly locked.
- Impact: Build-time substitution risk; non-reproducible mobile builds.
- Verification: `git ls-files` for lockfiles; `grep -L -- '--hash' services/*/requirements.txt` lists all seven.
- Remediation: `pip-compile --generate-hashes`; commit Gemfile.lock/Podfile.lock; digest-pin clamav and observability images.
- Prerequisites: none.
- Complexity: S
- Evidence: ```fastapi==0.140.0   (no --hash lines in any services/*/requirements.txt)```
- **Remediation status:** PARTIAL — clamav digest-pinned; Go alpine bumped (SEC-B-08). Observability images still version-tagged without digests (no registry access); Python hashes, mobile lockfiles and first-party :latest defaults are outside these files.

### OBS-02 — Audit and remediation were therefore performed on an isolated export of 56f4525a
- Severity: INFO | Status: Confirmed | Platform: process | Component: audit method
- Location: `/home/blisswork/projects/Bliss-Work-remediation` (throwaway git repo, baseline commit of `git archive 56f4525a`) *(Corrected 2026-12-30: `~/projects/Bliss-Work-remediation/` no longer exists; the patch is in `~/archive/projects/`.)*
- Explanation: Findings carry line references to 56f4525a, the tree the investigators read before 07:21. The tenant-isolation tracer verified its cited paths are identical at 3d28c0ce except billing donation routes. All remediation edits are made in the export and delivered as a patch; the live checkout was not modified (a handful of stray edits made by early remediation agents after the reset were saved to the scratchpad and reverted).
- Root cause: n/a
- Impact: fixes are not live and not applied to the production checkout; applying them is an owner decision.
- Verification: `git -C /home/blisswork/projects/Bliss-Work-remediation log --oneline`
- Remediation: none required; see 13_REMEDIATION_STATUS.
- Prerequisites: none
- Complexity: S
- Evidence: ```baseline export of 56f4525a```
- **Remediation status:** NO-ACTION — Method note recorded in ENGINEERING_STATUS s11: audit/remediation done on an isolated export of 56f4525a; live checkout untouched; patch delivery is an owner decision.


## Verified-OK controls (checked and found correct)

#### CI/CD, deploy & operations (I)

- GitHub Actions are all pinned by full commit SHA (checkout, setup-*, upload/download-artifact, docker/*, trivy, codeql, gitleaks, golangci-lint, sbom); only `sslcom/esigner-codesign` is pinned to a SHA with a `# develop` comment (`GH:release.yml`). `permissions: contents: read` is set at the top of every workflow; broader scopes only on the Trivy/CodeQL SARIF jobs (`ci.yml:560-563`, `codeql.yml:54-57`). No `pull_request_target` anywhere. Secrets are passed through `env:` for the SSH key step only and scrubbed (`rm -f ~/.ssh/id_deploy`, `if: always()`).
- Concurrency groups: deploy-prod `deploy-prod`, release `release-desktop`, deploy-site, with `cancel-in-progress: false` for deploy/release (`GH:deploy-prod.yml:49-51`); CI cancels superseded runs.
- Workflow paths resolve for the nested layout (root-level `.github`, `defaults.run.working-directory: Bliss-Work`, explicit `Bliss-Work/` prefixes on action inputs).
- Makefile deploy machinery is careful: branch/clean-tree guard (`Makefile:748-775`), flock lock (`:1610-1617`), env/KEK guard, edge guard (DNS->host IP match), Caddy config validation before recreate, bundle completeness check, health gate with crash-loop short-circuit, ERR-trap rollback with digest/tag restore, `prod-build` refuses to overwrite the rollback tag, no `latest` deploys (`:1519`), image retention 1+1.
- Base images: Dockerfiles (Go/Python/Node/Rust/nginx/postgres/caddy) are digest-pinned, multi-stage; all app images have `USER` non-root and `HEALTHCHECK` (only rust ws-gateway's Dockerfile has no HEALTHCHECK, supplied by the compose overlay; infra/web/postgres/caddy rely on upstream users). Compose app services: `cap_drop: ALL`, `read_only: true`, tmpfs `/tmp`, `restart: unless-stopped`, healthchecks, `depends_on` with `service_healthy` / `service_completed_successfully` (`docker-compose.prod.yml:150-185, 833-900`).
- Toolchain consistency: go.mod `go 1.26` everywhere = CI `GO_VERSION` = Dockerfile `golang:1.26`; Python 3.13 in CI and all Python Dockerfiles; Node 22.13.0 in `.nvmrc` = CI; `rust-toolchain.toml` 1.100.0 = toolchain Dockerfile note.
- Kafka persistence hazard is fixed in source (`KAFKA_LOG_DIRS` on `kafkadata`, `docker-compose.prod.yml:~765`); topics have `retention.bytes` set per partition (`infra/kafka/create-topics.sh:19-29,75`); Redis/Kafka are not host-published; secrets files are gitignored (`.env`, `.env.prod`, `keys/*.pem`, `.deploy/`).
- Deploy preflight enforces JWT private key mode 600/uid 10001 and PG server key 600/uid 70 (`Makefile:~900-915`); live files match.
- Services expose `/readyz` (Python, Go) and structured logging with request-id handling exists in auth/task/telemetry/sticky/integrations/messaging/ws-gateway (grep of `x-request-id`); sticky-relay and email-worker have no `/readyz` route (healthcheck is process-level).
- Prometheus rule coverage in repo is broad (Kafka lag, DB conns, 5xx, CoreServiceDown, outbox, backup, restore-test, VM memory) and promtool-tested in `infra-policy.yml`; the weakness is deployment (OPS-02), not rule content. `HostDiskFillingUp` relies on cAdvisor `container_fs_*` which docs say sees no containers on this Docker; no cert-expiry or external probe rule exists.

## Not examined / Blocked

#### CI/CD, deploy & operations (I)

- GitHub-side settings (branch protection on Prod-Sid, required reviews/status checks, environments, which secrets are actually set, whether VPS_HOST reaches this VM through NAT): not visible from the host.
- Upstream/perimeter firewall (Proxmox/gateway) and hypervisor-level snapshots/backups: no access; OPS-01 and OPS-07 severity depend on them.
- Production database contents (whether donation rows exist that would make migrations 0043/0014 refuse): DB read not attempted; the Rust/Go/Python migration runners' behaviour on failure was not traced beyond the Makefile.
- Jenkinsfile/Makefile.release (release-manifest flows) and `scripts/ci/*.sh` were skimmed, not line-reviewed; docker-compose.crossregion/ws-load/billing-staging/recording overlays and Caddyfile/WAF not reviewed here.
- No build/test was executed (read-only rules); toolchain claim that `rust:trixie@sha256:0b0e...` equals rustc 1.100.0 was not verified.
- Image tag/digest of running containers vs `.deploy/last-good` manifests (`rel_verify_running`) not independently re-verified; certificate expiry on the live edge not checked (no outbound probe made).
