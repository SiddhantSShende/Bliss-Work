# Dual-domain CI/CD

**Audience:** whoever approves, runs or debugs a BlissWork production release.
**Purpose:** how one commit becomes one set of images running on every domain.
**Last verified:** 2026-11-20. The release logic was rehearsed against a local HTTPS stand-in and with `PRELOADED` config validation. It has **not** been run against production (see `dual-domain-verification.md` for exactly what was and was not exercised).

## Pipeline

```
push to Prod-Sid ─► CI (ci.yml: lint, typecheck, tests, go -race, trivy, e2e)
                        │ success only (workflow_run)
                        ▼
                deploy-prod.yml ─ ssh ─► builder host
                        │   RELEASE_MODE unset: make prod-deploy            (this host only — unchanged default)
                        │   RELEASE_MODE=sync : make prod-fetch release-build release-sync
                        ▼
   release-build  build every image once ─► .deploy/releases/<tag>/manifest.txt (image IDs)
   release-sync   per target in infra/deploy/targets.conf, in order:
                    deploy ─► verify over HTTPS ─► record
                        ▼
   .deploy/releases/<tag>/status.json   synchronized | partial | failed
```

Nothing deploys from a feature branch or a pull request: `deploy-prod.yml` runs only after CI succeeds on `Prod-Sid`, `prod-deploy` refuses any other branch or a dirty tree, and `release-sync` additionally refuses a commit that is not on `origin/Prod-Sid`.

There is no second deployment system. Every target is deployed by the existing `make prod-deploy` (guard, lock, health gate, browser smoke test, automatic rollback). `release-*` targets (in `Makefile.release`) only decide *which images* it uses and *verify the result*.

## Image strategy

- **Tag** = the short commit (`RELEASE_TAG`, default `git rev-parse --short HEAD`). It must resolve to the checked-out commit, must not be `latest`, and must not be the host's current known-good tag.
- **Built once.** `release-build` builds the services and WAF edge (`compose build`) and the web image (`apps/web/Dockerfile`), then records every image ID in the manifest.
- **One web image for every domain.** Its service URLs are origin-relative; it also carries `/version.json`.
- **Same bits everywhere, checked.** A target runs `prod-deploy PRELOADED=1`, which does not build or pull. It verifies each image exists and that its ID equals the manifest, and aborts otherwise.
- **Distribution:** `local` (already here), `ssh` (images streamed with `docker save | ssh ... docker load`, then verified remotely), or `manual` (`release-export` bundle plus `release-import` with SHA-256 check). The private registry at `192.168.30.118:5000` is not required.

## Targets file

`infra/deploy/targets.conf`: `name|domain|transport|where|role`. Targets run top to bottom; the first is the **gate** (the host that built the release). A failed gate stops the rollout. A failed follower makes the release `partial`.

## Triggers

| Trigger | What runs |
|---|---|
| Push to `Prod-Sid`, CI green | `deploy-prod.yml`. Default: single-host `prod-deploy`. With repository variable `RELEASE_MODE=sync`: `prod-fetch`, `release-build`, `release-sync`. |
| Manual (`workflow_dispatch`) | The same, regardless of CI. |
| Jenkins `DEPLOY_TO_PROD` | Builds and pushes to the registry, then `prod-deploy` on this host. It no longer takes a `WEB_DOMAIN`. It is not part of `release-sync`. |

## Required secrets and variables

- Secrets (existing): `VPS_HOST`, `VPS_USER`, `VPS_SSH_KEY`, optional `VPS_REPO_DIR`.
- Variable: `RELEASE_MODE` (`sync` to enable).
- On the builder host, for `ssh` targets: key-based ssh to each target, and on each target `make`, passwordless `sudo docker`, and a git checkout of this repo on `Prod-Sid`.
- Optional: `RELEASE_ALERT_CMD` (a command invoked with the alert text on any failure or partial release).
- No credentials are stored in the repo or in `targets.conf`.

## Concurrency

`release-build` and `release-sync` share `.deploy/releases.lock` (`flock`, non-blocking: a second run fails immediately). `deploy-prod.yml` has `concurrency: deploy-prod` with `cancel-in-progress: false`. Each host's `prod-deploy` keeps its own lock.

## Deployment order and failure handling

1. Gate target: deploy, then verify.
2. Followers in file order: deploy (or, for `manual`, check and print commands), then verify.
3. Status per target: `ok`, `failed`, `skipped` (gate failed) or `pending-manual`.
4. Overall: `synchronized` only if every target is `ok`. Otherwise `partial` (some ok) or `failed` (none ok), `release-sync` exits non-zero, and the alert hook runs.
5. A target whose deploy or verification fails is rolled back to the tag it was running before (`RELEASE_AUTO_ROLLBACK=1`, the default), using `prod-rollback ROLLBACK_TAG=<prev>`.

Rollback detail: `dual-domain-rollback.md`. Check detail: `dual-domain-verification.md`.

## Database migrations

Each service applies its own migrations at startup inside `prod-deploy`'s core rollout, so a migration runs once per database, by the service that owns it. Whether the two domains share a database is **not yet established** (the app host could not be inspected). If they are separate, each host migrates its own database when it deploys, and the health gate fails the deploy on a failed migration. Keep schema changes additive so the previous image still works during a rollback window (see `DEPLOY.md`, task-svc migration 014). No tool here copies data between hosts.
