# Deployment and infrastructure — overview and map

> **Consolidated 2026-11-26 and again 2026-12-04.** This document contains the former `docs/DOCKER_CONTAINER_OPTIMIZATION_REPORT.md` as a "Merged record" section at the end (original SHA-256 first 16 hex: `5a015998e260ec3f`), and, since 2026-12-04, the former `docs/deployment/` documents: the five dual-domain documents (cicd, audit, operations, rollback, verification) → [§8](#8-dual-domain-release-appblissworknetworkcom--communicationrnrtechscom); `jenkins-release-pipeline.md` → [§9](#9-jenkins-digest-based-immutable-release-pipeline); `rust-first.md` → [§10](#10-rust-first-deploy-per-service-rustlegacy-fallback). The meeting-participant-reconciliation and Rust messaging-svc deployment plans moved to [`../architecture/meeting-lifecycle.md`](../architecture/meeting-lifecycle.md).

**Purpose.** One place that says *what is deployed how*: which thing ships through which path, what must be true before, how to verify it, and how to undo it.
The step-by-step procedures live in the focused runbooks linked from each row; this document does not repeat them.
**Scope.** Production host, backend + web app, marketing website, desktop and mobile clients, and the one-time/host-level provisioning they depend on.
**Last verified:** §§1–6 on 2026-11-04 (§5.1–5.3 production observations 2026-11-05) against `Makefile` (help text and variables), `.github/workflows/*`, `docker-compose.prod.yml`, `Bliss-Website/scripts`, and the runbooks named below.
Commands below are quoted from those sources; **none of the commands quoted here was executed** (the read-only checks recorded in §5.1 are the only production contact). Live deployment state is **not asserted** except in §5.1–5.3, which record dated, read-only checks of the production host (2026-11-05) — re-run them (§5) before relying on them. §§7–10 were consolidated on 2026-12-04 from source documents dated 2026-11-20 to 2026-11-28 and were **not re-verified against a live system** (what was re-checked in the tree is stated in each section and in *Last verified* at the end).

## 1. Four different things ship four different ways

> The table below was verified 2026-11-04. Which host serves which public domain changed afterwards — read [§7](#7-which-domain-is-served-from-where-read-before-8) first.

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
**Jenkins:** a `Jenkinsfile` builds, scans and publishes images and can deploy an immutable digest manifest — see [§9](#9-jenkins-digest-based-immutable-release-pipeline); `scripts/check-jenkins-images.mjs` guards its image list.
**Several domains / Rust services:** one release onto many domains is [§8](#8-dual-domain-release-appblissworknetworkcom--communicationrnrtechscom); the per-service Rust/legacy selection inside `make prod-deploy` is [§10](#10-rust-first-deploy-per-service-rustlegacy-fallback); `RUST_SERVICES`, `.deploy/rust-active` and `RUST_DEFAULT_SERVICES` change what `prod-deploy` builds.

## 3. Desktop release

Manual, Makefile-driven, and **built from the working tree** (anything uncommitted ships). Sanctioned sequence (from the Makefile help and `DESKTOP_RELEASE.md`):
`make desktop-build-local` (build Linux + Windows in the pinned image and run **every** release check — artifacts, all 8 fuses, packaged renderer — **without publishing**) → `make desktop-release-local` (confirms, then publishes) →
`make desktop-verify-published` (read-only: public feed serves an intact release; `DESKTOP_VERSION=x.y.z`). `make desktop-check` re-runs the checks on an existing build. **`make desktop-build` uses host tooling and must never be used for a release.**
Publishing order matters for the update feed: installers → checksums → **manifests (`latest*.yml`) last** (`DESKTOP_RELEASE.md` §E). The updater also performs a second-source integrity check against a mirrored manifest (`DEPLOY.md`, "The second-source integrity check").
The known-good baseline (0.3.27) and the 0.3.26 black-screen regression are recorded in `DESKTOP_RELEASE.md`; `DEPLOY.md` notes that a locally-packaged `0.1.0` build is not a release.
**macOS:** `make desktop-release-macos` / `-smoketest` / `desktop-publish-macos-testing` build and publish **unsigned testing zips from Linux** (never production). A signed, notarized release needs macOS/CI hardware
(`release-macos.yml`, [macOS Apple Silicon release runbook](../macos/MACOS_LINUX_APP_PACKAGING.md#1011-apple-silicon-release-runbook-workflow-path)); a Linux cross-built **arm64** package will not launch on Apple silicon.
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
| Backups, PITR, restore tests | `BACKUPS.md` (includes the former `PGBACKREST-SETUP.md`: WAL archiving / PITR activation) | `scripts/{backup-db,backup-offsite,restore-db,restore-test}.sh`, `infra/postgres/pgbackrest.conf`; **WAL archiving is "prepared, not yet active"** per `BACKUPS.md` |
| Scheduled jobs | `../../infra/systemd/README.md` | `infra/systemd/*.{service,timer}` (backup, retention/pruning, org purge, telemetry, restore test, media-disk check, …) |
| Observability and alerting | `OBSERVABILITY-ALERTS.md` | `infra/observability/` (Prometheus rules, Alertmanager, OTel collector, Tempo, Grafana) |
| Cross-region replication | `CROSS-REGION.md` | `docker-compose.prod.yml` (profile `crossregion`), `infra/nats/` |
| Call recording | `OPERATIONS.md` §11 | `docker-compose.prod.yml` (profile `recording`), `scripts/render-livekit-recording-config.sh` |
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

### 5.2 Phase 8 additions — read-only, 2026-11-05 (full record: `OBSERVABILITY-ALERTS.md`, Phase 8/9 outcomes)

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

### 5.3 Phase 9 additions — read-only, 2026-11-05 (full record: `OBSERVABILITY-ALERTS.md`, Phase 8/9 outcomes)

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
- **Release tooling vs. topology:** `infra/deploy/targets.conf` still encodes the 2026-11-20 two-host layout (§8.3). **Open:** the `local` gate row names a path on the old VPS.
- **Committed credential-like string in `INFRASTRUCTURE.md`** (audit R7, §8.9): **CONFIRMED present, 2026-12-23** (the 2026-12-04 "not reproduced" conclusion was wrong). Line 11 of `Bliss-Work/INFRASTRUCTURE.md` had a 15-character password-like string appended to the word "infrastructure-layer". It is in every revision since commit `3bcc7778` and nowhere else in the tree. Whether it is a live credential cannot be established from the repository (it was not tried anywhere). The working-tree copy was cleaned on 2026-12-23 (uncommitted); **git history still contains it** (history rewriting was out of scope). **Owner action: treat it as exposed and rotate whatever it belonged to; decide whether to purge history.** The value is deliberately not reproduced in any document.
- Postgres `5432` is published and gated in `DOCKER-USER` (a `ufw` rule cannot filter a published Docker port) — see `OPERATIONS.md` §7.

## 7. Which domain is served from where (read before §8)

| Domain | Where it is served (as of the 2026-11-25/28 sources) | Evidence |
|---|---|---|
| `app.blissworknetwork.com` | **This VM**, through the shared edge proxy → Caddy `:8088`. `.env.prod` sets `DOMAIN`, `WEB_ORIGIN` and every `VITE_*` URL for it; packaged desktop builds target it and read the update feed from `/downloads` | §10 domain notes (Rust-first source, 2026-11-25); `.env.prod.example` re-checked 2026-12-04 (`DOMAIN=app.blissworknetwork.com`) |
| `communication.rnrtechs.com` | The **old VPS**, not this VM; untouched by the move. Project notes add that it is an IPv6-only VPS unreachable from this VM | Rust-first source (2026-11-25); the IPv6-only/unreachable detail comes from project notes, not from the merged sources |

**The 2026-11-20 dual-domain audit (§8.9) was written from the opposite viewpoint.** Run on the old VPS, it found that VPS serving
`communication.rnrtechs.com` and *not* serving `app.blissworknetwork.com` (then HAProxy → a LAN VM at `192.168.30.200`, unreachable from there). The
app domain has since been moved onto this VM, so the audit's per-host observations (Docker-daemon DNS, Caddy certificate for the old name,
`.env.prod` mismatch) describe the *old* VPS and must not be read as the state of this VM. The release tooling of §8 was built for that older
topology; see [§8.3](#83-targets-file) for the resulting stale configuration.

## 8. Dual-domain release (`app.blissworknetwork.com` + `communication.rnrtechs.com`)

> **RETIRED 2026-12-29 — historical record.** BlissWork now has one application domain, `app.blissworknetwork.com`. The second domain above, and `blisswork.rnrtechs.com`, were removed from source, Caddy, CI and release targets; their VPS no longer exists and their DNS records are an owner action. Everything below describes the topology *as it was* and is kept as evidence, not as current instructions. Current state, client-migration strategy and the operator checklist: [`RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md`](RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md).

**Purpose.** Keep both public domains on one release: build every image once, put the exact same images on each domain's host, deploy with the
existing `make prod-deploy`, verify each domain over HTTPS and record the result. There is no second deployment system: `release-*` targets
(`Makefile.release`, included by the `Makefile`) only choose *which images* `prod-deploy` uses (`PRELOADED=1`) and verify the outcome.
**Status:** Implemented / rehearsed locally (2026-11-20) against a local HTTPS stand-in; **never run against production** and never against
a real second host. The `ssh` transport and `prod-rollback ROLLBACK_TAG` path were not exercised for real (the latter was syntax-checked only).

### 8.1 Pipeline

```
push to Prod-Sid ─► CI (ci.yml: lint, typecheck, tests, go -race, trivy, e2e)
                        │ success only (workflow_run)
                        ▼
                deploy-prod.yml ─ ssh ─► builder host
                        │   RELEASE_MODE unset: make prod-deploy            (this host only — the default)
                        │   RELEASE_MODE=sync : make prod-fetch release-build release-sync
                        ▼
   release-build  build every image once ─► .deploy/releases/<tag>/manifest.txt (image IDs)
   release-sync   per target in infra/deploy/targets.conf, in order:
                    deploy ─► verify over HTTPS ─► record
                        ▼
   .deploy/releases/<tag>/status.json   synchronized | partial | failed
```

Nothing deploys from a feature branch or pull request: `deploy-prod.yml` runs only after CI succeeds on `Prod-Sid`; `prod-deploy` refuses other
branches or a dirty tree; `release-sync` also refuses a commit not on `origin/Prod-Sid`.

### 8.2 Image strategy

- **Tag** = short commit (`RELEASE_TAG`, default `git rev-parse --short HEAD`). It must resolve to the checked-out commit, must not be `latest`,
  and must not be the host's current known-good tag.
- **Built once.** `release-build` builds the services and WAF edge (`compose build`) and the web image (`apps/web/Dockerfile`), recording every
  image ID in the manifest. `RELEASE_IMAGES` defaults to `$(DEPLOY_SHA_IMAGES) web`.
- **One web image for every domain.** Service URLs are origin-relative: a `VITE_*` value starting with `/` is resolved against the page origin at
  startup (`apps/web/src/resolveBase.ts`; `.env.prod.example` ships `VITE_AUTH_BASE=/api/auth` etc.). The image also carries `/version.json`,
  served by nginx (200, `application/json`, `no-store`; 404 when absent, never the SPA shell) and exposed as `GET /api/system/version` by Caddy
  (both `Caddyfile` and `Caddyfile.waf`). Before this change the bundle baked the domain in at build time from `ARG WEB_DOMAIN`.
- **Same bits everywhere, checked.** A target runs `prod-deploy PRELOADED=1`, which does not build or pull; it verifies each image exists and its
  ID equals the manifest, and aborts otherwise.
- **Distribution:** `local`, `ssh` (`docker save | ssh … docker load`, then verified remotely) or `manual` (`release-export` bundle +
  `release-import` with SHA-256 check). The private registry (LAN address, port 5000) is not required and is not reachable from other networks.
- **Rust interaction.** `DEPLOY_RUST_SERVICES` is empty whenever `REGISTRY` or `PRELOADED` is set, so **release-* and registry deploys are
  legacy-only (Go/Python)**: they never start Rust services (§10).

### 8.3 Targets file

`infra/deploy/targets.conf`: `name|domain|transport|where|role`. `transport` = `local` (where = absolute repo dir), `ssh` (`user@host:/abs/repo/dir`;
needs key auth, passwordless `sudo docker` and `make` there) or `manual` (where empty). `role`: `gate` (a failed gate stops the rollout) or
`follower` (failure ⇒ release `partial`). Targets run top to bottom; the host that built the release goes first as the gate. No credentials belong
in the file.

**Content on 2026-12-04 (superseded 2026-12-29: `targets.conf` now holds the single line `app|app.blissworknetwork.com|manual||gate`):** `communication|communication.rnrtechs.com|local|/home/ubuntu/BlissWork/Bliss-Work|gate` and
`app|app.blissworknetwork.com|manual||follower`. This reflects the 2026-11-20 topology (§7): on this VM the `local` gate path does not exist and
the gate would be the *old* VPS's domain. **Unresolved:** the file must be re-pointed (this VM's domain as the `local` gate; the old VPS as `manual`
or `ssh`) before `release-sync` is usable here; no source records an owner decision on that.

### 8.4 Triggers, secrets, concurrency

| Trigger | What runs |
|---|---|
| Push to `Prod-Sid`, CI green | `deploy-prod.yml`. Default: single-host `prod-deploy`. With repository variable `RELEASE_MODE=sync`: `prod-fetch`, `release-build`, `release-sync`. |
| Manual (`workflow_dispatch`) | the same, regardless of CI |
| Jenkins `DEPLOY_TO_PROD` | builds/pushes to the registry, then deploys on this host (now by digest manifest, §9). Takes no `WEB_DOMAIN`. Not part of `release-sync`. |

Secrets: `VPS_HOST`, `VPS_USER`, `VPS_SSH_KEY`, optional `VPS_REPO_DIR`; variable `RELEASE_MODE` (`sync` enables); optional `RELEASE_ALERT_CMD`
(invoked with the alert text on any failure or partial release). On the builder host, `ssh` targets need key auth to each target (and `make`,
passwordless `sudo docker`, a clean `Prod-Sid` checkout there). No credentials in the repo or `targets.conf`.
**GitHub-hosted automation is unreliable** (see §6); the Makefile commands below are the dependable path.

`release-build` and `release-sync` share `.deploy/releases.lock` (`flock`, non-blocking: a second run fails immediately). `deploy-prod.yml` has
`concurrency: deploy-prod`, `cancel-in-progress: false`. Each host's `prod-deploy` keeps its own lock.

### 8.5 Order and failure handling

1. Gate target: deploy, then verify. 2. Followers in file order: deploy (for `manual`: check and print commands), then verify.
3. Per-target status `ok` | `failed` | `skipped` (gate failed) | `pending-manual`. 4. Overall `synchronized` only if every target is `ok`;
otherwise `partial` (some ok) or `failed` (none ok); `release-sync` exits non-zero and the alert hook runs.
5. A target whose deploy or verification fails is rolled back to the tag it ran before (`RELEASE_AUTO_ROLLBACK=1`, default) via
`prod-rollback ROLLBACK_TAG=<prev>`.

**Database migrations.** Each service applies its own migrations at startup inside `prod-deploy`'s core rollout (once per database, by the owning
service); the health gate fails the deploy on a failed migration. Whether the two domains share a database was **never established** (the app
host could not be inspected). If separate, each host migrates its own database. Keep schema changes additive so the previous image works during a
rollback window (`DEPLOY.md`, task-svc migration 014). No tool here copies data between hosts.

### 8.6 Operations (run from `Bliss-Work/` on the builder host)

Commands (all `[WRITE]` except `DRY_RUN=1` and the two `release-status` calls):

```bash
git checkout Prod-Sid && git pull --ff-only     # clean tree on the approved commit
make prod-fetch
make release-build                              # builds every image once; writes the manifest
make release-sync DRY_RUN=1                     # read-only: show the plan
make release-sync                               # deploy + verify every target; writes status.json
make release-status                             # read-only (HTTPS only): every domain must report the same release as the first
make release-status RELEASE_TAG=<tag>           # read-only: every domain must report exactly <tag>
```

With `RELEASE_MODE=sync` the same sequence runs automatically after CI passes on `Prod-Sid`. `release-sync` exits non-zero unless **every**
domain is verified. `release-status` ends with `SYNCHRONIZED` or `OUT OF SYNC` (exit non-zero on the latter) and needs only `make`, `curl`,
`openssl`, `python3`, so it can be run from any machine that can reach the domains. Image digests: `.deploy/releases/<tag>/manifest.txt` (builder's
IDs) and per host `docker ps --format '{{.Names}} {{.Image}}'`. No web dashboard exists.

**A `manual` target** (a host the builder cannot reach, historically `app.blissworknetwork.com`): `release-sync` writes a bundle and prints:

```bash
# on the builder: bundle is .deploy/releases/<tag>/ (images.tar.gz, manifest.txt, SHA256SUMS)
scp -r .deploy/releases/<tag> <user>@<host>:/tmp/bliss-release-<tag>
# on the target, in its Bliss-Work checkout (branch Prod-Sid, clean):
make release-import BUNDLE=/tmp/bliss-release-<tag>   # [WRITE] checks SHA-256, loads, checks image IDs vs manifest
make prod-fetch                                       # [WRITE]
make prod-deploy PRELOADED=1 IMAGE_TAG=<tag>          # [WRITE]
```

Then `make release-sync` (or `release-status RELEASE_TAG=<tag>`) on the builder **verifies** and records it. When a route exists, change the target
line to `app|app.blissworknetwork.com|ssh|<user>@<host>:/path/to/Bliss-Work|follower`.

**When one domain is behind.** `release-status` shows which and which check fails. MISMATCH on `/api/system/version` only ⇒ the web image differs;
MISMATCH on `/api/<svc>` ⇒ that backend runs another tag. Re-run `release-sync` for the same tag: it **resumes** (a target already verified on the
release is left alone; laggards are deployed or, for `manual`, the commands are re-printed). If it cannot be brought forward, roll the other domain
back (§8.8).

**Environment.** Images are identical; environment is per host and separate: `.env`, `.env.prod`, certificates, signing keys, Postgres TLS files.
Never copy `.env.prod` between hosts. Set `WEB_ORIGIN` and `PUBLIC_BASE_URL` to **that host's own** browser-facing domain (auth-svc's CSRF guard
accepts exactly one origin) and every `VITE_*` to an origin-relative value. Cookies are `COOKIE_SECURE=true`, `SAMESITE=lax` (single-site; cross-domain
use needs a deliberate review).
**Not done by this tooling:** no database/customer-data sync, no DNS/HAProxy/OPNsense/firewall/TLS changes, no migrations of its own.

### 8.7 Verification (`release-status`; per domain, HTTPS only, read-only)

| Check | Request | Passes when |
|---|---|---|
| Edge | `GET /healthz` | body is exactly `ok` (served by Caddy) |
| TLS | handshake to `<domain>:443` | certificate readable, ≥7 days left |
| Web release | `GET /api/system/version` | JSON `version` equals the release tag (the baked `version.json`: `{"application":"BlissWork","version":"<tag>","commit":"<sha>"}`; public, no infrastructure detail) |
| Backends | `GET /api/<svc>/healthz` for auth, tasks, messaging, notifications, integrations, telemetry, sticky | each reports `version` = tag |
| Authentication | `GET /.well-known/jwks.json` | contains a key set |
| WebSocket | unauthenticated upgrade to `/ws` | 101/400/401/403 (404/502 ⇒ not routed) |

Not checked over the public edge: database/Redis/Kafka health, browser console errors, login with real credentials — use `make prod-smoke` and
`docker compose ps` on each host. A domain is **synchronized** when all its checks pass and every domain reports the same release.
Failure reading: `no version endpoint — old release?` = image predates this change; `MISMATCH <x> (want <tag>)` = that component runs another release;
`edge /healthz FAIL (curl: (35) TLS connect error)` = the domain could not be reached over TLS from where you ran it.

*Verified for real on 2026-11-20:* origin-relative URL resolution (9 unit tests, `tsc --noEmit` clean, a production Vite build to a scratch dir
contains no `blissworknetwork.com`/`rnrtechs.com` URL); nginx serves `/version.json`; Caddy rewrites `/api/system/version` (tested with the real
Caddy image) and both Caddyfiles and `nginx -t` validate; `release-status` against live `communication.rnrtechs.com` passed edge, TLS (76 days),
all seven backend versions (`627ab5b2`), JWKS and websocket — and `/api/system/version` correctly **failed** because production did not yet run
the change; release logic against a local HTTPS stand-in (synchronized, partial, failed gate, deploy-ok-verify-fails, alert hook, refusal of
unknown tag/live rollback tag/dirty tree, `status.json`); export/import round trip (image ID identical; tampered bundle and wrong-ID image
refused); compose config validates with the registry overlay.
***Not* verified:** any real deploy in either mode, the on-host `docker build` of the web image, the `ssh` transport, `prod-rollback ROLLBACK_TAG`
against production, anything on the app domain's host, a real browser against the new bundle, real login/websocket session, and whether the two
domains share a database. Acceptance criteria still open: both domains on the same commit, both version endpoints equal, no critical console or
backend errors, a tested rollback.

### 8.8 Rollback

| Situation | Behaviour |
|---|---|
| `prod-deploy` fails (build, health gate, smoke) on a host | pre-existing: that host rolls back to `.deploy/last-good` and re-checks health |
| Deploy ok but `release-sync` verification fails | target rolled back to its pre-release tag (`prod-rollback ROLLBACK_TAG=<prev>`), `last-good` reset, alert raised; disable with `RELEASE_AUTO_ROLLBACK=0` |
| Gate target fails | followers `skipped`; nothing after the gate touched; overall `failed` |
| A follower fails | gate stays on the new release; overall `partial`; **the domains are on different releases** until resolved |
| A `manual` follower not yet deployed | `pending-manual`, overall `partial` |

Previous images stay available: `prod-deploy` keeps the current image plus one previous per service (`KEEP_IMAGE_TAGS`, default 2 =
`MAX_TOTAL_IMAGE_VERSIONS`), and `last-good` advances only after health and smoke pass.

```bash
make release-rollback TARGET=<name> ROLLBACK_TAG=<previous tag>   # [WRITE] runs prod-rollback PRELOADED=1 ROLLBACK_TAG=<tag> locally or over ssh
```

For a `manual` target it prints the command to run there. `prod-rollback` redeploys the images of `<tag>` still on the host, waits for health, runs
the smoke test and records `<tag>` as known-good; it does not touch git state. Find the previous tag via `cat .deploy/last-good` *before* the
failed release, `docker images 'task-board/auth-svc'` (newest first), or an earlier release's `status.json`.
**Resolving a partial release:** roll forward (fix the cause on the failed domain, repeat the deploy, `make release-status RELEASE_TAG=<tag>`) or
roll back the other domain (`release-rollback TARGET=<gate> ROLLBACK_TAG=<prev>`, then `release-status RELEASE_TAG=<prev>`). Do not retry blindly:
a failed deploy may have partially applied a migration; read the failing service's `docker compose logs` first. **Rolling back images does not
roll back schema or data**; there is no automated database rollback. Take a backup before a risky migration (`../BACKUPS.md`) and treat destructive
schema changes as a separately approved release.

### 8.9 Audit of 2026-11-20 — findings and what is still open

The audit ran read-only from the old VPS (the host then serving `communication.rnrtechs.com`). Re-read per §7: its host-level observations are about
that VPS. Repository/design findings remain valid.

*Architecture verified then:* monorepo deploy branch `Prod-Sid`; edge Caddy+Coraza WAF (`infra/caddy/Caddyfile.waf` mounted) → nginx static → services;
LiveKit and coturn host-networked; two pre-existing deploy systems (`deploy-prod.yml` → SSH → `make prod-deploy` building on the host; `Jenkinsfile`
→ LAN build VM → private registry → `prod-deploy` registry mode) that both end in the same `make prod-deploy` machinery (guard, flock lock, health
gate, browser smoke, rollback to `.deploy/last-good`); migrations run by each service at startup, none from CI. (The audit also said there was no
Rust in the repo; that is no longer true — §10.)

| ID | Finding (2026-11-20) | Status per the sources / 2026-12-04 re-check |
|---|---|---|
| R1 | No mechanism deployed any release to `app.blissworknetwork.com` | Tooling now exists (§8.1–8.8) but its target config is stale (§8.3); **open** |
| R2 | `.env.prod` declared the app domain as web/cookie/CORS origin while the deployed bundle called `communication.rnrtechs.com` | Bundle fix in repo (origin-relative). On this VM `.env.prod` and the served domain now agree (§7). **Resolved for this VM by the move; not verified live** |
| R3 | Caddy container could not resolve DNS (ACME/ARI failures); old name's certificate expired 2027-02-04 | Observed on the old VPS only; **Unknown** for this VM (see §6 and the Caddy ACME correction doc) |
| R4 | Web image was domain-specific | Fixed in repo (`resolveBase.ts`, relative Dockerfile defaults). **Deployed: Unknown** |
| R5 | Registry is a private LAN address, unusable as distribution to a remote host | Still true; export/import and `ssh` transport exist instead |
| R6 | Two deploy pipelines would double divergence | Still two (GitHub SSH build-on-host; Jenkins). Jenkins since redesigned (§9). **Open** |
| R7 | A credential-like string was reported in `INFRASTRUCTURE.md` (line 11, mid-sentence) | **Confirmed 2026-12-23** (15 characters appended to "infrastructure-layer", present since commit `3bcc7778`; removed from the working tree, still in git history; value never copied here). **Open: owner rotates whatever it belonged to; decides on history purge** |
| R8 | TLS over IPv6 from the old VPS to itself failed (`curl` without `-4`); cause not investigated | **Unknown** |
| R9 | The old VPS's snap-Docker daemon could not resolve DNS (`127.0.0.53` stub permission denied), so `prod-deploy`/`release-build` could fail at the build step (before any service is touched) | Old-VPS condition; **not re-checked** |

*Other 2026-11-20 configuration facts:* LiveKit's webhook URL pointed at `https://app.blissworknetwork.com/api/messaging/livekit/webhook`
(`infra/livekit/livekit.yaml`; prod LiveKit webhooks are on — now that the app domain is on this VM this is consistent, but confirm). Desktop and
mobile clients had `PROD_ORIGIN=communication.rnrtechs.com` hard-coded and that origin had to stay live for shipped clients (newer desktop builds
target the app domain, §10). Postgres 5432 is allow-listed to one company egress address (`infra/host/db-allowlist.sh`).

*Decisions recorded 2026-11-20:* (1) the app domain was HAProxy → VM `192.168.30.200` (which `../DEPLOY.md` also names as the Windows desktop-build
runner; whether the same VM was not verified); (2) that host is not reachable from the old VPS ⇒ `manual` target; (3) one image must serve both domains;
(4) the builder host is the full app host for its domain, the other domain is a follower; (5) build/deploy stay Makefile-based.

*Remaining actions from the audit (not done by that work):* (1) origin-relative `VITE_*` in each host's `.env.prod` (production env file; not edited);
(2) per-host `WEB_ORIGIN`/`PUBLIC_BASE_URL`; (3) fix the Docker-daemon (R9) and Caddy-container (R3) resolvers where they still apply; (4) provide a
path to the other host and change its row from `manual` to `ssh` (and fix the gate row, §8.3); (5) confirm R7 against git history and rotate the credential if it was ever committed;
(6) set repository variable `RELEASE_MODE=sync` only after 1–4. All six remain **not confirmed done** in the sources.

## 9. Jenkins digest-based immutable release pipeline

**Status:** Implemented in the repo; **never run in a real Jenkins**. The tooling is tested only with stubs (`make check-ci-scripts` =
`node --test scripts/ci/*.test.mjs`, 46 stub tests passing per project notes of 2026-11-26; also covers the Makefile's digest deploy/rollback logic).
Not re-run in this consolidation. Per project notes, setup of the Jenkins controller/agents, credentials and the Build/Registry VMs is still to be done.

The `Jenkinsfile` builds images on the **Build VM**, publishes them to the **Registry VM**, proves them, records an immutable release manifest and
(optionally) deploys that exact manifest to the **production/Deployment VM** by image **digest**. Production never builds, never pushes, never reads `:latest`.

```
Git (Prod-Sid) → Jenkins controller (orchestrates only)
  → build-vm:  validate → quality gate → change detection
               → BuildKit builds (BUILD_PARALLELISM at a time, registry cache)
               → push candidates (no --load) → Trivy scan of each @digest → SECURITY GATE
               → registry verification (every digest, bytes re-hashed) → release manifest
  → production: pull image@digest (read-only credential) → health → readiness → smoke
               → digest check → SUCCESS     or     ROLLBACK to the previous release's digests
```

**Authoritative identity.** `image@sha256:<digest>` in the release manifest. `:<git-sha>`, `:b<build>`, `:latest` are convenience labels applied
registry-side to verified digests (nothing in digest mode reads them; legacy tag-based `make prod-deploy` without `RELEASE_MANIFEST` still does).
`:cand-b<build>` = candidate push before any gate; `<image>:buildcache` = BuildKit cache only. The manifest (`release-manifest.json`, archived on
every build, never containing credentials) holds project, full git commit, Jenkins build, release id, timestamp, registry, namespace, environment,
security result and **every** image's digest.

**Unchanged images** keep the digest of the **previous release** (`previous_release_id`; the last release that passed every gate, kept on the Build VM in
`$RELEASE_STATE_DIR`, default `~/.blisswork-ci/releases`) — not whatever `:latest` is. Changed files are measured from both the last successful build
and the previous release's own commit (union). No usable previous release (first run, state lost, other registry, rewritten history) ⇒ everything is
built (losing the state dir is safe); a carried digest gone from the registry (GC) ⇒ rebuilt; an image the previous release never contained ⇒ built.

**Security gate.** `SCAN_IMAGES=true` (default) scans each pushed candidate by digest from the registry (`trivy image --image-src remote …@sha256:…`).
Trivy missing, scanner error, missing/corrupt report, or a report for another digest ⇒ **fails**. HIGH/CRITICAL (`SECURITY_SEVERITY`,
`SECURITY_IGNORE_UNFIXED`) ⇒ fails the build (`SECURITY_GATE=enforce`; no longer "unstable"). `SECURITY_GATE=report-only` or `SCAN_IMAGES=false` yields a
release with `eligible_for_production: false`: publishable, **not deployable** (`DEPLOY_TO_PROD` is refused up front and re-validated in the deploy
stage). Only changed images are scanned in a build; carried images inherit their release's result.

**Build, cache, disk (`scripts/ci/`).** `build-image.sh` keeps per-image `--cache-from/--cache-to type=registry,…:buildcache,mode=max`; cache export
failures are non-fatal (`ignore-error=true`), a missing cache is a cold build, an unusable cache causes one clean retry without `--cache-from`.
Images go straight to the registry (`--push`, no `--load`). `disk-guard.sh` removes stopped containers and dangling images only, caps the BuildKit cache
(`BUILDKIT_CACHE_KEEP_GB`, tightened when space is low) and **stops the pipeline** if free space on the Docker data dir or workspace is below
`MIN_FREE_GB` (default 15 GB); never `prune -a`. Registry-VM disk is not visible to Jenkins: monitor it and garbage-collect `:buildcache`/`:cand-*` tags there.
Other scripts in `scripts/ci/`: `deploy-release.sh`, `release-manifest.mjs`, `release-state.sh`, `scan-image.sh`, `remote-sync.sh`, `check-prod-csp.mjs`.

**Deploy and rollback (production host).** `DEPLOY_TO_PROD=true` (needs scan on, gate enforced, commit = tip of `Prod-Sid`) runs
`scripts/ci/deploy-release.sh`: fast-forward the production checkout to the release commit, copy the manifest, then
`make prod-deploy … RELEASE_MANIFEST=… RELEASE_MANIFEST_SHA256=…`. With a manifest `prod-deploy` verifies checksum/commit/completeness/eligibility
**before touching anything**, pins every service to `image@digest` through a generated compose override
(`.deploy/releases/<id>/docker-compose.release.yml`), pulls, rolls, and declares success only after: container health → nginx bundle readiness → edge +
real-browser smoke → public `/api/*/healthz` probes → **every running container's image equals its manifest digest**. Any failure ⇒ automatic rollback to
the **previous release's manifest** by digest (pull + up + the same checks; no build, no tags, no `:latest`). The first digest release adopts the digests
of the currently running images as its rollback target; if those cannot be read (images built locally on that host) rollback falls back to the previous tag
and says so. The deploy's last line tells Jenkins the outcome: `DEPLOYED`, `ROLLED_BACK`, `ROLLBACK_FAILED` (page a human), `FAILED`, `NOT_DEPLOYED`.
`.deploy/last-good-release` (`<release-id> <image-tag>`) is written just before `.deploy/last-good` and honoured only while its tag equals `last-good`.
Make helper functions: `rel_mode`, `rel_init_tool`, `rel_field`, `rel_gen_override`, `rel_prepare`, `rel_resolve_prev`, `rel_baseline`, `rel_api_health`,
`rel_verify_running`, `rel_prune` (Makefile). Because this is a registry/manifest deploy it is **legacy-only** (no Rust overlays, §8.2).

Manual deploy of a manifest **[WRITE]**:
`make prod-deploy IMAGE_TAG=<sha> REGISTRY=<host> NAMESPACE=blisswork RELEASE_MANIFEST=<file> RELEASE_MANIFEST_SHA256=$(sha256sum <file> | cut -d' ' -f1)`.

| Credential | Held by | Permission |
|---|---|---|
| `docker-registry` | Jenkins → Build VM only | registry **push** (also cache and verification) |
| `docker-registry-pull` | the production host's own `docker login`; Jenkins only for the probe | registry **pull** only; before each deploy Jenkins proves it can pull and is refused a blob upload (`VERIFY_DEPLOYER_READONLY`) |
| `prod-ssh` | bound only in the deploy step | SSH to the production host |

**Operating notes.** Agent label `build-vm` needs docker, buildx, node ≥ 20, git, make, trivy and the quality-gate tools. `Jenkinsfile` is in
`GLOBAL_PATHS`, so the first run rebuilds every image. `scripts/check-jenkins-images.mjs` (`make check-jenkins-images`) requires the Jenkinsfile `IMAGES`
map to include every deployed image (see the Docker record below: `billing-svc` was missing from it on 2026-11-04; not re-checked).

**Image retention (1 current + 1 previous).** On the production host each service keeps at most two image versions: current and the immediately
previous (the rollback target); older ones are removed after a deploy passed health and smoke. One `Makefile` setting drives both prune paths
(`MAX_CURRENT_IMAGES := 1`, `MAX_PREVIOUS_IMAGES := 1`, `MAX_TOTAL_IMAGE_VERSIONS` = 2): `KEEP_IMAGE_TAGS` (SHA-tagged images; `prod-deploy` /
`make prod-prune`) and `KEEP_RELEASES` (digest releases; `rel_prune`) default to it. The tag being deployed, the live `last-good` tag and the previous
`last-good` tag are protected and counted **first**; only remaining slots go to the newest other tags, so a leftover tag/manifest from a failed deploy
never evicts the real rollback image and the window is never exceeded; for digest releases the active and rollback releases are authoritative and a digest
still used by a kept release is never removed. `latest`, untagged images and the build cache are untouched (see `disk-guard.sh`). Pruning is idempotent,
`docker rmi` failures are ignored (retried next deploy/`prod-prune`), and nothing is removed before the new release is promoted to `last-good`.
Consequence: rollback depth is one release; overriding `KEEP_IMAGE_TAGS`/`KEEP_RELEASES` on the command line widens it. Registry `:cand-*`/`:buildcache`
tags still need Registry-VM garbage collection. **Status:** in the Makefile, uncommitted / not deployed as of the 2026-11-26 source.

## 10. Rust-first deploy (per-service Rust/legacy fallback)

**Audience:** whoever runs `make prod-deploy` on the production VM. **Status:** Implemented in the Makefile (uncommitted at last report, not claimed
deployed as a whole); the **only** Rust services in production are the six in `.deploy/rust-active`. **Not parity validated** (see below).

**What `make prod-deploy` does.** For each service in `RUST_SERVICES` it builds the Rust image (`rust-services/<svc>/Dockerfile`) and runs it from
`docker-compose.rust.d/<svc>.yml`, layered over `docker-compose.prod.yml` under the **same compose service name** as the Go/Python service (same env,
network, replicas, limits, Caddy upstream). Everything else deploys as before. Registry/`PRELOADED` deploys (release-*, Jenkins) never use Rust.

| Item | Value (Makefile re-read 2026-12-04) |
|---|---|
| `RUST_DEFAULT_SERVICES` | `doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker` — exactly the six already running Rust, equal to the contents of `.deploy/rust-active` on this host |
| Overlays present in `docker-compose.rust.d/` | the six above **plus** `auth-svc`, `billing-svc`, `task-svc`, `notification-svc`, `ws-gateway` (not defaults) |
| `messaging-svc` | no overlay; Rust refuses `EXTMAIL_ENABLED=true`, which `.env.prod` sets (external mail not ported). Plan and gates: [meeting-lifecycle](../architecture/meeting-lifecycle.md) |
| `graph-gw` (Node) | the 2026-11-25 source said "retained by decision"; `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` (later) records an owner decision of 2026-11-27 to migrate it to Rust (async-graphql), port in progress, no Rust image yet. **The exceptions file wins.** |
| `caddy` | not Rust |

Services not in the default set, with the recorded reason (all are approved exceptions in `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt`, review-by 2026-12-31):

| Service | Why not default | Opt in |
|---|---|---|
| `auth-svc`, `billing-svc` | the Python auth-svc carries the AEIV payment-evidence, lifecycle, deletion and backup-verification rules that Rust auth-svc lacks (see [../billing/AEIV_SUBSCRIPTION_INTEGRATION.md](../billing/AEIV_SUBSCRIPTION_INTEGRATION.md#blockers-and-open-items): readiness verdict and the seven enablement prerequisites); the Rust donation code was removed on 2026-12-05 together with the donation feature, so donations no longer differ between the two | re-add only when the subscription rules are ported **and** compiled/tested |
| `task-svc`, `notification-svc` | removed from the default 2026-11-28: no clean differential run yet, so a plain `make prod-deploy` can never switch a service to Rust by itself | `RUST_SERVICES="<default set> task-svc"`, one service at a time |
| `ws-gateway` | overlay and `ws-gateway healthcheck` added 2026-11-27 but never compiled or run in a container; singleton holding live websockets | `RUST_SERVICES="<defaults> ws-gateway"` |
| `messaging-svc` | see above | n/a (no overlay) |

The 2026-11-25 reason list (legacy source moved on after the port: auth 51 files — complimentary subscriptions, billing sync, Aerion/donation handover,
RBAC policy, migrations 0034-0038; billing 17 — donations via Aerion; messaging 38 — external mail, meeting limits, `call.ending_soon`; task 3 — analytics
`allTime`; notification 4; ws-gateway 1 — `call.ending_soon`) was partly overtaken by commit `b2accc77`, which brought six Rust ports up to the then-current
Go/Python behaviour; its warning that nothing is parity validated still stands. The other six services had byte-identical legacy source.

| Service | Rust image | Fallback image |
|---|---|---|
| doc-converter, integrations-svc, telemetry-svc, sticky-svc, email-worker, auth-svc, billing-svc, task-svc | `task-board/<svc>-rust:<tag>` | `task-board/<svc>:<tag>` (Python) |
| notification-svc | `task-board/notification-svc-rust:<tag>` | `task-board/notification-svc:<tag>` (Go) |
| sticky-relay | `task-board/sticky-relay-rust:<tag>` | `task-board/sticky-relay:<tag>` (Go) |

**Commands**

```
make prod-deploy                        # [WRITE] Rust for the default set
make prod-deploy RUST_SERVICES="a b"    # [WRITE] exactly these, in this rollout order
make prod-deploy RUST_SERVICES=none     # [WRITE] everything Go/Python (the old behaviour)
make prod-rust-status                   # read-only: image + health of every service
make prod-fallback service=integrations-svc    # [WRITE] back to Go/Python NOW, and stay there (records .deploy/rust-disabled)
make prod-rust-enable service=integrations-svc # [WRITE] lift the pin; next prod-deploy rebuilds Rust
scripts/ci/check-rust-first.sh          # policy check: every services/<name>/Dockerfile service is a default (with overlay + Rust Dockerfile) or an unexpired approved exception
```

While the public name is forwarded by the shared proxy the edge guard refuses a `DOMAIN` that does not resolve to an address on this host:
`DEPLOY_PUBLIC_IPS=<shared-proxy public address> make prod-deploy` (the source names the office egress address, `183.82.156.92`).

**How the fallback works**

| Failure | What happens |
|---|---|
| A Rust image does not **build** | dropped from the Rust set; its Go/Python image is built instead; deploy continues (nothing running touched yet) |
| A Rust container is not **healthy** after rollout | log tail printed; the Go/Python image is built and started in its place; deploy continues; other services unaffected |
| The Go/Python image also fails, or any other service fails | the existing full rollback to `.deploy/last-good` |

Rust services roll one at a time, in `RUST_SERVICES` order, with `--no-deps` (sticky-svc before sticky-relay, which depends on it). Rollback restores
what the previous good deploy ran: its Rust services where `<svc>-rust:<prev-tag>` is still on the host, Go/Python for the rest. `prod-fallback` builds
the Go/Python image at the live tag if absent (HEAD must then be that commit), swaps only that service, waits for health and records the pin.
State files (git-ignored, `.deploy/`): `rust-active` (services left on Rust by the last fully healthy deploy; `make prod`, `prod-up`, `prod-restart` read it
so they use the same definitions) and `rust-disabled` (operator pins to Go/Python; always skipped).

**What a health check cannot tell you.** Fallback is triggered by build failure and failed health, **nothing else**: a Rust service that starts, is
healthy and answers a request differently from Go/Python stays in service. Validation level on 2026-11-25
(merged into `docs/migration/rust/MIGRATION_STATUS.md`, sections "Last known results" and "Supply chain"; raw logs indexed in `docs/migration/rust/evidence/README.md`): unit tests 1271 pass / 0 fail; `cargo deny` and `cargo audit`
clean; **not done:** the 155 infrastructure tests (Postgres, Redis, Kafka), differential parity against the Go/Python services, real SMTP/Kafka TLS
handshakes, the Redis-backed CAPTCHA store, OpenTelemetry export. Deliberate, documented behaviour changes (not regressions): DLQ records drop e-mail
fields (SEC-1); SMTP with credentials requires STARTTLS (SEC-2); `/auth/captcha` and other Rust-only deviations are in the per-service migration reports.

**Domains (as stated by the Rust-first source, 2026-11-25).** Web app `https://app.blissworknetwork.com` is served by this VM via the shared proxy →
Caddy `:8088`; `.env.prod` already points `DOMAIN`, `WEB_ORIGIN` and every `VITE_*` URL at it. Packaged desktop builds target
`https://app.blissworknetwork.com` (`apps/desktop/src/shared/endpoints.ts`, API + `wss://…/ws`) and read their update feed from
`https://app.blissworknetwork.com/downloads` (`apps/desktop/package.json`); installers already in the field keep the old origin until they update.
`communication.rnrtechs.com` resolves to the old VPS, not this VM, and is untouched by this change. (Project notes add that the `/downloads` feed on this
VM was empty at the time of the topology check — see `../DESKTOP_RELEASE.md`.)

## 11. Compose layout and env-file policy

**Audience:** anyone who edits a Compose file, adds an opt-in stack, or deploys. **Status:** Implemented (2026-12-07, **uncommitted at that date; since committed in `b99459f9`**); statically validated by resolved-configuration comparison, **never run** (no stack was started, no Jenkins run). Verdict recorded then: **PARTIALLY COMPLETE**. Merged here on 2026-12-30 from the former `docs/operations/COMPOSE_CONSOLIDATION_REPORT.md` (full Rust-fragment / canonical-vs-supporting summary also in [`../DEPLOY.md`](../DEPLOY.md), "Compose files: canonical vs supporting"). Facts below were re-checked against the tree on 2026-12-30; the 2026-12-07 measurements are labelled as such and were **not re-run**.

### 11.1 Layout (verified in the tree 2026-12-30)

| File | Project | Contents |
|---|---|---|
| `docker-compose.yml` (dev) | `task-board` | 36 services, 17 always on. Profiles: `kms` (vault), `crossregion` (nats, region-bridge), `observability` (7), **`ws-load`** (7 `ws-load-*` services; network `ws-test`; volume `ws_load_pgdata`), **`billing-staging`** (`billing-staging-postgres`, `billing-svc-staging`; network and volume `billing-staging`, `billing_staging_pgdata`) |
| `docker-compose.prod.yml` (production) | `task-board-prod` | 39 services, 33 always on. Always on, formerly separate overlays: `clamav` + messaging-svc `EXTMAIL_*` env + network `extmail-scan` + volume `clamav_db` (was the extmail overlay); nginx **pull mode** through `NGINX_IMAGE` / `WEB_DIST_TARGET` (was the registry overlay); `livekit` config path through `LIVEKIT_CONFIG_FILE` (default `./infra/livekit/livekit.yaml`). Profiles: `recording` (`livekit-egress`), `crossregion` (`nats-a-1/2/3`, `region-bridge`, volumes `jetstream_data_1..3`), `routed` (`delivery-svc`, pre-existing) |

Production is deployed from `docker-compose.prod.yml` **alone**, always with `--env-file .env --env-file .env.prod`. `-f docker-compose.yml -f docker-compose.prod.yml` validates but is a syntactic merge (same-named dev and prod services merge) and is **not** a deployable topology; nothing uses it. Supporting Rust fragments — `docker-compose.rust.d/*.yml` (10 today: auth-svc, doc-converter, email-worker, integrations-svc, notification-svc, sticky-relay, sticky-svc, task-svc, telemetry-svc, ws-gateway; `billing-svc.yml` was removed by the billing decommission), 10 `rust-services/<svc>/deploy/docker-compose.rust.yml`, `rust-services/ws-gateway/deploy/docker-compose.redrive.yml`, `rust-services/doc-converter/tests/parity/docker-compose.parity.yml` and the archived `docs/billing/DONATION/phase3/proposed/docker-compose.billing-dark.yml` — were **deliberately not folded** (decision 2026-12-07, owner-approved): they are the per-service Rust-first mechanism of [§10](#10-rust-first-deploy-per-service-rustlegacy-fallback). Folding them would need one profile pair per service plus a Makefile rewrite, a separate reviewed change (risk R1).

**Env files at the repository root are exactly four:** `.env`, `.env.example`, `.env.prod` (mode 0600, untracked, ignored), `.env.prod.example`. `.env.ws-load` was removed; `.gitignore` keeps the rules `.env.billing-staging` and `/.env.ws-load` so a stale copy cannot be committed by `git add .`. The service-level template `services/billing-svc/.env.staging.example` is **retained** (tracked; header points to the `billing-staging` profile and to the gitignored `.env`) — it is not a root env file, and the billing decommission report classifies the staging stack and this template as "retained with the source; delete together". Variable placeholders for the staging stack (`BILLING_STAGING_*`, `RAZORPAY_*`, `BILLING_INTERNAL_TOKEN`) live in `.env.example` as commented placeholders.

### 11.2 Decisions and why

| Former overlay | Decision | Reason |
|---|---|---|
| extmail | folded in **unconditionally** | the deploy always layered it (its header wrongly said "opt-in"); a profile would have removed the running `clamav` container on the next deploy |
| registry | variables, default = host-build | one file cannot `!reset`/`!override`. Makefile `compose()` exports `NGINX_IMAGE=$REGISTRY_PREFIX/web:$IMAGE_TAG` and `WEB_DIST_TARGET=/srv/web_dist-unused` only when `PULL_MODE=1` (set by `REGISTRY` or `PRELOADED`), moving the `web_dist` mount to a path nginx never reads so it cannot shadow the baked bundle. The deploy starts nginx with `--no-deps` and never names web-builder. `scripts/check-jenkins-images.mjs` reads the web image name from the Makefile |
| recording | profile `recording` + `LIVEKIT_CONFIG_FILE` | `livekit-egress` is profile-gated. The Redis loopback publish is **not** a profile: `redis` carries a commented `ports: ["127.0.0.1:6379:6379"]` block because it changes a running stateful container (127.0.0.1 is load-bearing: a bare published port bypasses ufw) |
| crossregion | profile `crossregion` | only new services; resolved config equals the old overlay apart from `profiles` |
| billing-staging | profile in `docker-compose.yml` | isolated stack, own Postgres + billing-svc; `${…}` without default became `${…:-}` so config renders (Postgres still refuses an empty password). Wrapper `scripts/run-billing-reconciliation.sh` defaults `COMPOSE_FILE` to `docker-compose.yml` and sets `COMPOSE_PROFILES=billing-staging` (survives `sudo` via `COMPOSE_SUDO_ENV_VARS`). Project name is now `task-board` (was directory-derived); network/volume names unchanged; no staging containers existed |
| ws-load | profile in `docker-compose.yml`, services renamed `ws-load-*` | dev file already has `postgres`, `redis`, `kafka`, `messaging-svc`, `ws-gateway`, `pgdata`. Old hostnames are network aliases; **`container_name` pins `ws-load-test-<old name>-1`**; gateway image tag stays `ws-load-test-ws-gateway:latest`; volume key `ws_load_pgdata` is pinned to the existing name `ws-load-test_pgdata` (data re-attaches) |

Other resolved conflicts: `WS_LOAD_KEYS_DIR:?` (required) would break every dev command because interpolation ignores profiles, so it defaults to `${HOME}/ws-load-test-keys` and the jwks bind uses `create_host_path: false` (a missing key directory now fails instead of creating a root-owned one — intentional behaviour change). `.env.ws-load` held three variables: `WS_LOAD_KEYS_DIR` (a path, not a secret) moved to `.env` and documented as a commented placeholder in `.env.example`; `WS_GATEWAY_PORT` already existed in `.env`/`.env.example` (same value 8090; do not run the ws-load gateway together with the dev ws-gateway, same port); `WS_GATEWAY_INTERNAL_TOKEN` was **deliberately not merged** (no consumer: the isolated gateway hard-codes its dev literal, and `.env`/`.env.prod` hold conflicting values) — the isolated stack must never hold a real token.

### 11.3 Operating the opt-in stacks

- **Load test** — **[WRITE]** `make ws-load-up` / `make ws-load-down` (Makefile `WS_LOAD_COMPOSE`: `docker compose -p ws-load-test -f docker-compose.yml --env-file .env --profile ws-load`; `up -d --build ws-load-gateway ws-load-messaging-stub ws-load-postgres`, the other four come via `depends_on`). The project name `ws-load-test` is **required**: `rust-services/tools/ws-load/*` address `ws-load-test-<name>-1` and refuse any other project. Generate the throwaway keys first: `python3 rust-services/tools/ws-load/gen-test-keys.py`. `down` keeps the throwaway Postgres volume; `down -v` with the profile deletes `ws-load-test_pgdata` and `billing_staging_pgdata` respectively (disposable data).
- **Billing staging** — **[WRITE]** profile `billing-staging` of `docker-compose.yml`, normally through `scripts/run-billing-reconciliation.sh` (and its systemd unit `blisswork-billing-reconciliation-staging.service`). billing-svc itself is decommissioned in production; the staging harness and source are retained.
- **Cross-region** — `--profile crossregion` on the prod file; see [`../CROSS-REGION.md`](../CROSS-REGION.md). Nothing in the deploy path activates a profile.
- **Call recording** — **[AUTH]** all five conditions of the comment above `livekit-egress` in `docker-compose.prod.yml` (summary in [`../OPERATIONS.md`](../OPERATIONS.md) §11): `--profile recording`; uncomment `redis.ports` (`127.0.0.1:6379:6379`) — this **recreates Redis**, a brief outage of presence, the replay outbox and RTC signalling, so do it in a maintenance window; render `infra/livekit/livekit.recording.yaml` with `scripts/render-livekit-recording-config.sh` (gitignored, carries the Redis password; absent from the tree today, consistent with recording being off) and set `LIVEKIT_CONFIG_FILE` in `.env.prod`; `RECORDINGS_ENABLED=true`; participants are told the call is recorded. **Rollback is symmetrical:** drop the profile, unset `LIVEKIT_CONFIG_FILE`, re-comment `redis.ports`, set `RECORDINGS_ENABLED=false`, recreate (written recordings stay readable). Recording is off in production and has never been enabled.
- **Profiles are not isolation.** Services without a profile are always enabled, so `docker compose --profile ws-load up -d` with no service names would also start the dev stack — use the make targets. `down -v` on the default dev project cannot reach the profile-only volumes (checked with `--dry-run` 2026-12-07). Under `-p ws-load-test` the dev `pgdata` key also resolves to `ws-load-test_pgdata`; harmless unless dev Postgres is started under that project name. `docker compose up` on the prod file with no profile and no service names behaves as before.

### 11.4 CI and script references

`check-resource-policy.py` now evaluates profiles/env instead of overlay files; `check-jenkins-images.mjs` finds the web image in the Makefile; `infra-policy.yml` globs (`docker-compose*.yml`) still match and its job name was left unchanged (it may be a required status check). **Rollback compatibility, kept on purpose:** `Makefile` (`rust_apply_args` / `PROD_COMPOSE`, lines 89–96 and ~573) and `scripts/apply-memory-reservations.sh:35` still add `-f docker-compose.extmail.yml` **only if that file exists** — it never does now, but an automatic rollback that checks out a pre-consolidation commit brings the old overlay back, and without the guard compose would drop `clamav` and messaging-svc's `EXTMAIL_*` env. These are the only intentional references to a deleted Compose file besides "formerly …" notes and dated historical records.

**`region-bridge` Rust-first exception.** `region-bridge` (Go-only, no Rust port) is now in `docker-compose.prod.yml`, so `scripts/ci/check-rust-first.sh` (which scans every `services/<name>/Dockerfile` build in that file, profile-gated or not) failed until a line was added to `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt` (present today; review date **2026-12-31**). The checker was deliberately **not** changed to skip profile-gated services (that would let any service dodge Rust-first by adding `profiles:`). Removal condition: a Rust port merged and verified with parity/differential evidence and added to `RUST_DEFAULT_SERVICES` with `docker-compose.rust.d/region-bridge.yml`. 2026-12-07 evidence: checker OK (13 services, 6 Rust defaults, 7 exceptions), self-test 23/23, and a temp copy without the line fails as it should.

### 11.5 Equivalence evidence (2026-12-07; method, not re-run)

**Method:** resolve both configurations with the real `.env` + `.env.prod` (`docker compose config --format json`, `IMAGE_TAG=ci`), hash every environment value, compare canonicalised JSON; scratch output deleted, no value printed. Also `docker compose … config --quiet` for dev, dev with each/all profiles, prod, prod with each profile, prod + the default Rust fragments (all exit 0; prod with only the example env files fails on `GRAFANA_ADMIN_PASSWORD` `:?`, pre-existing and by design), `up --dry-run` of the three ws-load entry services (creates exactly the seven `ws-load-test-*-1` containers, no dev service), and `down -v --dry-run` on default dev (touches only `pgdata`, `media_blobs`).

| Scenario | Old | New | Result |
|---|---|---|---|
| default deploy | prod + extmail | prod | **0 differences** (33 services, volumes, networks, env hashes) |
| deploy invocation | prod + extmail + 6 default Rust fragments | prod + 6 fragments | **0 differences** |
| crossregion | + overlay | `--profile crossregion` | only `profiles: [crossregion]` on 4 services |
| recording | + overlay (+ rendered livekit config) | `--profile recording` + `LIVEKIT_CONFIG_FILE` | `profiles` on egress; **`redis.ports` absent** (manual step); `livekit` mount stays `livekit.yaml` unless the variable is set |
| registry / pull mode | + registry overlay | `NGINX_IMAGE`, `WEB_DIST_TARGET` | nginx image identical; `web_dist` mounted at an unread path; `depends_on: web-builder` retained and web-builder defined without the `host-build` profile (never started by the deploy) |
| dev default | dev | dev | **0 differences**; all profiles add only the 9 new services, 2 volumes, 2 networks |
| billing-staging | old file | profile | only `profiles: [billing-staging]` added; volume/network identical |
| ws-load | old file | profile | only the intended renames: `container_name` (7), aliases (5), `profiles` (7), `depends_on` renamed (2), volume key (same resolved name), explicit image tag |

Script/CI checks run on 2026-12-07: `scripts/ci/pipeline.test.mjs` 38/38; `check-rust-first.sh` OK + test 23/23; `check-alertmanager-prod.mjs` / `check-prod-csp.mjs` 10/10; `bash -n`/`py_compile`/`node --check` on edited scripts; `make -n ws-load-up ws-load-down`, `make help`. Pre-existing failures, unchanged by this work and **not re-checked 2026-12-30 (Unverified today)**: `check-resource-policy.py` "pipeline tooling sets no memory flags" on `scripts/restore-test.sh:131` (`--memory 2g`); `check-jenkins-images.mjs` workermetrics paths for messaging-svc/notification-svc (`services/shared/workermetrics` not in image paths); `scripts/tests/ci-regressions.test.mjs` 2 failures (sandbox lacks `Makefile.release`; `restore-test`). Not run: Go tests (no `go` on that host), any real Jenkins run, any container start.

### 11.6 Open risks and owner decisions (as of the 2026-12-07 verdict; none re-decided since)

- **R1** Rust fragments not folded (decision above). The literal "exactly two Compose YAML files" is true of the **root**, not the whole tree.
- **R2** Recording needs the manual `redis.ports` step and recreates Redis (11.3).
- **R3** Registry/pull mode proven by config comparison and stub tests only; a manual unscoped `compose up -d` of nginx *without* `--no-deps` in pull mode would start web-builder (the Makefile never does; `make prod-up` guards with a confirmation). `rel_gen_override` lists services with `--profile '*'`, so a release override can also name profile-gated services if a manifest lists them; harmless, never started.
- **R4** Nothing was started: ws-load, pull mode through Jenkins, the profiles, the staging stack and the key-dir failure message are untested at runtime. The default resolved production config equals the previous one, so the change adds no recreations by itself; the next `make prod-deploy` recreates whatever else already differs from the running containers.
- **R5** Profiles are not isolation (11.3).
- **R6** The `region-bridge` exception expires **2026-12-31** (11.4) — owner review due.
- **R7** `docker-compose.yml` billing-staging project name changed (11.2).
- **R8** Pre-existing, untouched: duplicate keys in `.env.prod` (`WEB_ORIGIN`, `INVITE_BASE_URL`) and `.env.prod.example` (`LOG_LEVEL`, `FCM_SERVICE_ACCOUNT_JSON`); mode-0664 secret files (OPS-08); `.env` and `.env.prod` share ~70 key names (`.env.prod` wins in the deploy order, `.env` alone drives dev). `INTEGRATIONS_DB_PASSWORD` and `STICKY_DB_PASSWORD` (required, in `.env.prod`) are absent from both example files, and the `EXTMAIL_*` (31), `BRIDGE_*`, `NATS_CERTS_DIR`, `BACKUP_DIR`, `BACKUP_READ_GID` variables have defaults but no example entry (documented in [`../external-mail/DEPLOYMENT.md`](../external-mail/DEPLOYMENT.md) and [`../CROSS-REGION.md`](../CROSS-REGION.md)). **Unverified 2026-12-30.**
- **R9** Stale comments left on purpose in two bind-mounted production files because editing them changes what the running container sees: `infra/livekit/livekit.yaml:55` and `infra/observability/prometheus.yml:210,214` still say `docker-compose.recording.yml` (confirmed still present 2026-12-30). Dated records (`docs/production-readiness-audit/*`, `BLISSWORK_REMEDIATION/*`, `BILLING_SVC_*.md`, `docs/TECHNICAL_AUDIT_AND_REMEDIATION.md`, `docs/migration/rust/SERVICE_MIGRATIONS.md`) keep old names as history.
- **R10** Resolved: `services/billing-svc/.env.staging.example` had been wrongly deleted and was restored from `HEAD` (36 lines, header updated).

### 11.7 Rollback of the consolidation

The 2026-12-07 backup (`~/compose-consolidation-backup-2026-12-07/originals.tgz`, mode 0600, SHA-256s next to it) is **no longer present on this host as of 2026-12-30 (Unverified whether it was archived elsewhere)**. The deleted files are recoverable from Git: `git show b99459f9^:Bliss-Work/docker-compose.<extmail|registry|recording|crossregion|billing-staging|ws-load>.yml` (and `.env.ws-load` was never tracked — it held only a dev literal, a path and a port, all three dispositioned in 11.2). Rolling back means restoring those files, the Makefile/script edits of `b99459f9`, and re-adding `-f` layering; production itself was never altered by the consolidation. An automatic deploy rollback to a pre-consolidation commit is already handled by the `docker-compose.extmail.yml` guard (11.4).

## Related documentation

[`../DEPLOY.md`](../DEPLOY.md) · [`../OPERATIONS.md`](../OPERATIONS.md) · [`../DESKTOP_RELEASE.md`](../DESKTOP_RELEASE.md) · [`../BACKUPS.md`](../BACKUPS.md) · [`../KEY-ROTATION.md`](../KEY-ROTATION.md) · [`../OBSERVABILITY-ALERTS.md`](../OBSERVABILITY-ALERTS.md) · [`../CROSS-REGION.md`](../CROSS-REGION.md) · [`../../INFRASTRUCTURE.md`](../../INFRASTRUCTURE.md) · [`../architecture/meeting-lifecycle.md`](../architecture/meeting-lifecycle.md) (messaging-svc migration 0049 rollout, Rust messaging-svc plan) · [`../migration/rust/SERVICE_MIGRATIONS.md`](../migration/rust/SERVICE_MIGRATIONS.md) · [`../migration/rust/MIGRATION_STATUS.md`](../migration/rust/MIGRATION_STATUS.md)

(Merged from `docs/deployment/dual-domain-cicd.md`, `dual-domain-deployment-audit.md`, `dual-domain-operations.md`, `dual-domain-rollback.md`, `dual-domain-verification.md`, `jenkins-release-pipeline.md` and `rust-first.md`.)

**Former documents.** `docs/operations/COMPOSE_CONSOLIDATION_REPORT.md` (40 KB, 2026-12-07) → [§11](#11-compose-layout-and-env-file-policy); recover with `git show 275ae9a5:Bliss-Work/docs/operations/COMPOSE_CONSOLIDATION_REPORT.md` (path relative to the outer repo root).

## Last verified

§§1–6 and the merged Docker record: dates as stated in each section (2026-11-04/05, not repeated here). §§7–10: 2026-12-04 — consolidated from 8 source documents (2026-11-20 to 2026-11-28); not re-verified against a live system. Re-checked in the tree on 2026-12-04: `infra/deploy/targets.conf` content; `Makefile.release` targets; `RUST_DEFAULT_SERVICES` and `.deploy/rust-active`; the overlay list in `docker-compose.rust.d/`; `RUST_APPROVED_EXCEPTIONS.txt`; `resolveBase.ts`, the `/api/system/version` Caddy handlers and `VITE_*` defaults in `.env.prod.example`; `DEPLOY_RUST_SERVICES` being empty under `REGISTRY`/`PRELOADED`; `Jenkinsfile` `DEPLOY_TO_PROD` guards; `.env.prod.example` `DOMAIN`.

§11: 2026-12-30 — merged from `COMPOSE_CONSOLIDATION_REPORT.md` (2026-12-07); layout, profiles, env-file names, Makefile targets, `RUST_APPROVED_EXCEPTIONS.txt` entry, `.gitignore` rules, billing-staging template and the commented `redis.ports` block re-checked in the tree; resolved-config equivalence figures and test results are the 2026-12-07 measurements and were **not re-run** (no `docker compose` was executed).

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
