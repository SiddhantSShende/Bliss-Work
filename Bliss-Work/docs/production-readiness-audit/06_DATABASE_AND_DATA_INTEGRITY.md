# 06 — Database and Data Integrity

_Audit date: 2026-12-05 · Branch `Prod-Sid` · Baseline commit `56f4525a` · Method: static inspection plus read-only host inspection; no builds, no test suites, no production database access._ **Audience:** engineers, security auditors and operators. **Purpose:** database, migration, backup, retention and data-integrity findings. **Point-in-time record, 2026-12-05/07 — historical; do not read as current state (see docs/README.md and the owning documents).**

Scope: all service schemas and migrations, RLS, roles, connection budget, retention, backup/restore. Connection budget was computed statically: ~200–220 worst case against `max_connections=1000` — exhaustion is not a risk. Migration numbering has no gaps and `check-migrations.mjs` passes. Live database contents were **not** examined (read denied); anything depending on row counts is marked unverified.

**34 findings in scope:** P0 0 · P1 5 · P2 13 · P3 15 · INFO 1



## Findings

### DB-01 — No scheduled backups exist on the production host and there is no PITR; RPO is "unbounded"
- Severity: P1 | Status: Confirmed | Platform: infra | Component: postgres / backup
- Location: `infra/systemd/*.timer` (not installed), `docker-compose.prod.yml:512-613` (stock image, no archive_mode), `infra/postgres/Dockerfile:1-28`, `infra/postgres/pgbackrest.conf:1-35`
- Explanation: The repo ships blisswork-backup/restore-test/prune/org-purge timers, but on this VM (which is the prod host) none is installed. `systemctl list-unit-files | grep blisswork` returns only `blisswork-vm-memory.{service,timer}`. `/var/backups/blisswork` (the unit's BACKUP_DIR) exists but its top-level mtime is 2026-10-27 06:17 (root, 0700), i.e. no backup set has been created/rotated in that directory for 5+ weeks. `/etc/blisswork-backup.env`, `/etc/blisswork/` (signing key dir) do not exist. The only DB dumps on the host are an ad-hoc, UNENCRYPTED set from the 2026-11-25 org-migration (`/home/blisswork/rnr-backups/dst-20261125T094737Z/*.dump`, mode 0600, small). WAL archiving/PITR is "prepared, not applied": `postgres` still runs the stock image with no `archive_mode`; `infra/postgres/Dockerfile` is "NOT YET REFERENCED BY docker-compose.prod.yml". The unit files also hardcode `/home/ubuntu/BlissWork/...` (12 files) which is not this host's checkout (`/home/ubuntu/BlissWork` holds only Bliss-Website/downloads), so copying them verbatim would install failing timers (install-backup-timers.sh exists to render host-correct copies but has not been run). docs/BACKUPS.md:66-80 itself admits "no scheduled backup" and ~24h RPO, but the actual state is worse: RPO is the time since the last manual dump.
- Root cause: backup automation was written for a different host and never installed on the host that serves production; WAL archive change deferred because `archive_mode` needs a restart.
- Impact: A single-disk host (/dev/sda1, 290G, 70% used) holds the only copy of 9 databases + chat media. Disk loss, operator error (`DROP`, bad migration — see DB-02), or the previously seen disk-full/VM power-off events (prod Kafka incident 2026-11-20, VM shutdowns 2026-11-28) can lose all customer data with no recovery path. It also blocks auth-svc's permanent-org-deletion safeguard, which requires a signed backup manifest + restore evidence (scripts/backup-db.sh:36-41) — those deletions can never become eligible.
- Verification: `systemctl list-unit-files | grep -i blisswork`; `systemctl list-timers --all`; `stat -c '%y %U' /var/backups/blisswork`; `ls /etc/blisswork-backup.env /etc/blisswork` (both ENOENT); `grep -n archive_mode docker-compose.prod.yml` (no match). Contents of /var/backups/blisswork not listable (root 0700) — inference from directory mtime, so "no new set since 2026-10-27" is Probable rather than certain; absence of timers is certain.
- Remediation: Run `infra/systemd/install-backup-timers.sh --offsite-remote ... --apply` (create /etc/blisswork/backup.key, store a copy off-host), take and verify one manual backup+restore-test now, then schedule the pgBackRest change (own maintenance window) with an off-host repo (repo1-path is local disk today, pgbackrest.conf:15-16).
- Prerequisites: root on the VM; off-host destination; key custody decision.
- Complexity: M
- Evidence: ```blisswork-vm-memory.timer enabled   (only blisswork unit file present)
drwx------ 3 root root ... Oct 27 06:17 /var/backups/blisswork
docker-compose.prod.yml:513  image: postgres:17-alpine@sha256:dc17...   (no archive_mode)```
- **Remediation status:** PREPARED — Backup + restore-test + freshness timers, off-host copy and signed manifests prepared via the installer; no PITR/WAL archiving (RPO = backup interval). Nothing installed or run.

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

### PY-01 — Deploying HEAD runs fail-closed donation-drop migrations in billing-svc and auth-svc; prod data state unverified
- Severity: P1 | Status: Confirmed (occurred in production 2026-12-05: deploy health-gate failed and auto-rolled back) | Platform: backend/infra | Component: billing-svc migration 0014, auth-svc migration 0043
- Location: `services/billing-svc/migrations/0014_remove_donation_schema.sql:23-40`; `services/auth-svc/migrations/0043_remove_donation_schema.sql:21-35`; runner `services/billing-svc/app/db.py:run_migrations` (called from `app/main.py` lifespan before the app serves)
- Explanation: Both migrations `RAISE EXCEPTION` (and the service aborts startup) if any historical donation row still exists. They are designed to be preceded by a manual archive step (`tools/donation-archive/donation_archive.py export -> verify -> remove`). Migrations run on every replica boot inside the lifespan, so an un-archived row makes the container crash-loop. For auth-svc this is an authentication outage, not just a billing one. The running prod images (3d28c0ce) predate these files, so the first deploy of HEAD is the first time they execute.
- Root cause: schema removal coupled to service boot with a manual precondition that nothing in the deploy path (compose/Makefile) enforces.
- Impact: If prod holds any `support_donations*` row or any `billing_handover_tokens` donation row, billing-svc (2 replicas) and auth-svc (2 replicas) fail to start on deploy. Whether prod holds such rows was NOT verified (no DB access). Prior-session notes (not evidence) say an archive had not been made and legacy pending rows existed.
- Verification: read both SQL files; `docker ps` shows prod on 3d28c0ce; `grep -n RAISE` in both files.
- Remediation: before any deploy of this tree, run the count queries read-only against prod and either archive or confirm zero; add a pre-deploy gate (`make prod-deploy`) that runs the same counts and aborts before rolling auth-svc; consider making 0043 non-fatal (log + skip DROP) for auth-svc so a data-hygiene issue cannot cause a login outage.
- Prerequisites: prod DB read access (owner decision).
- Complexity: S
- Evidence: ```IF n > 0 THEN RAISE EXCEPTION 'refusing to drop %: % historical donation row(s) are still present; archive them first ...'```
- **Remediation status:** MITIGATED — Migrations stay fail-closed. New read-only preflight (scripts/ops/preflight-donation-rows.sh) blocks prod-deploy when donation rows exist or the count cannot be determined, pointing to tools/donation-archive. Not run.

### SEC-B-01 — Scheduled backup, retention, purge and secret-redaction timers are not installed on the production host
- Severity: P1 | Status: Probable | Platform: infra | Component: infra/systemd, scripts/backup-db.sh, host scheduling
- Location: `infra/systemd/blisswork-backup.timer`, `infra/systemd/install-backup-timers.sh`, `infra/systemd/blisswork-redact-expired-secrets.timer`, `blisswork-refresh-token-prune.timer`, `blisswork-gc-attachments.timer`, `blisswork-prune-event-tables.timer`, `blisswork-org-purge.timer`, `blisswork-telemetry-rollup.timer`
- Explanation: The repo ships 11 systemd timer/service pairs for DB backup, restore-test, token pruning, expired-secret redaction, attachment GC, event-table pruning, org purge, telemetry rollup and billing sync. On the host that is serving production, only `blisswork-vm-memory.timer` is installed. No cron entries exist for these jobs either (`/etc/cron.d` holds only e2scrub; user crontab empty). The backup directory `/var/backups/blisswork` (root:root 0700, unreadable by this user) has a directory mtime of 2026-10-27, i.e. nothing has been added to it since that date (mtime inference only; contents not readable). The backup unit files also hard-code `/home/ubuntu/BlissWork/Bliss-Work/scripts/...` and `/home/ubuntu/bliss-backup-key.txt`, paths that do not exist on this host (`/home/ubuntu/BlissWork` contains only Bliss-Website, downloads, downloads-backup), so installing them as-is would fail. `/etc/blisswork/` (manifest signing key dir created by `scripts/backup-keygen.sh`) also does not exist.
- Root cause: Timers were authored for a different host layout (user `ubuntu`) and never installed or adapted for this VM.
- Impact: No automated, verifiable backup of Postgres or chat media on the production VM (pgbackrest conf is local-disk only and still carries a placeholder cipher passphrase). Disk loss or operator error means unrecoverable data loss. Retention/redaction jobs (expired secrets, refresh tokens, event tables, org purge for deletion requests) are not running, which is also a privacy/GDPR erasure risk and an unbounded-growth risk.
- Verification: `systemctl list-unit-files | grep -i bliss` -> only `blisswork-vm-memory.*`; `systemctl list-timers --all` -> no backup timer; `ls /etc/cron.d /etc/cron.daily` -> no blisswork entries; `stat -c '%y' /var/backups/blisswork` -> 2026-10-27; `ls /etc/blisswork*` -> No such file. Caveat: root's crontab and /var/backups/blisswork contents were unreadable, so a root-level scheduler outside systemd/cron.d cannot be fully excluded.
- Remediation: Run a backup now by hand to a verified location, then install the timers with paths rewritten for `/home/blisswork/projects/Bliss-Work/Bliss-Work`, generate the manifest signing key (`scripts/backup-keygen.sh`), run `restore-test` once, and ship encrypted copies off-host. Alert on `time() - last_backup_success`.
- Prerequisites: root on the host (owner decision).
- Complexity: M
- Evidence: ```ExecStart=/usr/bin/env bash -c 'BACKUP_ENCRYPTION_KEY="$(cat /home/ubuntu/bliss-backup-key.txt)" exec /home/ubuntu/BlissWork/Bliss-Work/scripts/backup-db.sh'  (infra/systemd/blisswork-backup.service)```
- **Remediation status:** PREPARED — One idempotent installer (dry-run default) renders host-agnostic backup/retention/purge/redaction/freshness units and enables them; nothing installed. Host steps listed in the runbook.

### ARCH-08 — auth-svc admin panel reads billingdb and telemetrydb directly using the owning services' own (read-write) DB roles
- Severity: P2 | Status: Confirmed | Platform: backend | Component: auth-svc admin (services/auth-svc/app/admin)
- Location: `services/auth-svc/app/config.py:69-74` (validation_alias TELEMETRY_DATABASE_URL / BILLING_DATABASE_URL), `:379-413`; `services/auth-svc/app/admin/db.py:57-62` (two engines); `services/auth-svc/app/admin/routes.py:106-118` (`SET TRANSACTION READ ONLY`); Rust twin `rust-services/auth-svc/src/config.rs` (BILLING_DATABASE_URL, TELEMETRY_DATABASE_URL).
- Explanation: The comment says production "should set the explicit variables to read-only roles scoped to each database", but the variables it reads are literally the same names the owning services use. In `.env.prod` BILLING_DATABASE_URL authenticates as role `billing_user` and TELEMETRY_DATABASE_URL as `telemetry_user` (role names read, not secrets), i.e. the owner/DDL roles. Read-only is enforced only by a per-transaction `SET TRANSACTION READ ONLY` in application code (can be bypassed by any SQL injection or code path that omits it). It also makes auth-svc a co-owner of two other services' schemas (shared-table / cross-service coupling).
- Impact: a bug in auth admin routes (super_admin gated) can read/write billing ledger and telemetry; schema changes in billing/telemetry can break auth admin pages; violates database-per-service ownership.
- Verification: `grep "^BILLING_DATABASE_URL=" .env.prod | sed role-only`; db.py/routes.py lines above.
- Remediation: use distinct env names (AUTH_ADMIN_BILLING_RO_URL) with `GRANT SELECT` only roles (scripts/provision-audit-roles.sql is a pattern); better, expose read models via billing/telemetry internal APIs or Kafka projections.
- Prerequisites: DB role creation.
- Complexity: M
- Evidence: ```admin_billing_database_url: str = Field(default="", validation_alias="BILLING_DATABASE_URL")```
- **Remediation status:** PREPARED — auth-svc reads AUTH_ADMIN_BILLING_RO_URL / AUTH_ADMIN_TELEMETRY_RO_URL first, falling back to the old env names (no behaviour change until set). SELECT-only role script added at auth-svc/ops/provision-admin-readonly-roles.sql; operator must run it and set the URLs.

### ARCH-09 — Audit-log archive (independent copy) is silently disabled in production: AUDIT_ARCHIVE_DATABASE_URL is not set anywhere
- Severity: P2 | Status: Confirmed | Platform: backend/infra | Component: auth-svc audit_archive
- Location: `services/auth-svc/app/audit_archive.py:74-75,147-153` (returns immediately with a warning when unset); absent from `.env.prod`, `.env.prod.example`, `docker-compose.prod.yml` (grep); running container env names for auth-svc-1 contain no AUDIT_ARCHIVE*.
- Explanation: The hash-chained audit_log has a designed independent archive (docs claim tamper-evidence) but the loop is a no-op without the DB URL; only a log warning marks it. There is no compose service or database for the archive (infra/postgres/audit/archive-init.sql exists but nothing in prod mounts it).
- Impact: audit entries have no independent copy; a DB-level attacker (see ARCH-01) can rewrite the chain without detection.
- Verification: `docker inspect task-board-prod-auth-svc-1 ... | cut -d= -f1 | grep AUDIT_ARCHIVE` -> empty; `grep -rn AUDIT_ARCHIVE docker-compose.prod.yml .env.prod.example` -> empty.
- Remediation: provision the archive DB (separate instance/credentials), set the var, alert on `audit_archive_enabled==0`.
- Prerequisites: decision on archive location.
- Complexity: M
- Evidence: ```log.warning("audit_archive_not_configured", detail="AUDIT_ARCHIVE_DATABASE_URL is unset: audit entries have no independent copy")```
- **Remediation status:** PREPARED — See DB-08: forwarded and documented; stays off until an operator provisions the independent archive database and sets AUDIT_ARCHIVE_DATABASE_URL.

### DB-02 — Pending donation-removal migrations (auth 0043, billing 0014) will crash-loop on boot if any donation rows exist, and fail the repo's own back-compat gate
- Severity: P2 | Status: Confirmed (occurred in production 2026-12-05: billing 0014 refused with 2 donation rows) | Platform: backend | Component: auth-svc, billing-svc migrations
- Location: `services/billing-svc/migrations/0014_remove_donation_schema.sql:1-51`, `services/auth-svc/migrations/0043_remove_donation_schema.sql:1-45`, `scripts/check-migration-backcompat.mjs`
- Explanation: Both migrations first `RAISE EXCEPTION` if any historical donation row exists ("archive them first") and then `DROP TABLE support_donations…` / `DROP COLUMN donation_id`. Migrations run at boot, in ONE transaction per service, on every replica (Python `run_migrations`, services/auth-svc/app/db.py:105-177; Rust runner shares the ledger). If the guard trips, the whole run (including unrelated pending migrations such as auth 0039-0042 and billing 0013) rolls back and the service never becomes healthy. If it passes, the DROPs execute while the other replica still runs image `3d28c0ce`, which contains the donation code paths and migrations 0010/0011 (confirmed: `git ls-tree 3d28c0ce` lists billing 0010/0011). Neither file carries `-- ACKNOWLEDGE-BREAKING`, so the repo's own CI gate blocks them (I ran it: `✗ BLOCKING … line 46: DROP TABLE … line 45: DROP COLUMN`).
- Root cause: destructive schema removal shipped in the same release as the code removal, with the archive step (tools/donation-archive) a manual precondition that is not enforced anywhere in the deploy path; per project memory the prod archive was never made (prod DB read denied).
- Impact: (a) deploy-time outage of billing-svc/auth-svc if rows exist (memory notes 2 legacy pending donation rows in the old design — unverified for billingdb/authdb); (b) during rollout the old replica errors on donation endpoints; (c) rollback requires the manual `services/*/rollback/*_down.sql`, which are never run by tooling.
- Verification: `node scripts/check-migration-backcompat.mjs --files services/billing-svc/migrations/0014_remove_donation_schema.sql services/auth-svc/migrations/0043_remove_donation_schema.sql` → BLOCKING. Row counts in prod: Not verified.
- Remediation: Before deploy run `SELECT count(*)` on the six donation tables / `billing_handover_tokens WHERE purpose='donation'`, archive or explicitly decide; split into expand (code removal) then contract (drop) releases and add the ACKNOWLEDGE-BREAKING rationale; make deploy preflight run the same counts.
- Prerequisites: prod DB read access (owner decision).
- Complexity: S
- Evidence: ```IF n > 0 THEN RAISE EXCEPTION 'refusing to drop %: % historical donation row(s) are still present; archive them first …'
DROP TABLE IF EXISTS support_donations;```
- **Remediation status:** NEEDS-DECISION — Pre-flight now blocks the deploy before billing 0014/auth 0043 can crash-loop. Owner must decide archive vs retention of donation data (tools/donation-archive tested only on a disposable DB). Default: keep fail-closed, archive first.

### DB-03 — All retention/pruning jobs are scheduled only by systemd timers that are not installed: refresh tokens, outbox, consumed_events, telemetry raw events grow unbounded on prod
- Severity: P2 | Status: Confirmed | Platform: infra | Component: auth-svc, task-svc, sticky-svc, integrations-svc, telemetry-svc, messaging-svc, notification-svc
- Location: `infra/systemd/blisswork-{prune-event-tables,refresh-token-prune,telemetry-prune,org-purge,redact-expired-secrets,gc-attachments}.timer`; `scripts/prune-event-tables.sh:1-100`; `services/auth-svc/app/jobs/prune_refresh_tokens.py`; `services/telemetry-svc/app/jobs/prune.py`
- Explanation: Nothing in-process deletes from `refresh_tokens`, `outbox`, `consumed_events`, `idempotency_keys`, `email_consumed` (email-worker does prune inline: services/email-worker/app/relay_consumer.py:1086), or drops `activity_events_YYYYMMDD` partitions; those are only done by the jobs above, run by timers that this host lacks (see DB-01). Telemetry rollup is the exception (Rust `spawn_roller`, rust-services/telemetry-svc/src/workers.rs:258). `scripts/prune-event-tables.sh:2-26` itself documents the consequence (outbox keeps full plaintext JSON payloads forever, indexes outgrow memory, backups/restores stretch). Also unscheduled: `purge_orgs` (so org deletion never completes), `redact_expired_secrets`, `gc-attachments`.
- Root cause: same as DB-01 — jobs designed for systemd on a different host; no in-service scheduler fallback.
- Impact: Unbounded table/index growth, vacuum debt, a confidentiality window (plaintext outbox payloads, per prune-event-tables.sh:22-26), expired-secret redaction and org purge/crypto-shred not happening. Growth rate/size is Not measured (no DB access).
- Verification: `systemctl list-timers --all | grep -i blisswork` → only vm-memory; `grep -rn "DELETE FROM outbox" services rust-services` shows only the job files and `purge`-paths.
- Remediation: Install timers (DB-01) and fix DB-04 first; alert on `blisswork_*_last_run` metrics.
- Prerequisites: DB-04 fix.
- Complexity: S
- Evidence: ```$ systemctl list-unit-files | grep -i blisswork
blisswork-vm-memory.service / blisswork-vm-memory.timer```
- **Remediation status:** PREPARED — refresh-token, outbox/consumed_events, telemetry and org-purge jobs all have templated units installed by the single installer; scripts pick the Python or Rust implementation. Not installed.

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

### DB-05 — billing_user gets a known default password on a fresh-volume init (BILLING_DB_PASSWORD not passed to the postgres container)
- Severity: P2 | Status: Confirmed | Platform: infra | Component: postgres init
- Location: `docker-compose.prod.yml:575-588` (env list), `infra/postgres/init/02-create-roles.sh:27`
- Explanation: The postgres service forwards AUTH/TASK/MESSAGING/NOTIFICATION/EMAIL/TELEMETRY/INTEGRATIONS/STICKY_DB_PASSWORD but not `BILLING_DB_PASSWORD` (.env.prod does define the variable name). The init script falls back to `billing_dev_pw` when it is unset. Init runs on any empty data volume (disaster recovery, new host, wiped volume), so the recreated `billing_user` would have a publicly-known password, while billing-svc's `BILLING_DATABASE_URL` carries the real one (service would also fail to log in until reset). On the live DB the role was created by scripts/create-billing-db.sh, so this is latent; but combined with the port exposure (DB-06) it is a credential-default hazard on rebuild.
- Root cause: variable added to .env.prod and init script but omitted from the compose `environment:` block.
- Impact: Weak-credential DB role after DR/rebuild; ledger/purchase data (billingdb) reachable with a default password from any host that passes the allowlist.
- Verification: `sed -n 575,588p docker-compose.prod.yml` (no BILLING_*); `grep -n billing_dev_pw infra/postgres/init/02-create-roles.sh`.
- Remediation: Add `BILLING_DB_PASSWORD: ${BILLING_DB_PASSWORD:?}` (and make the init script fail instead of defaulting when POSTGRES_PASSWORD is non-dev).
- Prerequisites: none
- Complexity: S
- Evidence: ```STICKY_DB_PASSWORD: ${STICKY_DB_PASSWORD}      # last entry; no BILLING_DB_PASSWORD
BILLING_PW="${BILLING_DB_PASSWORD:-billing_dev_pw}"```
- **Remediation status:** RESOLVED-SRC — BILLING_DB_PASSWORD and all nine role passwords passed to postgres with ${X:?}; 02-create-roles.sh aborts on unset/CHANGE_ME/dev-default values unless ALLOW_DEV_DB_PASSWORDS=1 (dev compose only). Fresh volume only. Test added (unrun).

### DB-06 — Postgres is published on 0.0.0.0:5432; protection depends on an out-of-repo DOCKER-USER allowlist I could not verify; TLS is not enforced by pg_hba
- Severity: P2 | Status: Potential | Platform: infra | Component: postgres
- Location: `docker-compose.prod.yml:611` (`ports: "0.0.0.0:5432:5432"`), `infra/host/db-allowlist.sh`, `docker-compose.prod.yml:523-534`
- Explanation: `ss -ltn` shows `0.0.0.0:5432` listening on the host (LAN IP 192.168.30.200, probably NATed). The compose file's own comment says the only gate is the iptables DOCKER-USER chain installed by db-allowlist.sh. I cannot read `iptables`/`/etc/ufw/after.rules` (permission denied) so the allowlist is Not verified. No custom pg_hba is mounted, so the stock image rule `host all all all scram-sha-256` applies: `ssl=on` is offered but non-TLS connections are accepted (ssl_min_protocol_version only applies when TLS is used). Credentials are scram, per-service roles, so exposure is brute-force/DoS and a non-TLS downgrade, not anonymous access.
- Root cause: convenience port publication for admin tooling.
- Impact: If the allowlist is absent or stale, the DB is internet-reachable (password auth only, max_connections=1000).
- Verification: `ss -ltn | grep 5432`; `iptables -S DOCKER-USER` (needs root — not done).
- Remediation: Bind to 127.0.0.1 (use SSH tunnel) or mount a pg_hba.conf with `hostssl` only and `host … reject`; verify the DOCKER-USER rule with root.
- Prerequisites: root to verify
- Complexity: S
- Evidence: ```ports:
  - "0.0.0.0:5432:5432"```
- **Remediation status:** PARTIAL — Loopback publication by default (SEC-B-02). Not changed: TLS enforcement for host-originated connections and the unverifiable host allowlist (W2). Needs postgres recreate.

### DB-07 — Key-rewrap tool omits telemetrydb by default; a KEK rotation would make telemetry ciphertext unreadable
- Severity: P2 | Status: Confirmed | Platform: backend | Component: scripts/rewrap-crypto-keys.py, telemetry-svc
- Location: `scripts/rewrap-crypto-keys.py:64-65`, header `:15`
- Explanation: telemetrydb has `org_keys` (services/telemetry-svc/migrations/0001_init.sql, plus encrypted `activity_events.detail_enc` and activity-session titles, 0008) and uses the same DATA_MASTER_* KEK (services/telemetry-svc/app/config.py:207-209). The script header claims "org_keys.wrapped_dek (all service DBs)" but `DBS` defaults to `authdb,taskdb,messagingdb,integrationsdb`. Running `--apply` per the documented procedure and then switching DATA_* to the new values leaves telemetry's DEKs wrapped under the old KEK → every telemetry decrypt fails. Additionally each DB is rewrapped in its own transaction (`migrate_db`), so a failure on DB n leaves DBs 1..n-1 on the new KEK and the rest on the old (non-atomic across DBs).
- Root cause: list not updated when telemetry-svc added column encryption (comment on line 64 says "Extend if a new service adds column encryption").
- Impact: Latent (only on rotation): permanent loss of readability of telemetry detail/titles unless REWRAP_DBS is set manually; rotation is also the documented remedy for the dev-default passphrase issue.
- Verification: `grep -n "^DBS" scripts/rewrap-crypto-keys.py`; `grep -n "CREATE TABLE.*org_keys" services/*/migrations/*.sql` shows auth/task/messaging/telemetry/integrations.
- Remediation: Default to all five DBs, discover DBs with an `org_keys` table, take a pre-rotation backup (DB-01), and make the multi-DB switch resumable/idempotent (detect already-rewrapped rows).
- Prerequisites: none
- Complexity: S
- Evidence: ```DBS = os.environ.get("REWRAP_DBS", "authdb,taskdb,messagingdb,integrationsdb").split(",")```
- **Remediation status:** RESOLVED-SRC — rewrap-crypto-keys.py defaults to include telemetrydb, refuses --apply if another DB has org_keys but is unlisted, and skips databases already on the new KEK (resumable). Not run; needs asyncpg/argon2.

### DB-08 — External audit archive is not configured in prod and audit_log is still owned by the app role unless provisioning was run (unverified)
- Severity: P2 | Status: Confirmed (config absent) / Not verified (role provisioning) | Platform: backend/infra | Component: auth-svc audit chain
- Location: `services/auth-svc/app/audit_archive.py:75` (reads `AUDIT_ARCHIVE_DATABASE_URL`), `scripts/provision-audit-roles.sql:1-30`, `services/auth-svc/migrations/0027_owner_invariants.sql:157-173`, `services/auth-svc/migrations/0031_audit_integrity.sql:1-90`, `infra/postgres/audit/archive-init.sql`
- Explanation: The tamper-evidence design (hash chain + gapless `seq` + chain-guard trigger, 0004/0018/0031) is sound for non-owner writers, but it relies on two operator steps: `provision-audit-roles.sql` (moves audit_log/triggers to a NOLOGIN `audit_owner`, strips auth_user to SELECT + EXECUTE audit_append) and an external `audit_archive` database. `.env.prod` has no `*ARCHIVE*` variable and neither compose nor .env.prod.example reference `AUDIT_ARCHIVE_DATABASE_URL`, so the archive exporter is disabled (gauge `audit_archive_enabled` = 0). Until provisioning is run, `auth_user` owns audit_log and can `ALTER TABLE … DISABLE TRIGGER`, delete or rewrite rows and recompute the chain (the script's own header, lines 10-13, says so). I could not query prod to see whether provisioning happened; DB-02/DB-01 constraints apply.
- Root cause: security hardening is manual, post-migration, and not enforced/preflighted by deploy.
- Impact: Audit-log integrity claims in docs are not independently enforceable on prod; a compromised auth-svc credential or SQL-injection with DDL can alter history undetected (no external copy).
- Verification: `grep -c ARCHIVE .env.prod` → 0; `grep -rn AUDIT_ARCHIVE docker-compose.prod.yml .env.prod.example` → none.
- Remediation: Run archive-init.sql + provision-audit-roles.sql, set AUDIT_ARCHIVE_DATABASE_URL, add a deploy preflight asserting `pg_class.relowner` of audit_log ≠ app role; ship daily anchor digest off-host.
- Prerequisites: superuser DB access; owner decision on archive host
- Complexity: M
- Evidence: ```-- BEFORE: `auth_user` owns audit_log, so it can UPDATE/DELETE rows, DISABLE the append-only and chain triggers, or DROP them.```
- **Remediation status:** PREPARED — AUDIT_ARCHIVE_DATABASE_URL now forwarded to auth-svc and documented; archive-init.sql and scripts/provision-audit-roles.sql steps in runbook. An operator must provision the archive DB/roles and set the URL; location/retention is an owner choice.

### DB-09 — Migrations run in one boot-time transaction per replica under a 30 s statement_timeout with no lock_timeout; plain CREATE INDEX / ALTER TABLE on live tables
- Severity: P2 | Status: Potential | Platform: backend | Component: all Python/Rust/Go migration runners
- Location: `services/auth-svc/app/db.py:105-177`; `rust-services/crates/bliss-db/src/migrate.rs:97-140`; `services/auth-svc/app/config.py:349` (statement_timeout=30000); `services/messaging-svc/internal/store/store.go` (Migrate)
- Explanation: Every pending file is executed in a single transaction while holding a transaction-scoped advisory lock; there are 275 non-CONCURRENTLY `CREATE [UNIQUE] INDEX` statements (CONCURRENTLY is impossible inside the transaction) and many `ALTER TABLE` statements (each takes ACCESS EXCLUSIVE). The runner pool sets `statement_timeout=30s` (Python and Rust `bliss-db` config.rs:72) but no `lock_timeout`/`idle_in_transaction_session_timeout`. Consequences: (1) an `ALTER TABLE outbox …` / `CREATE INDEX … ON outbox` (e.g. auth 0040, task 021, sticky 006, integrations 0023, billing 0013, messaging 0050 — all pending) queues behind any in-flight query on the table and, once queued, blocks every later query on that table (lock queue) for the whole of the transaction; (2) any statement/backfill exceeding 30 s on a large table (e.g. a future index on `activity_events`, `messages`, `channel_messages`) rolls back the entire run and crash-loops all replicas, because every replica retries the same migration. Large-table risk is static only — current table sizes were not measured (the 2026-11-25 dumps suggest authdb is ~3 MB, so today's practical risk is low).
- Root cause: "migrate at boot" model with no expand/contract tooling or lock budget.
- Impact: Potential deploy-time stalls/outages as data grows; latent today.
- Verification: `grep -ci "concurrently" services/*/migrations/*.sql` (only comments); runner code above.
- Remediation: Set `SET LOCAL lock_timeout='5s'` in the runner, run heavy index builds as out-of-band CONCURRENTLY steps, and add a pre-deploy table-size check.
- Prerequisites: none
- Complexity: M
- Evidence: ```connect_args = {"server_settings": {"statement_timeout": "30000"}}   (no lock_timeout)```
- **Remediation status:** RESOLVED-SRC — All Python runners now take a pg advisory lock, set lock_timeout (MIGRATION_LOCK_TIMEOUT_MS, default 15 s) and run one transaction per migration file, so a failure rolls back only that file. RISK: DDL behind a long query can fail boot; tune the env. || W9: W9 added the Go messaging runner (per-file txn, advisory lock, lock_timeout).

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

### PY-03 — Reconciliation scan starves: abandoned `pending` purchases never leave `pending`, scan is `ORDER BY created_at ASC LIMIT 50`
- Severity: P2 | Status: Confirmed | Platform: backend | Component: billing-svc reconciliation (latent: Razorpay off)
- Location: `services/billing-svc/app/reconciliation.py:97-109` (`_find_stale_pending_purchase_ids`), `:253-262` (`left_pending` branch); `services/billing-svc/app/purchase_settlement.py` (`settle_purchase_order_failure` unused)
- Explanation: The scan selects the oldest 50 `pending` purchases that have an order id. Nothing ever moves a purchase out of `pending` unless a payment is captured: `attempt_cannot_succeed` only marks the ATTEMPT failed (`mark_attempt_failed`), the purchase stays `pending`; `settle_purchase_order_failure` has no caller (grep); ambiguous/unpaid orders are explicitly "never treated as failure". So every abandoned checkout and every failed-only purchase permanently occupies a slot among the 50 oldest. Once 50 such rows exist, newer purchases are never reconciled.
- Root cause: no terminal/expiry state for abandoned purchases and no cursor/rotation in the scan.
- Impact: when purchases are enabled, a customer who pays then closes the tab (so `/confirm` is never called) is not credited once the backlog of dead rows reaches 50; money captured, no credit. Also each pass re-queries Razorpay for the same dead rows (API quota).
- Verification: read the SQL above; `grep -rn settle_purchase_order_failure services/billing-svc/app` (only its definition); `grep -n "'expired'"` shows status only set inside that unused function.
- Remediation: expire purchases whose every attempt is failed/old (>24h) with `settle_purchase_order_failure`; add `reconciliation_checked_at` and order by it (or paginate with a keyset cursor); alert on rows older than N hours.
- Prerequisites: none.
- Complexity: M
- Evidence: ```"SELECT id FROM credit_purchases WHERE status = 'pending' AND gateway_order_id IS NOT NULL AND created_at < :cutoff ORDER BY created_at ASC LIMIT :limit"```
- **Remediation status:** RESOLVED-SRC — Reconciliation now terminalizes abandoned pending purchases (new 'expired' action after PURCHASE_ABANDON_AFTER_HOURS, default 48 h) and rotates its scan (migration 0015 adds last_reconciled_at) so old rows cannot starve new ones.

### TEST-21 — Migration testing is partial: up/apply-from-empty covered for Python, Go upgrade tests skipped, no rollback test, no Rust-vs-legacy schema drift test beyond shared-crates job
- Severity: P2 | Status: Confirmed | Platform: backend/ci | Component: migrations
- Location: `scripts/check-migrations.mjs` (CI lint-js: filenames/duplicate blocks), `scripts/check-migration-backcompat.mjs` (PR-only, `ci.yml:178-196`, `if: github.event_name == 'pull_request'`), python integration `db_app` fixtures (apply all migrations on empty PG17 as owner, then app role), `services/auth-svc/tests/integration/test_migration_lock.py`, `test_owner_migrations.py`, `services/billing-svc/tests/integration/test_migrations.py`, `services/task-svc/tests/integration/test_idempotency_migration_compat.py`, Go `migrate_upgrade_db_test.go` (TEST-01, skipped), rollback dirs `services/auth-svc/rollback/*.sql` (9 down scripts), `services/billing-svc/rollback/`
- Explanation: Apply-from-empty is exercised for auth/billing/task/integrations (CI integration matrix) but not sticky-svc/telemetry-svc (TEST-06), email-worker has `tests/test_migrations.py` unit only. Upgrade-from-previous-prod-schema test exists only for messaging-svc and is DB-gated. No test applies any `rollback/*_down.sql` (grep of tests/scripts for "rollback/" = none), so the down scripts are untested artefacts. backcompat lint runs only on pull_request events, not on direct pushes to Prod-Sid (the deploy branch).
- Impact: a migration that fails on upgrade of the real schema, or a broken down-script, is found in production.
- Verification: `grep -rn "rollback/" services/*/tests scripts` (none); `sed -n 178,182p ../.github/workflows/ci.yml`.
- Remediation: nightly job restoring a sanitized prod schema dump then applying pending migrations; test down scripts in the same job; run backcompat lint on push too.
- Prerequisites: schema-only dump
- Complexity: M
- Evidence: ```if: github.event_name == 'pull_request'```
- **Remediation status:** PARTIAL — NEW scripts/tests/test_rollback_scripts.py (static: rollback scripts have forward migrations, non-empty, drop only created tables; logic cross-checked by shell, test not run). DB round-trip/nightly job specified, not built.

### ARCH-17 — billing purchase advisory lock: session lock on a pooled SQLAlchemy connection may leak if unlock fails
- Severity: P3 | Status: Potential | Platform: backend | Component: billing-svc/app/purchase_order_orchestration.py
- Location: `services/billing-svc/app/purchase_order_orchestration.py:33-67`.
- Explanation: `_claim_order_lock` takes `pg_try_advisory_lock` on a connection checked out of the SQLAlchemy pool; `_release_order_lock` swallows unlock errors and then `conn.close()`, which returns the connection to the pool - it does not terminate the backend, contrary to the docstring ("released the moment its backend connection terminates"). If the unlock fails, the lock stays held by an idle pooled backend and later `pg_try_advisory_lock` for that purchase returns false ("in flight") until the connection is recycled. Impact limited: purchases are gated by RAZORPAY_PURCHASES_ENABLED (off).
- Remediation: use `pg_advisory_xact_lock` in a held transaction, or `conn.invalidate()` on unlock failure.
- Prerequisites: none.
- Complexity: S
- Evidence: ```That means a failure here is purely cosmetic (the lock still gets released, just not "early")```
- **Remediation status:** RESOLVED-SRC — Same fix as PY-21: try/finally around the claim and invalidate() of the connection when unlock fails, so a session advisory lock cannot stay on a pooled connection.

### DB-10 — Migration runners re-execute edited migrations (with RLS bypass) instead of refusing; check-migrations.mjs comment claims the opposite
- Severity: P3 | Status: Confirmed | Platform: backend | Component: all migration runners
- Location: `services/auth-svc/app/db.py:150-181`, `rust-services/crates/bliss-db/src/migrate.rs:12-15`, `scripts/check-migrations.mjs:131`
- Explanation: A changed checksum only logs `migration_file_changed_after_apply` and re-runs the file (with `app.bypass_rls=on`) and overwrites the ledger. `scripts/check-migrations.mjs:131` says "the runner refuses a changed checksum" — documentation drift. Git shows 7 migrations were modified after their first commit (task 014_idempotency_actor_fingerprint [contains a DELETE/UPDATE backfill against idempotency_keys], sticky 002, messaging 0012, auth 0016/0017/0032/0033); any edit to a data-moving file re-executes its DML on the next boot of every environment.
- Root cause: back-compat with pre-ledger behaviour was kept ("behaviour is unchanged").
- Impact: Silent re-execution of backfills/DELETEs on a typo fix; inconsistent schemas between environments.
- Verification: read lines above; `git log --follow --oneline -- <file>` count ≥2 for the 7 files.
- Remediation: Make a checksum mismatch a hard failure (allow an explicit allowlist for the known edited files).
- Prerequisites: none
- Complexity: S
- Evidence: ```if previous is not None:
    log.warning("migration_file_changed_after_apply", …)   # then falls through and re-runs```
- **Remediation status:** RESOLVED-SRC — Changed checksum of an applied migration is refused (not silently re-run with RLS bypass) unless MIGRATIONS_ALLOW_CHANGED_CHECKSUM=true; tests per service (not run). || W9: W9 changed the default to non-strict: drift is logged + gauge, boot never refused; MIGRATIONS_STRICT_CHECKSUM=true refuses.

### DB-11 — billing-svc has no row-level security on any of its 9 org-scoped money tables
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc
- Location: `services/billing-svc/migrations/0001_billing_schema.sql:1-164` (billing_accounts, credit_ledger, credit_purchases, org_billing_state, org_membership_billing, billing_renewal_runs…), later 0004/0006/0007
- Explanation: Every other org-bearing service (auth, task, messaging, telemetry, integrations, sticky) ENABLE+FORCE RLS with `org_isolation` policies (via `apply_org_isolation`). `grep -il "row level" services/billing-svc/migrations/*.sql` returns nothing. Tenant separation in billing depends solely on `WHERE org_id = …` in application SQL (not audited here).
- Root cause: billing-svc added after the RLS programme; check-migrations.mjs only polices services that already define the helper.
- Impact: Defence-in-depth gap on the ledger/purchase tables; any missing org filter leaks cross-tenant balances.
- Verification: grep above.
- Remediation: Add `apply_org_isolation()` + app-side `set_org_context`, starting with credit_ledger/credit_purchases/org_billing_state.
- Prerequisites: app changes to set `app.org_id`/`bypass_rls`
- Complexity: M
- Evidence: ```$ grep -il "row level" services/billing-svc/migrations/*.sql   → (no output)```
- **Remediation status:** NEEDS-DECISION — Enabling FORCE RLS on billing tables breaks every query unless app code first sets app.org_id / app.bypass_rls on every path (routes, renewal, reconciliation, outbox); no code sets it today. Recommend phased rollout starting with credit_ledger, in shadow. Nothing changed.

### DB-12 — messaging-svc `threads`, `thread_members`, `task_discussions` carry org_id but no RLS (documented as deliberate)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc
- Location: `services/messaging-svc/migrations/0003_threads_inbox.sql`, `services/messaging-svc/migrations/0035_task_discussions.sql:29-31`
- Explanation: 0035 states "No RLS policy, matching threads/thread_members … access is gated at the store layer". All other messaging org tables are covered (0007, 0014, 0015, 0023, 0026, 0029, 0033, 0046/47/51). Also stale comment at 0035:5-6 ("Store.Migrate re-Execs every file on EVERY boot") contradicts the ledger.
- Impact: Defence-in-depth gap only.
- Verification: `grep -n "ROW LEVEL\|apply_org" services/messaging-svc/migrations/0003_threads_inbox.sql 0035_task_discussions.sql` → none.
- Remediation: `SELECT apply_org_isolation('threads'); …('thread_members'); …('task_discussions');` (needs app.org_id set on those code paths — verify first).
- Prerequisites: store-layer review
- Complexity: M
- Evidence: ```-- No RLS policy, matching threads/thread_members (0003_threads_inbox.sql): access is gated at the store layer```
- **Remediation status:** RESOLVED-SRC — All task_discussions SQL verified to run inside withOrg; migration 0053 applies apply_org_isolation. threads/thread_members left as documented decision (not asserted). Side note: task_discussions is absent from orgPurgeTables.

### DB-13 — RLS is not a barrier to SQL injection or a compromised service: bypass GUC is session-settable and the runtime role owns the schema
- Severity: P3 | Status: Confirmed (design) | Platform: backend | Component: all service DB roles
- Location: `infra/postgres/init/02-create-roles.sh:60-72` (role owns `public`), policies in e.g. `services/task-svc/migrations/009_org_isolation.sql:75-92`
- Explanation: Policies allow `current_setting('app.bypass_rls', true) = 'on'`, a plain custom GUC any session can `set_config`. Each service role is the schema/table OWNER (migrations run as the same role), so it can also `ALTER TABLE … DISABLE ROW LEVEL SECURITY`/`NO FORCE`. FORCE RLS therefore protects against missing `SET LOCAL app.org_id` bugs (fail-closed, good) but not against SQLi or a stolen service credential. Positive: roles are per-service, per-database, PUBLIC CONNECT revoked, verify-full TLS in all nine `*_DATABASE_URL`s (names inspected, passwords not read).
- Impact: Limits what "RLS enforced" can claim; no separate migrator vs runtime roles.
- Remediation: Split migrator (owner) from runtime role (non-owner, NOBYPASSRLS), and gate bypass on a role/`pg_has_role` or a signed token instead of a GUC.
- Prerequisites: role redesign
- Complexity: L
- Evidence: ```OR current_setting('app.bypass_rls', true) = 'on'```
- **Remediation status:** NEEDS-DECISION — Splitting migrator (owner) from runtime (non-owner NOBYPASSRLS) roles is infra/role redesign (init scripts, per-service URLs), outside this ownership. Recommend a migrator role per service in a later phase. Nothing changed.

### DB-14 — Retention gaps: billing-svc outbox is never pruned; integrations send-attempt tables and provider_activity have no retention
- Severity: P3 | Status: Confirmed (no job) / Not verified (size) | Platform: backend | Component: billing-svc, integrations-svc
- Location: `scripts/prune-event-tables.sh:63-70` (JOBS list has no billing-svc), `services/billing-svc/migrations/0001_billing_schema.sql:152-164` and `0005_outbox_dead_letter.sql`; `services/integrations-svc/app/jobs/prune_event_tables.py:75-103` (targets: outbox, consumed_events, oauth_states only)
- Explanation: billing-svc has an outbox (published rows with full JSON payload) and no prune job or `app/jobs/prune_event_tables.py`. integrations-svc `mail_send_attempts`/`message_send_attempts`/`webhook_events` are idempotency/ledger tables with no DELETE anywhere; `provider_activity` mirrors message bodies (encrypted) with no retention (product decision, but unbounded). All are low volume today.
- Remediation: Add billing-svc to the prune job set and retention for the integrations ledgers.
- Prerequisites: DB-04
- Complexity: S
- Evidence: ```declare -a JOBS=( "messaging-svc…" "notification-svc…" "task-svc…" "auth-svc…" "integrations-svc…" "sticky-svc…" )  # no billing-svc```
- **Remediation status:** PARTIAL — Added billing-svc prune job (outbox published >7 d; Dockerfile/requirements get shared prune_events) and integrations targets (terminal send attempts >90 d, webhook_events >30 d). provider_activity retention is an owner decision. Scheduling needs W2 (handoff) + image rebuild.

### DB-15 — Go services have no statement/idle-in-transaction timeouts; Postgres runs near-stock tuning
- Severity: P3 | Status: Confirmed | Platform: infra/backend | Component: messaging-svc, notification-svc, postgres
- Location: `services/messaging-svc/internal/store/store.go:73-90`, `services/notification-svc/internal/db/db.go:42`, `docker-compose.prod.yml:523-572`
- Explanation: Python (`statement_timeout=30000`) and Rust (30 s default) set a server-side statement timeout; messaging-svc/notification-svc (pgx) set none, and the server sets none (no `statement_timeout`, `idle_in_transaction_session_timeout`, `log_min_duration_statement`, `pg_stat_statements`, autovacuum or checkpoint tuning in the `-c` list). A stuck transaction in a Go pod can hold row locks/vacuum horizon indefinitely. Connection budget (computed): Python 6 services × 2 replicas × (5+5) = 120; auth admin read engines 2 × (2+2) × 2 = 16; messaging 2 × 10 (+5 if replica URL) = 20–30; notification 2 × 10 = 20; Rust telemetry/integrations/sticky/email-worker use the same defaults (counted above/≈10 each) ⇒ roughly 200–220 backends worst case vs `max_connections=1000` (compose:553) — no exhaustion risk; the 1000 figure is ~5x demand (and costs per-backend memory), and comments at compose:73 ("128 of max_connections=200"), :545-549, :554 ("6144M limit") are stale (limits were removed; box has 29 GB RAM, 32 cores, no swap).
- Remediation: set `idle_in_transaction_session_timeout` (server) and pgx `RuntimeParams{"statement_timeout":…}`; enable `pg_stat_statements` and slow-query logging; refresh comments.
- Prerequisites: none
- Complexity: S
- Evidence: ```poolCfg.MaxConns = 10  (no statement_timeout in pgxpool config)  /  - max_connections=1000```
- **Remediation status:** RESOLVED-SRC — statement_timeout (30s) and idle_in_transaction_session_timeout (60s) set as pgx startup params in messaging-svc and notification-svc, env-overridable; SET LOCAL exemptions for migrations and org purge.

### DB-16 — Backup design weaknesses (when it is installed): unauthenticated AES-CBC, per-DB non-atomic dumps, local pruning not tied to offsite, plain-format serial restore
- Severity: P3 | Status: Confirmed | Platform: infra | Component: scripts/backup-db.sh, backup-offsite.sh, restore-db.sh
- Location: `scripts/backup-db.sh:98-99,147,197` (openssl enc -aes-256-cbc -pbkdf2, no MAC), `:253-260` (local prune by mtime), `scripts/backup-offsite.sh`, `scripts/restore-db.sh`
- Explanation: (1) `openssl enc -aes-256-cbc` provides no integrity; tampering is only caught by the SHA-256 in the Ed25519-signed manifest (good, but restore-db.sh itself does not verify the manifest — it pipes straight into psql). (2) Each database is dumped by a separate `pg_dump`, so the nine dumps are not a single consistent snapshot across services (cross-service ids can dangle after restore; restore-test checks FK-sat only within DBs). (3) Local retention deletes sets older than KEEP_DAYS (14) after a successful local run regardless of whether offsite succeeded (offsite is a separate ExecStart; a failed offsite does not stop local pruning, and the remote has no retention/immutability). (4) Plain-format dumps restore serially via `psql --single-transaction` into an existing (must-be-empty) DB — slow RTO at scale; no guard against restoring over a populated DB beyond ON_ERROR_STOP. (5) Crypto-shred caveat: the backup header says shredded orgs stay unreadable "even from a backup", but backups taken before the shred (up to 14 days + offsite copies) contain the org_keys row. Memory use is not a concern: dumps stream container→openssl→file (no buffering). The restore-test design (isolated `--network none` container, signed evidence; scripts/restore-test.sh:1-30) is good but unproven on this host.
- Remediation: use `age`/`openssl enc -aead`-style or gpg AEAD; `pg_dump --snapshot`/quiesce or accept per-DB RPO and document; make restore-db.sh verify manifest; use `-Fc` + `pg_restore -j`.
- Prerequisites: DB-01
- Complexity: M
- Evidence: ```openssl enc -aes-256-cbc -pbkdf2 -salt -pass env:BACKUP_ENCRYPTION_KEY```
- **Remediation status:** PARTIAL — Backups now GnuPG AES-256 with integrity check, verified before restore, legacy files still restorable, prune tied to confirmed off-host copy, signed manifest with checksums, globals dump kept. Per-DB (non-atomic) dumps and serial restore remain.

### DB-17 — Postgres CA private key is world-readable on the host and bind-mounted into the DB container
- Severity: P3 | Status: Confirmed | Platform: infra | Component: postgres TLS
- Location: `infra/postgres/certs/ca.key` (mode 0664), `docker-compose.prod.yml:598-600` (`./infra/postgres/certs:/etc/postgres/certs:ro`)
- Explanation: The whole certs directory (including `ca.key`) is mounted into the postgres container although the server only needs server.crt/server.key/ca.crt. `ca.key`, `ca.crt`, `server.crt` are `-rw-rw-r--`; only server.key is 0600 (owner uid 70). The directory is git-ignored (only `.gitignore` is tracked — verified with `git ls-files`), so no repo leak. Any local user (or a container escape/postgres RCE) can mint certs trusted by every service (`sslmode=verify-full` with this CA). Cert expiry 2028-09-27 (fine).
- Remediation: chmod 0600 ca.key, move it off the host, mount only the three needed files.
- Prerequisites: none
- Complexity: S
- Evidence: ```-rw-rw-r-- 1 blisswork blisswork 3272 Oct 27 04:58 ca.key```
- **Remediation status:** PARTIAL — Compose mounts only server.crt/server.key/ca.crt, not the whole certs dir (ca.key out of the container). ca.key is still world-readable on the HOST: a human must move it off the host or chmod 0600 (runbook s.2).

### DB-18 — Duplicate / redundant indexes (messaging-svc call tables)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc
- Location: `services/messaging-svc/migrations/0015_calls.sql:120-121` (`idx_call_participants_user (user_id, call_id)`) duplicated by `0029_call_transcript.sql:123-124` (`idx_call_participants_user_call (user_id, call_id)`)
- Explanation: Byte-identical key definitions under two names → double write amplification on `call_participants`. (My scan of all migration dirs for same-table duplicate/prefix-redundant indexes found only this; `idx_call_screenshares_call` was already dropped by 0037.)
- Remediation: `DROP INDEX idx_call_participants_user_call;` in a new migration.
- Prerequisites: none
- Complexity: S
- Evidence: ```CREATE INDEX IF NOT EXISTS idx_call_participants_user_call ON call_participants (user_id, call_id);```
- **Remediation status:** RESOLVED-SRC — Migration 0052 drops the duplicate call_participants index idempotently with lock_timeout (runner is single-tx, so no CONCURRENTLY); static test added.

### GO-08 — Unbounded list queries on channel endpoints (ListChannels, ChannelMemberIDs) against a 10-connection pool
- Severity: P3 | Status: Potential | Platform: backend | Component: messaging-svc store
- Location: `services/messaging-svc/internal/store/channels_read.go:104-200` (`ListChannels`), `services/messaging-svc/internal/store/channels_membership.go:335-366` (`ChannelMemberIDs` -> `channelMemberIDsAll`), `services/messaging-svc/internal/store/store.go:83` (`poolCfg.MaxConns = 10`)
- Explanation: `GET /api/v1/channels` has no LIMIT (a paged variant `/channels/mine` exists) and runs a correlated unread count (`SELECT count(*) FROM channel_messages ... seq > last_read_seq`) plus a LATERAL last-message lookup per channel. `GET /channels/{id}/members` returns every member ID by design. Pool size is a hard-coded literal 10 per replica (not env-configurable); code comments record a previous incident of ~260 goroutines waiting on pgxpool.Acquire.
- Root cause: Legacy un-paged endpoints retained; fixed small pool.
- Impact: Heavy users or very large channels hold pooled connections longer and can starve the pool, delaying all requests on that replica. Not measured.
- Verification: read the SQL (no LIMIT, `WHERE c.org_id = $1`), `MaxConns = 10` literal.
- Remediation: Deprecate `/channels` in favour of `/channels/mine`, bound the unread count (cap at e.g. 100, `LIMIT` subquery), page the member list, make pool size an env setting.
- Prerequisites: client migration for pagination
- Complexity: M
- Evidence: ```poolCfg.MaxConns = 10
... WHERE c.org_id = $1
ORDER BY c.last_msg_at DESC NULLS LAST, c.created_at DESC`   // no LIMIT```
- **Remediation status:** RESOLVED-SRC — ListChannels/ChannelMemberIDs take optional limit/offset with finite default and X-Next-Offset header; response body shape unchanged. DB and handler tests added, UNTESTED.

### PY-21 — Order-creation advisory-lock connection can leak, and a failed unlock returns a still-locked session to the pool
- Severity: P3 | Status: Potential | Platform: backend | Component: billing-svc purchase_order_orchestration.py
- Location: `services/billing-svc/app/purchase_order_orchestration.py:33-51` (`_claim_order_lock`: no try/finally around `get_raw_connection`/`fetchval`), `:54-75` (`_release_order_lock`)
- Explanation: if `fetchval` raises, `conn` is never closed (connection leak until GC). The docstring claims Postgres frees the lock "the moment its backend connection terminates", but `conn.close()` returns the connection to the SQLAlchemy pool (it is not terminated), so an unlock that fails without killing the connection leaves a session-level advisory lock held on a pooled connection; later `pg_try_advisory_lock` from other connections for that purchase returns false (`409 retry in progress`).
- Impact: very low probability (unlock failure normally means a dead connection which pre-ping discards); dormant (Razorpay off). Remediation: wrap in try/finally; on unlock failure `await conn.invalidate()`. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```acquired = await apg.fetchval("SELECT pg_try_advisory_lock(hashtext($1))", ...)``` with no exception handling before `return conn`.
- **Remediation status:** RESOLVED-SRC — Advisory-lock claim wrapped in try/finally; a failed unlock invalidates the pooled connection (backend closed, lock dropped) instead of returning it still locked. Docstring corrected.

### PY-22 — Migration runner re-executes any migration whose file content changed after apply
- Severity: P3 | Status: Confirmed | Platform: backend/infra | Component: db.py `run_migrations` (all services)
- Location: `services/billing-svc/app/db.py:run_migrations` (same in task-svc, others): `previous != checksum` -> logs a warning and runs the file again
- Explanation: editing an applied migration silently re-runs it on the next boot. For billing-svc, an edit to 0010/0011/0012 after 0014 dropped the donation tables would re-create them (the 0014 checksum is unchanged so it will not run again). Same hazard for non-idempotent data migrations anywhere. Task-svc also has two files with prefix `003_` (`003_column_encryption.sql`, `003_rls.sql`), ordered lexically.
- Remediation: refuse to boot (or require an explicit env override) on a changed checksum. Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```if previous is not None: log.warning("migration_file_changed_after_apply", ...)``` then `await apg.execute(sql)`.
- **Remediation status:** RESOLVED-SRC — Runners compare stored checksums and refuse to start on a changed applied migration unless MIGRATIONS_ALLOW_CHANGED_CHECKSUM=true (MigrationChecksumError). RISK: drifted prod ledgers will block boot until pre-checked or overridden once. || W9: W9 changed the default to non-strict (see DB-10).

### SEC-A-06 — Purge job does not delete `invite_batches` rows for a purged org (data retention gap)
- Severity: P3 | Status: Confirmed | Platform: backend/db | Component: auth-svc purge
- Location: `services/auth-svc/app/jobs/purge_orgs.py:70-` (symbol: `PURGE_STATEMENTS`); table in `services/auth-svc/migrations/0032_invite_batches.sql:13-26`
- Explanation: `invite_batches` is org-scoped (ENABLE+FORCE RLS), added in migration 0032, but `grep -n invite_batches purge_orgs.py` returns no match. The job's own comment notes FK-missing tables fail the purge loudly, but this table has no FK blocking, so it silently persists after "purge".
- Root cause: Table added after the purge list was written.
- Impact: Residual per-org rows (idempotency records, possibly invitee emails) survive a deleted/crypto-shredded org; weakens the erasure promise.
- Verification: `grep -n "invite_batches" services/auth-svc/app/jobs/purge_orgs.py` (no output) vs migration file.
- Remediation: Add `DELETE FROM invite_batches WHERE org_id = :org` to `PURGE_STATEMENTS` and a test enumerating all org_id tables against the list.
- Prerequisites: none
- Complexity: S
- Evidence: ```PURGE_STATEMENTS: tuple[str, ...] = (
    "UPDATE identities SET last_user_id = NULL " ...   # no invite_batches entry```
- **Remediation status:** RESOLVED-SRC — purge_orgs now deletes invite_batches rows for the purged org (no migration needed); test added in test_org_deletion.py.

### SEC-B-06 — Production at-rest encryption uses the "dev" KEK provider: master key derived from an env-var passphrase present in every container
- Severity: P3 | Status: Confirmed | Platform: backend/infra | Component: services/shared/crypto, auth-svc config
- Location: `services/auth-svc/app/config.py:237` (default `"dev"`), `:303-313` (dev accepted in prod), `services/shared/crypto/crypto.py:117-122` (class docstring), `.env.prod` has DATA_KEK_PROVIDER unset (live container has no DATA_KEK_*/KMS vars)
- Explanation: Prod runs `DevKEKProvider` (Argon2id of DATA_MASTER_PASSPHRASE+SALT -> AES-GCM wrap of per-org DEKs). The class docstring says "NOT for production — prod uses KMSKEKProvider", while auth-svc's config deliberately accepts `dev` in production as long as the sentinel defaults are replaced (documentation drift). Passphrase and salt are real (64/32 chars, not placeholder-like) but live in env of every service (SEC-B-03) and in `.env.prod` (mode 664).
- Impact: Encryption at rest protects only against stolen DB files/dumps; anyone with host/docker access or any service foothold recovers the KEK and decrypts all tenants' columns. No key rotation/HSM/audit trail of KEK use.
- Verification: grep + `docker inspect task-board-prod-auth-svc-1` env names (no DATA_KEK_PROVIDER, DATA_KMS_*).
- Remediation: Move to Vault transit/KMS (code exists: KMSKEKProvider) or at minimum restrict the passphrase to the services that encrypt, fix the docstring.
- Prerequisites: KMS/Vault provisioning.
- Complexity: M
- Evidence: ```data_kek_provider: str = "dev"``` and ```AAD = org_id. NOT for production — prod uses KMSKEKProvider.```
- **Remediation status:** NEEDS-DECISION — dev KEK provider kept (changing it re-wraps every org DEK). Options: accept, Vault transit, cloud KMS; recommend KMS if a cloud account exists, else Vault. DATA_KEK_*/VAULT_* forwarded only to the five encrypting services; documented, off by default.

### DB-19 — Documentation drift (INFO)
- Severity: INFO | Status: Confirmed | Platform: docs | Component: infra/systemd, compose, docs
- Location: `infra/systemd/blisswork-backup.service:2` ("all six service DBs"; script covers nine: backup-db.sh:38), `docker-compose.prod.yml:73,545-549,554` (max_connections 200 / 6144M limit vs 1000 / no limit), `services/messaging-svc/migrations/0035_task_discussions.sql:5` and `scripts/check-migrations.mjs:131` (runner re-exec / refuses claims), `infra/postgres/audit/archive-init.sql` and `docs/BACKUPS.md:66-76` (accurate that nothing is deployed, but the "prepared" artifacts are not wired anywhere).
- Remediation: refresh comments with the next change to those files.
- Prerequisites: none
- Complexity: S
- Evidence: ```#   6 HTTP services x 10 max backends x 2 replicas   = 120 … 128 of max_connections=200```

---
- **Remediation status:** PARTIAL — Docs side: BACKUPS/DEPLOYMENT/ARCH notes, 0035 RLS correction recorded (migration 0053 + SERVICE_ARCHITECTURE). Stale compose max_connections/6144M comments are W1's (handoff #1); applied 0035 not editable.


## Verified-OK controls (checked and found correct)

#### Database & migrations (F)

- Migration numbering: auth 0001-0043, billing 0001-0014, telemetry 0001-0015, integrations 0001-0023, messaging 0001-0051, task 001-021, sticky 001-006, email-worker 0001-0005, notification 001-008 are gap-free; duplicate versions exist only in messaging (0014, 0022, 0029, 0034) and task (003, 014), all grandfathered and enforced closed by `scripts/check-migrations.mjs:62-100`. `node scripts/check-migrations.mjs` → "migrations OK — 9 directories".
- Runner concurrency: transaction-scoped `pg_advisory_xact_lock` taken via the SQLAlchemy connection (services/auth-svc/app/db.py:111-128), ledger `schema_migrations(filename, checksum)`, whole run atomic; Rust runner is a faithful port sharing ledger and lock key (rust-services/crates/bliss-db/src/migrate.rs:1-30); same SQL dirs are used by Python/Go/Rust (no forked copies under rust-services/*/migrations) so Rust-vs-Python schema parity is by construction.
- Column/table drift spot check: scripted comparison of every `INSERT INTO <table> (cols…)` and `UPDATE <table> SET col=` in Python/Go/Rust code for 9 services against columns derived from migrations (CREATE TABLE + ADD/DROP/RENAME COLUMN) found zero missing columns (only expected non-matches: schema_migrations, audit_archive in the separate archive DB, message_hides created via DO block). Limit: multi-line f-string SQL and SELECT lists not covered.
- RLS coverage and policy correctness: auth (0003, 0005, 0013, 0017, 0026, 0033-0034, 0041, 0042), task (003_rls, 009, 011-012, 016, 018-019, 006), messaging (0007, 0014, 0015, 0023, 0026, 0029, 0033, 0046/47/51), telemetry (0001-0002, 0004-0014 incl. per-partition policies at 0001_init.sql:100-115), integrations (0002, 0004, 0005, 0012-0019), sticky (002) use ENABLE + FORCE and a fail-closed predicate `org_id = NULLIF(current_setting('app.org_id', true), '')::uuid OR bypass` (e.g. task-svc 009_org_isolation.sql:75-92), schema-qualified pg_policies guard; check-migrations.mjs forbids re-inlining. Intentionally global tables (refresh_tokens, identities, outbox, consumed_events, routing_directory, admin_*) have no org column.
- Audit chain: 0004/0018/0031 give per-org gapless seq, BEFORE INSERT chain-guard trigger with advisory lock (0031:39-68), append-only trigger blocking UPDATE/DELETE except for purged orgs (0027:157-173), unique `(org_id, seq)` index; purge deletes via `audit_purge_org` only.
- Org purge: crypto-shred (`DELETE FROM org_keys`) in same tx as tombstoning (services/auth-svc/app/jobs/purge_orgs.py:165-185), per-org transactions with `FOR UPDATE SKIP LOCKED`.
- Telemetry partitioning: daily `activity_events_YYYYMMDD` created by `ensure_activity_partitions` (called from ingest, prune, and Rust activity.rs:318/workers.rs:478), prune refuses to drop unrolled days (telemetry-svc/app/jobs/prune.py header), DROP not DELETE.
- Per-service roles: nine roles, one database each, PUBLIC CONNECT revoked (infra/postgres/init/02-create-roles.sh:36-72); all nine `*_DATABASE_URL` in .env.prod use their own role and `sslmode=verify-full` (names/params inspected, passwords not read); superuser used only by init/backup/rewrap.
- Backup script correctness: `pipefail`, `.part` + rename, min-size and header decrypt verification, globals (roles) dump, media tar leg, signed manifest only after all legs verified, prune only after success (scripts/backup-db.sh:20-30,92-120,141-165,217-262); restore-test uses a network-less throwaway Postgres with signed evidence (scripts/restore-test.sh:1-30).
- Idempotent/additive: ADD COLUMN uses IF NOT EXISTS; NOT NULL adds use constant defaults (no rewrite on PG ≥11); 0041 uses `NOT VALID` for the new CHECK; destructive drops (task 005, auth 0020, billing 0014, auth 0043) are staged or guard-checked.
- Prune job design (outbox published-only, dead-lettered never deleted, bounded batches) in services/shared/prune_events and task/auth/sticky/integrations/messaging/notification jobs; Rust ports exist (integrations/sticky/telemetry main.rs) — only the scripts' invocation is wrong (DB-04).
- Postgres exporter present (compose:1494); TLS 1.2 floor; image pinned by digest; `oom_score_adj: -300`.

## Not examined / Blocked

#### Database & migrations (F)

- No live DB access (by rule): actual table sizes, bloat, existing indexes, whether RLS flags/policies match migrations in prod, whether provision-audit-roles.sql was applied, ledger contents (`schema_migrations`), presence of donation rows (DB-02), pg_hba effective content, `SHOW` values of running server.
- iptables/ufw DOCKER-USER allowlist (root-only) — DB-06 unverified.
- Contents of /var/backups/blisswork (root 0700) and any off-host copy; offsite remote configuration; backup key custody.
- Did not verify app SELECT/WHERE column usage beyond INSERT/UPDATE heuristic, nor per-query index suitability (EXPLAIN impossible); `org_id` FK-less cross-table consistency (e.g. task_assignees.org_id vs tasks.org_id has no composite FK) only noted, not exploited.
- Did not read all 275 CREATE INDEX statements individually, nor email-worker/sticky/notification schemas in depth; messaging ext_mail (0046/0047) and meeting-series migrations only sampled for RLS.
- Rust-vs-Python parity checked at runner + shared-SQL-dir level only; did not diff Rust and Python SQL strings table-by-table. pgBackRest runbook not executed; restore-test.sh not run.
- Soft-delete consistency and cascade behaviour across services reviewed only for org purge (auth); other services' purge consumers (org.deleted) not traced here.
- donation-archive tooling (tools/donation-archive) not reviewed.
