# 03 — Security Audit

_Audit date: 2026-12-05 · Branch `Prod-Sid` · Baseline commit `56f4525a` · Method: static inspection plus read-only host inspection; no builds, no test suites, no production database access._ **Audience:** engineers, security auditors and operators. **Purpose:** authentication, authorization, tenant isolation, application, infrastructure and supply-chain findings. **Point-in-time record, 2026-12-05/07 — historical; do not read as current state (see docs/README.md and the owning documents).**

Scope: authentication, authorization, tenant isolation, application security, infrastructure security, supply chain. Benchmarked against OWASP ASVS / Top 10 themes. No credentials are reproduced; locations and exposure classes only.

**Posture summary:** no P0 (no confirmed unauthenticated or cross-tenant exploit path) was found. Authentication core (JWT validation, refresh rotation, RLS fail-closed with FORCE on tenant tables, webhook verification, XSS sinks) is sound. The material risk is *blast radius and operational security*: one shared secret environment for every container, unauthenticated plaintext Kafka that triggers destructive consumers, a published Postgres port gated only by an unverified external firewall, and rate-limit/CAPTCHA controls that are bypassable or may collapse to one bucket.

**69 findings in scope:** P0 0 · P1 5 · P2 21 · P3 38 · INFO 5



## Findings

### ARCH-01 — Every container receives every secret (single shared env_file), including internet-facing graph-gw and ws-gateway
- Severity: P1 | Status: Confirmed | Platform: infra | Component: docker-compose.prod.yml `x-svc-defaults`
- Location: `docker-compose.prod.yml:108-117` (comment), `:152-158` (env_file anchor); inherited by auth-svc, task-svc, notification-svc, messaging-svc, integrations-svc, billing-svc, telemetry-svc, sticky-svc, sticky-relay, ws-gateway, graph-gw, email-worker; rust.d overrides do not re-declare env_file.
- Explanation: The compose header documents that per-service secret isolation was deliberately traded for one merged `.env.prod` ("every *_INTERNAL_TOKEN ... single merged file"). Result: each of the 20+ app containers holds the Postgres superuser password, all nine per-service DB role passwords/URLs, every X-Internal-Token (AUTH/TASK/MESSAGING/INTEGRATIONS/BILLING/STICKY/WS_GATEWAY), DATA_MASTER_PASSPHRASE (KEK), REDIS_PASSWORD, SMTP_PASSWORD, LIVEKIT_API_SECRET and JWT_PRIVATE_KEY_PATH. Verified on the running containers by listing variable NAMES only (docker inspect | cut -d= -f1): graph-gw-1, sticky-relay-1 and ws-gateway-1 all carry POSTGRES_PASSWORD, DATA_MASTER_PASSPHRASE, *_DB_PASSWORD, *_DATABASE_URL, all *_INTERNAL_TOKEN, REDIS_PASSWORD, SMTP_PASSWORD, LIVEKIT_API_SECRET, JWT_PRIVATE_KEY_PATH.
- Root cause: x-svc-defaults env_file anchor pulled the whole .env.prod into every service.
- Impact: One RCE/SSRF/env-leak in the weakest, most exposed container (graph-gw parses untrusted GraphQL; ws-gateway terminates public websockets) yields superuser access to all nine databases (cross-tenant data, bypass of per-service DB roles and RLS), every service-to-service token (forge internal calls), the column-encryption KEK passphrase and the SMTP credential. The per-service DB-role design (infra/postgres/init/02-create-roles.sh) provides no isolation in practice.
- Verification: `docker inspect task-board-prod-graph-gw-1 --format '{{range .Config.Env}}{{println .}}{{end}}' | cut -d= -f1 | grep -E 'POSTGRES_PASSWORD|DATA_MASTER_PASSPHRASE|INTERNAL_TOKEN'` (names only). Compose lines above.
- Remediation: Split into per-service env files (or docker/compose `secrets:` + per-service `environment:`) so each container gets only its own DB URL, its own inbound token and the outbound tokens for callees it actually calls; remove POSTGRES_PASSWORD, DATA_MASTER_PASSPHRASE and JWT_PRIVATE_KEY_PATH from every service except the ones that use them (KEK only where Cryptor is built; private key only auth-svc).
- Prerequisites: matrix of which service reads which var (see "Inventory facts" -> env/dependency tables). Rotation of all secrets afterwards is advisable.
- Complexity: M
- Evidence: ```x-svc-defaults: &svc-defaults ... env_file: - path: .env.prod required: false``` and header "see the dated addendum ... for why that per-service isolation was traded for a single merged file."
- **Remediation status:** RESOLVED-SRC — See SEC-A-01: internet-facing graph-gw and ws-gateway no longer get every secret (graph-gw none; ws-gateway only own tokens/Redis). Rust overlays inherit the same lists; each Rust service's own env names were checked against them.

### SEC-A-01 — One merged .env.prod hands every internal token, DB credential and KEK secret to every service container
- Severity: P1 | Status: Confirmed (config read) / blast radius Potential | Platform: infra | Component: docker-compose.prod.yml `x-svc-defaults`
- Location: `docker-compose.prod.yml:108-122` (symbol: `x-svc-defaults` env_file comment/anchor)
- Explanation: Every application service inherits the single `.env.prod` via `<<: *svc-defaults`. The file defines BILLING/AUTH/TASK/MESSAGING/WS_GATEWAY/INTEGRATIONS/STICKY `*_INTERNAL_TOKEN` values (names confirmed with `grep -o`), DB and Redis credentials, and encryption secrets. Any one service (for example a Rust `doc-converter`-adjacent or file-handling service, or a graph-gw RCE) therefore holds every other service's caller credential. The per-callee token model in `internal_auth.py` / `internalauth.go` is defeated: the token proves "some container in the stack", not "service X".
- Root cause: Deliberate trade-off recorded in the compose comment (per-service env_file isolation was removed).
- Impact: Compromise of any single container (the lowest-assurance ones parse untrusted input: clamav-adjacent upload paths, graph-gw, email-worker, integrations-svc OAuth) gives forged internal calls to auth-svc (`/internal/*`), billing (`/internal/*`), messaging, ws-gateway fan-out, and sticky. This is lateral movement across tenant boundaries (internal endpoints take org_id/user_id from the body).
- Verification: `sed -n 108,122p docker-compose.prod.yml`; `grep -o '^[A-Z0-9_]*INTERNAL[A-Z0-9_]*=' .env.prod` lists 8 internal-secret names in one file; no `env_file:` override per service.
- Remediation: Restore per-service env files (only the callee tokens a service actually calls plus its own DB role), or use Docker secrets / files mounted per service. At minimum split DB role passwords and KEK material out of the shared file.
- Prerequisites: Compose change plus a coordinated secret re-issue; owner decision (it was traded away deliberately).
- Complexity: M
- Evidence: ```# config plus every secret — including the per-callee X-Internal-Token
# values — from this single .env.prod. Every application service below just
# inherits this env_file entry via `<<: *svc-defaults`; none re-lists its own.```
- **Remediation status:** RESOLVED-SRC — env_file removed everywhere; each service lists its own vars (x-env-* groups). graph-gw gets no secrets, ws-gateway only its tokens, *_DB_PASSWORD only postgres. Config renders; never run. Recreates all services at next deploy; a new var must be added to the service list.

### SEC-A-02 — Kafka is PLAINTEXT with no auth/ACL and consumers act on unsigned events (forgeable `org.deleted`)
- Severity: P1 | Status: Confirmed (config + consumer) | Platform: backend/infra | Component: kafka, task-svc consumer, other consumers
- Location: `docker-compose.prod.yml:752-775` (symbol: kafka env), `services/task-svc/app/consumer.py:359-366` (symbol: `_dispatch` org.deleted branch)
- Explanation: The broker listens PLAINTEXT with no SASL/ACL. Event envelopes carry no signature. task-svc handles `org.deleted` by running `purge_org` (row deletion of the org's task data) based solely on `event["orgId"]`; `user.created`/`user.removed` similarly mutate membership state. `grep -n "verify\|signature\|hmac" services/task-svc/app/consumer.py` finds nothing.
- Root cause: Network-segment trust only; combined with SEC-A-01 any container can reach `kafka:9092`.
- Impact: A compromised container (or any process on the compose network) can publish `org.deleted` for any org id and irreversibly delete that tenant's task data in task-svc, or forge `user.created`/membership events to plant users in another org. No auth-svc compromise required.
- Verification: Read `consumer.py:352-366`; `grep -n PLAINTEXT docker-compose.prod.yml`. Exploit path is static-traced, not executed.
- Remediation: Enable SASL/SCRAM + per-service ACLs (write to own topics only; only auth-svc may produce `org.deleted`), and/or HMAC-sign events and verify in consumers; for destructive events re-check state with auth-svc over an authenticated call before purge.
- Prerequisites: Broker restart and client config on all producers/consumers (the compose comment says this is planned; `services/shared/kafka_security` exists).
- Complexity: L
- Evidence: ```KAFKA_LISTENERS: PLAINTEXT://:9092,CONTROLLER://:9093
...
elif event_type == "org.deleted":
    # The whole workspace is gone. ...```
- **Remediation status:** PREPARED — Opt-in docker-compose.kafka-sasl.yml (SASL/SCRAM, per-service principals, deny-by-default authorizer) + sasl-bootstrap.sh (users, ACLs; only auth-svc writes auth.events) + runbook. Default PLAINTEXT unchanged. Never run against a broker; stage first.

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

### TEN-01 — Any org member can add themselves (or anyone) to a locked/private project channel via POST /tasks
- Severity: P1 | Status: Confirmed (code trace; not exercised) | Platform: backend | Component: task-svc (projects/tasks_write) + messaging-svc internal channel API
- Location: `services/task-svc/app/projects.py:101-170` (symbol: `resolve_or_create_project`), `services/task-svc/app/projects.py:223-262` (`sync_assignees_to_project_channel`), `services/task-svc/app/routes/tasks_write.py:340-362` (existing project looked up by id with no authorization), `:444` (legacy-mode resolve by name), `:637-640` (sync call); `services/messaging-svc/internal/store/channels.go:259-266,285-300` (`AddChannelMembersInternal`, `requireManager=false`)
- Explanation: Project channels are created with `isLocked: true` and the creator as sole member (projects.py:44). Visibility of a project to members is otherwise enforced by `_AUTHORIZED_PROJECT` (creator, or sender/assignee of one of its tasks; projects_read.py), and analytics comments state "Members never see another member's projects". But `POST /api/v1/tasks` resolves an EXISTING project by exact normalized name (`title` with `taskTitle`, or `newProjectName`) or by `projectId` without checking that the caller is authorized for that project. With `allocation=NOW` it then calls `sync_assignees_to_project_channel(org, project.channel_id, sender_id, assignee_ids)`, which POSTs to messaging-svc `/internal/channels/{id}/members`. That handler calls `AddChannelMembersInternal`, which deliberately skips `requireChannelManager`/membership ("trusted internal caller that has already made the authorization decision") and only checks the channel is in the org and the members are in the org. task-svc made no such decision. Self-assignment is explicitly allowed (tasks_write.py:424-429), so the caller can name themselves as assignee.
- Root cause: authorization delegated to a "trusted internal caller" that performs no authorization; project resolve-by-name/id is existence-only.
- Impact: Within one org, a regular member who knows (or guesses) the exact name or UUID of a project they are not part of becomes a member of its locked channel and can read the full history (`ChannelMessages` has no join-time cutoff: `WHERE m.channel_id=$1 AND m.seq<$2`, channels_read.go ~line 280) and post to it; by also being the sender of a task in the project they become authorized for `GET /projects/{id}` and `GET /tasks/projects/{id}/analytics` (task titles, senders, assignees). They can also force-add any other org member to that channel (and assign them a task). Not cross-tenant: org_id is always from the verified JWT and both services re-check org.
- Verification: Trace. Request: `POST /api/v1/tasks` (via /api/tasks/) body `{"taskTitle":"x","title":"<existing project name>","assigneeIds":["<own user id>"],"allocation":"NOW"}` -> tasks_write.py:444 `resolve_or_create_project` -> projects.py:123-130 returns the existing row (no auth) -> tasks_write.py:637-640 `sync_assignees_to_project_channel(org, project.channel_id, me, [me])` -> messaging `POST /internal/channels/{channel}/members` -> `AddChannelMembersInternal` (requireManager=false). Derived mode with `"projectId":"<uuid>"` hits the same sync via `_resolve_derived_title_and_project` (tasks_write.py:351-361). A wrong name guess creates a new project+channel for the guesser (noisy but harmless). Not run (analysis-only).
- Remediation: In `create_task` (both modes) and the schedule worker, before using an existing project require the caller to be authorized for it (creator, org_admin, or already a party via `_AUTHORIZED_PROJECT`), else 404/403; or make messaging `AddChannelMembersInternal` require the actor to be a member/manager of the target channel (pass actor claim roles). Add an integration test: member B posts a task naming A's project -> must not become a channel member.
- Prerequisites: authenticated org member; knows exact project name (normalized) or project UUID.
- Complexity: S
- Evidence:
```
# tasks_write.py:351-361
existing_project_row = ( ... "SELECT id, name_enc, channel_id FROM projects WHERE id = :id AND org_id = :org AND channel_id IS NOT NULL" ...
# channels.go:259-263
// AddChannelMembersInternal adds members on behalf of a trusted internal
// caller that has already made the authorization decision.
```
- **Remediation status:** RESOLVED-SRC — task-svc requires project-channel membership (org_admin only for immediate tasks) before using an EXISTING project (legacy+derived+by-name); messaging internal add-members gains requireActorAuthorized/actorRoles (member or org_admin); schedule worker/participants/reassign sync sends it. Tests added,

### APP-01 — Desktop installers are unsigned; auto-update trust reduces to a sha512 served from the same host as the installer
- Severity: P2 | Status: Confirmed | Platform: desktop | Component: release / electron-updater
- Location: `apps/desktop/package.json:build.win` (no `publisherName`/`sign`), `apps/desktop/package.json:build.mac.notarize=false`, `GIT/.github/workflows/release.yml:473-486` (signing step gated `if: env.ES_USERNAME != ''`), `apps/desktop/src/main/updater.ts:60-62` (symbol: `initAutoUpdate`)
- Explanation: The live Windows installer carries no Authenticode signature (PE certificate table size 0). electron-updater's `generic` provider therefore verifies only the sha512 in `latest.yml`, which is served by the same nginx/directory as the installer (`infra/nginx/default.conf` `/downloads/` alias `/srv/downloads`). Anyone who can write to that directory (or the CI deploy key that rsyncs to it) can push a malicious installer plus matching `latest.yml` and every client installs it (`autoInstallOnAppQuit = true`). Windows publisher-signature checking by electron-updater is also inactive because no `publisherName` is configured.
- Root cause: Code-signing credentials never provisioned (docs: "Credentials Blocked"); signing is optional in the workflow and the preflight only warns.
- Impact: Single-host / single-key compromise = code execution on all desktop clients. Also SmartScreen warnings for every user.
- Verification: PE header read of `/home/ubuntu/BlissWork/downloads/BlissWork-windows-x64.exe` gave `cert table offset 0 size 0`; `grep -n "publisherName" apps/desktop/package.json` returns nothing; `grep -n "ES_USERNAME" GIT/.github/workflows/release.yml`.
- Remediation: Obtain a Windows code-signing identity (the eSigner step already exists) and make signing mandatory for non-`build_only` releases; set `win.signtoolOptions.publisherName`/equivalent so electron-updater enforces the publisher; pin the third-party signing action to a reviewed SHA (already a TODO in the workflow).
- Prerequisites: Business decision + certificate purchase.
- Complexity: M
- Evidence: ```cert table offset 0 size 0``` / ```if: env.ES_USERNAME != ''```
- **Remediation status:** NEEDS-DECISION — No certificate obtainable here. Prepared: build/verify-win-signed.cjs (fails publish on unsigned PE, override ALLOW_UNSIGNED_WINDOWS_RELEASE=1), sign-win.cjs TB_REQUIRE_WIN_SIGNING. Owner must buy/provision a cert, then CI wiring + publisherName (handoff W2).

### APP-02 — Second-source update-integrity check is not provisioned in the shipped build and fails open in every uncertain case
- Severity: P2 | Status: Confirmed | Platform: desktop | Component: `update-integrity.ts`, `updater.ts`, `electron.vite.config.ts`
- Location: `apps/desktop/src/main/update-integrity.ts:100-170` (symbol: `checkSecondSource`), `apps/desktop/src/main/updater.ts:21-24`, `apps/desktop/electron.vite.config.ts` (`define: __TB_UPDATE_MANIFEST_MIRROR_URL__`), built `apps/desktop/out/main/index.js:5108`
- Explanation: The mirror URL is baked from `process.env.TB_UPDATE_MANIFEST_MIRROR_URL` at build time; no such variable exists in `.env.prod` (names grep) or infra, and the compiled bundle contains `process.env.TB_UPDATE_MANIFEST_MIRROR_URL?.trim() || "".trim() || void 0`, i.e. the check is disabled and returns `blocking:false` ("no second-source manifest configured"). Even when provisioned, it blocks ONLY when version and filename match and the hash differs: a manifest with a different version, a missing entry, an unreachable mirror or malformed JSON are all `blocking:false` and the download proceeds. An attacker who publishes a higher version number with their own hash is therefore never blocked.
- Root cause: Defensive-in-depth designed as advisory ("never brick updates"); never provisioned; no signature on the manifest.
- Impact: The advertised "second source" gives no protection today (and weak protection if enabled).
- Verification: `grep -n "SECOND_SOURCE_MANIFEST_URL" apps/desktop/out/main/index.js`; read `update-integrity.ts:117-170` (every non-match branch returns `blocking:false`).
- Remediation: Replace with signed update artifacts (APP-01). If keeping the mirror: treat "configured but unreachable/version mismatch/missing" as blocking, sign `manifest.json`, and fail the release build when `TB_UPDATE_MANIFEST_MIRROR_URL` is empty for a real release.
- Prerequisites: APP-01 or a hosted independent origin.
- Complexity: M
- Evidence: ```const SECOND_SOURCE_MANIFEST_URL = process.env.TB_UPDATE_MANIFEST_MIRROR_URL?.trim() || "".trim() || void 0;```
- **Remediation status:** PARTIAL — Client check now fails CLOSED when mirror configured (incl. non-https/unreachable/other version); build guard fails release build with empty mirror (TB_RELEASE_BUILD=1). CI env + provisioning mirror + publish-before-feed order handed to W2/owner.

### ARCH-07 — Kafka is PLAINTEXT with no authentication/ACLs while consumers perform destructive actions on `auth.events` (org.deleted purge)
- Severity: P2 | Status: Probable (config confirmed; exploit needs a foothold on the docker network) | Platform: infra/backend | Component: kafka, messaging/task/notification consumers
- Location: `docker-compose.prod.yml:772-775` (PLAINTEXT listeners and map), SASL_SSL variant only commented at :781; `services/messaging-svc/internal/kafka/consumer.go:217-218` (`org.deleted` -> `purgeOrg`); same type handled by task-svc, notification-svc, sticky-svc, integrations, telemetry (org purge consumers).
- Explanation: Any container on the `taskboard` network (all services incl. graph-gw/ws-gateway, which also hold the DB superuser per ARCH-01) can produce to `auth.events`. Consumers trust the payload: a forged `{"type":"org.deleted","orgId":<victim>}` causes each service to purge that tenant's rows; `session.revoked`/`user.*` events can alter access projections. The code has a kafka_security/kafkaauth layer (SASL/TLS) that prod does not enable (no KAFKA_SECURITY_PROTOCOL in the container env).
- Impact: destructive cross-tenant action reachable from any compromised internal container.
- Verification: compose lines; container env names for kafka-using services contain no KAFKA_SECURITY_*; consumer.go:217.
- Remediation: enable SASL/SCRAM (or mTLS) with per-service principals and topic ACLs (only auth-svc may write auth.events); at minimum add an HMAC/signature field on destructive events or require org.deleted to be confirmed against auth DB via internal API before purge.
- Prerequisites: secret provisioning per service (ties to ARCH-01).
- Complexity: L
- Evidence: ```KAFKA_LISTENER_SECURITY_PROTOCOL_MAP: CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT```
- **Remediation status:** PREPARED — As SEC-A-02: under the opt-in ACLs only auth-svc may WRITE auth.events, so forging org.deleted needs its credential. Consumer-side signature verification is a code change, not infra. Not applied.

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

### FE-01 — Login CAPTCHA bypassed by self-declared `clientPlatform`
- Severity: P2 | Status: Confirmed | Platform: backend/web | Component: auth-svc /auth/login (contract with shared ApiClient.login)
- Location: `services/auth-svc/app/routes/captcha_service.py:230-240,262-263` (symbol: `is_exempt_platform`, `verify_and_consume`); `services/auth-svc/app/config.py:219` (`captcha_exempt_platforms`); `.env.prod.example:537`; client `packages/shared/src/policy/clientPlatform.ts:16-22`
- Explanation: `/auth/login` skips CAPTCHA verification entirely when the request body field `clientPlatform` equals `macos` or `ios`. The value is attacker-controlled JSON. The code comments say so explicitly ("any caller can claim it").
- Root cause: A product policy ("native macOS/iOS apps are not challenged") is implemented as a trust-the-client switch, not as an attestation or a per-platform credential.
- Impact: The CAPTCHA on login protects against credential stuffing and brute force. Any script can send `"clientPlatform":"macos"` and skip it, leaving only the per-IP rate limits, which I did not evaluate here. `/auth/orgs` is not affected.
- Verification: Read `captcha_service.py:262` (`if is_exempt_platform(client_platform): return`) and `auth.py:263-265`, where `body.clientPlatform` is passed straight through. `.env.prod.example:537` sets `CAPTCHA_EXEMPT_PLATFORMS=macos,ios`. The live `.env.prod` value was not read. Python auth-svc is the deployed runtime per the brief.
- Remediation: Set `CAPTCHA_EXEMPT_PLATFORMS=` (empty) in `.env.prod`, so every platform is challenged. If native apps must skip it, replace the declared-platform check with a verifiable signal (app attestation, a signed device token, or a separate native-only endpoint with a secret). Alternatively make the exempt path stricter on rate limits and lockouts.
- Prerequisites: none
- Complexity: S (config) / M (attestation)
- Evidence: ```if is_exempt_platform(client_platform):\n        return```  and  ```captcha_exempt_platforms: str = "macos,ios"```
- **Remediation status:** RESOLVED-SRC — Same server-side fix as SEC-A-04: self-declared clientPlatform no longer skips CAPTCHA by default. No frontend file changed (not owned).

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

### SEC-A-03 — Per-IP rate limits and lockout keys likely collapse to one bucket behind the shared nginx hop
- Severity: P2 | Status: Probable (not live-verified; Redis key scan was denied) | Platform: infra/backend | Component: `services/auth-svc/app/net.py`, `services/shared/client_ip/client_ip.py`, `rate_limit.py`
- Location: `services/shared/client_ip/client_ip.py:54-75` (symbol: `client_ip`), `services/auth-svc/app/config.py:264` (`trusted_proxy_hops: int = 1`), `services/auth-svc/app/rate_limit.py:222-226`
- Explanation: Client IP = XFF element `parts[-hops]` with hops=1, i.e. the rightmost entry, "the address our edge (Caddy) saw". Topology: shared nginx-proxy (192.168.30.2) -> Caddy -> auth-svc, with Caddy `trusted_proxies static 192.168.30.2`. If nginx appends the client to XFF and Caddy appends nginx, the rightmost is nginx and every user maps to `192.168.30.2`; if Caddy does not append for trusted proxies the rightmost is the true client. Which holds depends on nginx config outside this repo, so I could not confirm.
- Root cause: The hop count is a static number tied to an external proxy chain.
- Impact: If collapsed: all users share one `authrl:{method}:{path}:{ip}` bucket, so (a) one attacker exhausts login/reset/invite budgets for everyone (auth DoS), and (b) per-IP brute-force protection is meaningless (the per-identity lockout of 8 failures/15 min still applies). If the other way (XFF spoof when Caddy is bypassed) not exploitable because rightmost is used.
- Verification: Code read only. To confirm: `redis-cli --scan --pattern 'authrl:*'` and inspect whether the IP segment is 192.168.30.2 (denied in this session by the permission classifier; not retried).
- Remediation: Confirm the live chain; set `TRUSTED_PROXY_HOPS` accordingly, or use `X-Real-IP`/PROXY protocol from the trusted nginx. Add a startup log of the resolved client IP for a canary request.
- Prerequisites: Access to the shared nginx config / Redis.
- Complexity: S
- Evidence: ```# Index from the right: hops=1 -> parts[-1], the address our edge saw.
if len(parts) >= hops:
    candidate = parts[-hops]```
- **Remediation status:** PREPARED — Caddyfile.internal: trusted_proxies_strict + header_up X-Forwarded-For {http.vars.client_ip}, so the service sees the real client as last XFF entry; TRUSTED_PROXY_HOPS=1 stays right. Needs Caddy recreate and live verification (runbook s.3); placeholder unexercised.

### SEC-A-04 — CAPTCHA on /auth/login is skippable by self-declaring `clientPlatform` = macos/ios
- Severity: P2 | Status: Confirmed | Platform: backend | Component: auth-svc captcha
- Location: `services/auth-svc/app/routes/captcha_service.py:230-262` (symbol: `is_exempt_platform`, `verify_captcha`), `services/auth-svc/app/config.py:219`, caller `routes/auth.py:264`
- Explanation: The body field `clientPlatform` is attacker-controlled and, if it equals `macos` or `ios`, the CAPTCHA check returns immediately. The code's own docstring admits "any caller can claim it".
- Root cause: Policy exemption keyed on an unverifiable client claim.
- Impact: Credential stuffing/brute force against `/auth/login` is not CAPTCHA-challenged; remaining defences are the per-IP limiter (see SEC-A-03) and per-identity lockout (8/15 min), so identity lockout becomes a targeted-DoS vector instead (attacker locks any known user out of the whole org set).
- Verification: `grep -n captcha_exempt services/auth-svc/app/config.py`; read lines above.
- Remediation: Replace the exemption with a verifiable attestation (App Attest / DeviceCheck token verified server-side) or remove it; keep the limiter strict for exempted platforms.
- Prerequisites: Native client support for attestation.
- Complexity: M
- Evidence: ```The declaration is unverifiable, so this is a product policy, not a control:
any caller can claim it.
...
return client_platform.strip().lower() in settings.captcha_exempt_platform_set```
- **Remediation status:** RESOLVED-SRC — captcha_exempt_platforms now defaults to empty (every platform gets the challenge); CAPTCHA_EXEMPT_PLATFORMS env override kept; tests updated. Native macOS/iOS clients must handle the challenge or the operator opts in via env.

### SEC-A-05 — Org deletion needs only the org slug from an owner session: no password/MFA step-up, and it immediately locks out all members
- Severity: P2 | Status: Confirmed (design) | Platform: backend | Component: auth-svc org_lifecycle
- Location: `services/auth-svc/app/routes/org_lifecycle.py:112-223` (symbol: `request_delete`, `_request_delete`), `services/auth-svc/app/schemas_core.py:258-266` (`DeleteOrgRequest`)
- Explanation: The only confirmation is the typed slug (not a secret). The owner role is re-read from the DB (`require_live_owner`), and a 7-day grace plus owner notice and cancel exist, but there is no re-authentication. `_request_delete` revokes other members' sessions (lines ~196-210).
- Root cause: Step-up not implemented for destructive owner actions.
- Impact: A stolen owner access token (300 s) or hijacked session can immediately lock out a whole tenant and start a purge timer; the cancel path is the only recovery and relies on the owner seeing the notice.
- Verification: Read `org_lifecycle.py:112-223` and `DeleteOrgRequest`.
- Remediation: Require fresh password/MFA (re-auth within N minutes) for `/org/delete`, ownership transfer and super-admin-level actions; defer member session revocation until grace ends or until a second confirmation.
- Prerequisites: Client UX for step-up.
- Complexity: M
- Evidence: ```class DeleteOrgRequest(BaseModel):
    """Typed confirmation for org deletion — must equal the org's slug.
...
    slug: str```
- **Remediation status:** NEEDS-DECISION — Implemented behind ORG_DELETE_REQUIRE_REAUTH (default OFF): optional stepUp {password|mfa} on DELETE org, verified server-side, with tests. Client does not send stepUp yet, so enabling needs a client change. Recommend ON once the client ships it.

### SEC-B-02 — Production Postgres is published on every host interface; its only gate is an external, unverifiable host firewall rule
- Severity: P2 | Status: Potential | Platform: infra | Component: docker-compose.prod.yml postgres
- Location: `docker-compose.prod.yml:610-611`; `infra/host/db-allowlist.sh:16-19`; live: `docker ps` shows `task-board-prod-postgres-1 0.0.0.0:5432->5432/tcp`
- Explanation: Postgres is the only datastore bound to `0.0.0.0`. The compose comment states ufw does not protect published ports and that the only control is a DOCKER-USER allowlist installed by a root script that must be run out-of-band. The image uses stock `pg_hba` (no custom hba in infra/postgres), so any reachable client may attempt scram auth, including as the superuser whose password is also in every app container (see SEC-B-03). The allowlist (`-i <ext-if> ... -j DROP`) is scoped to the public NIC; this host's only NIC is eth0 192.168.30.200/24 on a LAN, and the hard-coded allow IP (183.82.156.92, same as DEPLOY_PUBLIC_IPS) is a public address, so whether the rule is installed, and what it does, cannot be inferred from the repo.
- Root cause: Convenience publish for admin tools instead of an SSH tunnel or 127.0.0.1 bind.
- Impact: If the DOCKER-USER rule is missing or mis-scoped, any LAN host (and anything NAT-forwarded to 5432) can brute-force/attack the production DB with superuser rights; one successful credential compromise exposes all tenants' data (RLS is bypassed by superuser).
- Verification: grep of compose + `docker inspect task-board-prod-postgres-1 --format '{{.HostConfig.PortBindings}}'` -> `map[5432/tcp:[{0.0.0.0 5432}]]`. `iptables -S DOCKER-USER` and `/etc/ufw/after.rules` need root and could not be read, so the live gate is Not verified.
- Remediation: Bind to `127.0.0.1:5432` (or drop `ports:`) and use `ssh -L` for admin access; if a host publish is required, verify with `iptables -S DOCKER-USER` as root and add a monitoring check.
- Prerequisites: root to verify live state.
- Complexity: S
- Evidence: ```ports:
      - "0.0.0.0:5432:5432"```
- **Remediation status:** RESOLVED-SRC — postgres 5432 published as ${POSTGRES_BIND_ADDR:-127.0.0.1}:5432; old behaviour via POSTGRES_BIND_ADDR=0.0.0.0 (then the host allowlist is mandatory). Applies when postgres is recreated. Host firewall is W2's.

### SEC-B-03 — Every application container receives every secret (shared env_file), including the Postgres superuser, all DB passwords, the data-encryption master passphrase and other services' internal tokens
- Severity: P2 | Status: Confirmed | Platform: infra | Component: docker-compose.prod.yml x-svc-defaults
- Location: `docker-compose.prod.yml:153-156` (env_file in `x-svc-defaults`); `:198-199` (web-builder); comment `:114-122` documents the trade-off
- Explanation: All services inherit `env_file: .env.prod`. Live `docker inspect` (names only) shows that graph-gw (Node), ws-gateway, sticky-relay, integrations-svc, task-svc etc. each contain POSTGRES_PASSWORD, AUTH_DB_PASSWORD, DATA_MASTER_PASSPHRASE, DATA_BLIND_INDEX_KEY, MEDIA_URL_SECRET, LIVEKIT_API_SECRET, TURN_SECRET, REDIS_PASSWORD, SMTP_PASSWORD, GRAFANA_ADMIN_PASSWORD. The compose file itself notes an earlier per-service split was reversed in favour of one merged file.
- Root cause: Convenience/operational simplicity chosen over least privilege; no docker secrets, no per-service env files.
- Impact: Any single-service compromise (RCE, SSRF reading /proc/self/environ, debug endpoint, malicious dependency in the 1700-package Node tree of graph-gw) yields superuser DB credentials (bypasses the per-service least-privilege roles and RLS the platform is built on), the KEK passphrase that decrypts every org's DEK (SEC-B-06), the media-URL signing secret (universal attachment read) and all inter-service tokens. This voids the blast-radius containment that per-service roles and `cap_drop`/`read_only` are meant to give. Severity capped at P2 because a foothold is required.
- Verification: `docker inspect task-board-prod-graph-gw-1 --format '{{range .Config.Env}}{{println .}}{{end}}' | sed 's/=.*//' | grep -E '^(POSTGRES_PASSWORD|DATA_MASTER_PASSPHRASE|...)$'` printed all of them; same for ws-gateway-1, sticky-relay-1, integrations-svc-1, task-svc-1. nginx/coturn do not receive them.
- Remediation: Split env files per service (each gets only its own DB URL/password, its callee tokens, JWT public material); remove POSTGRES_PASSWORD from app services (init container only); use compose `secrets:` file mounts for KEK/signing keys.
- Prerequisites: container recreate window.
- Complexity: M
- Evidence: ```env_file:
    - path: .env.prod
      required: false   (x-svc-defaults, docker-compose.prod.yml:153-156)```
- **Remediation status:** RESOLVED-SRC — Same change as SEC-A-01: no container gets the superuser, other services' DB passwords, KEK material or foreign internal tokens; KEK vars only reach the five encrypting services. Static isolation tests added (unrun).

### SEC-B-04 — Client IP behind the second (shared nginx) proxy resolves to the proxy's address: per-IP rate limits and audit IPs collapse into one bucket for app.blissworknetwork.com
- Severity: P2 | Status: Probable | Platform: infra/backend | Component: infra/caddy/Caddyfile.internal, TRUSTED_PROXY_HOPS consumers (auth-svc, task-svc, integrations-svc, telemetry-svc, messaging-svc, ws-gateway)
- Location: `infra/caddy/Caddyfile.internal:85` (`trusted_proxies static 192.168.30.2`), `:121` (`http://:8088`); `services/messaging-svc/internal/middleware/ratelimit_clientip.go:60,94`; `services/auth-svc/app/config.py:264` (`trusted_proxy_hops: int = 1`); `.env.prod.example:728`
- Explanation: App traffic for app.blissworknetwork.com now arrives client -> shared nginx-proxy (192.168.30.2) -> Caddy :8088 -> service. Caddy trusts 192.168.30.2 and APPENDS the observed peer to X-Forwarded-For, so the header becomes `<client>, 192.168.30.2`. Every service takes the entry `len(parts)-TRUSTED_PROXY_HOPS` with hops default 1 = the RIGHTMOST entry = 192.168.30.2. TRUSTED_PROXY_HOPS is not set in .env.prod nor in the running auth-svc/messaging-svc/integrations-svc containers (checked), so the default 1 applies. The repo's own .env.prod.example describes exactly this failure ("every per-IP bucket was ONE GLOBAL BUCKET") and says to raise hops only when a proxy is added in front of Caddy, which was done on the app domain but the value was not changed. The legacy communication.rnrtechs.com domain (direct to Caddy) correctly needs 1, so a single global value cannot satisfy both entry points.
- Root cause: Edge topology changed (shared proxy added) without a matching hop-count/per-site policy.
- Impact: Unauthenticated per-IP limits (login, captcha, refresh, ws-ticket, livekit webhook budget) become one shared bucket across all users of the web app: one attacker exhausting the bucket locks every user out of login (platform-wide DoS with a trivial request loop), while audit logs and lockout attribution record 192.168.30.2 instead of the real client. Rate-limit-based brute-force protection per source is effectively absent. Not measured live; derived from Caddy's documented XFF-append behaviour plus code.
- Verification: Read Caddyfile.internal + clientIP implementations; `docker inspect` confirms TRUSTED_PROXY_HOPS unset. Live confirmation would be to log the derived client IP for two different external clients (not done; no log carries it).
- Remediation: Make Caddy overwrite XFF with the client address taken from the nginx-proxy's header (e.g. `header_up X-Forwarded-For {http.request.header.X-Forwarded-For}` after `client_ip_headers X-Forwarded-For` + `trusted_proxies` so `{client_ip}` is the real client), or set hops=2 for the :8088 path via a per-site env; add a startup self-check/alert (an `eventpipeline.yml` rule already mentions this risk).
- Prerequisites: coordinate with whoever owns the shared nginx-proxy (outside repo).
- Complexity: S
- Evidence: ```if len(parts) >= trustedProxyHops { if ip := parts[len(parts)-trustedProxyHops]; ip != "" { return ip }``` and ```trusted_proxies static 192.168.30.2```
- **Remediation status:** PREPARED — Same Caddy change as SEC-A-03 (client IP collapsed behind the shared nginx hop). Needs Caddy recreate; verify via access-log client_ip and authrl:* Redis keys (steps in .env.prod.example and runbook s.3).

### SEC-B-05 — Kafka is PLAINTEXT with no authentication/ACLs, Redis has no TLS, and all datastores share one flat bridge with the 15 app services
- Severity: P2 | Status: Confirmed | Platform: infra | Component: kafka, redis, taskboard network
- Location: `docker-compose.prod.yml:772-776` (KAFKA_LISTENERS PLAINTEXT, SECURITY_PROTOCOL_MAP), `:647-650` (redis requirepass only; TLS flags commented), `:1659-1660` (single `taskboard` bridge)
- Explanation: Any container on `taskboard` can produce/consume any topic with no credentials (outbox, billing, org-lifecycle, notification topics), and can reach Redis (password present in every container env, SEC-B-03) and Postgres. Compose comments acknowledge this and state it must not be exposed off-host (it is not published: only 9092/tcp in-network).
- Root cause: Single-broker dev-style Kafka retained in prod; in-tree clients historically lacked SASL/TLS wiring (the Rust bliss-kafka crate now has a security module).
- Impact: A compromised or buggy service can forge events (e.g. org purge, membership, entitlement, notification triggers) consumed by other services, and read all chat/event traffic. Combined with SEC-B-03 it removes lateral-movement barriers.
- Verification: Read compose; `docker ps` shows only `9092/tcp` unpublished. No ACL/SASL config in infra/kafka.
- Remediation: Segment networks (data tier vs app tier, per-service networks for Postgres/Redis), enable SASL_SCRAM + ACLs when clients support it, enable Redis TLS or at least ACL users per service.
- Prerequisites: client wiring (Python aiokafka, Go kafka-go) for SASL.
- Complexity: L
- Evidence: ```KAFKA_LISTENER_SECURITY_PROTOCOL_MAP: CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT```
- **Remediation status:** PARTIAL — Kafka auth/ACL prepared (SEC-A-02; SASL_PLAINTEXT does not encrypt, KRaft controller port still plaintext). Redis TLS and the flat bridge network unchanged: need certificates / network redesign and a restart window.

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

### TEN-02 — Call recordings, chat, notes and call detail readable by any member of the hosting org (not just participants) given the call UUID
- Severity: P2 | Status: Confirmed (design, documented in code) | Platform: backend | Component: messaging-svc calls/recordings
- Location: `services/messaging-svc/migrations/0015_calls.sql:~134-155` (policy `call_access`), `0024_call_recordings.sql:~70-90` (`call_recording_access`), `services/messaging-svc/internal/api/recordings.go:52-77` (`getCallRecording`), `internal/store/call_recordings.go:268-289` (`RecordingForCall`), `internal/store/call_transcript.go:158-170` (`callHostOrgForRead`), `internal/store/calls.go:1452-1465` (`GetCall`)
- Explanation: The read path for a call, its recording (signed playback link), its chat and notes relies solely on the RLS disjunct `org_id = app.org_id` (plus participant disjunct for cross-org guests). No handler checks the caller is on the roster. Comments state this is deliberate ("any org member may read back their own org's meeting content"). Joining the media room is correctly gated by seat/channel membership (`AuthorizeCallAccess`, calls.go:1888+); only the read-back path is org-wide. This also covers 1:1 DIRECT calls and meetings the caller was never invited to.
- Root cause: org-wide read policy for call content; no per-participant object check.
- Impact: Any same-org member who obtains a call UUID can obtain a playback URL for a recording of a call they were not in, and read its chat/notes. Call IDs are UUIDv7, not enumerable via the list endpoints I read (`ListMyCalls`, `ListChannelCalls` are participant/channel-member gated), so exploitation needs the id (shared links, logs, screenshots, a colleague). Not cross-tenant.
- Verification: Read `getCallRecording` -> `RecordingForCall` (withCaller + SELECT with no participant predicate) and the policy text. Not run.
- Remediation: For DIRECT/ad-hoc and channel calls require roster/channel membership (or org_admin) in `RecordingForCall`, `RecordingForPlayback`, `callHostOrgForRead` and `GetCall`; keep org-wide only for meetings if that is the product decision, and document it.
- Prerequisites: authenticated member of the hosting org; call UUID; a recording existing.
- Complexity: M
- Evidence:
```
-- 0024_call_recordings.sql
USING ( org_id = NULLIF(current_setting('app.org_id', true), '')::uuid OR EXISTS (SELECT 1 FROM call_participants cp ...
```
- **Remediation status:** NEEDS-DECISION — Roster-only recording/chat/notes read-back is a product decision. Added OPT-IN CALL_CONTENT_PARTICIPANTS_ONLY (default off = unchanged) on RecordingForCall/ForPlayback/callHostOrgForRead. Options: keep org-wide / roster-only / roster+channel members+org_admin.

### APP-05 — File-transfer and attachment IPC handlers bypass the sender-validation table (weaker `sender === mainWindow.webContents` check only)
- Severity: P3 | Status: Confirmed | Platform: desktop | Component: `file-sink.ts`, `attachment-open.ts`
- Location: `apps/desktop/src/main/file-sink.ts:85-87,95,138,166,190,204,215`; `apps/desktop/src/main/attachment-open.ts:121-126,128`
- Explanation: `filesink:*`, `hash:*` and `attachment:open` use raw `ipcMain.handle/on` with a locally defined `fromMainWindow = e.sender === getMainWindow()?.webContents`. Unlike `trustedHandle`, this does not check the sending frame (top-level only), its URL (own renderer content) or window role. These channels ARE listed in `IPC_CHANNEL_ROLES`, so the table suggests they are covered; they are not. Preload exposure is main-window only and `harden.ts` blocks navigation, so exploitation requires a renderer compromise first (defence-in-depth gap, not an open hole).
- Root cause: Handlers predate the central table and were not migrated (`index.ts:197` has the stronger helper but these modules avoid importing it to prevent a cycle).
- Impact: A sub-frame or navigated main webContents could still invoke disk-write/fetch IPC.
- Verification: `grep -n "ipcMain\.\(on\|handle\)" apps/desktop/src/main/file-sink.ts apps/desktop/src/main/attachment-open.ts`.
- Remediation: Replace with `trustedHandle`/`trustedOn` from `ipc-sender.ts` (channels already in the table).
- Prerequisites: APP-04 validation.
- Complexity: S
- Evidence: ```const fromMainWindow = (e: { sender: Electron.WebContents }): boolean =>\n    e.sender === getMainWindow()?.webContents;```
- **Remediation status:** RESOLVED-SRC — filesink:*, hash:*, attachment:open now registered via trustedHandle/trustedOn (role main, top frame, own content); local fromMainWindow removed; tests updated incl. denial path. Untested.

### APP-06 — `attachment:open` fetches any renderer-supplied https URL in the main process, no host allowlist or size cap; relies on an extension deny-list before `shell.openPath`
- Severity: P3 | Status: Confirmed | Platform: desktop | Component: `attachment-open.ts`
- Location: `apps/desktop/src/main/attachment-open.ts:128-175` (symbol: `registerAttachmentOpen`), `:66-77` (`uniquePath`), `:79-98` (`EXECUTABLE_EXTENSIONS`)
- Explanation: Only `safeExternalUrl` (https, no credentials, <=2048 chars) is checked; the URL is fetched from main (any host, internal addresses included, no response-size limit, 5 min timeout), streamed to Downloads and, unless the extension is on a deny-list, opened with the OS default handler. `uniquePath` uses `existsSync` then `createWriteStream(path)` (flag "w"), so a file created between the two is overwritten (contrast `file-sink.ts` which uses exclusive `wx`). Types not on the deny-list (e.g. `.html`, `.svg`, `.xhtml`, `.mht`) open in the default app.
- Root cause: URL origin not constrained to the attachment/API origins that the CSP already enumerates.
- Impact: With a compromised renderer: SSRF from the user's machine, disk fill, opening attacker-chosen content. Needs renderer compromise first.
- Verification: read the handler; `grep -n "createWriteStream" apps/desktop/src/main/attachment-open.ts`.
- Remediation: Allowlist the API/attachment origins from `resolveEndpoints`, cap bytes, open with `wx`, and prefer reveal-in-folder over `openPath` except for a positive allowlist of safe types.
- Prerequisites: none
- Complexity: S
- Evidence: ```const res = await fetch(safe, { signal: AbortSignal.timeout(FETCH_TIMEOUT_MS) });```
- **Remediation status:** RESOLVED-SRC — attachment:open: https + origin allowlist from configured endpoints (+TB_ATTACHMENT_ORIGINS), 256 MiB cap (header + streamed), 5 min timeout, same-origin redirects only (manual, max 3), exclusive 'wx' create. Untested; a CDN-hosted attachment URL needs TB_ATTACHMENT_ORIGINS.

### APP-07 — DevTools reachable in production builds via the View menu / accelerator
- Severity: P3 | Status: Confirmed | Platform: desktop | Component: `menu.ts`
- Location: `apps/desktop/src/main/menu.ts:66-71`
- Explanation: The application menu includes `{ role: "toggleDevTools" }` with no `app.isPackaged` condition, so Ctrl+Shift+I / F12 opens DevTools on the main window in shipped installers. The console runs with the preload bridge (`window.taskboard`: `getRefreshToken`, `fileSink`, `openAttachment`, ...) and can neutralise the app's own screenshot-protection feature. This is the user's own session, so it is primarily a self-XSS / social-engineering vector and a control-bypass for the screenshot guard, not an external exploit.
- Root cause: Default template menu.
- Impact: Social-engineered "paste this in the console" token theft; screenshot-guard bypass.
- Verification: `grep -n toggleDevTools apps/desktop/src/main/menu.ts`.
- Remediation: Include `toggleDevTools` only when `!app.isPackaged`, and set `webPreferences.devTools: app.isPackaged ? false : true`.
- Prerequisites: none
- Complexity: S
- Evidence: ```{ role: "toggleDevTools" },```
- **Remediation status:** RESOLVED-SRC — DevTools off in packaged builds unless TB_ENABLE_DEVTOOLS=1: webPreferences.devTools on all 5 window factories + toggleDevTools removed from menu; no openDevTools calls. Untested.

### APP-08 — Plaintext fallback for the refresh-token mirror and task cache when safeStorage is unavailable; synchronous main-thread file I/O on hot paths
- Severity: P3 | Status: Potential | Platform: desktop | Component: `session-token.ts`, `cache.ts`
- Location: `apps/desktop/src/main/session-token.ts:116-160` (`readMirror`/`writeMirror`), `apps/desktop/src/main/cache.ts:47-60` (`setTasks`), `apps/desktop/src/main/ws-bridge.ts:55-57`
- Explanation: (a) When `safeStorage.isEncryptionAvailable()` is false the 30-day refresh token is written as plaintext to `userData/session.bin` (mode 0600 requested; `cache.ts` writes plaintext task titles/descriptions with default mode). On Linux, `isEncryptionAvailable()` can still be true with the weak "basic_text" backend; the code never inspects `safeStorage.getSelectedStorageBackend()`. (b) `cache.ts:setTasks` runs `safeStorage.encryptString` + `writeFileSync` synchronously on the Electron main thread for every `sticky` message from the ws-process, and `session-token.ts:readMirror` does `existsSync`+`readFileSync` on every `auth:refresh-token` IPC. Not measured; static risk of main-thread stalls under event bursts (sticky windows and tray share that thread).
- Root cause: Convenience persistence design.
- Impact: Credential at rest unprotected on headless/basic_text Linux; potential UI jank.
- Verification: read the cited lines; `grep -n "getSelectedStorageBackend" -r apps/desktop/src` -> none.
- Remediation: Refuse to persist the refresh token when backend is `basic_text`/unavailable (force re-login); use async atomic writes, mode 0600, and debounce `setTasks`.
- Prerequisites: none
- Complexity: S
- Evidence: ```writeFileSync(file, body, { mode: 0o600 });``` (plaintext branch)
- **Remediation status:** RESOLVED-SRC — Refresh token and task cache never written plaintext: no keyring/basic_text => memory only + one-time user dialog + stale plaintext deleted. Writes async/atomic/serialised, mirror cached in memory, setTasks debounced (flush at quit). Chromium cookie jar persistence unchanged. Untested.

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

### DB-17 — Postgres CA private key is world-readable on the host and bind-mounted into the DB container
- Severity: P3 | Status: Confirmed | Platform: infra | Component: postgres TLS
- Location: `infra/postgres/certs/ca.key` (mode 0664), `docker-compose.prod.yml:598-600` (`./infra/postgres/certs:/etc/postgres/certs:ro`)
- Explanation: The whole certs directory (including `ca.key`) is mounted into the postgres container although the server only needs server.crt/server.key/ca.crt. `ca.key`, `ca.crt`, `server.crt` are `-rw-rw-r--`; only server.key is 0600 (owner uid 70). The directory is git-ignored (only `.gitignore` is tracked — verified with `git ls-files`), so no repo leak. Any local user (or a container escape/postgres RCE) can mint certs trusted by every service (`sslmode=verify-full` with this CA). Cert expiry 2028-09-27 (fine).
- Remediation: chmod 0600 ca.key, move it off the host, mount only the three needed files.
- Prerequisites: none
- Complexity: S
- Evidence: ```-rw-rw-r-- 1 blisswork blisswork 3272 Oct 27 04:58 ca.key```
- **Remediation status:** PARTIAL — Compose mounts only server.crt/server.key/ca.crt, not the whole certs dir (ca.key out of the container). ca.key is still world-readable on the HOST: a human must move it off the host or chmod 0600 (runbook s.2).

### FE-02 — Web sign-out swallows a failed /auth/logout, so the refresh cookie stays valid
- Severity: P3 | Status: Confirmed | Platform: web | Component: packages/app/src/lib/signOut.ts
- Location: `packages/app/src/lib/signOut.ts:57-62` (symbol: `signOut`); caller `packages/app/src/features/ProfileMenu.tsx:47-50`
- Explanation: `await api.logout(bodyToken ?? undefined).catch(() => {});` ignores any failure (offline, 5xx, timeout), then clears the in-memory store, broadcasts logout, and navigates to /login. On web the only credential is the HttpOnly refresh cookie, and it is cleared only by the server's response to /auth/logout.
- Root cause: Sign-out is best-effort on the network leg, with no retry and no user-visible warning.
- Impact: After a "signed out" click on a flaky or offline connection, the refresh cookie and server session remain valid. The next page load runs `SessionBootstrap` → `/auth/refresh` and silently signs the user back in. On a shared computer this is an account-exposure window.
- Verification: Code trace as above. `SessionBootstrap.tsx` calls `refreshSessionDetailed` on every load. `signOut.ts` comments confirm the failure is intentionally ignored.
- Remediation: If the logout call fails, warn the user ("sign-out not confirmed") and retry, or persist a "pending logout" marker so the next load retries /auth/logout before refreshing.
- Prerequisites: none
- Complexity: S
- Evidence: ```await api.logout(bodyToken ?? undefined).catch(() => {});\n  useSession.getState().clear();```
- **Remediation status:** RESOLVED-SRC — signOut: failed/5xx/408 revoke still signs out locally, toasts 'sign-out not confirmed' (9 locales) and sets tb.pendingRevoke marker; SessionBootstrap retries /auth/logout first on next load and skips refresh while pending; setSession clears marker. Body-token platforms (desktop/mobile) warn only. Untested.

### FE-03 — Meeting chat and notes persist in localStorage across sign-out and user switch
- Severity: P3 | Status: Confirmed | Platform: web/desktop | Component: lib/callChat.ts, lib/callNotes.ts, lib/meetingArtifact.ts, lib/conversationPrefs.ts
- Location: `packages/app/src/lib/callChat.ts:182,186-190`; `packages/app/src/lib/callNotes.ts:119,123-127`; `packages/app/src/lib/meetingArtifact.ts:74-92`; `packages/app/src/lib/signOut.ts:41-66`
- Explanation: Meeting chat and shared notes are copied to localStorage under `bliss.chat.<callId>` and `bliss.notes.<callId>` as plaintext JSON, and the keys are not scoped to a user. `signOut()` clears no localStorage. There is no `localStorage.clear/removeItem` anywhere in the sign-out path. Other per-user prefs (`tb.conversation.prefs`, `tb.mail.prefs`, `tb.mail.source`) are not cleared either.
- Root cause: Local persistence was added for reload-resilience with no lifecycle tied to identity.
- Impact: On a shared browser profile, the next user (or anyone with disk access) can read earlier users' meeting chat and notes. The `QueryClient` cache is correctly cleared on identity change (`clearCacheOnIdentityChange.ts`), but these stores are not.
- Verification: `grep -rn removeItem packages/app/src` shows only unrelated keys (theme, meetingEndingNotice, locale). Nothing removes `bliss.chat.*`, `bliss.notes.*` or `tb.*prefs`.
- Remediation: On `signOut()` and on an identity change, delete `bliss.chat.*`, `bliss.notes.*`, `tb.conversation.prefs`, `tb.mail.*`, or scope the keys by userId and expire them.
- Prerequisites: none
- Complexity: S
- Evidence: ```const KEY = (callId: string) => `bliss.notes.${callId}`;```
- **Remediation status:** RESOLVED-SRC — userLocalData.purgeUserLocalData removes bliss.chat.*, bliss.notes.*, tb.conversation.prefs, tb.mail.prefs, tb.mail.source and resets live createLocalStore stores; run on signOut and on user change via clearCacheOnIdentityChange; owner key tb.localData.owner purges on takeover (legacy un-owned data adopted, not wiped). Untested.

### FE-04 — Access JWT still sent in the WebSocket URL query (`?token=`)
- Severity: P3 | Status: Confirmed (client); Not verified (live edge logging) | Platform: web | Component: shared/ws-client + ws-gateway
- Location: `packages/shared/src/ws-client/WsClient.ts:350` (`const url = \`${this.opts.url}?token=${encodeURIComponent(token)}\``); `services/ws-gateway/internal/server/server.go:69` (comment: legacy `?token=` allowed by default); `services/ws-gateway/internal/server/server.go:193` registers `/ws-ticket`, but nothing in `packages/` or `apps/` references `ws-ticket`
- Explanation: The client authenticates the socket by putting the access token in the URL, because browsers cannot set headers on a WebSocket. The server side of the ticket mechanism exists (`/ws-ticket`), but the web client does not use it. The Caddy edge rule at `infra/caddy/Caddyfile.internal:60-73` redacts `token` in logs. A prior note says the running Caddy container needs a recreate to pick this up. I could not verify the running config.
- Root cause: SEC-01 migration incomplete (client side not started).
- Impact: The token is valid for about 15 minutes. Without the redaction it would appear in proxy and access logs and in `docker logs` on every reconnect. Exposure is limited to log readers and proxy hops.
- Verification: `grep -rn "ws-ticket\|wsTicket" packages apps --include=*.ts --include=*.tsx` returned nothing. Read WsClient.ts:350.
- Remediation: Fetch a single-use ticket from `/ws-ticket` and connect with `?ticket=`. Then set the gateway `rejectQueryToken` to true. Confirm the running Caddy has the redaction block.
- Prerequisites: gateway ticket endpoint (exists in source)
- Complexity: M
- Evidence: ```const url = `${this.opts.url}?token=${encodeURIComponent(token)}`;```
- **Remediation status:** PARTIAL — WsClient (web only, via runtime.tsx ticketUrl) POSTs /ws-ticket with bearer and dials ?ticket=; falls back to ?token= on any failure, backs off 10min if 404/non-JSON. Edge does not route /ws-ticket yet and WS_ALLOW_QUERY_TOKEN stays true; desktop/mobile unchanged: see handoff/W6-to-infra.md. Untested.

### GO-04 — WS tickets not enabled in prod; access JWT travels in the /ws query string (and /presence, /turn-credentials always accept ?token=)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: ws-gateway auth
- Location: `services/ws-gateway/internal/server/handle_wsticket.go:97-130` (`authenticateWS`), `services/ws-gateway/internal/server/presence_http.go:11-18` (`extractToken`), `services/ws-gateway/internal/wsticket/config.go:67` (`AllowQueryToken: true` default)
- Explanation: The ticket mechanism is implemented but `WS_TICKET_KEYS` is not set in the running container (env names checked), so `POST /ws-ticket` answers 404 and clients use `/ws?token=<JWT>`. `AllowQueryToken` defaults to true. Independently of that flag, `extractToken` used by `/presence`, `/presence/query` and `/turn-credentials` falls back to `?token=` unconditionally.
- Root cause: Feature shipped dark; no enable step.
- Impact: Short-lived access JWTs appear in URLs: reverse-proxy/WAF/Coraza logs, browser history of non-WS calls, error logs. Caddyfile.internal redacts `token` in the Caddy log, but that only helps if the running Caddy container loaded it (not verified) and does not cover other hops.
- Verification: `docker inspect task-board-prod-ws-gateway-1 --format '{{range .Config.Env}}{{println .}}{{end}}' | cut -d= -f1 | grep WS_` returns only BROADCAST_GROUP_ID, GATEWAY_INTERNAL_TOKEN, MAX_CONNECTIONS, MAX_CONNS_PER_USER; `grep WS_TICKET .env.prod docker-compose.prod.yml` empty.
- Remediation: Provision `WS_TICKET_KEYS`, roll out clients, then set `WS_ALLOW_QUERY_TOKEN=false`. Make `extractToken` Authorization-header-only for HTTP routes.
- Prerequisites: client rollout
- Complexity: M
- Evidence: ```return strings.TrimSpace(r.URL.Query().Get("token"))   // presence_http.go extractToken fallback```
- **Remediation status:** MITIGATED — /presence and /turn-credentials no longer accept ?token=; /ws query token controllable via WS_ALLOW_QUERY_TOKEN; tickets NOT enabled in prod config. Uncompiled ticket code reviewed line by line.

### GO-06 — ws-gateway presence query is not tenant-scoped
- Severity: P3 | Status: Confirmed | Platform: backend | Component: ws-gateway /presence/query
- Location: `services/ws-gateway/internal/server/presence_http.go:36-75` (`handlePresenceQuery`), `services/ws-gateway/internal/store/presence.go:310-349` (`OnlineAmong`)
- Explanation: The handler authenticates, then calls `OnlineAmong(ctx, body.UserIDs)` with caller-supplied IDs; `claims.OrgID` is used only in a log line. `OnlineAmong` checks `presenceKey(uid)`, which is keyed by user ID only.
- Root cause: Presence keyed by user, no org membership check on the query.
- Impact: Any authenticated user of any org can learn whether any user UUID is currently online (up to 500 per call). Requires knowing the UUID; low sensitivity but a cross-tenant information leak. (Cross-org meetings are a legitimate reason users might share IDs, which is why this is not higher.)
- Verification: read both functions.
- Remediation: Intersect requested IDs with users sharing an org with the caller (or filter by `IsOnlineInOrg`-style org presence keys).
- Prerequisites: none
- Complexity: S
- Evidence: ```online, err := s.store.OnlineAmong(r.Context(), body.UserIDs)   // claims.OrgID unused```
- **Remediation status:** RESOLVED-SRC — Same fix as SEC-A-10: presence query scoped to caller org.

### PY-14 — Webhook stores the full Razorpay payload (payer PII) in `credit_purchases.gateway_last_event`, overwritten on every delivery including replays
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc razorpay_webhook (latent)
- Location: `services/billing-svc/app/routes/razorpay_webhook.py:122-125`
- Explanation: `json.dumps(payload)` of the whole event (Razorpay payment entities include payer email/contact and instrument detail) is written in clear text, before any status check, so even no-op duplicates rewrite it. No retention/encryption (other services encrypt columns via `crypto.cryptor`).
- Remediation: store only event id/type/payment id/status/amount; or encrypt; keep first event. Prerequisites none. Complexity: S.
- Verification: reading. Evidence: ```text("UPDATE credit_purchases SET gateway_last_event = :ev WHERE id = :id"), {"ev": json.dumps(payload), ...}```
- **Remediation status:** RESOLVED-SRC — Webhook stores a redacted event (id/type/payment id/status/amount) in gateway_last_event instead of the full payload, and no longer overwrites it on replays of a final row.

### PY-18 — Idempotency-Key replay does not verify the request matches the stored purchase
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc routes/purchases.py
- Location: `services/billing-svc/app/routes/purchases.py:88-97, 142-150`
- Explanation: A second `POST /purchases` with the same key but different `credits` returns the original purchase (no 409/422). A client bug or key reuse could cause the user to pay a different amount than the quote displayed to them.
- Remediation: store a request hash with the key and reject mismatches (as task-svc already does with its canonical-body hash, `tasks_write.py:40-46`). Complexity: S. Prerequisites none.
- Verification: reading. Evidence: ```existing = await _existing_by_key(db, principal.org_id, key)  ... return _row_to_response(row)``` with no comparison to `body.credits`.
- **Remediation status:** RESOLVED-SRC — Idempotency-Key replay now compares the request to the stored purchase and answers 409 on mismatch instead of returning an unrelated purchase.

### RS-13 — CORS accepts `Origin: null` / `file://` / `app://` with `Allow-Credentials: true` in production (legacy parity)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: sticky-svc, integrations-svc, telemetry-svc
- Location: `rust-services/sticky-svc/src/middleware.rs:316-335` (`allowed_origin`), `:340`; `integrations-svc/src/middleware.rs:361`; `telemetry-svc/src/http_layer.rs:438,451`
- Explanation: `origin == "null" || starts_with("app://") || starts_with("file://")` is accepted in all environments and credentials are allowed. Rust code reads only `Authorization: Bearer` (no cookie auth: `verify_bearer` in `crates/bliss-auth/src/authenticate.rs:89-100`), so a cross-origin page still needs a stolen bearer token; the Python legacy has the same policy (`services/sticky-svc/app/main.py:114-117`). This is for the Electron/file shells.
- Impact: low; sandboxed iframes (`null` origin) can make credentialed cross-origin reads, but with bearer-only auth there is no ambient credential to abuse. Listed for the web/desktop auditors' CORS inventory.
- Verification: read the three middleware files.
- Remediation: drop `Allow-Credentials` for the services that do not use cookies; restrict `null` to explicit desktop builds.
- Prerequisites: confirm no cookie-auth path exists in the gateway (Caddy)
- Complexity: S
- Evidence: ```if origin == web_origin || origin == "null" || origin.starts_with("app://") || origin.starts_with("file://") { return true; }```
- **Remediation status:** NEEDS-DECISION — Packaged desktop renderer sends Origin: null (apps/desktop, Go cors_desktop.go SEC-B-10), so unconditional rejection would break it. Added CORS_ALLOW_DESKTOP_ORIGINS (default true = unchanged; false rejects null/file:///app:// everywhere) in sticky/integrations/telemetry via bliss-config. Owner: set false if no desktop clients.

### RS-14 — Latent secret exposure via `#[derive(Debug)]` on credential-bearing config structs
- Severity: P3 | Status: Potential | Platform: backend | Component: email-worker, integrations-svc
- Location: `rust-services/email-worker/src/config.rs:15` (`#[derive(Clone, Debug)] Settings` with `smtp_password: String` at `:42`); `rust-services/integrations-svc/src/creds.rs:20-26,29-36` (`ServerCreds`, `AppCredentials` with client secrets, `derive(Debug)`)
- Explanation: unlike `SecurityConfig`, `SecretUrl`, `Dek`, `BlindIndexKey` which have redacting `Debug` impls, these derive it. I found no current `{:?}`/`?settings`/`?creds` logging of them (grep of tracing macros in non-test code), so nothing leaks today.
- Impact: a future `tracing::info!(?settings)` or error `{:?}` would write the SMTP password / OAuth client secrets into container logs.
- Verification: `grep -nE '\?(creds|cfg|config|settings)\b' non-test code` → no hits.
- Remediation: wrap secrets in a redacting newtype (the workspace already depends on `zeroize`).
- Prerequisites: none
- Complexity: S
- Evidence: ```#[derive(Clone, Debug)] pub struct Settings { ... pub smtp_password: String, ...```

---
- **Remediation status:** RESOLVED-SRC — Hand-written redacting/opaque Debug for email-worker Settings, integrations ServerCreds/AppCredentials/Config, telemetry Config and bliss-redis RedisConfig (url redacted), each with a test. Not done: source-only auth-svc/other Settings structs still derive Debug.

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

### SEC-A-07 — Shared Redis password and non-atomic rate-limit INCR/EXPIRE (self-healing but racy)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: auth-svc rate limiter
- Location: `services/auth-svc/app/rate_limit.py:222-236` (symbol: `_check`)
- Explanation: `INCR` then `EXPIRE` is two round trips; a crash between them leaves a key without TTL. The code re-arms when `ttl < 0` on a later call, so impact is bounded. Redis is a single instance shared with the authz-version store, so a Redis outage degrades limiting to the in-process fallback (per-pod).
- Root cause: No Lua/`SET NX EX` atomic pattern.
- Impact: Minor: brief over-limit or lockout window; no bypass found.
- Verification: Read lines.
- Remediation: Use a single `INCR` with `EXPIRE ... NX` (Redis 7) in a pipeline/Lua.
- Prerequisites: none
- Complexity: S
- Evidence: ```count = await self._redis.incr(key)
if count == 1:
    await self._redis.expire(key, window)```
- **Remediation status:** RESOLVED-SRC — Rate limiter increments and sets the TTL atomically in one Lua script (no INCR/EXPIRE gap); fail-open/closed semantics kept; fake Redis in tests now evals the script.

### SEC-A-08 — Hardcoded personal support recipient address in source; `/auth/support` has no dedicated rate limit
- Severity: P3 | Status: Confirmed | Platform: backend | Component: auth-svc routes/support.py
- Location: `services/auth-svc/app/routes/support.py:27-52` (symbol: `SUPPORT_RECIPIENT`, `submit_support_request`)
- Explanation: The recipient is a named individual's mailbox hardcoded in code (not configurable); the route is authenticated (`get_principal`) but not in `_SENSITIVE_LIMITS`, so only the global default limit applies. Each call enqueues an outbox event that becomes an email.
- Root cause: Config not externalised; no per-user limit.
- Impact: PII/ops coupling (changing recipient needs a deploy); an authenticated member can spam the support mailbox (limited by default limit and body size).
- Verification: grep of `rate_limit.py` for `/auth/support` shows no entry.
- Remediation: Move to settings; add a per-user limit (e.g. 5/hour).
- Prerequisites: none
- Complexity: S
- Evidence: ```SUPPORT_RECIPIENT = "<individual mailbox, redacted>"  # support.py:29```
- **Remediation status:** RESOLVED-SRC — Python auth-svc: hard-coded address removed; SUPPORT_REQUEST_RECIPIENT required (503 + log when unset); per-user limit 5/h added next to the existing per-IP 3/min. Compose must pass the env (handoff W3-to-W1). Rust copies handled by W5.

### SEC-A-09 — ws-gateway still accepts the access JWT in the `?token=` query string; the ticket flow is uncompiled source
- Severity: P3 | Status: Confirmed (code) / deployment state per compose | Platform: backend | Component: ws-gateway
- Location: `services/ws-gateway/internal/server/server.go:60-70` (rejectQueryToken zero value = legacy allowed), `internal/server/presence_http.go:10-17` (`extractToken`), `internal/wsticket/*`, `contracts/ws-ticket/*`
- Explanation: The design in `contracts/ws-ticket` (30 s single-use sealed tickets in Redis) is source-only and, per project state, never compiled or deployed. Prod still uses `/ws?token=<JWT>`, and `rejectQueryToken` defaults to false, so a 300 s bearer lands in proxy/access logs and browser history. `/presence/query` also accepts `?token=`.
- Root cause: Migration to tickets not finished.
- Impact: Short-lived bearer leakage in URL logs (TTL 300 s limits the window). Compile status of the ticket code is unknown, so any claim that SEC-01 is mitigated is unverified.
- Verification: Read `server.go:60-70`, `presence_http.go:10-17`; no build performed (not permitted).
- Remediation: Finish and compile ticket flow, then set `rejectQueryToken=true`; scrub `token` from Caddy/nginx access logs meanwhile.
- Prerequisites: Build host, client change.
- Complexity: M
- Evidence: ```// rejectQueryToken is the zero value (false = legacy ?token= allowed) so```
- **Remediation status:** MITIGATED — ?token= now env-controlled (WS_ALLOW_QUERY_TOKEN, default true) with flip-over plan documented; header-only on /presence and /turn-credentials; ticket flow re-read statically. Tickets not enabled; needs Caddy /ws-ticket route + client rollout.

### SEC-A-10 — `/presence/query` is an org-membership/online oracle for any user id supplied
- Severity: P3 | Status: Potential | Platform: backend | Component: ws-gateway presence
- Location: `services/ws-gateway/internal/server/presence_http.go:59-90` (symbol: `handlePresenceQuery`)
- Explanation: The handler verifies the bearer and caps the request at 500 ids, then queries presence for the caller's `claims.OrgID` (log line references org). Whether ids are filtered to the caller's org depends on the presence store key; I read the handler header but did not fully trace the store keying, so cross-org leakage is not confirmed.
- Root cause: n/a (unverified).
- Impact: If presence is keyed per org, none. If global, user-id enumeration of online state.
- Verification: Partial read only.
- Remediation: Confirm presence keys are `org:{id}:user:{id}`; add a unit test with a foreign-org id.
- Prerequisites: none
- Complexity: S
- Evidence: ```claims, err := s.verifier.VerifyFor(r.Context(), extractToken(r), r.Method)```
- **Remediation status:** RESOLVED-SRC — /presence/query now checks membership in the caller's org set (OnlineAmongInOrg); ids outside the org report offline. Tests added, UNTESTED.

### SEC-A-11 — Super-admin helper scripts use default compose + `.env` and can touch prod credentials
- Severity: P3 | Status: Confirmed | Platform: ops | Component: `scripts/reset_super_admin.py` (root `reset_super_admin.py` is a 9-line wrapper), `verify_super_admin_password.py`
- Location: `reset_super_admin.py:1-9`, `scripts/reset_super_admin.py`, `verify_super_admin_password.py` (symbol: `main`)
- Explanation: Both run `docker compose exec/up` with the default compose file and read `.env` (not `.env.prod`); run on this host (prod) they resolve to whatever project is in cwd. The verify script handles a plaintext password in process/argv-adjacent paths. No auth beyond host shell access.
- Root cause: Operational scripts with no environment guard.
- Impact: Operator error (resetting the wrong stack) or password exposure in shell history/process list. Not remotely exploitable.
- Verification: Read the scripts; `mint_access_token` refuses `super_admin` unless `allow_super_admin=True` (verified OK).
- Remediation: Require explicit `--compose-file`/`--env-file`, read password via prompt/stdin only, log an audit entry.
- Prerequisites: none
- Complexity: S
- Evidence: ```# wrapper: delegates to scripts/reset_super_admin.py```
- **Remediation status:** PARTIAL — scripts/reset_super_admin.py refuses on a production-looking host without --confirm-prod plus explicit --compose-file/--env-file and host-name confirmation; syslog audit line; tests added, not run. Root verify_super_admin_password.py is not W2-owned (handoff).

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

### SEC-B-09 — WebSocket authenticates with the access JWT in the URL query by default; the ticket mechanism is disabled in prod and not routed by Caddy
- Severity: P3 | Status: Confirmed | Platform: backend/infra | Component: ws-gateway, Caddy
- Location: `services/ws-gateway/internal/wsticket/config.go:67` (`AllowQueryToken: true`), `services/ws-gateway/internal/server/handle_wsticket.go:112-122,97-109`; `infra/caddy/Caddyfile.internal` (matcher `@ws path /ws /ws/*` only)
- Explanation: Prod has no `WS_TICKET_KEYS` (ws-gateway env names checked), so `/ws-ticket` answers 404 and every browser connects with `?token=<JWT>`. Caddy has no route for `/ws-ticket` anyway (the SPA fallthrough would answer). Caddy redacts the `token` query in its own logs, but the shared nginx-proxy at 192.168.30.2 sits in front for the app domain and is outside this repo, so whether it logs full URIs is unknown. Access TTL is 300 s (limits the window).
- Impact: Short-lived bearer tokens may be written to proxy access logs/monitoring; a log reader can replay them for up to 5 minutes. Origin checks do not defend this (token is the credential).
- Verification: grep config defaults; `docker inspect task-board-prod-ws-gateway-1` env names (WS_MAX_*, WS_BROADCAST_GROUP_ID only).
- Remediation: Finish the SEC-01 rollout (generate WS_TICKET_KEYS, add `/ws-ticket` to Caddy `@ws`-style route, client change, then `WS_ALLOW_QUERY_TOKEN=false`); confirm shared nginx-proxy log format excludes query strings for /ws.
- Prerequisites: client release.
- Complexity: M
- Evidence: ```AllowQueryToken:  true,```
- **Remediation status:** MITIGATED — Same change as SEC-A-09: query-token acceptance gated, ticket path fixed and documented; remains enabled by default until tickets are rolled out by a human (default true per brief).

### SEC-B-10 — Credentialed CORS is allowed for the opaque `null` origin and any `file://`/`app://` origin in production on every service
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc, task-svc, integrations-svc, telemetry-svc, sticky-svc, auth-svc, ws-gateway, notification-svc CORS
- Location: `services/messaging-svc/internal/api/api.go:234-241`; `services/task-svc/app/main.py:92-103`; `services/ws-gateway/internal/server/origin.go:15,38-41`
- Explanation: `^(file://.*|app://.*|null)$` is accepted in all environments with `Access-Control-Allow-Credentials: true` (comment: "browser sends the auth cookie cross-origin"). Any attacker page can obtain an `Origin: null` context (sandboxed iframe, data: URL) and the API will reflect it with credentials allowed. Exploitability today is limited because: API auth is a Bearer header (not ambient), and the refresh cookie is `SameSite=lax` (COOKIE_SAMESITE=lax in .env.prod) so the browser will not send it on a cross-site sub-request. The control therefore rests entirely on SameSite and on keeping tokens out of reach.
- Impact: Defence-in-depth gap: if cookie SameSite is ever set to `none` (the .env example mentions it for cross-site deployments) or any cookie-authenticated state-changing endpoint exists, any website can drive it. `file://.*` also matches arbitrary local HTML files.
- Verification: Read each CORS config.
- Remediation: Drop `null`/`file://` from the browser-facing CORS (desktop can use a fixed `app://bliss` origin only, exact match), or disable credentials for those origins and rely on Bearer.
- Prerequisites: desktop client origin audit.
- Complexity: S
- Evidence: ```desktopRe := regexp.MustCompile(`^(file://.*|app://.*|null)$`)```
- **Remediation status:** NEEDS-DECISION — Desktop renderer genuinely uses null/file:// with credentials, so not removed. Added CORS_ALLOW_DESKTOP_ORIGINS (default true) gate in ws-gateway, messaging-svc, notification-svc; other services not W4-owned. Recommend false once desktop uses a custom origin.

### SEC-B-11 — ws-gateway `/presence/query` returns online status for arbitrary user IDs without org scoping
- Severity: P3 | Status: Confirmed | Platform: backend | Component: ws-gateway
- Location: `services/ws-gateway/internal/server/presence_http.go:64-81`; `services/ws-gateway/internal/store/presence.go:72,310-329`
- Explanation: The handler verifies the JWT but then passes the caller-supplied `userIds` straight to `OnlineAmong`, which reads `presence:u:<userId>` keys. Keys are per-user (no org in the key), and `claims.OrgID` is not applied to the query (it is only logged on error).
- Impact: Cross-tenant presence oracle: any authenticated user can learn whether any known user UUID (from any org) is currently online (up to 500 per call). Requires knowing the UUIDs (not guessable but they appear in shared channels, invites, etc.).
- Verification: Read both functions; no org filter or membership check between handler and store.
- Remediation: Intersect the requested IDs with the caller's org (cache of org member IDs) or key presence by `orgID:userID`.
- Prerequisites: none.
- Complexity: S
- Evidence: ```online, err := s.store.OnlineAmong(r.Context(), body.UserIDs)```
- **Remediation status:** RESOLVED-SRC — Same fix as SEC-A-10: presence query scoped to caller org.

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

### SEC-B-14 — Secrets passed on container command lines; coturn peer-deny list incomplete
- Severity: P3 | Status: Confirmed | Platform: infra | Component: redis, coturn, livekit
- Location: `docker-compose.prod.yml:647-650` (`--requirepass ${REDIS_PASSWORD}`), `:380-381` (`--static-auth-secret=${TURN_SECRET...}`), `:383-386` (denied peers), `:663` (healthcheck `redis-cli -a "$$REDIS_PASSWORD"`), `infra/livekit/livekit.yaml` (`prometheus.port 7882`, host network)
- Explanation: Redis and coturn secrets are in the process argv and in `docker inspect` Config.Cmd (visible to every member of the `docker` group and via /proc inside the host-network coturn). coturn `--denied-peer-ip` omits 0.0.0.0/8, 100.64.0.0/10, 169.254.0.0/16 and all IPv6 private/loopback ranges, so TURN relays can be pointed at link-local/metadata-style addresses and IPv6 loopback services on the host (coturn runs with `network_mode: host`).
- Impact: Credential disclosure to local/docker-group users; TURN-relay based SSRF/lateral reachability to host-local IPv6/link-local services. Limited because credentials are HMAC-gated.
- Verification: Read compose; `docker inspect` would show the same (not run to avoid printing secrets).
- Remediation: Use `--requirepass` via config file mount / `REDIS_PASSWORD` + `requirepass` in conf; coturn secret via config file; add `--denied-peer-ip` for 0.0.0.0-0.255.255.255, 100.64.0.0-100.127.255.255, 169.254.0.0-169.254.255.255, and IPv6 ::1, fc00::/7, fe80::/10 (or `--no-multicast-peers` + explicit allow).
- Prerequisites: none.
- Complexity: S
- Evidence: ```--denied-peer-ip=192.168.0.0-192.168.255.255
      --prometheus --prometheus-port=9641```
- **Remediation status:** PARTIAL — coturn --denied-peer-ip extended (0/8, CGNAT, link-local, ::1, ULA, fe80). Secrets still in argv for redis/coturn/kafka-exporter (no env/file option without image changes). IPv6 ranges untested on coturn 4.6.

### SEC-B-15 — Secret files on the host are group/world-readable; the Postgres CA private key sits in the directory mounted into the DB container
- Severity: P3 | Status: Confirmed | Platform: infra | Component: .env, .env.prod, .env.ws-load, infra/postgres/certs
- Location: `.env`, `.env.prod`, `.env.ws-load` (mode 664 owner blisswork:blisswork); `infra/postgres/certs/ca.key` (mode 664); `docker-compose.prod.yml:595` (`./infra/postgres/certs:/etc/postgres/certs:ro`)
- Explanation: `stat` shows 664 on all three env files (readable by every local user) and on `ca.key`. `.env` also holds the compose-interpolation secrets for TURN/LiveKit/Redis (used by prod) mixed with dev placeholder values (DATA_KEK_PROVIDER=dev, VAULT_TOKEN, DOMAIN=communication.rnrtechs.com differing from .env.prod). `ca.key` is mounted into the Postgres container although only `server.crt/server.key/ca.crt` are needed; `server.key` itself is correctly 0600 (uid 70). `keys/ed25519_private.pem` is 0600 uid 10001 in a 0710 dir (good).
- Exposure classification (none printed): .env.prod/.env/.env.ws-load are untracked and gitignored (`git check-ignore` confirmed), never in git history (`git log --all -- .env .env.prod` empty), excluded from Docker contexts (`.dockerignore:61-69`), and no private key/secret literal exists in tracked files (regex scan clean). Tracked `.env.example`, `.env.prod.example`, `services/billing-svc/.env.staging.example` contain only placeholders. Exposure is therefore local-host only (other local users, docker-group members such as `blisswork`, backups of the home directory).
- Impact: Any local account (this host has `ubuntu` too) can read all production secrets and mint a DB server cert.
- Verification: `stat -c '%a %U %n' .env .env.prod .env.ws-load keys/*.pem infra/postgres/certs/*`; `git ls-files | grep -E '(^|/)\.env'` -> only examples.
- Remediation: `chmod 600` env files and `ca.key`; keep the CA key off the host (or in a separate dir not mounted); mount only the three needed files.
- Prerequisites: none.
- Complexity: S
- Evidence: ```664 blisswork .env.prod```
- **Remediation status:** PARTIAL — Installer tightens .env/.env.prod/.env.ws-load/keys/*.pem/ca.key to 0600 (dry-run default) and warns about the CA key; compose mount of the cert dir is not W2-owned (handoff) and ca.key must be moved off the host by a human.

### SEC-B-16 — No rate limiting at the edge, and several public routes bypass the WAF
- Severity: P3 | Status: Confirmed | Platform: infra | Component: infra/caddy/Caddyfile.internal, coraza config
- Location: `infra/caddy/Caddyfile.internal:125-160` (routes before `coraza_waf`: /ws, /livekit, /downloads, attachment/media), `infra/caddy/Dockerfile:20-21` (only the coraza module is compiled in), `infra/caddy/coraza/coraza.conf:11-21`
- Explanation: Caddy is built with only coraza-caddy; there is no rate-limit module and no `limit_req` in nginx. All flood control is in-application (slowapi/Redis, Go limiter) and, per SEC-B-04, keyed on an address that is wrong for the app domain. `/ws`, `/livekit/*` (LiveKit Twirp admin API reachable with a valid API-key JWT), `/downloads`, `/api/messaging/api/v1/attachments`, `/media/*`, `/recordings/*` are routed before the WAF by design. Positive: Coraza is `SecRuleEngine On`, CRS PL1, 13 MB body limit, request body 1 MB cap on the AEIV webhook route.
- Impact: Volumetric or connection-level abuse of unauthenticated endpoints (login, captcha, `/ext/*`, `/.well-known/jwks.json`) is limited only by app limiters; the LiveKit signalling path gets no inspection.
- Verification: grep `rate_limit|limit_req` in infra/caddy and infra/nginx -> none; Caddyfile route order read.
- Remediation: Add a rate-limit plugin (caddy-ratelimit) or fail2ban on Caddy logs keyed on the real client IP; restrict `/livekit/twirp` at the proxy (the app needs only the websocket `/rtc`).
- Prerequisites: SEC-B-04 first.
- Complexity: M
- Evidence: ```@livekit path /livekit /livekit/*
		handle @livekit {
			uri strip_prefix /livekit
			reverse_proxy host.docker.internal:7880```
- **Remediation status:** PARTIAL — Done: /ws-ticket routed to ws-gateway; LiveKit Twirp block prepared but commented (messaging-svc derives its API URL from public LIVEKIT_URL unless LIVEKIT_API_URL is set; enable order in file). Not done: edge rate limiting (no module in the Caddy build), WAF-bypass routes.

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

### SEC-B-19 — Chat attachments are not malware-scanned and accept any file type (ClamAV is wired only to external-mail attachments)
- Severity: P3 | Status: Confirmed | Platform: backend | Component: messaging-svc uploadAttachment
- Location: `services/messaging-svc/internal/api/attachments.go:92-135` vs `internal/extmail/service/attachments.go:130-146` (fail-closed ClamAV only for extmail)
- Explanation: Chat uploads are size-capped (MEDIA_MAX_BYTES 100 MiB + 64 KiB framing), per-org daily quota checked, authorization checked before reading bytes, content type sniffed from bytes, filename sanitized, stored content-addressed with validated key (no path traversal), and served with an allowlist of inline types, `nosniff`, sandbox CSP, `Content-Disposition: attachment` for everything else. No antivirus scan is applied, and the executable-extension deny list used for external mail (`scan/policy.go`) is not applied to chat uploads. The extmail path is fail-closed (`scan_unavailable` refuses). The deployed ClamAV container is only on the `extmail-scan` network.
- Impact: Malware can be distributed through chat; on recipients' machines it is the client OS defense that matters. Not a server compromise.
- Verification: grep `clamav|Scan(` in messaging-svc -> only extmail packages.
- Remediation: Optionally scan on commit via the existing `scan.ClamAV` client or add the executable deny/warn list.
- Prerequisites: ClamAV network attachment.
- Complexity: M
- Evidence: ```mime := media.Sniff(head, declared, filename)``` (no scan call between sniff and WriteStream)
- **Remediation status:** PARTIAL — Added executable/dangerous-type denylist (415) with env extras/opt-out; size cap already enforced (MEDIA_MAX_BYTES). No ClamAV client exists in messaging-svc: malware scan needs owner design (clamd network attach + client).

### TEN-03 — billing-svc has no RLS on any table (confirms prior claim; no exploit found)
- Severity: P3 | Status: Confirmed (absence of RLS), no exploitable handler | Platform: backend | Component: billing-svc
- Location: `services/billing-svc/migrations/*.sql` (no `ROW LEVEL SECURITY` anywhere); handlers `services/billing-svc/app/routes/*.py`
- Explanation: `billing_accounts`, `credit_ledger`, `credit_purchases`, `org_billing_state`, `org_membership_billing`, `org_low_balance_alert_state`, `billing_renewal_runs`, `membership_renewal_runs`, `support_donations` (org_id/user_id bearing) are unprotected by RLS, so isolation depends entirely on each `WHERE org_id = :org`. I enumerated every route and found every one scoped (see Verified-OK). The risk is regression: one future query without the org predicate leaks across orgs with no second wall.
- Root cause: RLS rolled out to other services but not billing.
- Impact: none today; defense-in-depth gap.
- Verification: `grep -rn "ROW LEVEL" services/billing-svc/migrations` returns nothing; route-by-route trace under Verified-OK.
- Remediation: add `apply_org_isolation`-style policies for org_id tables and set `app.org_id` per request transaction in `session()` like task-svc; add a CI check mirroring `scripts/check-migrations.mjs`.
- Prerequisites: none
- Complexity: M
- Evidence:
```
grep -rn "ROW LEVEL" services/billing-svc/migrations  -> (no output)
```
- **Remediation status:** NEEDS-DECISION — billing-svc RLS: no exploit; adding RLS needs per-request org GUC plumbing in every billing path + bypass for pollers/webhooks (same as DB-11 owner decision). Options: full FORCE RLS rollout (M-L), RLS only on credit_ledger/purchases, or keep + lint test. Nothing changed.

### TEN-04 — GET /api/v1/billing/ledger `before` cursor subquery is not org-scoped
- Severity: P3 | Status: Confirmed | Platform: backend | Component: billing-svc
- Location: `services/billing-svc/app/routes/balance.py:34-36` (symbol: `list_ledger`)
- Explanation: `clause = "AND created_at < (SELECT created_at FROM credit_ledger WHERE id = :before)"` looks the cursor row up by id only. With another org's ledger id the caller's page is filtered by a foreign timestamp (a 1-bit-per-query ordering oracle, only useful if a foreign ledger UUID is known); a non-UUID value probably yields a DB error 500 (id column is uuid; not verified).
- Root cause: cursor subquery omits `AND org_id = :org`.
- Impact: negligible information disclosure (relative timestamp of a foreign ledger row), requires a foreign UUIDv7.
- Verification: read the clause; the outer query is `WHERE org_id = :org`, the subquery is not.
- Remediation: add `AND org_id = :org` to the subquery and validate `before` as UUID (404/422).
- Prerequisites: authenticated user; foreign ledger id.
- Complexity: S
- Evidence:
```
clause = "AND created_at < (SELECT created_at FROM credit_ledger WHERE id = :before)"
```
- **Remediation status:** RESOLVED-SRC — Ledger `before` cursor subquery now scoped AND org_id = :org; integration test added (not run).

### TEN-05 — RLS bypass is a plain custom GUC any statement on the app role can set; app roles own their tables
- Severity: P3 | Status: Confirmed (design weakness; no request path reaches it) | Platform: backend/infra | Component: messaging-svc, task-svc, auth-svc, integrations, telemetry, sticky RLS policies
- Location: `services/messaging-svc/migrations/0007_rls.sql:84,88` and `0026_org_isolation.sql` (`apply_org_isolation`), `services/task-svc/migrations/003_rls.sql`, `009_org_isolation.sql`; `infra/postgres/init/02-create-roles.sh`
- Explanation: every policy is `org_id = app.org_id OR current_setting('app.bypass_rls', true) = 'on'`. `app.bypass_rls` is an unprivileged custom GUC; `SET app.bypass_rls='on'` (or `set_config`) by the owning role disables isolation for the session/transaction. Roles are NOSUPERUSER/NOBYPASSRLS (good) and FORCE RLS stops the owner bypassing by default, but the owner role can also `ALTER TABLE ... DISABLE ROW LEVEL SECURITY`/`DROP POLICY`. So RLS only helps against missing predicates, not against SQL injection or a compromised service.
- Root cause: bypass keyed on a user-settable GUC rather than a role/`SECURITY DEFINER` function or separate bypass role.
- Impact: none exploitable found. I traced all `set_config('app.bypass_rls','on')` call sites: messaging-svc `withBypass`/`setBypassGUC`/`beginBypassGUC` (store.go:275,479,504) are used by Kafka consumers, the outbox, SFU/LiveKit webhooks, sweepers, and internal X-Internal-Token endpoints, plus request paths that do their own check first (`RedeemInvite` calls.go:1053, call transcript read/write after `callHostOrgFor*`, ext-mail OAuth callback after state consume, attachments reap); task-svc `set_bypass_rls` only in consumer.py, outbox.py, deadlines.py, schedule_worker.py, org_purge.py. No request-controlled value selects bypass. The only value ever set from request data is `app.org_id` (JWT claim, bound parameter). I did not find string-built SQL fed by request input in task-svc/billing-svc (dynamic clauses are fixed server fragments; `packages.py:118` builds the SET list from a fixed key set).
- Verification: grep of all bypass call sites, reading each request-path one; `grep` for f-string SQL in task-svc/billing-svc.
- Remediation: gate bypass via a dedicated role (`SET ROLE`/separate worker DSN with BYPASSRLS) or a SECURITY DEFINER check; REVOKE ALTER TABLE from the runtime role by using a separate migration-owner role.
- Prerequisites: SQL injection or code execution in a service.
- Complexity: L
- Evidence:
```
OR current_setting('app.bypass_rls', true) = 'on'   -- 0007_rls.sql:84
```
- **Remediation status:** NEEDS-DECISION — Bypass GUC is a plain custom GUC settable by any statement on the app role (roles own tables). Verified-safe hardening needs role split (owner vs app role, NO FORCE-bypass via GUC -> SECURITY DEFINER helper or signed bypass) = infra/DB design; not done. Options: split owner/app roles; wrap bypass in

### SEC-A-12 — Documentation drift: docs/comments state per-service secret isolation and WS ticket as shipped
- Severity: INFO | Status: Confirmed | Platform: docs | Component: docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, project memory
- Location: `docker-compose.prod.yml:108-122`, `services/ws-gateway/internal/server/server.go:60-70`
- Explanation: Older plan text describes per-service internal-secret files; the compose file says that was reversed. WS ticket docs describe a mitigation that is source-only.
- Root cause: Docs not updated after the revert.
- Impact: Misleading assurance for reviewers.
- Verification: compare compose comment vs plan.
- Remediation: Update docs to current state.
- Prerequisites: none
- Complexity: S
- Evidence: ```See the dated addendum in docs/AUTH_AUTHZ_REMEDIATION_PLAN.md, Phase 2```

---
- **Remediation status:** RESOLVED-SRC — Docs corrected: AUTH_AUTHZ_REMEDIATION_PLAN status block + addendum (isolation reverted 2026-09-03, allowlist compose now source-only/untested/not deployed), WEBSOCKET_ARCHITECTURE s1.10 (tickets disabled everywhere), KEY-ROTATION, SECURITY; verified against compose/ws-gateway/client/Caddy.

### SEC-B-20 — Hygiene and documentation drift items
- Severity: INFO | Status: Confirmed | Platform: repo | Component: misc
- Location: `services/messaging-svc/internal/extmail/syncer/worker.go.bak2` (tracked backup file in a production Go package); `infra/caddy/Caddyfile`, `Caddyfile.waf`, `Caddyfile.internal.proposed` (three inert edge configs next to the live `Caddyfile.internal`); `services/shared/crypto/crypto.py:117-122` docstring vs auth-svc config (see SEC-B-06); `docker-compose.prod.yml` header says "no per-service ... NOT"; observability stack declared in compose but not running; `.env.prod` `REQUIRE_EMAIL_VERIFICATION=false` and `EMAIL_PROVIDER=Hostinger Email` (display string) in production (auth investigator should assess); `.env` DOMAIN (communication.rnrtechs.com) differs from `.env.prod` DOMAIN (app.blissworknetwork.com) and is what compose interpolation (coturn realm, caddy ACME_EMAIL) uses.
- Impact: Operator confusion; wrong config could be mounted on rollback.
- Remediation: Delete .bak2; mark inert Caddyfiles clearly or move to docs/.
- **Remediation status:** PARTIAL — Docs/pointers done (DEPLOYMENT s11, OPERATIONS). Tracked worker.go.bak2 and inert Caddyfile/Caddyfile.waf/.proposed need non-docs owners (handoff W8-to-owners #8); .env DOMAIN item is host config.

### SEC-B-21 — Desktop installers served from /downloads include unsigned test builds
- Severity: INFO | Status: Confirmed | Platform: infra/desktop | Component: nginx /downloads
- Location: `/home/ubuntu/BlissWork/downloads` (mounted at `docker-compose.prod.yml` nginx volume, `infra/nginx/default.conf:/downloads/`) contains `BlissWork-mac-arm64-unsigned-test.zip`, `BlissWork-mac-x64-unsigned-test.zip`, exe/deb/AppImage; served with `Content-Disposition: attachment`, `nosniff`.
- Explanation: Serving unsigned binaries from the production download path trains users to bypass OS warnings; update manifests (`latest*.yml`) integrity depends solely on TLS. Out of my scope to assess the updater (desktop investigator).
- Remediation: Remove unsigned artefacts from the public path; sign/notarize.

---
- **Remediation status:** PARTIAL — publish-macos-testing-builds.sh now refuses without ALLOW_UNSIGNED_TEST_PUBLISH=1. Existing unsigned files must be removed by hand and nginx/site configs are other owners' (handoff).

### TEN-06 — Documentation drift: migration 0035 claims threads/thread_members have no RLS (they do); prior claim (b) partly refuted
- Severity: INFO | Status: Confirmed | Platform: backend | Component: messaging-svc migrations
- Location: `services/messaging-svc/migrations/0035_task_discussions.sql:29-31` vs `0007_rls.sql:41-56`
- Explanation: 0035 says "No RLS policy, matching threads/thread_members (0003_threads_inbox.sql)". But `0007_rls.sql` lists `'threads'` and `'thread_members'` in `org_tables` and ENABLEs+FORCEs RLS with the `org_isolation` policy on them (both have org_id). So only `task_discussions` (org_id column) truly lacks RLS in messaging; its handlers (`OpenTaskDiscussion`, `BulkTaskDiscussions`, `SendTaskDiscussionMessage`, store/task_discussions.go) gate by conversation membership (`OpenConversation` -> `requireSameOrgUser`) or `requireChannelMember` and `WHERE td.org_id = $1`, and the bulk query JOINs `conversation_members`/`channel_members` on the caller. `task_id` is opaque (not validated against task-svc) so a caller can tag their own DM/channel with any task id, but that only affects rows the caller already belongs to.
- Remediation: add `SELECT apply_org_isolation('task_discussions');` in a new migration; fix the 0035 comment.
- Complexity: S
- Evidence:
```
-- 0035: "No RLS policy, matching threads/thread_members"   -- 0007: 'threads', 'thread_members' in org_tables[]
```
- **Remediation status:** RESOLVED-SRC — Applied 0035 comment cannot be edited; migration 0053 header (W4) already states threads/thread_members have RLS since 0007 and enables RLS on task_discussions. Verified 0053 safe (all access via withOrg/begin_org or bypass). Docs correction handed to W8.

### TEN-07 — billing-svc /webhooks/razorpay reachable through the public edge; stale docstring
- Severity: INFO | Status: Confirmed | Platform: infra/backend | Component: caddy + billing-svc
- Location: `services/billing-svc/app/routes/razorpay_webhook.py:80`; `infra/caddy/Caddyfile.internal` (`handle_path /api/billing/*`, no rule for `webhooks/razorpay`)
- Explanation: In the deployed tree the mounted Caddyfile has no block for the direct Razorpay receiver (the Prod-Sid version had a comment "must never be public"; the current one has none, `grep -c webhooks/razorpay` = 0 in all three Caddyfiles). Docstring cites a non-existent `config.razorpay_direct_webhook_enabled` ("OFF by default"). Safe today because `verify_webhook_signature` returns False when `RAZORPAY_WEBHOOK_SECRET` is empty (razorpay.py:229) and `.env.prod` has no RAZORPAY_* names; it becomes live the moment a secret is set.
- Remediation: block `*/webhooks/razorpay` at the edge or add the feature flag the docstring describes.
- Complexity: S
- **Remediation status:** RESOLVED-SRC — Docstring is accurate: config.razorpay_direct_webhook_enabled now exists (default false, route 404s) and W1's Caddyfile.internal now 404s */webhooks/razorpay. No W9 change needed beyond verification.


## Verified-OK controls (checked and found correct)

#### Auth/authz security (A)

- JWT verification pins `algorithms=["EdDSA"]`, checks issuer, requires exp/iat/sub: `services/auth-svc/app/security/auth_dep.py` (`verify_bearer`).
- Token minting refuses `super_admin` unless explicitly allowed; kid rotation publishes current + previous key: `services/auth-svc/app/security/keys.py`.
- Refresh tokens are opaque, SHA-256 hashed, rotated in families with reuse detection and a 30 s replay grace: `services/auth-svc/app/service.py` (`rotate_refresh_token`).
- RLS: ENABLE + FORCE with `org_isolation` on app.org_id GUC set transaction-locally (`set_org_guc`); per-service non-superuser roles: `migrations/0003_rls.sql`, `0013_org_isolation.sql`, `0032_invite_batches.sql:25-26`, `infra/postgres/init/02-create-roles.sh`.
- Org owner check re-read from DB under lock for delete/cancel: `routes/org_lifecycle.py:136-155,272`; denied attempts audited (`_audit_denied`).
- Org delete uses 7-day grace, owner notices, cancel path and crypto-shred of `org_keys`.
- authz-version guard fails closed (503) for admin/non-GET when Redis is down: `services/shared/authz_version`, Go `authzver`.
- Internal token checks are constant-time and fail-closed: `services/shared/internal_auth`, `internalauth`, `crates/bliss-internal-auth`; Caddy blocks `/internal*`, introspection and direct Razorpay matchers at the edge (`infra/caddy/Caddyfile.internal` ~170-185).
- Per-identity lockout (8 failures / 15 min) with shared password across memberships; MFA TOTP replay counter and SHA-256 backup codes (`mfa_service.py`, `mfa_totp.py`).
- Origin enforcement (`enforce_origin`) on state-changing routes; security headers and body-size limit in `middleware.py`.
- Production safety assertions at startup: `config.py` `_enforce_prod_safety`.
- Contract vector `contracts/ws-ticket/vector.json` uses a documented known-answer test key only (harmless unless reused).

#### Infrastructure & application security (B)

- Container runtime: all 15 app services + doc-converter run non-root (uid 10001/`app`), `cap_drop: ALL`, `read_only: true`, not privileged (live `docker inspect`; `docker-compose.prod.yml:173-178`). No `privileged`, `cap_add`, `docker.sock` mount, or host PID in prod compose except cadvisor (SEC-B-13).
- Network exposure: only Caddy 80/443 (+192.168.30.200:8088) and Postgres (SEC-B-02) are published; Prometheus/Alertmanager/Grafana/pushgateway bind 127.0.0.1 (`docker-compose.prod.yml:1454,1482,1594,1636`); Kafka/Redis/ClamAV/doc-converter unpublished. doc-converter sits on `internal: true` network `converter` (`:1665-1669`) with only messaging-svc attached.
- Dockerfiles: all service Dockerfiles (Go/Python/Node/Rust) set `USER`, digest-pin base images and have HEALTHCHECKs (except ws-gateway rust); `.dockerignore:61-69` excludes `.env*`, `keys/`, `*.pem`, cert keys; rust `.dockerignore` allowlist style.
- Secrets in git: none (regex scan of tracked files for private keys, AWS/Google/Slack/GitHub/Razorpay token formats clean; tracked `.env*.example` placeholders only; `.gitignore:38-43` covers .env, .env.prod, .env.ws-load, keys/*.pem; git history for .env/.env.prod empty). `keys/ed25519_private.pem` 0600 uid 10001 in 0710 dir; `infra/postgres/certs/server.key` 0600 uid 70.
- Postgres TLS: server cert, `ssl_min_protocol_version=TLSv1.2`, app DB URLs use `sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt` with per-service least-privilege roles; startup validators in auth-svc refuse dev defaults/superuser/`sslmode!=verify-full` in production (`services/auth-svc/app/config.py:286-313`). CA valid to 2036, server cert to 2028.
- Edge: Coraza WAF engine On with CRS (PL1), 13 MB body limit, WS/jwks exceptions narrow (`infra/caddy/coraza/coraza.conf:11-21`, `rules/99-tuning.conf`); HSTS, `X-Content-Type-Options`, `X-Frame-Options: DENY`, `Referrer-Policy`, `-Server` on all site blocks; SPA CSP is strict (`script-src 'self'`, `object-src 'none'`, `frame-ancestors 'none'`) (`Caddyfile.internal:~300`); `*/metrics`, `*/openapi.json`, `*/docs`, `*/internal/*`, and `*/webhooks/razorpay` return 404 publicly; Caddy log filter redacts `token` query (`:55-65`). nginx: `autoindex off`, `alias` used with trailing-slash prefix (no traversal), downloads forced to attachment.
- Attachment handling: authorize-before-read, MaxBytesReader, streaming multipart (no memory buffering), byte-sniffing with closed inline allowlist, filename sanitizer, content-addressed validated keys (`internal/blob/fs.go` `ErrBadKey`), HMAC-signed download URLs with kind/org/user binding and re-authorization per hit (`internal/media/sign.go`, `api/attachments_media.go`). Extmail attachments: fail-closed ClamAV, executable-extension/double-extension deny list.
- SSRF: extmail IMAP/SMTP dial path uses `netguard` (port allowlist 143/993/465/587, reserved ranges incl. NAT64/6to4/Teredo, resolve-once-then-dial-IP so no DNS rebinding; `EXTMAIL_ALLOW_PRIVATE_HOSTS` refused in production, `internal/config/config.go:527`). integrations-svc providers call fixed hosts only (slack.com, graph.microsoft.com, gmail.googleapis.com, token endpoints from config); geocode/maps hard-code provider hosts and take validated numeric lat/lng; converter URL is fixed config on an isolated network. No link-preview fetcher exists.
- Webhooks: AEIV webhook uses key-id selection, HMAC over `t.` + raw bytes, constant-time compare, +-300 s tolerance, unique event-id dedup, 401 stores nothing, Caddy 1 MB body cap (`services/auth-svc/app/billing/signing.py`, `routes/aeiv_webhook.py`); LiveKit webhook verifies HS256 JWT with pinned algorithm, issuer, body SHA-256 constant-time (`messaging-svc/internal/livekit/egress.go:460-486`) and has a per-IP budget; Razorpay receiver is 404 at the edge and flag-gated, HMAC over raw body.
- Command injection / deserialization: no `shell=True`, `os.system`, `pickle.load`, `yaml.load`, `eval` in services (only doc-converter's `subprocess.Popen` with argv list, own process group, no shell); admin CSV export neutralizes formula prefixes (`auth-svc/app/admin/routes.py:1618-1622`). Crypto primitives: AES-GCM with AAD=org_id, Argon2id, HMAC-SHA256, `secrets`/CSPRNG for captcha, HMAC-SHA1 only where coturn mandates it (`turn.go:5`); internal token comparison via shared constant-time helpers (`internal_auth`, `internalauth`).
- XSS: no `dangerouslySetInnerHTML`/`innerHTML`/`document.write` in packages/app, packages/ui, apps/web, apps/desktop sources (matches are comments); chat renders as text segments (`packages/app/src/lib/chatFormat.ts:50`, `features/CallChat.tsx:192`). Desktop Electron: `contextIsolation: true`, `nodeIntegration: false`, `sandbox: true`, external URL allowlist, window-open/navigation guards (`apps/desktop/src/main/harden.ts`, `shared/external-url.ts`).
- GraphQL (graph-gw): persisted operations only in prod, introspection refused in production at config load, depth limit, masked errors, CORS off (`services/graph-gw/src/server.ts`, `config.ts:78`).
- WebSocket: Origin validated with exact match before upgrade and before auth, JWT verified before `Accept`; `/turn-credentials`, `/presence` require JWT; TURN credentials are HMAC time-limited (`ws-gateway/internal/server/handlews.go`, `turn.go:46`).
- Backups scripts: AES-256-CBC with PBKDF2 and `-pass env:` (key never in argv), Ed25519-signed manifests, signing key generated umask 077 (`scripts/backup-db.sh`, `scripts/backup-keygen.sh`). Jenkins registry login uses `--password-stdin`.
- Dependencies: Cargo.lock present (385 crates, all crates.io registry, `deny.toml` present), go.sum present for every module with third-party deps, npm lockfile v3 with integrity, Python versions exactly pinned, `patches/` contains two benign-looking patch-package diffs (zod comment text; eslint-plugin-react), `.npmrc` empty (no registry/auth config).

#### Tenant isolation (handler-level) (L)

billing-svc (deployed tree 3d28c0ce; all org/user ids come from the Ed25519-verified JWT via `Principal`, auth.py:68-120, with authz-version guard; none from path/body):
- GET /api/v1/billing/balance (balance.py:19) `ledger.get_balance(db, principal.org_id)`; GET /ledger (balance.py:28) `WHERE org_id = :org` (cursor caveat TEN-04); GET /balance/reconcile (balance.py:62) `OrgAdminDep` + principal.org_id.
- GET /packages, /packages/{id}, /pricing: global catalog, auth required, no tenant data. POST/PATCH /packages and PUT /pricing/{key}: `PlatformOperatorDep` backed by `platform_operators` table (platform_authz.py), not a JWT role; key whitelist `_KNOWN_KEYS`.
- POST /purchases/quote, POST /purchases, GET /purchases/{id}, POST /purchases/{id}/retry, POST /purchases/{id}/confirm: `OrgAdminDep`; every lookup via `_fetch_purchase_for_org(db, id, principal.org_id)` (purchase_queries.py:51), idempotency keyed `(org, key)`; confirm verifies Razorpay signature against the server-stored order id and re-fetches the payment from Razorpay before settling.
- Donation routes (present in 3d28c0ce): POST/GET /donations and GET /donations/{id} all `WHERE ... user_id = :user_id AND org_id = :org_id`, cursor subquery also scoped (donation_queries.py:62-79).
- /internal/v1/billing/* (internal.py, internal_donations.py): `internal_token_matches` constant-time, fail-closed on empty secret; edge Caddy returns 404 for `*/internal/*` (Caddyfile.internal:156-157). Org ids in these come from auth-svc (trusted).
- Razorpay webhook: HMAC over raw bytes, empty secret -> reject; then order->purchase via attempts table + row lock.
messaging-svc:
- JWT claims -> `claims.OrgID/UserID` used for every /api/v1 handler (verifier middleware api.go:346+). Every store method runs inside `withOrg`/`setOrgGUC`/`withCaller` (GUC bound as parameter to set_config) and additionally filters `org_id` explicitly (defense in depth).
- Threads: `GetThread` (JOIN thread_members tm.user_id=caller AND t.org_id=org; threads.go:285-289), `ListThreadMessages` (thread_members check, :362), `IgnoreThread` (org + sender/recipient check, :213-222), `ReplyToThread` (threads WHERE org_id, then `conversationMembers` requires caller == user_low/high; attachments.go:120-135).
- Conversations/messages: DeleteMessageForAll author-only; HideMessage/SetReaction/SetMessageStar JOIN conversation_members/channel_members on caller; ForwardSource requires low/high membership or `requireChannelMember` (forward_link.go:185+).
- Channels: `requireChannelMember` / `requireChannelManager` (channels.go:742, channels_roles.go:105) with `classifyChannelOrgLookup` org check; all of ChannelMessages, receipts, roster, kick, role set, block, pin, delete, clear call them. `JoinChannel` only for unlocked channels in caller org and honours blocks. `AddChannelMembers` (public) requires manager; members must belong to org (`verifyMembersInOrg`). (Internal variant: see TEN-01.)
- Task discussions: see TEN-06.
- Attachments/media: `AuthorizeAttachmentReads`, `GetAttachmentForDownload` re-check `requireScopeMember` per object on every hit (attachments.go:367-491); signed token binds attachment/org/user/kind/exp and the handler checks `id == grant.AttachmentID && grant.Kind` (attachments_media.go:100-106); upload authorizes scope before reading the body; commit only by uploader; preview uses same path (media_preview.go). Recording download re-authorizes via `RecordingForPlayback` (subject to TEN-02). Mail: `requireMailReader` (mail_deliveries owner), ext mail all `owner_user_id = $userID` (extmail_read.go, extmail_accounts.go, extmail_outgoing.go), org DEK per org.
- Calls: `AddParticipant` requires hosting org + caller present + invitee same org (+channel membership for channel calls) (calls.go:488-560); cross-org guests only via hashed single/multi-use invite token (`RedeemInvite`, constant-time compare, bypass used only after token validated, joiner org stamped as their own); `AuthorizeCallAccess` gates token mint (calls.go:1888).
- /internal/* messaging endpoints: `internalauth.Matches` fail-closed (internal_delivery.go:27-30), Caddy 404s `*/internal/*`; ext-mail OAuth callback uses single-use state + browser session hash.
task-svc:
- `PrincipalDep` from verified JWT; every handler calls `set_org_context(db, principal.org_id)` first; tables tasks/task_assignees/projects/task_comments/task_channels/task_schedules/project_channels/idempotency_keys/org_keys/user_projection have FORCE RLS (003_rls.sql, 009 + apply_org_isolation calls in 011/012/016/018/019, 006 for availability_hidden).
- GET /tasks/{id}/detail: `ta.assignee_id = :me AND ta.task_id = :tid AND ta.org_id = :org` (tasks_read.py:161+). Comments list/create/replies: `_require_access` = sender or assignee, 404 otherwise (tasks_comments.py:35-52); reply parent must be top-level comment of the same task. Task analytics: sender or assignee only. Channel analytics: caller must be channel member via messaging internal check. Project analytics / GET /projects*: `_AUTHORIZED_PROJECT` (creator or party). Workspace overview: non-admins limited to tasks they are party to and own workload row; org_admin from verified claims sees org-wide (org-bounded).
- Assignee add/withdraw/reassign/review/acknowledge/complete/ignore/leave: participant/sender checks (participants.py:41-55,213+; reassign.py `sender != me` -> 403; reviews.py sender-only; transitions use `me`). Schedules: `s.sender_id = :sender` on get/patch/delete. Export: scope SQL fixed to sender/assignee = me. complete_project / link channel: creator or org_admin (`_can_complete`).
- `/internal/tasks/by-title` and `/internal/tasks/attribution`: internal token, org-bound `set_org_context`, edge 404 on `/internal/`.
- Task-svc has no attachment endpoints and no generic GET /tasks/{id} or PATCH/DELETE task for users.
RLS-wide:
- DB roles are NOSUPERUSER, no BYPASSRLS (infra/postgres/init/02-create-roles.sh; 0020 migration comment), policies are ENABLE+FORCE and fail closed when `app.org_id` is unset.
- Cross-tenant verdict: I could not construct a request by an org-A user that reads or mutates org-B data in billing-svc, messaging-svc or task-svc. Every org id used in SQL originates from the JWT; foreign object ids (purchase, thread, message, channel, attachment, call, task, project, comment, mail, donation) return 403/404 via org-scoped predicates and RLS.

## Not examined / Blocked

#### Auth/authz security (A)

- Live Redis key inspection (`authrl:*`) to confirm the XFF chain: denied by the permission classifier; not retried.
- Real nginx-proxy (shared, outside repo) configuration: not available.
- No compile/run of ws-ticket, Rust auth-svc, or any tests (builds prohibited).
- Not read line-by-line in full: `admin/routes.py` super-admin flows, SSO/OAuth in integrations-svc (provider flows are mock-only per project notes), graph-gw token handling (does not verify the token itself, downstream does), and billing Razorpay webhook signature code beyond route-level check.
- Exhaustive per-route IDOR tracing was done for auth-svc, task-svc and messaging internals by pattern; no concrete IDOR confirmed, but not every handler body was read.
- Database and prod secrets were not read.

#### Infrastructure & application security (B)

- Live host firewall state (iptables DOCKER-USER, ufw after.rules, ufw status): root required; SEC-B-02 and the real exposure of 5432/7880/9641 cannot be confirmed.
- Contents of `/var/backups/blisswork`, root crontab and root's systemd timers (permission denied): SEC-B-01 rests on absence of unit files/cron.d and directory mtime.
- The shared nginx-proxy at 192.168.30.2 (TLS, HSTS, XFF handling, access-log format): outside the repo and this host; affects SEC-B-04 and SEC-B-09.
- Whether `AEIV_EVENT_SECRETS` is set in `.env.prod`: a grep that would print the line was denied by the permission classifier and was not retried; billing webhook operability therefore Not verified.
- Package provenance of `@stackline/deepmerge` (no network lookup performed); Alpine 3.20 EOL date taken from the published release schedule, not re-verified online.
- Rust service sources were only checked at manifest/Dockerfile/route level (integrations-svc route list, Cargo.lock sources); no deep review of Rust handlers, rust ws-gateway, or Rust auth. Python/Go services other than ws-gateway, messaging-svc attachment/webhook/extmail paths, graph-gw, integrations-svc providers, doc-converter and the CORS/CSV spots were not audited line-by-line (backend investigators cover them).
- Mobile app (apps/mobile) and desktop auto-update signature verification, Electron fuses, CSP of desktop (only harden.ts reviewed); web app beyond XSS-sink grep.
- Observability configs (alertmanager receivers, grafana provisioning, loki/tempo auth) and infra/nats region configs and TLS were not reviewed; the stack is not running on this host.
- `scripts/` beyond backup-db/backup-keygen/restore references (purge-orgs.sh, gc-attachments.sh, migrate-blobs-to-s3.sh etc.) were pattern-scanned only (no `curl|sh`, `chmod 777`, argv passwords found).
- Runtime TLS posture (cipher suites, certificate chain on 443) was not probed; no network scanning performed.

#### Tenant isolation (handler-level) (L)

- Dynamic verification (no requests sent, no DB queries; read-only static review only). TEN-01/TEN-02 are code traces, not reproduced.
- auth-svc handlers and its bypass uses (login/MFA pre-org flows), and the Rust-deployed services' handlers (sticky-svc, telemetry-svc, integrations-svc, email-worker, doc-converter): only their migrations' RLS coverage was checked; the in-tree Python sticky/integrations code is not what runs.
- ws-gateway, notification-svc, graph-gw authorization (separate scopes).
- messaging-svc `hydrate`/`markDelivered` internal endpoints trust ids from ws-gateway by design; not traced beyond token gating.
- schedule_worker/ChannelMemberJoined consumer in task-svc (deferred allocation) were not traced for the TEN-01 pattern; `allocation=SCHEDULED/RECURRING` stores `project_id` and presumably syncs at fire time — likely the same hole.
- Whether any real Postgres role has been granted extra attributes (BYPASSRLS/superuser) beyond the init scripts was not checked (no DB access).
- Did not exhaustively grep every Go query for string concatenation; spot-checked (`call_transcript.go` table/column names are fixed literals).
