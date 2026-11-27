# Jenkins release pipeline: immutable, digest-based releases

The `Jenkinsfile` builds images on the **Build VM**, publishes them to the **Registry VM**,
proves them, records an **immutable release manifest**, and (optionally) deploys that exact
manifest to the **production/Deployment VM** by image **digest**. Production never builds,
never pushes, and never reads `:latest`.

```
Git (Prod-Sid) → Jenkins controller (orchestrates only)
  → build-vm:  validate → quality gate → change detection
               → BuildKit builds (BUILD_PARALLELISM at a time, registry cache)
               → push candidates (no --load) → Trivy scan of each @digest → SECURITY GATE
               → registry verification (every digest, bytes re-hashed) → release manifest
  → production: pull image@digest (read-only credential) → health → readiness → smoke
               → digest check → SUCCESS     or     ROLLBACK to the previous release's digests
```

## What is authoritative

| Thing | Role |
|---|---|
| `image@sha256:<digest>` in the **release manifest** | The identity of every artifact. Production deploys these. |
| `:<git-sha>`, `:b<build>`, `:latest` | Convenience labels, applied registry-side to verified digests. Nothing in production reads them (the legacy tag-based `make prod-deploy` without `RELEASE_MANIFEST` still does, unchanged). |
| `:cand-b<build>` | The candidate push, before any gate has passed. |
| `<image>:buildcache` | BuildKit cache only. Never a release. |

The manifest (`release-manifest.json`, archived on every build) holds project, full git commit,
Jenkins build, release id, timestamp, registry, namespace, environment, security result and
**every** image's digest, not just the changed ones. It never contains credentials.

## Unchanged images

An image that did not change keeps the digest it had in the **previous release**
(`previous_release_id` in the manifest), not whatever `:latest` is today. The previous release
is the last one that passed every gate, kept on the Build VM in
`$RELEASE_STATE_DIR` (default `~/.blisswork-ci/releases`). Consequences, all automatic:

* Changed files are measured from **both** the last successful build and the previous release's own
  commit (their union), so "unchanged" is exact.
* No usable previous release (first run, state lost, other registry, rewritten history) → every image
  is built. Losing the state directory is safe.
* A carried digest that has disappeared from the registry (registry GC) → that image is rebuilt.
* An image the previous release never contained → built.

## Security gate

`SCAN_IMAGES=true` (default) scans each pushed candidate **by digest, from the registry**
(`trivy image --image-src remote …@sha256:…`), so the scanned bytes are the released bytes.

* Trivy missing, scanner error, missing/corrupt report, or a report for a different digest → **fails**.
* HIGH/CRITICAL (`SECURITY_SEVERITY`, `SECURITY_IGNORE_UNFIXED`) findings → **fails the build**
  (`SECURITY_GATE=enforce`). It is no longer "unstable".
* `SECURITY_GATE=report-only`, or `SCAN_IMAGES=false`, produces a release marked
  `eligible_for_production: false`. It can be published but **cannot be deployed**: `DEPLOY_TO_PROD`
  is refused up front with those settings, and the deploy stage re-validates eligibility.
* Only scanned (changed) images are scanned in a given build; carried images inherit their own release's result.

## Build, cache, disk

* `scripts/ci/build-image.sh` keeps the per-image `--cache-from/--cache-to type=registry,…:buildcache,mode=max`.
  Cache **export** failures are non-fatal (`ignore-error=true`) and never change the pushed image; a
  missing cache is a normal cold build; an **unusable** cache causes one clean retry without `--cache-from`.
* Images go straight to the registry (`--push`); there is no `--load`, so nothing is duplicated in the Docker store.
* `scripts/ci/disk-guard.sh`: removes stopped containers and **dangling** images only, caps the BuildKit
  cache (`BUILDKIT_CACHE_KEEP_GB`, tightened if space is low), and **stops the pipeline** if free space on
  the Docker data dir or workspace is below `MIN_FREE_GB` (default 15 GB). Never `prune -a`.
  Registry-VM disk is not visible to Jenkins: monitor it, and garbage-collect `:buildcache`/`:cand-*` tags there.

## Deploy and rollback (production host)

`DEPLOY_TO_PROD=true` (needs scan on, gate enforced, commit = tip of `Prod-Sid`) runs
`scripts/ci/deploy-release.sh`: fast-forward the production checkout to the release commit, copy the
manifest, then `make prod-deploy … RELEASE_MANIFEST=… RELEASE_MANIFEST_SHA256=…`.

`make prod-deploy` with a manifest: verifies checksum / commit / completeness / eligibility **before
touching anything**, pins every service to `image@digest` through a generated compose override
(`.deploy/releases/<id>/docker-compose.release.yml`), pulls, rolls, and only then declares success after:
container health → nginx bundle readiness → edge + real-browser smoke test → public `/api/*/healthz`
probes → **every running container's image equals its manifest digest**.

Any failure → automatic rollback: the **previous release's manifest** is restored by digest (pull + up +
the same health/smoke/digest checks). No build, no BuildKit, no tags, no `:latest`. The first digest
release adopts the digests of the currently running images as its rollback target; if those can't be
read (images built locally on that host), rollback falls back to the previous tag and says so.
The deploy's last line tells Jenkins the outcome: `DEPLOYED`, `ROLLED_BACK`, `ROLLBACK_FAILED` (page a human),
`FAILED`, or `NOT_DEPLOYED`.

`.deploy/last-good-release` (`<release-id> <image-tag>`) is written just before `.deploy/last-good`
and is honoured only while its tag equals `last-good`, so a later non-release deploy can't mislead rollback.

## Credentials

| Credential | Held by | Permission |
|---|---|---|
| `docker-registry` | Jenkins → Build VM only | registry **push** (also used for cache and verification) |
| `docker-registry-pull` | the production host's own `docker login`; Jenkins only for the probe | registry **pull** only. Before each deploy Jenkins proves it can pull and is refused a blob upload (`VERIFY_DEPLOYER_READONLY`) |
| `prod-ssh` | bound only in the deploy step | SSH to the production host |

## Operating notes

* Agent label `build-vm` needs docker, buildx, node ≥ 20, git, make, trivy, and the existing quality-gate tools.
* `Jenkinsfile` is in `GLOBAL_PATHS`, so the first run of this pipeline rebuilds every image.
* The tooling is tested without Jenkins: `make check-ci-scripts` (stub docker/ssh/registry; also covers the
  Makefile's digest deploy and rollback logic).
* Manual deploy of a manifest: `make prod-deploy IMAGE_TAG=<sha> REGISTRY=<host> NAMESPACE=blisswork RELEASE_MANIFEST=<file> RELEASE_MANIFEST_SHA256=$(sha256sum <file> | cut -d' ' -f1)`.

## Image retention (1 current + 1 previous)

On the production host each service keeps **at most two image versions**: the current one and the
immediately previous one (the rollback target). Everything older is removed after a deploy has
passed health and smoke checks. One setting in the `Makefile` drives both prune paths
(`MAX_CURRENT_IMAGES := 1`, `MAX_PREVIOUS_IMAGES := 1`, `MAX_TOTAL_IMAGE_VERSIONS` = 2):

* `KEEP_IMAGE_TAGS` (SHA-tagged images, `make prod-deploy` / `make prod-prune`) and
  `KEEP_RELEASES` (digest releases, `rel_prune`) both default to it.
* The tag being deployed, the live `last-good` tag and the previous `last-good` tag are protected
  and counted against the window **first**; only the remaining slots go to the newest other tags.
  A leftover tag/manifest from a failed deploy therefore never evicts the real rollback image, and
  the window is never exceeded. For digest releases the active and rollback releases are
  authoritative; an image digest still used by a kept release is never removed.
* `latest`, untagged images and the build cache are never touched by this (see `disk-guard.sh`).
* Pruning is idempotent and `docker rmi` failures are ignored, so the next deploy or `make prod-prune`
  retries them. Nothing is removed before the new release has been promoted to `last-good`.
* Consequence: rollback depth is one release. Overriding `KEEP_IMAGE_TAGS`/`KEEP_RELEASES` on the
  command line deliberately widens it.
* The registry's own `:cand-*`/`:buildcache` tags are separate and still need Registry-VM garbage
  collection (see above); this policy only governs the images on the production host.
