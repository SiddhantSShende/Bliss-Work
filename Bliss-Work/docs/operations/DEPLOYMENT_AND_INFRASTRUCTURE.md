# Deployment and infrastructure — overview and map

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/DOCKER_CONTAINER_OPTIMIZATION_REPORT.md` | [Docker & Container Optimization Report](#merged-record-docker--container-optimization-report) | `5a015998e260ec3f` |


**Purpose.** One place that says *what is deployed how*: which thing ships through which path, what must be true before, how to verify it, and how to undo it.
The step-by-step procedures live in the focused runbooks linked from each row; this document does not repeat them.
**Scope.** Production host, backend + web app, marketing website, desktop and mobile clients, and the one-time/host-level provisioning they depend on.
**Last verified:** 2026-11-04 against `Makefile` (help text and variables), `.github/workflows/*`, `docker-compose.prod.yml`, `Bliss-Website/scripts`, and the runbooks named below.
Commands below are quoted from those sources; **none of the commands quoted here was executed** (the read-only checks recorded in §5.1 are the only production contact). Live deployment state is **not asserted** except in §5.1, which records one dated, read-only check of the production host (2026-11-05) — re-run it (§5) before relying on it.

## 1. Four different things ship four different ways

| Surface | What it is | Entry point (verified) | Logic lives in | Detailed runbook |
|---|---|---|---|---|
| **Backend + web app** | The compose stack on the production VPS: edge (Caddy), nginx serving the built web bundle, 8 Python + 5 Go services (`delivery-svc` runs from the ws-gateway image; counted from the Dockerfile bases and `docker-compose.prod.yml`, 2026-11-05), Node `graph-gw`, Kafka, Redis, Postgres, LiveKit/coturn, observability | `make prod-deploy` (run on the host, or by `deploy-prod.yml` over SSH) | the **Makefile** (`prod-guard`, `prod-fetch`, `prod-health`, `prod-smoke`, `prod-rollback`, `prod-prune`); the workflow only carries the SSH key | [`../DEPLOY.md`](../DEPLOY.md) |
| **Web app only** | The React bundle, built by the one-shot `web-builder` and served by nginx | `make web-release` (confirms first), or as part of `prod-deploy` | Makefile + `web-builder` in compose | [`../DEPLOY.md`](../DEPLOY.md) |
| **Marketing website** (`Bliss-Website`) | Static Vite site served by Caddy from a bind-mounted `dist/` | `bash Bliss-Website/scripts/deploy-site.sh` (workflow `deploy-site.yml` SSHes in and runs it) | that script (build into a staging dir, **rsync into `dist/`** — an in-place build would 404 the live site and break the bind mount) | `../../../Bliss-Website/README.md` |
| **Desktop app** | Electron installers + the electron-updater feed on the VPS `downloads/` dir | `make desktop-release-local` (manual, builds in the pinned image, confirms, publishes) or `make desktop-release` (dispatches `release.yml`) | Makefile, `scripts/publish-desktop.sh`, `scripts/verify-published-desktop.sh` | [`../DESKTOP_RELEASE.md`](../DESKTOP_RELEASE.md) (Windows/Linux); [`../macos/`](../macos/) (macOS) |
| **Mobile app** | React Native (Android/iOS) | `apps/mobile`: `./build-apk.sh` (debug APK), EAS profiles in `eas.json` | the app directory | [`../../apps/mobile/README.md`](../../apps/mobile/README.md) |
| **Infrastructure / host** | Postgres roles + TLS, JWKS keys, Kafka topics, WAF, host firewall, systemd timers, backups | one-time scripts under `scripts/` and `infra/`; no single entry point | scripts, `infra/`, compose | [`../OPERATIONS.md`](../OPERATIONS.md), [`../BACKUPS.md`](../BACKUPS.md), [`../../infra/systemd/README.md`](../../infra/systemd/README.md) |

Important separations: a **desktop** release never touches the backend; **`prod-deploy`** never publishes installers; the **marketing site** and the **web app** are different builds served by different containers.
The web app and the marketing site both build into a `dist/` that is bind-mounted read-only into the live Caddy/nginx — **never run a plain `npm run build` in `apps/web` or `Bliss-Website` to "check" something**; build with `--outDir` to a scratch directory.

## 2. Backend + web deploy

**Prerequisites (enforced by `make prod-deploy` unless overridden):** on branch `Prod-Sid` with a **clean tree** (`DEPLOY_ALLOW_DIRTY=1` skips this — "never in CI"); both env files present — compose is always invoked with
`--env-file .env --env-file .env.prod` (Makefile `PROD_COMPOSE`; do not run the prod compose file with `.env` alone); `docker` needs `sudo` on the host; an image tag (`IMAGE_TAG`, default `git rev-parse --short HEAD`, or the one in `.deploy/last-good`).
**What it does (Makefile help):** guard → lock → `git fetch` + fast-forward-only → build images (or pull, with `REGISTRY=<host>` + `NAMESPACE`) → roll the core services → rebuild and publish the web bundle → wait for health
(`HEALTH_TIMEOUT`, default **60 s**, which is also the hard ceiling: `HEALTH_TIMEOUT_MAX := 60` in the `Makefile`; the earlier 420 s figure is out of date) → smoke test (HTTPS + real browser) → save `.deploy/last-good` → prune old image tags (`KEEP_IMAGE_TAGS`, default **2** = 1 current + 1 previous; see *Image retention* in `docs/deployment/jenkins-release-pipeline.md`).
**Verification:** `make prod-health` (polls the core services), `make prod-smoke`, `make prod-ps`; confirming the *actually deployed* tag is described in `DEPLOY.md` ("Confirming what's actually deployed").
**Rollback:** automatic on **any** failure (resets to the previous known-good version); manual `make prod-rollback` redeploys `.deploy/last-good` without touching git state; `IMAGE_TAG=<tag>` redeploys a specific release (`DEPLOY.md`, "Manual deploy and rollback").
**First deploy of a service that owns a new database:** the Postgres init SQL only runs on an empty volume, so create the database and role first (`scripts/create-<service>-db.sh`) and run `scripts/preflight-db-roles.sh`; otherwise the service crash-loops and the 420 s gate rolls the deploy back
(incident record: [`../DEPLOY.md`](../DEPLOY.md), *Troubleshooting → Incident record*).
**Core service lists** (Makefile `DEPLOY_CORE_SERVICES` / `DEPLOY_CORE_HEALTH_SERVICES`): the data tier, LiveKit/coturn, and every application service; ws-gateway and graph-gw are in the health list.
**Jenkins:** a `Jenkinsfile` exists for registry-mode builds (`REGISTRY`); `scripts/check-jenkins-images.mjs` guards its image list.

## 3. Desktop release

Manual, Makefile-driven, and **built from the working tree** (anything uncommitted ships). Sanctioned sequence (from the Makefile help and `DESKTOP_RELEASE.md`):
`make desktop-build-local` (build Linux + Windows in the pinned image and run **every** release check — artifacts, all 8 fuses, packaged renderer — **without publishing**) → `make desktop-release-local` (confirms, then publishes) →
`make desktop-verify-published` (read-only: public feed serves an intact release; `DESKTOP_VERSION=x.y.z`). `make desktop-check` re-runs the checks on an existing build. **`make desktop-build` uses host tooling and must never be used for a release.**
Publishing order matters for the update feed: installers → checksums → **manifests (`latest*.yml`) last** (`DESKTOP_RELEASE.md` §E). The updater also performs a second-source integrity check against a mirrored manifest (`DEPLOY.md`, "The second-source integrity check").
The known-good baseline (0.3.27) and the 0.3.26 black-screen regression are recorded in `DESKTOP_RELEASE.md`; `DEPLOY.md` notes that a locally-packaged `0.1.0` build is not a release.
**macOS:** `make desktop-release-macos` / `-smoketest` / `desktop-publish-macos-testing` build and publish **unsigned testing zips from Linux** (never production). A signed, notarized release needs macOS/CI hardware
(`release-macos.yml`, [macOS Apple Silicon release runbook](../macos/MACOS_RELEASE_DECISION.md#merged-record-macos-apple-silicon-release-runbook)); a Linux cross-built **arm64** package will not launch on Apple silicon.
**Microsoft Store:** not covered by the update feed — `../DESKTOP_RELEASE.md` (section "Merged record: Microsoft Store submission — BlissWork desktop"), workflow `build-msix.yml` (manual dispatch). Signing: `../DESKTOP_RELEASE.md` (section "Merged record: Code-signing & notarization — BlissWork desktop").

## 4. Infrastructure and host provisioning

| Concern | Where documented | Executable artifacts |
|---|---|---|
| Secrets, required prod env, `.env.prod` | `OPERATIONS.md` §1 | `.env.prod.example`; production startup validators refuse unsafe config |
| TLS at the edge, in-transit TLS, WAF (OWASP CRS) | `OPERATIONS.md` §2, §8 | `infra/caddy/{Caddyfile,Caddyfile.waf,Dockerfile}`, `scripts/gen-db-certs.sh`, `scripts/verify-edge-routes.sh` |
| Per-service DB roles, Postgres TLS | `OPERATIONS.md` §3 | `scripts/create-*-db.sh`, `scripts/preflight-db-roles.sh` |
| JWT keypair / JWKS rotation | `OPERATIONS.md` §4, `KEY-ROTATION.md` | `scripts/gen-keys.ts`, `scripts/rewrap-crypto-keys.py` |
| Kafka topics and security, Redis | `OPERATIONS.md` §5–6 | `infra/kafka/create-topics.sh`; Redis capacity: [`../architecture/REDIS_AND_SCALABILITY.md`](../architecture/REDIS_AND_SCALABILITY.md) |
| Host hardening, firewall, Postgres 5432 exposure | `OPERATIONS.md` §7 | `infra/host/{harden-host.sh,db-allowlist.sh,nats-gateway-allowlist.sh}` |
| Backups, PITR, restore tests | `BACKUPS.md`, `../../infra/postgres/PGBACKREST-SETUP.md` | `scripts/{backup-db,backup-offsite,restore-db,restore-test}.sh`, `infra/postgres/pgbackrest.conf`; **WAL archiving is "prepared, not yet active"** per `PGBACKREST-SETUP.md` |
| Scheduled jobs | `../../infra/systemd/README.md` | `infra/systemd/*.{service,timer}` (backup, retention/pruning, org purge, telemetry, restore test, media-disk check, …) |
| Observability and alerting | `OBSERVABILITY-ALERTS.md` | `infra/observability/` (Prometheus rules, Alertmanager, OTel collector, Tempo, Grafana) |
| Cross-region replication | `CROSS-REGION.md` | `docker-compose.crossregion.yml`, `infra/nats/` |
| Call recording | `RECORDING.md` | `docker-compose.recording.yml`, `scripts/render-livekit-recording-config.sh` |
| Scale roadmap (what to shard/add and when) | `../../INFRASTRUCTURE.md` | — |
| Docker data root, host quirks | `DEPLOY.md` ("Host-specific Docker data root") | — |

## 5. Verifying what is actually live (do this before trusting any doc)

`make prod-ps`; the tag in `.deploy/last-good`; `git log -1` on the host; for desktop, `make desktop-verify-published`; for alert delivery, which file the running `alertmanager` container actually mounts (`docker inspect`) and whether the secret exists (§5.1: as of 2026-11-05 it is the dev sink and the secret does not). Do not print `docker compose config` or `.env.prod`: with the real env files they contain secrets. Use `config -q` to validate, as `OPERATIONS.md` §10 does.

### 5.1 Observed production state — 2026-11-05 ~06:30 UTC (the single place this is recorded; other documents point here)

Read-only checks run **on the production host** (`docker inspect`/`ps`, `GET` requests to Prometheus on `127.0.0.1:9091`, Kafka list/describe); nothing was changed and no secret was printed (only the named variables below were read). Static inference is marked as such. Re-run before relying on it: it will drift.

| Fact | Observed |
|---|---|
| Deployed build | `auth-svc`, `messaging-svc`, `ws-gateway`, `telemetry-svc` run images tagged **`99244974`** (commit of 2026-11-03), created 2026-11-03, up 2 days, healthy. `99244974` is an ancestor of `HEAD` (`8e2fe50a`), **8 commits behind**. Other services were not inspected |
| What that commit contains | The WebSocket remediation (migrations `0041`–`0043`, `ws.fanout.parked.v1` in `create-topics.sh`, `outbox-redrive`, signed push, token renewal, replay protocol) and the Phase 5.6 crypto/pool metrics. It does **not** contain the other sessions' in-flight work (telemetry cursor-primary `0013`, owner governance `0026`/`0029`) or the frontend loading/retry rework — those are uncommitted and therefore **not deployed** |
| Runtime proof the WebSocket code is live | Prometheus scrapes `ws_replay_outcomes_total`, `ws_fanout_persist_backlog`, `ws_fanout_parked_recipients_total`, `ws_token_renewals_total`, `messaging_outbox_listener_up`, `messaging_consumer_dead_letters`; topic `ws.fanout.parked.v1` exists; consumer group `ws-gateway-prod` has an active member and lag 0 on the partitions sampled; `WS_BROADCAST_GROUP_ID=ws-gateway-prod`, `WS_MAX_CONNECTIONS=12000`, no `WS_FANOUT_MODE` (broadcast; routed mode off) in the gateway's environment. The migration ledger was **not** queried (the 0042 trigger working and a healthy service are the evidence) |
| Runtime proof Phase 5.6 is live | `dek_cache_hits_total` (5 series) and `db_pool_acquire_duration_seconds_count` are scraped (Gate A, see `PERFORMANCE_REMEDIATION_STATUS.md`) |
| Prometheus | started and last loaded its configuration on **2026-09-29**; only 4 rule files and **32 of the 72 alert rules in the repository were loaded** (79 rules in the repository after Phase 8; see §5.2) (the 40 that are not include every alert added since: `WSGatewayPersistBacklog`, `WSGatewayRecipientsParked`, `WSGatewayParkFailing`, `WSGatewayConsumerPaused`, `ConsumerDeadLettersPending`, and all of `authorization.yml`). Loaded and relevant: `RedisMemoryCritical`, `WSGatewayOutboxWriteErrors`, and `RedisRejectingWrites` with its **defective** connection-count expression (loaded, healthy, inactive). Scrape jobs lack `sticky-relay` and `otel-collector-self` (Gate B not applied). **Needs an authorized reload** |
| Tracing | no `OTEL_*` variable in the running `auth-svc` or `telemetry-svc` environment; no collector span series (Gate C not applied) |
| cAdvisor / postgres-exporter | still `gcr.io/cadvisor/cadvisor:v0.49.1` (Gate D not applied) and `postgres-exporter:v0.16.0` while compose pins `v0.17.1` |
| Token lifetime | `JWT_ACCESS_TTL_SECONDS=300` in the running `auth-svc` and `telemetry-svc` |
| Telemetry retention | the live `.env.prod` and the running `telemetry-svc` carry `TELEMETRY_RAW_RETENTION_DAYS=90` — the **ignored** prefixed name; `RAW_RETENTION_DAYS` is unset, so the effective value is the default 90 |
| **Alertmanager — delivery is NOT working as designed** | The running `alertmanager` container (up 5 weeks) mounts `infra/observability/alertmanager/alertmanager.yml` — the **dev sink**, routing every alert to an in-network webhook on the otel-collector — not `alertmanager.prod.yml` as `docker-compose.prod.yml` specifies; the webhook secret file `/etc/alertmanager/secrets/webhook_url` is **missing or empty inside the container**. The host side *is* provisioned: `.env.prod` sets `ALERTMANAGER_WEBHOOK_URL_FILE` and that host file exists and is non-empty (content not read), so the only missing step is the recreate. Prometheus lists it as its one active Alertmanager and has sent ≈2.3 million notifications with 0 errors, so alerts are accepted — and go to a log sink. Applying the prod config needs the container **recreated** (a plain `reload` will not remount a file) and a test alert to confirm the webhook receives it. Authorized operator action |
| **Not checked** | The database ledger; the web bundle and desktop/mobile builds in users' hands; Windows/macOS client behaviour; staging history |

### 5.2 Phase 8 additions — read-only, 2026-11-05 (full record: `PHASE_8_PRODUCTION_ALERTING_REMEDIATION_REPORT.md`)

| Fact | Observed |
|---|---|
| **The webhook secret is not a URL** | The host file named by `ALERTMANAGER_WEBHOOK_URL_FILE` is a single 35-character line with **no URL scheme** (checked by boolean properties only; the value was never printed). Alertmanager reads `url_file` per notification, so a container recreated today would report *ready* and then fail every delivery. `scripts/preflight-alertmanager-webhook.mjs` now fails on it. The owner must supply a real https webhook URL **before** the Alertmanager recreate |
| Alert count | 79 alert rules in the repository (75 when Phase 8 began, +4 added); 32 loaded; evaluating all 79 against production data raises no error. Three loaded rules are semantically defective (`RedisRejectingWrites`, `OutboxNotDraining`, `ContainerMemoryNearLimit`) and are corrected only in the repository |
| What a reload would fire on day one | `HostDiskFillingUp` (real: root disk 99 %, ~2.7 GB free), `KafkaConsumerLagHigh` (`auth-routing-site-a`, benign — owner decision), `ConsumerDeadLettersPending` (one parked `messaging-svc` row), `AlertmanagerNotificationsFailing` (while the secret is invalid). `authorization.yml` (untracked, another session's) is picked up automatically by the rules glob |
| Prometheus reload mechanism | `--web.enable-lifecycle` is **off**: `POST /-/reload` is refused; reload is `SIGHUP` to the Prometheus process (or a recreate) |
| `DOCKER_ROOT_DIR` | unset in `.env.prod`; Docker Root Dir is `/var/snap/docker/common/var-lib-docker`. The cAdvisor compose default `/var/lib/docker` does not exist here; a recreate without it fails (`invalid spec`) |
| cAdvisor | pinned `v0.60.5` does **not** restore container names on snap Docker; recommendation: defer (Phase 8 §7) |
| postgres-exporter | `v0.17.1` validated against this Postgres 17.10 (bgwriter collector succeeds; `v0.16.0` fails it); pinned by digest in compose; still `v0.16.0` in production |
| Tracing | collector and Tempo are up (5 weeks) and healthy; **no service exports to them** — `OTEL_EXPORTER_OTLP_ENDPOINT` is present in `.env` with an **empty** value (corrected in Phase 9; Phase 8 said "set") and absent from `.env.prod`; the running `auth-svc`, `task-svc`, `messaging-svc` and `ws-gateway` containers all have it unset/empty |
| Disk | root volume 99 % used (191 G of 193 G) — also the reason not to enable tracing (Tempo writes to local disk) or pull further images before cleanup |

### 5.3 Phase 9 additions — read-only, 2026-11-05 (full record: `PHASE_9_PRODUCTION_ALERTING_ACTIVATION_REPORT.md`)

Observed 2026-11-05 ~08:50–09:20 UTC. **Prepared and validated offline only — nothing below was applied to production.**

| Fact | Observed |
|---|---|
| Webhook preflight | `node scripts/preflight-alertmanager-webhook.mjs` still **FAIL** (3 checks: not a URL, not https, no host). Owner has not supplied the real URL. Alertmanager is still the dev sink and is 404-ing every delivery (`alertmanager_notifications_failed_total{integration="webhook"}` rising) |
| cAdvisor sees **no Docker containers** | v0.49.1 on snap Docker (containerd snapshotter) logs `failed to identify the read-write layer ID` for every container and exports only systemd cgroups (61 unnamed zero-limit series + `/`). Hence the 56 false `ContainerMemoryNearLimit` alerts, and hence every `container_*` rule (`ContainerCPUThrottled`, `ContainerMemoryNearLimit`, `ContainerMemoryHighNoLimit`, `ContainerOOMKilled`) cannot see containers. `ContainerTelemetryMissing` (new) reports this |
| Disk | `/` 99 % (191 G of 193 G, 2.9 G free), inodes 19 %. Consumers: `/home/ubuntu` 95 G (39 G are `scratch-*`/`bw-*` trees of many sessions, `.gradle` 12 G, `.vscode-server` 8.4 G), Docker 76 G (containerd/images 42 G, volumes 30 G of which **25 G unused** across 347 volumes, container logs 4.7 G), build cache 22.7 G. Prometheus TSDB is only 3.1 G. Running observability containers were created 2026-09-08, **before** the compose `logging:` cap (10m × 3) existed, so their json logs are uncapped: cAdvisor alone has a 1.7 GB log (one error per container per minute) |
| `KafkaConsumerLagHigh` | `auth-routing-site-a` / `routing.events.v1`, partition 11, 17,436 behind and growing ~2.9k/day, **zero members**. Benign by design on this single-site deployment (`SITE_ENDPOINT_MAP` unset so auth-svc never starts the consumer). Excluded from the two lag alerts in the repository |
| `ConsumerDeadLettersPending` | one parked `task_projector` row, `task.assigned`, `retries_exhausted`, quarantined 2026-10-23: "assignee has no projected email". A genuine unresolved failure (one assignment mail was never sent). Not touched |
| Prometheus config drift | the container holds an old inode of `prometheus.yml`: 19 jobs running, 23 in the file (missing `otel-collector-self`, `billing-svc`, `sticky-svc`, `sticky-relay`). `billing-svc:8010`, `sticky-svc:8008` and `sticky-relay:8010` answer `/metrics` from the prod network; `otel-collector:8888` does **not** (self-metrics are bound to localhost until the collector is recreated) |
| Rule count | 81 alert rules in the repository (79 + 2 added in Phase 9); 32 loaded; `authorization.yml` is 8 of the 81 and none of its service metrics exist in production |
| Tracing | confirmed off: `.env` has the variable present but empty, `.env.prod` lacks it, running services have it unset. `.env.prod.example` no longer ships it enabled (commented out in Phase 9) |

## 6. Known discrepancies and limitations

- **GitHub-hosted automation is unreliable/unverified.** `ci.yml`, `deploy-prod.yml`, `deploy-site.yml`, `release.yml` all trigger on `Prod-Sid`, but a project note (2026-09-11) records them failing instantly with no runner assigned; the Makefile paths above are the dependable ones. Re-verify before relying on a push to deploy.
- **`Bliss-Website/README.md` said pushes to `main` deploy**; the workflow triggers on `Prod-Sid` (corrected in the README).
- **Makefile help** (`Makefile:153` and the comment at `:928`) still describes mobile as "the responsive web app, no native workspace", although `apps/mobile` is `@taskboard/mobile` (React Native/Expo, native `android/` and `ios/` projects tracked, EAS profiles). Wording proposed in `PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md` §5; the Makefile is not changed. No make target or workflow builds mobile, and the `Jenkinsfile` excludes it on purpose.
- **`make demo` is broken**: the target runs `npm run demo`, but the root `demo` script was removed in `3bcc7778`.
- ~~`.env.example` points at `docs/INTEGRATIONS-SETUP.md`~~ — corrected 2026-11-05; it now points at `DEPLOY.md`.
- The `INFRASTRUCTURE.md` "Status: what has actually landed" section is point-in-time (2026-10-08).
- Postgres `5432` is published and gated in `DOCKER-USER` (a `ufw` rule cannot filter a published Docker port) — see `OPERATIONS.md` §7.

## Related documentation

[`../DEPLOY.md`](../DEPLOY.md) · [`../OPERATIONS.md`](../OPERATIONS.md) · [`../DESKTOP_RELEASE.md`](../DESKTOP_RELEASE.md) · [`../BACKUPS.md`](../BACKUPS.md) · [`../KEY-ROTATION.md`](../KEY-ROTATION.md) · [`../OBSERVABILITY-ALERTS.md`](../OBSERVABILITY-ALERTS.md) · [`../CROSS-REGION.md`](../CROSS-REGION.md) · [`../../INFRASTRUCTURE.md`](../../INFRASTRUCTURE.md)


---

## Merged record: Docker & Container Optimization Report

> **Former file:** `docs/DOCKER_CONTAINER_OPTIMIZATION_REPORT.md` (last modified 2026-11-12, SHA-256 `5a015998e260ec3f…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Date: 2026-11-04 · Branch: `Prod-Sid` · Scope: repository files only. **Nothing was deployed, committed, pushed, restarted, pruned or deleted** on the production stack. All runtime tests used scratch containers with `bwopt-*` names or `bw-opt/*` image tags (since removed), on a network-less or isolated setup.

Legend: **[M]** measured on this host · **[P]** projected from a measurement (arithmetic shown) · **[–]** not measured.

---

### 1. Executive summary

The images and Compose files were already in good shape: digest-pinned bases, multi-stage builds, non-root uid 10001, `cap_drop: ALL`, read-only root filesystems, per-service memory/CPU limits that track real usage. The remaining waste was concentrated in a few specific places, and I changed only those.

| # | Finding | Change | Result |
|---|---|---|---|
| 1 | `COPY` followed by `RUN chown -R` stores every binary twice | `COPY --chown` in 4 Go Dockerfiles | messaging-svc 241→129 MB, notification-svc 107→62 MB, sticky-relay 42.5→30.1 MB **[M]** |
| 2 | graph-gw installed every workspace's dependencies (React, exceljs, koffi, …) and then duplicated them with `chown -R` | scoped `npm ci --workspace` + `COPY --chown` | **1.04 GB → 385 MB [M]**, same behaviour under prod flags |
| 3 | **No log rotation anywhere.** 4.6 GB of logs on a 97 %-full disk, one container at 1.8 GB | `json-file` 10 MB × 3 on app + observability services | bounded at 30 MB/container; rotation proven on this Docker **[M]** |
| 4 | Python healthcheck spawns a shell + a Python importing `urllib` every 10 s: ~70–80 % of each Python replica's lifetime CPU | exec-form socket probe, same pass/fail contract | 410 → 191 ms CPU per probe (−60 % net of exec overhead) **[M]**; ≈0.26 core fleet-wide **[P]** |

Not done, and why, is in §13. Headline: `no-new-privileges` **cannot** be enabled on this host (§13.1), and the host disk is at 97 % for reasons that are outside what this task was allowed to touch (§12).

### 2. Container inventory

Sizes are `docker image ls` for the deployed tag `99244974`. Runtime = live prod `docker stats` single snapshot (idle-ish) **[M, n=1]**; limits from `docker-compose.prod.yml`.

| Service | Base image | Size now → after | Runtime | Prod mem (use / limit) | Notes |
|---|---|---|---|---|---|
| auth-svc ×2 | python:3.13-slim | 421 MB | Python/uvicorn | 122 / 512 MiB | venv 178 MB |
| task-svc ×2 | python:3.13-slim | 387 MB | Python | 50 / 512 MiB | |
| integrations-svc ×2 | python:3.13-slim | 383 MB | Python | 26 / 384 MiB | |
| telemetry-svc ×2 | python:3.13-slim | 383 MB | Python | 81 / 384 MiB | |
| sticky-svc ×2 | python:3.13-slim | 382 MB | Python | 86 / 384 MiB | |
| billing-svc ×2 | python:3.13-slim | 337 MB | Python | 20–41 / 384 MiB | |
| email-worker | python:3.13-slim | 287 MB | Python | 33 / 384 MiB | |
| messaging-svc ×2 | alpine:3.20 | 241 → **129 MB** | Go ×4 binaries | 14–19 / 384 MiB | |
| notification-svc ×2 | alpine:3.20 | 107 → **62 MB** | Go ×2 binaries | 7–10 / 384 MiB | |
| sticky-relay | alpine:3.20 | 42.5 → **30 MB** | Go | 8 / 128 MiB | |
| region-bridge | alpine:3.20 | not deployed → 38 MB | Go | – | no deployed baseline |
| ws-gateway | alpine:3.20 | 104 MB | Go ×3 binaries | 16 / 1 GiB | already no chown layer |
| graph-gw ×2 | node:22-alpine | 1.04 GB → **385 MB** | Node (tsx) | 54–60 / 512 MiB | |
| doc-converter | python:3.13-slim + LibreOffice | 816 MB | Python | 14 / 1.25 GiB | see §13 |
| caddy (WAF) | caddy:2.11-alpine + coraza | 161 MB | Go | 76 / 128 MiB (59 %) | |
| nginx (web) | nginx:1.27-alpine + dist | – | nginx | 8 / 128 MiB | |
| postgres | postgres:17-alpine (stock image running) | – | | 381 MiB / 6 GiB | deliberately tuned |
| redis | redis:7.4-alpine | – | | 4 MiB / 3 GiB | AOF on, `maxmemory 2gb noeviction` |
| kafka | apache/kafka:3.9.0 | – | JVM | 831 MiB / 1.5 GiB (54 %) | |
| livekit, coturn | upstream | – | | 50 MiB, 6 MiB | |
| observability ×11 | upstream | – | | 5–151 MiB each | otel, prometheus, loki, tempo, grafana, alertmanager, exporters, cadvisor |

Compose variants found: `docker-compose.yml` (dev), `.prod.yml`, `.billing-staging.yml`, `.crossregion.yml`, `.recording.yml`, `.registry.yml`. Only dev and prod were modified.

### 3. Image sizes before / after

| Image | Before | After | Δ |
|---|---|---|---|
| graph-gw | 1,044,360,353 B | 385,388,824 B | **−628 MiB (−63 %)** |
| messaging-svc | 240,523,421 B | 129,131,865 B | −106 MiB (−46 %) |
| notification-svc | 106,677,382 B | 62,186,036 B | −42 MiB (−42 %) |
| sticky-relay | 42,489,068 B | 30,088,169 B | −11 MiB (−29 %) |
| **Sum of the four deployed** | 1,434 MB | 607 MB | **−787 MiB** |

"Before" is the deployed `99244974` image; its Dockerfile is identical to `HEAD` for these services (`git diff 99244974 HEAD` shows only `apps/web/Dockerfile` differs), so the comparison is like-for-like. Not built or compared: all Python images, ws-gateway, doc-converter, caddy, web (unchanged).

### 4. Memory — before / after

No production container was changed, so there is no production "after". Scratch comparison, same flags as prod (`--read-only --tmpfs /tmp --cap-drop ALL`), no network:

| graph-gw | Old image | New image |
|---|---|---|
| Idle RSS after 10 s | 93.1 MiB | 88.4 MiB (**within noise; not claimed as a win**) |
| PIDs | 44 | 44 |
| First healthy probe | 3.70 s | 3.67 s |
| `/healthz`, `/metrics`, `/graphql` 400 | identical | identical |

Memory limits were **not** lowered anywhere (§13).

### 5. CPU — before / after

**Finding [M]:** for auth-svc-1, task-svc-1 and integrations-svc-1 (uptime 32 h), cgroup CPU was 5,123 / 5,951 / 5,403 s, of which the main process used only 945 / 1,772 / 1,222 s. The remaining **~4,180 s is identical in all three** — a fixed per-replica cost. That matches the healthcheck: 115,000 s ÷ 10 s ≈ 11,500 probes × ~0.36 s. I attribute it to the probe by that arithmetic and by the benchmark below; I did not isolate it with a profiler.

| Probe (against real uvicorn, 60 runs, 0 failures) | CPU / probe |
|---|---|
| no-op `docker exec` (floor) | 43 ms |
| **current** `CMD-SHELL python -c "import urllib.request…"` | **410 ms** |
| **new** `CMD python -I -S -c <socket>` | **191 ms** |

Net of the floor: 367 → 148 ms (−60 %). At a 10 s interval that is 2.2 % of a core per replica; × 12 replicas on the `readyz` probe ≈ **0.26 core [P]**. Not yet observed in prod.

Idle CPU otherwise: in 4 samples ~6 s apart, one Python replica at a time spiked to 11–42 % while the rest sat near 1 % (a periodic job; cadence not measured, source not investigated).

### 6. Build time

graph-gw (new Dockerfile, warm base layers): 28.8 s wall. The four Go builds: 76 / 49 / 27 / 35 s. **No "before" build was run**, so no build-time improvement is claimed. Build disk cost is a real constraint (§12).

### 7. Dockerfile modifications

All paths under `Bliss-Work/`. Risk common to all five: none functional — ownership/permissions verified identical by hash (`ls -ldn` of `/app`, binaries, media volume matched the deployed image).

| File | Previous | New | Reason / measured benefit |
|---|---|---|---|
| `services/messaging-svc/Dockerfile` | `COPY` ×4 binaries, then `RUN chown -R app:app /app` | `adduser … && mkdir -p /app && chown app:app /app`; `COPY --chown=app:app` ×4; trailing chown removed | chown layer was 82.1 MB of duplicate data. −106 MiB **[M]**. Media-volume `chown` untouched; verified writable as uid 10001. |
| `services/notification-svc/Dockerfile` | same pattern | same fix | −42 MiB **[M]** |
| `services/sticky-relay/Dockerfile` | same pattern | same fix | −11 MiB **[M]** |
| `services/region-bridge/Dockerfile` | same pattern | same fix | Same mechanism; not deployed so no baseline |
| `services/graph-gw/Dockerfile` | `npm ci --omit=dev --ignore-scripts` (all workspaces); `RUN chown -R appuser /workspace` after 4 `COPY` | `npm ci … --workspace=@taskboard/graph-gw`; `COPY --chown=appuser:appuser`; `/workspace` created+owned with the user | `node_modules` 309 → 100 MB, 202 → 63 packages; chown layer was 344 MB. −628 MiB **[M]**. Lockfile still authoritative, versions unchanged. |

graph-gw extra risk: a scoped install could drop a dependency that only loads lazily. I tested tracing-enabled and `/graphql` paths specifically. The one failure found (`module-details-from-path`, §12.4) is **identical in the old image**.

### 8. Compose modifications

| File | Previous | New | Reason / benefit / risk |
|---|---|---|---|
| `docker-compose.prod.yml` | no `logging:` anywhere; daemon default `json-file`, no cap | `x-logging` anchor (`json-file`, 10m × 3) applied via `x-svc-defaults` (app services, incl. profile-gated `delivery-svc`) + `doc-converter` + 11 observability services = 24 resolved | Bounds each at 30 MB. Rotation proven on this Docker: ~20 MB of output → 3 files, 2.6 MB **[M]**. No consumer reads raw log files (no promtail/filelog) — grepped. **Risk:** changing `logging:` makes `compose up` recreate that container; app services already recreate every deploy (`IMAGE_TAG`). Observability containers recreate only if someone runs `up` for them (stateless, named volumes kept). |
| `docker-compose.prod.yml` | 6 × `CMD-SHELL python -c "import urllib.request…"` (auth, task, integrations, billing, telemetry, sticky-svc) | exec-form `CMD python -I -S -c <socket GET /readyz, pass only on 200>`; explanatory comment added | −60 % CPU per probe **[M]**. Semantics verified against real uvicorn: ready → 0, 503 → 1, wrong port → 1. Resolved string checked through `compose config` (CRLF literal intact, parses). **Risk:** a probe bug would show as unhealthy and stall `depends_on`; mitigated by the real-uvicorn test. |
| `docker-compose.yml` (dev) | same | same logging scope (12 of 17 services; stateful infra untouched) + same probe for 5 services | Dev stack has a 1.8 GB integrations-svc log on this host. |

Validated with `docker compose --env-file .env [--env-file .env.prod] -f … config -q` (exit 0 for both; output not printed because `config` emits real secrets).

### 9. Dependency reductions

- graph-gw: 139 packages removed from the image (202 → 63), all belonging to `apps/web`, `apps/desktop`, `packages/{app,ui}`: `emoji-picker-react` 41 MB, `lucide-react` 37, `koffi` 28, `exceljs` 23, `livekit-client` 15, `react-dom` 8, among others. Verified by listing the old image, not by import-grepping.
- Python: venv is 178 MB; largest are sqlalchemy 22, grpc 19, uvloop 16, cryptography 16, pillow 14+7, asyncpg 14. All are used by declared requirements. Only `pip` (13 MB) is removable; not done (§13).

### 10. Security

No control was weakened. Improvements: bounded logs remove a disk-exhaustion/availability risk; unchanged: non-root uid 10001, `cap_drop ALL`, read-only rootfs, tmpfs `/tmp`, digest-pinned bases, `--ignore-scripts` on the Node install. graph-gw now ships ~139 fewer packages, which shrinks supply-chain surface. **Not performed:** image vulnerability scan, SBOM, provenance (no scanner was run; none was verified present).

### 11. Tests executed

| Check | Result |
|---|---|
| Build graph-gw + messaging/notification/sticky-relay/region-bridge | all pass |
| graph-gw old vs new under prod flags: startup, `/healthz`, `/metrics`, `/graphql` | identical |
| graph-gw tracing-enabled | **fails identically in old and new** (§12.4) |
| 4 Go images: start under prod flags | reach config validation (not exec/permission errors); media volume writable as uid 10001 |
| Ownership/permission parity, messaging-svc | hash identical to deployed |
| Log rotation on this Docker | pass |
| New probe vs real uvicorn (200 / 503 / refused) | pass |
| `compose config -q` prod + dev | pass |
| `scripts/tests/ci-regressions.test.mjs` | 11/12 pass; 1 fail = migration check, pre-existing (§12.5) |
| `scripts/check-jenkins-images.mjs` | fails; **0 findings mention a service I edited**; pre-existing (§12.6) |

Not run: full-stack E2E, app unit tests (no application code changed), Python/ws-gateway/doc-converter rebuilds, any scan. Prod was unaffected: all 40 prod containers still up (30 healthy, 10 without healthchecks).

### 12. Failed tests and unresolved issues (all pre-existing or environmental)

1. **Host disk 97 % (6.9 GB free at start, ~4.3 GB now).** `docker system df`: build cache 19.8 GB, volumes 30.8 GB (25 GB reclaimable, 356 volumes, 23 active), images 22 GB (11 GB reclaimable). Each Go build cost ≈0.7 GB. I did **not** prune (forbidden). This needs an operator decision and is the largest operational risk found.
2. **4.6 GB of container logs.** Largest: dev integrations-svc 1.8 GB, prod cadvisor 1.6 GB, telemetry-svc (dev) 313 MB, prod postgres 205 MB. The Compose fix only takes effect when each container is recreated; existing files are not truncated.
3. Dev `task-board-sticky-relay-1` is crash-looping (`Restarting (1)`, running an untagged image). Not investigated.
4. graph-gw: `tracing_start_failed … Cannot find module 'module-details-from-path'` when `OTEL_EXPORTER_OTLP_ENDPOINT` is set. The lockfile has no entry for it. Latent: prod runs `tracing_disabled`, so nobody sees it yet. Needs a lockfile fix (out of scope).
5. `services/messaging-svc/migrations`: two files numbered `0034` (`0034_idempotency_state.sql`, `0034_message_stars.sql`), committed. Fails `check-migrations`; may trip a deploy gate.
6. Jenkins `IMAGES` map: `billing-svc` is deployed but never built/pushed by Jenkins; `services/shared/db_pool_metrics`, `kafka_stuck_metrics` and `patches/` aren't in any image's change-detection paths.
7. Per-service `.dockerignore` files (auth, task, … ) are inert: builds use the repo root as context, so only the root `.dockerignore` applies. Left in place.

### 13. Changes intentionally not implemented

1. **`no-new-privileges`** — on this host (snap Docker + AppArmor) it makes *every* container fail at exec, including bare `alpine sh` **[M]**. Enabling it would crash-loop the stack at the next deploy. The repo already warned about this in a comment; now verified host-wide. Re-test before any Docker reinstall.
2. **`pids_limit`** — no peak-PID data; graph-gw alone runs 44–45 PIDs and the stack has had `RLIMIT_NPROC` trouble before. A guessed limit is exactly what the brief prohibits.
3. **Lowering memory limits** — all services run at 2–60 % of limit except caddy (59 % of 128 MiB) and kafka (54 %). No peak data, so no reductions. Postgres (`shared_buffers` 1.5 GB) and Redis (AOF, 2 GB, `noeviction`) are deliberately tuned; left alone.
4. **`logging:` on postgres, redis, kafka, livekit, coturn, caddy, nginx** — would force their recreation on the next `deploy_core` (postgres has a known cert-owner trap on recreate). Use daemon-level `log-opts` instead.
5. **Healthcheck interval 10 s → 30 s with `start_interval`** — would cut probe CPU another ~3× but changes failure-detection latency; operator decision. Recommended follow-up.
6. **Python images**: no safe large win. `__pycache__` is kept deliberately (`PYTHONDONTWRITEBYTECODE=1`, so deleting it just moves compile cost to every start); removing `pip` saves 13 MB (3 %); no distroless Python matches 3.13. `chown -R /app` there is 1.8 MB.
7. **doc-converter (816 MB)** — LibreOffice + metric-compatible fonts are the product; trimming risks rendering fidelity.
8. **Go binaries / ws-gateway** — already `-trimpath -ldflags="-s -w"`, `CGO_ENABLED=0`; merging binaries would change behaviour.
9. Base-image swaps to distroless/scratch — images already use alpine 8 MB; wget is needed by healthchecks.

### 14. Remaining opportunities

Highest value first: (a) free disk (§12.1) and recreate cadvisor/postgres-exporter etc. so rotation applies; (b) daemon-level `log-opts`; (c) healthcheck interval/`start_interval`; (d) add BuildKit cache mounts for `pip`/Go modules (`PIP_NO_CACHE_DIR=1` currently re-downloads on every dependency change — not measured); (e) fix the graph-gw lockfile gap; (f) investigate the 10–40 % periodic CPU bursts across Python replicas; (g) check whether `nginx:1.27-alpine` is still a supported line (not verified); (h) run an image scanner.

### 15. Production deployment readiness

**Ready to deploy via the normal path, with caveats.** Every change is a file edit that takes effect at the next `make prod-deploy`; app containers are recreated by that anyway. Before deploying: resolve §12.5 (duplicate migration `0034`) and confirm free disk (builds need ~1 GB). First post-deploy checks: all six Python services reach `healthy` (new probe), `docker inspect … LogConfig` shows `max-size 10m`, graph-gw `/healthz`. **Rollback:** the seven edited files had no prior uncommitted changes, so `git checkout HEAD -- <file>` restores each exactly.

#### Files changed by this work
`docker-compose.prod.yml`, `docker-compose.yml`, `services/graph-gw/Dockerfile`, `services/messaging-svc/Dockerfile`, `services/notification-svc/Dockerfile`, `services/sticky-relay/Dockerfile`, `services/region-bridge/Dockerfile`, and this report.
