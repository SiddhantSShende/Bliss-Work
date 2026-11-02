# Phase 5.8 — Gate A: Phase 5.6 Instrumentation Deployment

## 1. Executive Summary

**Gate A was not executed.** Pre-deployment analysis surfaced a procedural
conflict between this phase's own constraints and the repository's only
established production deployment procedure, and the user elected to stop
and report rather than resolve it unilaterally. No image was built, no
container was recreated, and no production service state changed as a
result of this phase.

The conflict: `make prod-deploy` — the sole documented, automated
production deployment path (`Makefile`, `deploy_run`/`deploy_guard`) —
requires the working tree to be clean (or `DEPLOY_ALLOW_DIRTY=1`, which it
documents as "Never set this in CI") and derives its immutable `IMAGE_TAG`
from `git rev-parse --short HEAD`, then requires that tag to resolve to a
real, existing git commit distinct from the already-recorded known-good
tag. The Phase 5.6 instrumentation exists only as uncommitted working-tree
changes, and this phase's brief explicitly states "Do not stage or commit
changes." Those two constraints cannot both be satisfied by the
established procedure as written.

Three resolutions were offered to the user (commit only the Phase 5.6
files and use `make prod-deploy`; bypass the guard entirely with manual
`docker compose build`/`up`; or stop and report). The user chose to stop
and report the conflict without deploying.

Everything below Section 2 is read-only analysis and baseline measurement,
all completed before the conflict was raised and before any decision to
halt. Nothing in this phase modified git state, images, containers, or
configuration.

## 2. Pre-deployment Working-Tree Assessment

`git status --short` at the start of this phase matched the state left by
Phase 5.7, with no unexpected changes:

- The concurrent mobile session's edits under `apps/mobile/**`, plus
  `package.json`/`package-lock.json` and `packages/shared/src/**`, remain
  present and untouched.
- A concurrent session's edits to `docs/SECURITY.md` and ten
  `services/messaging-svc/internal/store/*.go` files (unrelated to Phase
  5.6/5.8) remain present and untouched.
- This phase's own area of interest — the five Phase 5.6 files
  (`services/shared/crypto/crypto.py`, `services/shared/crypto/pyproject.toml`,
  `services/shared/db_pool_metrics/db_pool_metrics.py`,
  `services/auth-svc/app/db.py`,
  `services/messaging-svc/internal/crypto/crypto.go`) plus their new test
  files and the new `metrics.go` — is present exactly as Phase 5.6 left it.
- `git stash list` still shows `stash@{0}: recovered: WIP on Prod-Sid:
  6117c7b9 (lost during concurrent stash pop)` as the first entry, untouched.

No file was modified, staged, or committed during this phase. No
`git stash`, `git reset`, `git clean`, or destructive checkout was run.

## 3. Deployment Scope and Service Matrix

Confirmed by direct inspection of each service's Dockerfile `COPY`
directives and application imports (not assumed from Phase 5.6's own
description):

| Service | Instrumentation required | Evidence | Image rebuild | Recreation required |
|---|---|---|---|---|
| auth-svc | Python crypto (shared lib) + DB-pool histogram | `app/db.py` imports `instrument_pool_acquire_duration`; `Dockerfile` COPYs `services/shared/crypto` and `services/shared/db_pool_metrics` | Yes | Yes |
| messaging-svc | Go crypto DEK-cache metrics | `internal/crypto/crypto.go`/`metrics.go` modified directly; compiled into the service binary | Yes | Yes |
| task-svc | Python crypto (shared lib) only | Imports `crypto`/`init_cryptor` across `app/consumer.py`, `app/routes/*.py`; Dockerfile COPYs `services/shared/crypto` | Yes | Yes |
| integrations-svc | Python crypto (shared lib) only | Imports `crypto` across `app/identities.py`, `app/outbound.py`, `app/routes/*.py`; Dockerfile COPYs `services/shared/crypto` | Yes | Yes |
| telemetry-svc | Python crypto (shared lib) only | Imports `crypto` in `app/ingest.py`, `app/sessions.py`, `app/org_purge.py`; Dockerfile COPYs `services/shared/crypto` | Yes | Yes |

**sticky-svc was investigated and excluded**: `app/config.py` only
*mentions* `services/shared/crypto` in a comment; it does not import or use
the crypto package, and its Dockerfile does not COPY that directory. No
rebuild is required for it.

**billing-svc** imports `db_pool_metrics` (`app/db.py`) but not
`instrument_pool_acquire_duration` (only the pre-existing `instrument_pool`
call) — the Phase 5.6 histogram was wired into auth-svc only, per the
Phase 5.6 brief's scope. billing-svc also has no service entry in
`docker-compose.prod.yml` at all (confirmed in Phase 5.7's prior work), so
it is not part of the running production stack regardless.

task-svc, integrations-svc, and telemetry-svc need a rebuild not because
their own application code changed, but because `services/shared/crypto`
is `COPY`'d into their images at build time (confirmed in each
`Dockerfile`) and baked in as local package source, not installed from a
registry — so the new DEK-cache metrics code only reaches a running
instance via an image rebuild, identically to auth-svc and messaging-svc.

## 4. Baseline Measurements

Captured read-only, before any deployment decision:

**Running image tags** (`docker ps`, all five services, both replicas
where applicable):

```
task-board-prod-auth-svc-1          task-board/auth-svc:6117c7b9          Up 7 hours (healthy)
task-board-prod-auth-svc-2          task-board/auth-svc:6117c7b9          Up 7 hours (healthy)
task-board-prod-task-svc-1          task-board/task-svc:6117c7b9          Up 7 hours (healthy)
task-board-prod-task-svc-2          task-board/task-svc:6117c7b9          Up 7 hours (healthy)
task-board-prod-messaging-svc-1     task-board/messaging-svc:6117c7b9     Up 7 hours (healthy)
task-board-prod-messaging-svc-2     task-board/messaging-svc:6117c7b9     Up 7 hours (healthy)
task-board-prod-integrations-svc-1  task-board/integrations-svc:6117c7b9  Up 7 hours (healthy)
task-board-prod-integrations-svc-2  task-board/integrations-svc:6117c7b9  Up 7 hours (healthy)
task-board-prod-telemetry-svc-1     task-board/telemetry-svc:6117c7b9     Up 7 hours (healthy)
task-board-prod-telemetry-svc-2     task-board/telemetry-svc:6117c7b9     Up 7 hours (healthy)
```

All ten containers report `healthy`. `.deploy/last-good` contains
`6117c7b9`, consistent with every running tag above — the deploy pipeline's
own rollback bookkeeping agrees with what is actually running.

**New metric names — confirmed absent on every instance**, scraped
directly from each service's own `/metrics` endpoint inside its container
(auth-svc :8001, task-svc :8002, messaging-svc :8004, integrations-svc
:8005, telemetry-svc :8006):

- `dek_cache_hits_total` — absent on all five.
- `dek_cache_misses_total` — absent on all five.
- `dek_cache_lookup_duration_seconds` — absent on all five.
- `db_pool_acquire_duration_seconds` — absent (checked on auth-svc, the
  only service it was wired into).
- `db_pool_acquire_timeouts_total` — absent (same).

One pre-existing, unrelated metric was observed on messaging-svc —
`messaging_db_pool_acquire_duration_seconds_total{pool="primary"}
0.776200948` — a different, already-deployed pgx-pool counter, not a
Phase 5.6 metric; noted here only to show the scrape itself was working
and returning real data, not an empty response.

No synthetic traffic was generated to produce this measurement; it reads
whatever counters already existed from normal production traffic.

Container uptime, health status, and image tags above constitute the full
baseline. CPU/memory/error-rate/latency baselines were not captured in
additional depth because no deployment proceeded to compare them against.

## 5. Build Results

**Not performed.** No image was built for any of the five services.

## 6. Deployment Results

**Not performed.** No container was recreated. All ten running containers
(plus the two unrelated `admin-report-auth` and legacy
`task-board-{service}-1` containers observed in `docker ps`, which were not
investigated further as they are outside this phase's scope) remain exactly
as they were at the start of this phase.

## 7. Image IDs and Digests

No new images exist. The current, unchanged image per service (confirmed
via `docker ps`):

| Service | Current image:tag |
|---|---|
| auth-svc | `task-board/auth-svc:6117c7b9` |
| task-svc | `task-board/task-svc:6117c7b9` |
| messaging-svc | `task-board/messaging-svc:6117c7b9` |
| integrations-svc | `task-board/integrations-svc:6117c7b9` |
| telemetry-svc | `task-board/telemetry-svc:6117c7b9` |

## 8. Post-deployment Metric Verification

**Not applicable** — no deployment occurred. Section 4's baseline scrape
is the only metric data collected in this phase, and it confirms the
Phase 5.6 metrics remain absent in production, unchanged from Phase 5.7's
finding.

## 9. Health and Regression Verification

**Not applicable** — no deployment occurred, so there is nothing to
compare against a post-deployment state. All five services' containers
remained `healthy` throughout this phase's (read-only) investigation.

## 10. Rollback Details

**Not applicable** — no deployment occurred, so no rollback is needed.
For reference, the deployment pipeline's own rollback bookkeeping
(`.deploy/last-good` = `6117c7b9`) is unchanged and still correct.

## 11. Services Not Deployed and Reasons

All five in-scope services (auth-svc, task-svc, messaging-svc,
integrations-svc, telemetry-svc) were not deployed, for the single reason
described in Section 1 and detailed below:

### The procedural conflict, in full

`make prod-deploy`'s `deploy_guard` (Makefile) refuses to proceed with a
dirty working tree:

```
if [ -n "$dirty" ]; then
    ...
    die "Refusing to deploy: the working tree has $count uncommitted change(s) (above). Commit, stash, or merge it first."
fi
```

It can be bypassed with `DEPLOY_ALLOW_DIRTY=1`, but the Makefile's own
comment next to that flag reads "Never set this in CI" — this is
documented as a deliberate, human-supervised escape hatch, not a standard
path.

Even with that bypass, `deploy_run` derives the image tag from the current
commit and insists it resolve to a real commit distinct from the already
recorded one:

```
IMAGE_TAG="${REQUESTED_TAG:-$(git rev-parse --short HEAD)}"
...
candidate_sha="$(git rev-parse "$IMAGE_TAG^{commit}" 2>/dev/null || true)"
[ "$candidate_sha" = "$new_sha" ] || die "Candidate image tag '$IMAGE_TAG' must resolve to deployed commit $new_sha."
if [ -n "$prev_tag" ] && [ "$IMAGE_TAG" = "$prev_tag" ]; then
    die "Candidate tag '$IMAGE_TAG' is the current known-good tag; refusing to overwrite the rollback image. Use a new immutable tag."
fi
```

Since the current `HEAD` is still `6117c7b9` — the exact tag already
recorded as the known-good release in `.deploy/last-good` — and the Phase
5.6 code is uncommitted, there is no way to produce a new, resolvable,
non-colliding immutable tag through this pipeline without creating a new
git commit.

This is a direct conflict with Phase 5.8's own instruction, "Do not stage
or commit changes." It is not a workaround-able implementation detail —
it is the documented design of the only production deployment procedure
this repository has (see also prior memory: deploys are done "by hand" per
`make prod-deploy`, not via any other script).

### Options presented to the user

1. Commit the five Phase 5.6 files only (leaving all other uncommitted
   work — mobile, concurrent-session store.go edits, etc. — untouched),
   giving `make prod-deploy` a real commit to tag and roll back against.
2. Bypass `make prod-deploy` entirely: build and recreate the five
   services by hand with direct `docker compose build`/`up` commands,
   manually reimplementing the health/rollback/smoke-test safeguards the
   automated pipeline would otherwise provide.
3. Stop and report the conflict without deploying.

**The user selected option 3.** No commit was made, no manual bypass was
attempted, and no image was built.

## 12. Outstanding Observability Gaps

Unchanged from Phase 5.7:

- None of the Phase 5.6 metrics are visible in production.
- OpenTelemetry tracing remains inactive (Gate C, not addressed here).
- Prometheus has not been reconfigured (Gate B, not addressed here).
- cAdvisor has not been upgraded (Gate D, not addressed here).

Additionally, this phase surfaces a new, process-level gap: there is
currently no documented way to deploy an uncommitted change to production
through the established pipeline. Any future phase that needs to ship
code without committing first will hit the identical blocker. Resolving
this (by deciding, as a project policy, whether instrumentation-only
changes may be committed ahead of a broader review, or by defining an
explicit manual-deploy procedure for this situation) is a prerequisite for
Gate A, not something this phase can resolve on its own.

## 13. Explicit Confirmation That Gates B, C, and D Were Not Executed

- **Gate B (Prometheus):** Not touched. `prometheus.yml` was not edited
  in this phase. Prometheus was not reloaded or restarted.
- **Gate C (OpenTelemetry):** Not touched. `.env.prod` was not edited. No
  OTEL environment variable was set or changed. No service was recreated
  for tracing purposes.
- **Gate D (cAdvisor):** Not touched. cAdvisor was not upgraded, and no
  Docker/containerd configuration was changed.

## Final Verification

- Only one new file was created by this phase: this report
  (`docs/PERFORMANCE_PHASE_5_8_REPORT.md`). `git status --short` confirms
  no other file changed.
- No application service was rebuilt, recreated, or restarted.
- No production environment configuration was modified.
- Prometheus was not reloaded.
- OTEL tracing was not activated.
- cAdvisor was not upgraded.
- Docker and containerd configuration remained untouched.
- No production synthetic traffic was generated.
- Concurrent-session changes (`apps/mobile/**`, `docs/SECURITY.md`, the
  ten `services/messaging-svc/internal/store/*.go` files, etc.) remain
  present and untouched.
- The recovered named stash (`stash@{0}: recovered: WIP on Prod-Sid:
  6117c7b9 (lost during concurrent stash pop)`) remains present and
  untouched.
- No destructive Git operation occurred. Nothing was staged or committed.
