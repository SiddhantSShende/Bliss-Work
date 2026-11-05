# Deployment and infrastructure — overview and map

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
(`HEALTH_TIMEOUT`, default **420 s**) → smoke test (HTTPS + real browser) → save `.deploy/last-good` → prune old image tags (`KEEP_IMAGE_TAGS`, default 3).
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
(`release-macos.yml`, [`../macos/MACOS_ARM64_RELEASE_RUNBOOK.md`](../macos/MACOS_ARM64_RELEASE_RUNBOOK.md)); a Linux cross-built **arm64** package will not launch on Apple silicon.
**Microsoft Store:** not covered by the update feed — `../../apps/desktop/STORE.md`, workflow `build-msix.yml` (manual dispatch). Signing: `../../apps/desktop/SIGNING.md`.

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
