# Deploying BlissWork

How code gets from a commit to production and to users' desktops.

**Last verified:** 2026-12-30 against the tree (Makefile targets and defaults, `docker-compose*.yml`, `.github/workflows/*` at the outer repository root, `patches/`, scripts and desktop source files named below). Nothing was deployed or run; host-side facts (what is installed on the production VM, the Windows build runner, GitHub secrets/variables) are **Unverified** from the tree.

The standalone integrations setup guide (`INTEGRATIONS-SETUP.md`) no longer exists; the integration OAuth/webhook
settings are documented inline in `.env.prod.example` (search for `outlook`).
For backups, key rotation and the WAF see [`OPERATIONS.md`](OPERATIONS.md).

**Database roles are checked before any service is rolled.** The Postgres data volume only runs its init SQL when empty, so a
service added after a host's first boot finds no database/role and crash-loops with an auth error indistinguishable from a bad
password. `make prod-deploy` therefore runs `scripts/preflight-db-roles.sh` (read-only existence check) *before any service is
rolled*. A **new** DB-owning service still needs its own `scripts/create-<service>-db.sh` and a call to it in `deploy_provision_db`
in the Makefile. **billing-svc is decommissioned** (see [`billing/BILLING_SVC_DECOMMISSIONING_REPORT.md`](billing/BILLING_SVC_DECOMMISSIONING_REPORT.md)): the deploy no longer creates or
requires `billingdb` / `billing_user`; the database is kept, untouched, on existing hosts. Every health gate is capped at **60 s**
(`HEALTH_TIMEOUT` may lower it, never raise it); a crash-looping container fails the gate immediately and the report names
the failing service, its health output, its logs and, for database auth failures, the likely cause. The incident that
taught this is recorded under *Troubleshooting* below.

## Compose files: canonical vs supporting

**Canonical root files (exactly two):** `docker-compose.yml` (development; opt-in profiles `ws-load` and `billing-staging`) and
`docker-compose.prod.yml` (production; opt-in profiles `recording`, `crossregion` and `routed` — `routed` was added to this list 2026-12-30 from the file). Everything that used to be a separate
overlay (extmail, registry, recording, crossregion, ws-load, billing-staging) lives inside one of these two files. Production
is deployed from `docker-compose.prod.yml` alone (`--env-file .env --env-file .env.prod`).

**Supporting fragments (deliberately not merged):** they are part of the Rust-first deploy mechanism (`RUST_SERVICES`,
`.deploy/rust-active`, per-service fallback in the Makefile, `scripts/ci/check-rust-first.sh`), not alternative stacks.
- `docker-compose.rust.d/<service>.yml` — one per Rust-capable service, layered over `docker-compose.prod.yml` by `make prod-deploy`.
- `rust-services/<service>/deploy/docker-compose.rust.yml`, `rust-services/ws-gateway/deploy/docker-compose.redrive.yml` and
  `rust-services/doc-converter/tests/parity/docker-compose.parity.yml` — service-local build/parity/test files.
Do not fold or delete these without changing that mechanism. Root env files are exactly `.env`, `.env.example`, `.env.prod`,
`.env.prod.example`. Details: [`operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §11](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md#11-compose-layout-and-env-file-policy) (corrected 2026-12-30: the former `COMPOSE_CONSOLIDATION_REPORT.md` was merged there).

## The pipeline

The workflows live in `.github/workflows/` at the **monorepo root**
(not inside `Bliss-Work/`) — GitHub Actions only ever
discovers workflows there. Inventory as of 2026-12-30: `ci.yml`, `deploy-prod.yml`, `release.yml`, `release-macos.yml` (manual), `build-msix.yml` (manual), `codeql.yml` (manual), `security-extra.yml` (push/PR), `infra-policy.yml` (push on compose/infra paths), `rust-services.yml` (push on Rust paths) and `deploy-site.yml` (manual only). The four in the diagram below are the deploy/release path. Each is a separate, directly push-triggered job;
only `deploy-prod.yml` additionally waits on CI.

```
                          push to Prod-Sid
                                │
        ┌───────────┬──────────┼──────────────┐
        ▼           ▼          ▼              ▼
 ┌─────────────┐ ┌─────────┐ ┌──────────────┐ ┌────────────────┐
 │  CI (ci.yml)│ │release  │ │ deploy-site  │ │ (deploy-prod    │
 │  lint·test  │ │.yml     │ │ .yml         │ │  waits below)   │
 │  go -race   │ │build    │ │ ssh → VPS    │ └────────────────┘
 │  trivy·e2e  │ │VM win + │ │ deploy-site  │
 └──────┬──────┘ │hosted   │ │ .sh          │
        │success │mac/linux│ └──────┬───────┘
        ▼        │artifact │        ▼
                 │sign/pub │
 ┌──────────────┐└────┬────┘  marketing site live at
 │deploy-prod   │     ▼       blissworknetwork.com
 │.yml          │  rsync → /downloads/
 │ssh → VPS     │  ↳ installers + latest*.yml
 │make          │  ↳ electron-updater feed
 │prod-deploy   │
 └──────┬───────┘       │
        ▼               ▼
 web app + backend       installed apps self-update
 live at app.blissworknetwork.com
                         on next launch
```

Nothing deploys from a feature branch or a pull request. `workflow_run` never
fires for `pull_request` events, and `deploy-prod.yml` is gated on
`conclusion == 'success'`, so a red CI run leaves it **skipped**. `release.yml`
is NOT gated on CI — it fires directly on push, so a release is never blocked by
an unrelated CI failure elsewhere in the monorepo. (`deploy-site.yml` is disabled
since 2026-12-29: the marketing website moved to its own repository.) (`release.yml` used to be CI-gated too, back when `ci.yml` was
never discovered at all and the gate could never fire; see the comment in
`release.yml` for why that gate was not reinstated once `ci.yml` was fixed.)

## Web app + backend

`.github/workflows/deploy-prod.yml` carries the SSH key and nothing else. All the
logic is in the **Makefile's `prod-deploy` target** (and the smaller targets it's
built from — `prod-guard`, `prod-fetch`, `prod-health`, `prod-smoke`,
`prod-rollback`, `prod-prune`), in the repo, so a deploy is reviewable in a PR
and reproducible by hand when GitHub is down. There used to be a separate
`scripts/deploy-prod.sh` for this; its entire behavior now lives in the
Makefile instead — see `make help` for every target and override.

What `make prod-deploy` does, in order:

1. **Guards.** Refuses to run unless the checkout is on `Prod-Sid` with a clean tree.
2. **Fast-forwards** to `origin/Prod-Sid` (never `reset --hard`, never a merge commit).
3. **Requires a previous known-good tag** in `.deploy/last-good` unless the
   operator explicitly authorizes a no-rollback first release. A candidate tag
   must be immutable and different from the current known-good tag; that tag is
   never rebuilt or overwritten.
4. **Builds all candidate images and the web bundle before changing services.**
   The web bundle is built into the checkout, not published to the live `web_dist`
   volume at this stage. A failed `npm ci` or Vite/TypeScript build therefore
   leaves production containers and the served bundle untouched.
5. **Rolls core services** — postgres, redis, kafka, livekit, coturn and the
   application services — via `compose up -d`, then waits for PostgreSQL and
   application healthchecks. PostgreSQL is also checked in the final all-service
   gate, so an unhealthy database cannot be masked by a later successful check.
   Caddy and nginx are deliberately excluded: nginx depends on `web-builder`, so
   including it in the core `up` would trigger a second build as a Compose
   dependency; Caddy in turn depends on nginx and the app services.
6. **Publishes the built bundle**, recreates nginx without starting its Compose
   dependencies, waits for nginx to become healthy, then recreates Caddy. The
   deploy then waits for every health-declaring service and makes one HTTPS
   request plus the browser smoke test.
7. **Reports the live Compose status and rolls back** if any production step
   fails and a verified previous release is available. If no known-good release
   exists, it reports that automatic rollback is unavailable and leaves recovery
   to an operator; it never describes that path as a successful rollback.
   `latest` aliases and `.deploy/last-good` are advanced only after health and
   smoke checks pass; the marker is atomically replaced.
8. **Prunes** all but the newest `KEEP_IMAGE_TAGS` image tags per service — default **2** (current + 1 previous; `MAX_CURRENT_IMAGES`/`MAX_PREVIOUS_IMAGES` in the Makefile). (Corrected 2026-12-30: was "3 most recent".)

Compose is always called with **both** `--env-file .env --env-file .env.prod`.
`.env` alone is not enough: `${LIVEKIT_API_KEY}` / `${LIVEKIT_API_SECRET}` are
interpolated directly into livekit's `LIVEKIT_KEYS` in `docker-compose.prod.yml`
and exist only in `.env.prod` — with `.env` alone that resolves to `": "` and
LiveKit authenticates nobody.

Before building images, the deploy also requires non-empty PostgreSQL TLS files
at `infra/postgres/certs/{server.crt,server.key,ca.crt}` and verifies that
`server.key` is mode `0600`, owned by uid `70`. It also requires the existing
Ed25519 signing pair at `keys/{ed25519_private.pem,ed25519_public.pem}`; auth-svc
loads its private key during startup, so a missing key makes it unhealthy and
blocks dependent services. The private key must be mode `0600`, owned by uid
`10001` to remain readable by auth-svc's non-root runtime user. These files are
intentionally gitignored and must be restored from the trusted production
backup or secret manager before deploying. The preflight never generates
replacement keys or certificates. Missing TLS material prevents PostgreSQL
from starting; the Compose dependency health gates then stop dependent services
from starting.

### Host-specific Docker data root

cAdvisor must mount Docker's actual data root at the same path inside its
container so its filesystem paths match Docker's container metadata.
`DOCKER_ROOT_DIR` defaults to `/var/lib/docker`, verified on the migrated VM.
For hosts with a different layout, set it in a Compose env file to the exact
`docker info --format '{{.DockerRootDir}}'` value; do not infer it from a
symlink or a volume name.

### Account-wide theme preferences

Theme preferences use the existing `users.theme_prefs` JSONB column from auth
migration `0021_theme_prefs.sql`; this rollout adds no migration or Kafka topic.
`PATCH /auth/me` commits the preference update and its `auth.events` outbox
signal together. `ws-gateway` must include the `auth.events` fanout consumer so
`user.theme_prefs_changed` reaches only that account's connected sessions. The
gateway drops other auth event types from client delivery; the signal carries no
private preference data. Deploy the gateway and auth-svc updates together (or
gateway first), then publish the web bundle. Electron uses the same renderer
integration and needs a normal desktop release to receive the feature; it does
not add another socket. Existing focus/visibility pulls and periodic
`GET /auth/me` reconciliation recover missed websocket events.

### Task-service schema compatibility and image-marker reconciliation

task-svc applies its migrations in one transaction before it starts serving.
Migration 014 adds nullable idempotency metadata, removes only orphaned
idempotency keys older than the documented one-day retry window, and preserves
the legacy `(org_id, key)` primary key so the previous application image can
still write during the rollback window. A newer schema contract that removes
that primary key must be a later release after every rollback image supports it.
If startup rejects a non-expired orphan key, restore its task or get explicit
approval for a narrowly scoped cleanup; do not clear the idempotency table.

Before relying on `.deploy/last-good` for rollback, compare it with the image
tags and immutable IDs of every running production service. The marker is
written only after the full deploy passes health and smoke checks; a targeted
Compose rollout or manual rollback does not reconcile it. If the marker and
running image set differ, stop before `make prod-rollback` or another automatic
deploy: record the live service/image mapping, confirm a complete healthy image
set that can serve as the rollback target, and reconcile the marker only through
an explicitly approved release operation.

If `.deploy/last-good` is absent or empty, `make prod-deploy` now stops before
building or changing production services. Missing metadata is not proof that
there was no previous release. First identify the running Compose project and
all service image tags, compare immutable image IDs, confirm the whole app is
healthy, and pass the HTTPS smoke test. The marker must resolve to a commit in
the checkout's Git history so the exact rollback source can be restored. Only
then may an operator explicitly record the verified release tag in
`.deploy/last-good`; never use the failed candidate tag as a substitute.

For a genuine first release with no previous production version, verify the
target host, Compose project, production certificates, data backups and
migration compatibility first, then explicitly authorize the lack of an
automatic rollback:

```bash
DEPLOY_ALLOW_NO_ROLLBACK=1 make prod-deploy
```

If that first rollout fails, the task exits non-zero and reports that recovery
is manual; it prints the current Compose service/image/status set, but does not
claim a rollback. Do not write the failed candidate to `.deploy/last-good`.
Inspect the exact project and its containers without printing their environment:

```bash
docker compose --project-name task-board-prod \
  --env-file .env --env-file .env.prod -f docker-compose.prod.yml ps -a
docker ps -a --filter label=com.docker.compose.project=task-board-prod \
  --format 'table {{.Names}}\t{{.Image}}\t{{.Status}}'
docker inspect --format 'image={{.Config.Image}} id={{.Image}} status={{.State.Status}} health={{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' \
  task-board-prod-postgres-1
docker inspect --format '{{json .State.Health}}' task-board-prod-postgres-1
docker volume ls --filter label=com.docker.compose.project=task-board-prod
```

For PostgreSQL startup failures, check its logs and the `infra/postgres/certs`
bind mount. After a host/VM migration, restore the existing trusted
`server.crt`, `server.key`, and `ca.crt` from an approved secure source before
restarting services. Keep `server.key` mode `0600` and uid `70`; verify the
certificate chain with
`openssl verify -CAfile infra/postgres/certs/ca.crt infra/postgres/certs/server.crt`.
Do not run `scripts/gen-db-certs.sh` as a production repair unless the operator
has explicitly approved a CA rotation and has updated every client's trust
bundle: a newly generated CA can make existing clients unable to connect.

If `.deploy/last-good` exists, compare its tag and immutable image IDs against
every running production service before `make prod-rollback`; a stale marker is
not a recovery target. If no complete verified image set is available, stop and
restore service configuration and data only from a verified recovery source.
Never use `docker compose down -v`, delete/reinitialize `pgdata`, or remove
production volumes as part of recovery.

### The clean-tree guard, and why it exists

`/home/ubuntu/BlissWork/Bliss-Work` is simultaneously your working copy **and**
production's docker build context. There is no separate deploy checkout, because
a second clone would spawn a second compose project with its own volumes.

So a deploy that blindly synced to `origin/Prod-Sid` would either destroy uncommitted
work or ship something nobody reviewed. `prod-guard` (and `prod-deploy`, which
runs it first) fails closed instead. If you see

```
✗ Refusing to deploy: the working tree has 65 uncommitted change(s)
```

that is the guard working. Commit or merge the branch; don't reach for the
override.

`DEPLOY_ALLOW_DIRTY=1` exists for deliberate hand-deploys of a branch. **Never set
it in CI** — it disables the only thing standing between an unreviewed working
tree and production.

### Manual deploy and rollback

```bash
# Normal deploy, by hand
make prod-deploy

# Deploy the current (possibly dirty, possibly non-Prod-Sid) tree — you own this
DEPLOY_ALLOW_DIRTY=1 make prod-deploy

# Redeploy the last known-good version right now (does not touch git state —
# only prod-deploy's own automatic, failure-triggered rollback does that)
make prod-rollback

# Roll back to a SPECIFIC older release instead of the last-known-good one
docker images 'task-board/auth-svc'          # find the tag you want
IMAGE_TAG=<sha> make prod-deploy-core
IMAGE_TAG=<sha> make prod-deploy-web
```

Confirm what is actually live from **Settings → About** in the app, which shows
the deployed commit SHA (`VITE_BUILD_SHA`, injected by `web-builder`). A page that
still says the old SHA means the browser is on a cached bundle, not that the
deploy failed.

### Confirming what's actually deployed

Two housekeeping fixes plus one new signal make it possible to trace a
running container back to the commit that produced it.

**Only one `.github/workflows/` directory is ever live.** GitHub Actions
discovers workflows exclusively at the monorepo root (see "The pipeline"
above). A second, stale copy of six workflows (`build-images.yml`,
`codeql.yml`, `loadtest-gate.yml`, `security-extra.yml`, `store-build.yml`,
`store-release.yml`) used to sit one directory too deep, in
`Bliss-Work/.github/workflows/` — GitHub had never once discovered or run
them from there. That copy has been deleted; a workflow that needs to exist
belongs at the repo root, next to the ones that are actually live (historical wording: "four" when written; the root now also holds `codeql.yml` and `security-extra.yml` — see the inventory under "The pipeline" — and the other four names above did not come back).

**The Jenkins pipeline's branch guard now matches the real branch.**
`Jenkinsfile`'s `RELEASE_BRANCH` was hard-coded to `main`, a branch that has
never existed on this remote (`git ls-remote --heads origin` lists only
`Prod-Sid` and `VPS-Shristi`) — the "Validate Branch" stage would have
refused every build. It now checks `Prod-Sid`, the branch production
actually deploys from. Note that Jenkins and the GitHub Actions pipeline
above are two independent pipelines, either of which can build and push
images — reconciling that overlap is a separate, unresolved question.

**The Jenkins pipeline now produces immutable, digest-based releases.** Build
VM → Registry VM → scan/verify → release manifest → `make prod-deploy
RELEASE_MANIFEST=…`, with automatic rollback by digest. See
[`operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §9](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md#9-jenkins-digest-based-immutable-release-pipeline).

**`/healthz` reports the deployed `IMAGE_TAG`.** Every backend service
returns its running image tag alongside the liveness check, e.g.:

```json
{"status": "ok", "version": "43da7d0"}
```

`docker-compose.prod.yml` sets `IMAGE_TAG: ${IMAGE_TAG:-dev}` explicitly in
each app service's `environment:` block. That override matters: without it, a
container would instead inherit the *static* `IMAGE_TAG=latest` that
`.env.prod` supplies via `env_file`, which does not track what is actually
running. `make prod-deploy` exports the real commit SHA before calling
`compose up`, so on a healthy deploy `version` matches `git rev-parse
--short HEAD` for that commit.

To confirm a deploy, curl each service through its public `/api/<svc>/*`
prefix (see `infra/caddy/Caddyfile`'s routing table) and compare `version`
against the commit you expect:

```bash
curl https://app.blissworknetwork.com/api/auth/healthz
curl https://app.blissworknetwork.com/api/tasks/healthz
curl https://app.blissworknetwork.com/api/notifications/healthz
curl https://app.blissworknetwork.com/api/messaging/healthz
curl https://app.blissworknetwork.com/api/integrations/healthz
curl https://app.blissworknetwork.com/api/telemetry/healthz
```

`ws-gateway`, `delivery-svc` and `graph-gw` are not proxied under `/api/*` —
their `/healthz` (like everyone's `/metrics` and `/internal/*`) is reachable
only from inside the compose network, e.g.:

```bash
sudo docker compose -f docker-compose.prod.yml exec ws-gateway wget -qO- http://localhost:8080/healthz
```

## One release on both domains

`make release-build` builds every image once; `make release-sync` puts the same images on every target in
`infra/deploy/targets.conf`, deploys each with `make prod-deploy PRELOADED=1`, verifies each domain over HTTPS
(`/api/system/version`, backend `/healthz` versions, JWKS, websocket route) and records `.deploy/releases/<tag>/status.json`.
`deploy-prod.yml` runs it when the repository variable `RELEASE_MODE=sync`; the default is the single-host deploy above.
The web image is domain-agnostic (origin-relative URLs, `apps/web/src/resolveBase.ts`), so one image serves every domain.
BlissWork now has one application domain, `app.blissworknetwork.com`; the former second domain was retired on 2026-12-29 ([`operations/RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md`](operations/RNRTECHS_DOMAIN_RETIREMENT_2026-12-29.md)). The multi-domain release tooling still exists and still takes a list of targets; the earlier two-domain audit is kept as history in [`operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §8](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md).

## Desktop app

`.github/workflows/release.yml` builds the Windows x64 NSIS `.exe` on the
repository-scoped self-hosted Windows runner on the build VM
(runner label `blisswork-release`; the build VM's address is not recorded in the tree — corrected 2026-12-30: this document previously gave `192.168.30.200`, which `docker-compose.prod.yml` shows is this production VM's own private address, so that was almost certainly wrong. **Unverified** from the tree). Linux and macOS stay on their
existing GitHub-hosted runners; Store AppX/MSIX packaging remains in
`.github/workflows/build-msix.yml` on its supported hosted Windows runner.

The VM receives the version resolved by the release coordinator and triggering
commit SHA, checks out that exact commit, and uploads its installer, blockmap,
and `latest.yml` as `installers-windows-latest`. The existing hosted release
job merges that artifact with the Linux/macOS artifacts, performs optional
Windows signing, regenerates the Windows updater manifest after signing,
generates checksums, and publishes the release. The VM receives no VPS
publishing credentials or code-signing secrets.

The hosted job continues to publish to `/home/ubuntu/BlissWork/downloads` on the
VPS. nginx serves that directory at `/downloads/` for both
`app.blissworknetwork.com` and `blissworknetwork.com`.

The production Compose `desktop-builder` service and its dedicated caches,
node_modules, downloads, and backup mounts are retired. Production deployment
still rebuilds the web bundle with `web-builder`; it no longer runs or depends
on any desktop builder.

**Fallback when CI is unavailable:** `make desktop-release-local` builds the
Linux (AppImage+deb) and Windows (nsis, via Wine — unsigned) installers on
whichever machine runs `make`, then publishes with `scripts/publish-desktop.sh`.
The build runs inside a Docker image pinned by digest (Node 24 / npm 11 / Wine 11,
the environment of every release through 0.3.24), so host Wine/Node are not
involved. On a new host run `scripts/setup-desktop-build-env.sh` once to pull it.
It carries no CI secrets and never builds macOS (Apple requires that on macOS
itself). `BACKUP_RETENTION` defaults to 3; `DEST`/`BACKUP` override the
publish/backup directories, e.g. to build into a scratch feed without touching
the live downloads. Before publishing, `scripts/check-packaged-fuses.mjs` fails
the build if the packaged executable has the wrong Electron fuses.

The full manual runbook — pre-release checks, `make desktop-build-local` (build and
validate without publishing), `make desktop-verify-published`, rollback, the 0.3.26
black-screen post-mortem and the known-good 0.3.27 baseline — is in
[`DESKTOP_RELEASE.md`](DESKTOP_RELEASE.md).

That directory is owned by the release pipeline and nothing else. It deliberately
sits **outside** any build output: it used to be `Bliss-Website/dist/downloads`,
and because `dist/` is Vite output that `npm run build` empties, every rebuild of
the marketing site wiped the entire installer set and update feed. If you ever
repoint it, keep that property — and update the `VPS_PATH` secret, the nginx
bind-mount in `docker-compose.prod.yml`, and nothing else.

**Versioning is coordinated centrally.** Normal branch/manual releases resolve
the version from the live updater feed; a `v1.2.3` tag uses exactly `1.2.3`.
The coordinator passes the same version and triggering commit SHA to every
build. `scripts/set-desktop-version.mjs` stamps the version at build time and
deliberately does **not** commit the bump back. The repo therefore stays at
`0.1.0`; a locally-packaged build is not a release.

For a non-publishing validation run, ensure `gh` is installed and authenticated
to this repository, then run:

```bash
make desktop-release build_only=true
```

This dispatches `release.yml` with its actual `build_only` input, skips live-feed
version lookup and release-secret preflight, and stamps
`0.0.0-validation.<github.run_number>`. It builds and validates Windows,
Linux, and macOS installers, leaving the artifacts in the workflow run.
Signing, checksums, VPS access, and publication are not run. To dispatch a
normal release instead, use `make desktop-release`; it checks GitHub CLI
availability, authentication, and workflow registration, then requires typing
`RELEASE` before dispatching a workflow that can publish production artifacts.
There is no fallback to the retired VPS builder.

### The update feed

`/downloads/` **is** the feed. `apps/desktop/package.json` declares
`publish: { provider: generic, url: https://app.blissworknetwork.com/downloads }`,
electron-builder bakes that into `app-update.yml` inside the package, and
`apps/desktop/src/main/updater.ts` polls it on launch.

It has to be a generic feed rather than GitHub Releases because **this repo is
private** — a GitHub feed needs a token, and a token shipped inside an installer
is a token anyone can extract.

Three things are load-bearing and fail *silently* if broken, so each has a guard:

| Requirement | What breaks without it | Guard |
|---|---|---|
| `latest*.yml` uploaded with the installers | Feed 404s; no update ever offered, no error shown | `Verify update manifests exist` step fails the build |
| Windows `sha512` recomputed **after** signing | Every download fails its integrity check at the last moment | `scripts/regen-update-manifest.mjs`, run unconditionally |
| Manifests served `no-cache` | Users sit up to an hour behind a release | Exact-match locations in `infra/nginx/default.conf` |

Installers keep the 1-hour cache — they are immutable per version, and the 110 MB
transfer is the expensive part.

`apps/desktop/package.json`'s `nsis.differentialPackage` is explicitly `false`.
electron-builder's default is `true`: `electron-updater` downloads a binary
*patch* and applies it directly against whatever is already on disk —
`electron.exe`, Chromium's own resource/engine files, `app.asar` — instead of
writing every file fresh. An interrupted or partial patch application (AV
scanning mid-write, the app killed mid-update, a disk hiccup) leaves those
files corrupted while the OS's own window chrome — plain `CreateWindow`,
untouched by any of this — still draws fine: a native title bar with a
permanently black content area, and even DevTools fails to open, since it is
a separate Chromium surface needing the same corrupted engine files. That
shipped for real in 0.3.3. A full download on every update costs more
bandwidth; it can never leave a half-patched install behind, because there is
nothing to patch against.

### The second-source integrity check

The feed above is a single-source trust model: `latest*.yml`'s sha512 comes
from the same host as the installer, so a compromised download host or
release pipeline can push a malicious auto-installed update with a hash that
"verifies" against itself. `apps/desktop/src/main/update-integrity.ts`'s
`checkSecondSource` adds an independent second opinion, fetched from
[`github.com/AE-4pvt/blisswork-update-manifest`](https://github.com/AE-4pvt/blisswork-update-manifest)
(public — unlike this repo — specifically so the desktop app can fetch its
`manifest.json` with no embedded token) via `raw.githubusercontent.com`.
Genuinely separate infrastructure from the BlissWork application host: a
different host, different DNS, different credentials.

Required after **every** installer publish, once `latest*.yml` is live:

```bash
node scripts/publish-second-source-manifest.mjs /home/ubuntu/BlissWork/downloads
```

The normal release workflow publishes the primary feed. Direct use of
`scripts/publish-desktop.sh` is an exceptional/manual path and requires
`ALLOW_DIRECT_DESKTOP_PUBLISH=1` when the destination resolves to the canonical
production downloads directory. The mirror script reads the just-published
`latest*.yml` files (all platforms) and pushes
an updated `manifest.json` to the mirror repo — see that script's own header
for the env vars that control which repo/checkout it uses. It does not
recompute any hash itself: the point is to catch the primary feed
disagreeing with itself between publish and download, not to add a second
hash algorithm with its own bugs.

`TB_UPDATE_MANIFEST_MIRROR_URL` (in `.env.prod`) is what turns this check on
for shipped clients — unset, `checkSecondSource` always falls back to the
pre-existing single-source trust model (not a regression, just not yet a
second opinion) and says so loudly in the logs. **Build-time, not runtime**:
`updater.ts` runs in the packaged app on an end user's machine, which never
has `.env.prod` — `electron.vite.config.ts` bakes the value into the bundle
at build time (`__TB_UPDATE_MANIFEST_MIRROR_URL__`, same pattern as the
Google geolocation key), so it has to be set **before** the desktop build
that should carry it, not after:

```
TB_UPDATE_MANIFEST_MIRROR_URL=https://raw.githubusercontent.com/AE-4pvt/blisswork-update-manifest/main/manifest.json
```

### Microsoft Store builds are not covered

`updater.ts` early-returns on `process.windowsStore`: the Store manages those
updates and electron-updater cannot self-install an MSIX. The manually triggered
`.github/workflows/build-msix.yml` workflow builds an MSIX-compatible AppX
package artifact only; it does not submit or publish it. Upload the artifact to
Partner Center for certification. **Store users may lag direct-download users**
by however long review takes.

## Dependency patches (`patches/`)

`patch-package` applies the files in `patches/` on `npm install`/`npm ci` through the
root `postinstall` hook. Builds that install with `--ignore-scripts` (the `web-builder`
service, `make prod-deploy`'s web build, and `apps/web/Dockerfile`) skip that hook, so
each of them runs `npx --no-install patch-package` explicitly right after `npm ci`. It
applies only committed patches, offline, and executes no package code. If you add a new
install path with `--ignore-scripts`, add the same step or the patches silently won't apply.

| Patch | Why | Retire when |
|---|---|---|
| `zod+4.6.7.patch` | Zod 4.5.4–4.6.7 ship two descriptive comments (`regexes.js` `anchor()` doc, `util.js` `NUMBER_FORMAT_RANGES`) containing the literal text `@__PURE__`. Rollup treats any comment containing that token as a PURE annotation, cannot attach it to a call, and prints `INVALID_ANNOTATION` for each (twice per desktop build: main + renderer). The patch rewords those four comments (`.js` + `.cjs`) to "PURE-annotated"; the real `/*@__PURE__*/` annotations are untouched and bundles are byte-identical before/after. | A Zod release stops using the literal token in prose, then delete the patch. |
| `eslint-plugin-react+7.37.5.patch` | `minimatch` named-export change (lint only). | eslint-plugin-react is upgraded past it. |
| `@jest+reporters+29.7.0.patch`, `jest-runtime+29.7.0.patch` | Added after this table was written (present in `patches/` 2026-12-30). Reason read from the patch contents: they replace `_interopRequireDefault(require('glob'))` / `.default.sync(...)` with `require('glob').sync(...)` for the glob major version now in the lock. Dependency-security context: `docs/security/` (SECURITY_PHASE_D_DEPENDENCIES_2026-12-29.md). | Jest is upgraded to a version compatible with that glob. |
| `node-gyp+12.4.0.patch` | Added likewise. Reason read from the patch: `tar >= 8` has no Node stream interface (`extract()` returns a Promise), so the download is checksummed while written to a temp file and then extracted with the `file` option. | node-gyp ships the fix. |

When Zod is bumped, patch-package warns that the patch was made for 4.6.7. If upstream
already fixed it the patch may fail to apply (harmless outside CI: the build just warns
again); delete it. If not, regenerate it: copy the new `zod` to a scratch project, make the
same four one-word edits, run `npx patch-package zod`, and rename the file to the new version.

## Repository secrets

| Secret | Used by | Required? | If absent |
|---|---|---|---|
| `VPS_HOST` | deploy-prod, release | **Yes** | `deploy-prod` fails; normal release preflight fails |
| `VPS_USER` | deploy-prod, release | Required for release; optional for deploy-prod | deploy-prod defaults to `blisswork` |
| `VPS_SSH_KEY` | deploy-prod, release | **Yes** | — |
| `VPS_PATH` | release | **Yes** | Normal release preflight fails |
| `TB_GOOGLE_API_KEY` | release (desktop build) | No | Added 2026-12-30 from `release.yml`: baked into the desktop bundle at build time (geolocation); behaviour when absent not re-verified |
| `VPS_REPO_DIR` | deploy-prod | No | Defaults to `/home/blisswork/projects/Bliss-Work/Bliss-Work` |
| `ES_USERNAME`, `ES_PASSWORD`, `ES_CREDENTIAL_ID`, `ES_TOTP_SECRET` | release | No | Windows installer ships **unsigned** (SmartScreen warnings) |
| `MAC_CSC_LINK`, `MAC_CSC_KEY_PASSWORD` | release | No | macOS build ships unsigned |
| `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID` | release | No | macOS build is not notarized |

Build-only release dispatches skip release-secret preflight and cannot publish.
Normal releases require the VPS credentials; signing secrets are optional, so
normal releases can be unsigned when a signing credential is not configured.

### Setting up the deploy key

One key serves both workflows. On the VPS:

```bash
ssh-keygen -t ed25519 -C "github-actions-deploy" -f ~/.ssh/blisswork_deploy -N ""
cat ~/.ssh/blisswork_deploy.pub >> ~/.ssh/authorized_keys
chmod 600 ~/.ssh/authorized_keys

cat ~/.ssh/blisswork_deploy      # ← the PRIVATE half; paste into VPS_SSH_KEY
rm ~/.ssh/blisswork_deploy       # GitHub is now the only copy
```

Then in **Settings → Secrets and variables → Actions**, add:

| Name | Value |
|---|---|
| `VPS_HOST` | the provider-assigned public hostname/IP that reaches this VM |
| `VPS_USER` | `blisswork` (or omit for deploy-prod; required by release) |
| `VPS_SSH_KEY` | the full private key, `-----BEGIN` through `-----END` inclusive |
| `VPS_PATH` | `/home/ubuntu/BlissWork/downloads` |

The VM's local interface uses a private address. Do not use that address as
`VPS_HOST` unless the GitHub runner can reach the private network. Configure the
provider's public IP/NAT and DNS so `app.blissworknetwork.com` reaches this VM
on TCP 80/443, and so `VPS_HOST` reaches it on SSH (TCP 22). The production
workflow now fails rather than reporting success when `VPS_HOST` is unset.

Verify before relying on it:

```bash
# From your laptop, with the private key
ssh -i /path/to/key blisswork@$VPS_HOST 'make -C /home/blisswork/projects/Bliss-Work/Bliss-Work prod-deploy'
```

Then run **deploy-prod** once from the Actions tab via *Run workflow* — manual
dispatch takes the same path as the automatic trigger, so a green manual run means
the automatic one will work.

## Troubleshooting

**Deploy job succeeded but the site looks unchanged.** Check Settings → About. If
the SHA is current, you are looking at a cached page — hard-reload. If it is stale,
`nginx` did not pick up the new `web_dist`; re-run `web-builder` and force-recreate
`nginx`.

**Deploy job failed and the site is up.** That is the rollback working. The job log
ends with the tail of each unhealthy service's output — start there.

**`web-builder` fails at `npm ci` with `Missing: <package> from lock file`.**
The committed root `package-lock.json` is inconsistent with the workspace
manifests. The root `apps/*` workspace includes mobile, so its lock entry and
dependency graph must remain in the root lock even though `web-builder` only
builds the web workspace. Regenerate it with the pinned Node/npm version, verify
a clean `npm ci --ignore-scripts` and the web build in an isolated checkout, and
deploy only after those checks pass. The web workspace pins both the Linux GNU
and Alpine/musl LightningCSS optional binaries to the locked LightningCSS
version; keep all three versions aligned if the CSS toolchain is upgraded. Do
not bypass `npm ci` or substitute `npm install` in production.

**Desktop app never updates.** In order:
1. `curl -i https://app.blissworknetwork.com/downloads/latest.yml` — expect 200,
   `Cache-Control: no-cache`, and a version **higher** than the installed one.
2. Unpack the installed app and check `resources/app-update.yml` names the generic
   URL. An app installed before the GitHub→generic switch carries the old feed and
   will never update; it needs one manual reinstall.
3. Compare the manifest hash against the file actually served:
   `openssl dgst -sha512 -binary BlissWork-windows-x64.exe | openssl base64 -A`.
   A mismatch means the manifest was not regenerated after signing.

**`Cannot fast-forward to origin/Prod-Sid`.** The host has commits `origin/Prod-Sid`
does not. Someone committed on the box. Resolve by hand — `prod-deploy` will not
rewrite history under a live build context.

### Incident record: rollback of `99f39326` (2026-11-02)

Merged here from the former `DEPLOYMENT_ROLLBACK_99f39326_ANALYSIS.md` (`git show 8e2fe50a:Bliss-Work/docs/DEPLOYMENT_ROLLBACK_99f39326_ANALYSIS.md`). The investigation changed nothing in production; it reproduced the failure on scratch Postgres 17 containers.

- **Historical note (2026-12-30):** billing-svc has since been decommissioned (see the top of this file); the lesson about DB-role preflight still applies to any new DB-owning service.
- **What happened.** `make prod-deploy` rolled `99f39326` back to `6117c7b9` automatically because both `billing-svc` replicas never passed `/readyz` inside the (then) 420 s health gate (`billing-svc` is in `DEPLOY_CORE_HEALTH_SERVICES`, so its health is mandatory). The rollback logic behaved correctly. `99f39326` itself did not touch billing configuration.
- **Root cause.** `billingdb` and the `billing_user` role **did not exist** on that host: the Postgres data volume predates `billing-svc`, and `infra/postgres/init/*` only runs on an empty volume. Postgres reports a missing role and a wrong password identically (`asyncpg InvalidPasswordError`), so the crash-loop looked like a credential mismatch. Rolling the image back cannot fix a missing database, so `billing-svc` kept crash-looping on the old tag. Fix: run `scripts/create-billing-db.sh` once (using the password already in `.env.prod`; no rotation) — see the pre-deploy rule at the top of this file.
- **Unrelated drift found at the same time.** The compose file pins `postgres-exporter` to `v0.17.1` (v0.16.0 predates Postgres 17 and logs `column "checkpoints_timed" does not exist` on every scrape), but the running container was still on v0.16.0 because `postgres-exporter` is in none of the Makefile's `DEPLOY_*_SERVICES` lists, so no deploy or rollback ever recreates it. Effect: lost `pg_stat_bgwriter_checkpoints_*` metrics only; nothing alerts on them. Applying it means recreating that one container, a production change that was not made. ****Checked 2026-11-05: not recreated** — the running container is still `postgres-exporter:v0.16.0` (created 2026-09-08) while compose pins `v0.17.1`, so the checkpoint-metric errors persist. Still a one-container recreate (a production change needing authorization).**
- **Still-open proposals (none wired into `make prod-deploy`; changing the Makefile needs review):** run `scripts/preflight-db-roles.sh` early in `prod-deploy` for every DB-owning core service, so a missing database fails in seconds with `MISSING: database=… role=…` instead of after 420 s (done: `deploy_provision_db` now runs both scripts, and the health gate is 60 s with restart-loop fast-fail); distinguish "never became ready" from "exited immediately" in the health-gate output; remind the operator to run `create-<service>-db.sh` when a new DB-owning service is added.
- **Not investigated:** the `task-board-prod_media_blobs` volume-ownership warning (a named volume, no evidence tied to the failure) and the frontend bundle-size warnings.

## Notes for the next deploy

Specific to the change set that added expiring presence, org deletion and chat
pagination. **Historical (2026-12-30): this change set shipped long ago — the migration files named below exist (`services/auth-svc/migrations/0009_org_deletion.sql`, `services/messaging-svc/migrations/0014_message_features.sql`) — and the section is kept only for its Redis presence-key rename procedure; the original instruction was to delete it once shipped.**

**Two new migrations apply themselves on boot.** `auth-svc` runs
`run_migrations()` and `messaging-svc` runs `store.Migrate()` at startup, so
`0009_org_deletion.sql` and `0014_message_features.sql` land when the containers
come up — there is no separate migrate step to remember, and no separate step to
forget. Both are idempotent (`IF NOT EXISTS` throughout) and additive: new
columns and tables only, nothing dropped or rewritten, so a rollback to the
previous image leaves them harmless rather than broken.

**The gateway's Redis presence keys are renamed** (`presence:user:` →
`presence:u:`, `presence:org:` → `presence:o:`) because they change type from
SET to ZSET, and `SADD` against a ZSET is a `WRONGTYPE` error rather than a
graceful failure. Two consequences:

- `ws-gateway` and `email-worker` must move together. `email-worker` reads that
  key directly to decide whether an unread message becomes an email; deploying
  it alone would make every recipient look offline and mail out notifications
  for messages people had already read. `make prod-deploy`'s core-services step
  does a single `compose up -d`, so this is already satisfied — but do not
  hand-restart one of the two on its own.
- Presence is empty for the first ~20 seconds after the gateway restarts, then
  rebuilds from client polls and reconnect snapshots. Expected, and the same
  behaviour any gateway restart has always had.

The old keys are abandoned rather than migrated. They carry no TTL (that was the
bug), so clear them once after the deploy has settled:

```bash
sudo docker compose -f docker-compose.prod.yml exec redis \
  redis-cli --scan --pattern 'presence:user:*' | xargs -r redis-cli DEL
sudo docker compose -f docker-compose.prod.yml exec redis \
  redis-cli --scan --pattern 'presence:org:*'  | xargs -r redis-cli DEL
```

**Postgres restarts.** The capacity settings (`max_connections`,
`shared_buffers`, …) are `-c` flags on the postgres container's command, so
applying them recreates the container — a brief outage for every service, not a
reload. Do it in the same window as the rest, not as a follow-up.

**Nothing here requires a desktop release.** The desktop fixes are real but ship
on their own cadence through `release.yml`; the backend deploy does not depend
on them and clients on the current build keep working.
