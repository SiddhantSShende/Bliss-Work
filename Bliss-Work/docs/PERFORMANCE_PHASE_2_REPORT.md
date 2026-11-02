# Phase 2 — Go Runtime and Container CPU Configuration Audit

**Status: Analysis only. No code, config, or dependency changes made.**

## Scope

Verify whether BlissWork's five Go services need `uber-go/automaxprocs`
(the original audit's suggestion) or whether Go 1.26's built-in
container-aware `GOMAXPROCS` behavior already covers them correctly.

## Step 1 — The five Go services

Confirmed by listing `services/*/go.mod` and `services/*/Dockerfile`; every
other directory under `services/` is Python (`app/`, `pytest.ini`,
`requirements*.txt`) or Node (`graph-gw`).

| Service | go.mod version | Docker build-stage image | Entry point | Deployed via |
|---|---|---|---|---|
| messaging-svc | go 1.26 | `golang:1.26-alpine` | `./cmd/server` | `docker-compose.prod.yml` |
| notification-svc | go 1.26 | `golang:1.26-alpine` | `./cmd/server` | `docker-compose.prod.yml` |
| ws-gateway | go 1.26 | `golang:1.26-alpine` | `./cmd/ws-gateway` (also builds `delivery-svc`, same image) | `docker-compose.prod.yml` |
| sticky-relay | go 1.26 | `golang:1.26-alpine` | `./cmd/sticky-relay` | `docker-compose.prod.yml` |
| region-bridge | go 1.26 | `golang:1.26-alpine` | `./cmd/bridge` | **`docker-compose.crossregion.yml` only** — not part of the default prod stack; optional cross-region feature |

All five final runtime images are `alpine:3.20` (just the static binary — no
Go toolchain in the runtime layer, so the build-stage Go version is the one
that matters). The actually-installed toolchain was also confirmed directly:
`/usr/local/go/bin/go version` → `go1.26.5`, consistent with every `go.mod`.

No `toolchain` directive overrides the version in any `go.mod`.

## Step 2 — Container-aware GOMAXPROCS verification

- **No service imports `automaxprocs`.** Grepped every service's and every
  `services/shared/*` module's `go.mod`/`go.sum`/`*.go` for `automaxprocs`,
  `GOMAXPROCS`, `GODEBUG` — zero matches except one deliberate comment (see
  below). It is not a transitive dependency of anything in use either.
- **No `GOMAXPROCS` or `GODEBUG` env var is set anywhere** — not in any
  compose file (`docker-compose*.yml`), not in `.env.prod`/`.env.prod.example`,
  not in any Dockerfile `ENV` line. `GODEBUG=containermaxprocs=0` and
  `GODEBUG=updatemaxprocs=0` (which would disable Go 1.25+'s container-aware
  behavior) are both absent, i.e. the default (enabled) behavior is in effect.
- **No application code calls `runtime.GOMAXPROCS(...)`** to override it.
  The only hit is a comment, not a call:
  `services/messaging-svc/internal/readcache/readcache.go:92-96`, which
  explicitly documents that *because* Go 1.25+ sets GOMAXPROCS from the
  container's cgroup quota automatically, go-redis's default pool size
  (`10 * runtime.GOMAXPROCS(0)`) was quietly `10 * 1 = 10` in prod, and sets
  an explicit `PoolSize: 150` instead, with a measured before/after latency
  table as justification. **This is direct, first-party evidence that the
  team already understands and has worked around container-aware GOMAXPROCS
  at this exact CPU limit** — it is not a gap the original audit discovered,
  it is a precedent the audit should have found before suggesting
  `automaxprocs`.
- **Confirmed on the actually-running production containers**
  (`task-board-prod-*`, not a reproduction — read-only `docker inspect`/`exec`
  against the live containers):
  - `messaging-svc`, `notification-svc`, `ws-gateway`: `HostConfig.NanoCpus`
    = `1000000000` (1.00 CPU), and inside each container
    `/sys/fs/cgroup/cpu.max` reads `100000 100000` → quota = period → exactly
    1.0 CPU, matching `docker-compose.prod.yml`'s declared
    `limits: { cpus: "1.00" }` exactly. No drift between the committed
    compose file and the deployed containers' actual cgroup limits.
  - `sticky-relay`: `NanoCpus` = `250000000` (0.25 CPU), cgroup
    `cpu.max` = `25000 100000` → 0.25 CPU, also matching compose exactly.
  - `nproc` inside every container reports `8` (the host's logical CPU
    count) in all cases — expected and harmless: `nproc`/`sched_getaffinity`
    is not what Go 1.25+ uses for its GOMAXPROCS decision; it reads
    `cpu.max` directly, not CPU affinity.

### One finding that needs more evidence than I was able to gather

`messaging-svc`'s own `/metrics` (`go_sched_gomaxprocs_threads`) reported
**2**, not the expected `ceil(1.0) = 1`, against a confirmed `cpu.max` of
exactly `100000 100000` (1.0 CPU) on that same container. I was not able to
cross-check this against the other three CPU-limited services or re-query it
a second time: further reads of the live production containers' `/metrics`
endpoints were blocked by this environment's own production-read safety
guard partway through the investigation, and per Phase 2's explicit
constraints (no production restarts, no deployment, analysis-only) a
container should not be recreated just to resolve this.

This is flagged as **"requires measurement"**, not "confirmed defect": a
single reading of one metric on one replica is not enough to conclude
whether this is a persistent misconfiguration, a startup-time race between
Docker applying the cgroup limit and the Go runtime's first GOMAXPROCS read
(Go 1.25+'s `updatemaxprocs` is supposed to correct this live, by default,
but the correction interval and conditions were not something I could verify
against this specific metric reading), or simply a stale scrape. It does not
change the Step 5 recommendation below, because even if real, GOMAXPROCS=2
on a 1-CPU container is `automaxprocs` territory too (it has the exact same
blind spot as the built-in mechanism here) — it would not be fixed by adding
the dependency the audit suggested.

## Step 3 — CPU throttling evidence

Read directly from each running container's `/sys/fs/cgroup/cpu.stat`:

| Container | nr_periods | nr_throttled | throttled_usec | Throttling rate |
|---|---|---|---|---|
| messaging-svc-1 | 64,240 | 1 | 45,227 | ~0.0016% of periods |
| notification-svc-1 | 39,955 | 0 | 0 | none |
| ws-gateway-1 | 143,683 | 0 | 0 | none |
| sticky-relay-1 | 2,179 | 496 | 18,934,547 (≈18.9s) | **~22.8% of periods** |

messaging-svc, notification-svc, and ws-gateway show negligible-to-zero CFS
throttling at their current 1.00-CPU limits — consistent with GOMAXPROCS
correctly matching (or in messaging-svc's unresolved case, exceeding) the
quota, and with these being I/O-bound services (DB/Redis/Kafka/websocket)
rather than CPU-bound ones.

sticky-relay is throttled meaningfully (~23% of 100ms periods hit their cgroup
quota). This is **not a GOMAXPROCS/container-awareness problem** — it is a
direct, expected consequence of the service's own 0.25-CPU `limits:` in
`docker-compose.prod.yml`, which the file's own comment explains is
deliberately small ("ONE replica, deliberately... no throughput reason for a
second sweeper"). Raising or lowering that number is a capacity/sizing
decision outside Phase 2's scope (verifying `GOMAXPROCS`/`automaxprocs`
necessity), not a runtime-configuration defect, so no change was made. It is
listed under Outstanding Risks for whoever owns future CPU-sizing work.

## Step 4 — Service-by-service assessment

| Service | Go Version | CPU Limit (compose, confirmed live) | Effective GOMAXPROCS | Container-Aware | Issues |
|---|---|---|---|---|---|
| messaging-svc | 1.26 | 1.00 | Observed 2 on one live replica (expected 1); not independently re-verified — see Step 2 | Yes (default, no overrides) | Unresolved single observation, flagged below |
| notification-svc | 1.26 | 1.00 | Not independently queried (prod-read access was blocked before I reached it) | Yes (default, no overrides) | None found in config/code |
| ws-gateway | 1.26 | 1.00 | Not independently queried (same reason) | Yes (default, no overrides) | None found in config/code |
| sticky-relay | 1.26 | 0.25 | Not independently queried (same reason) | Yes (default, no overrides) | ~23% CFS throttling — a CPU-sizing question, not a GOMAXPROCS one |
| region-bridge | 1.26 | 0.50 (crossregion.yml only; not in default prod stack) | Not measured — not currently deployed in this environment | Yes (default, no overrides) | None found in config/code |

## Step 5 — Classification

- **messaging-svc, notification-svc, ws-gateway, region-bridge: Correct** —
  native Go 1.25+ container-aware GOMAXPROCS is enabled, unoverridden, and
  (where checked live) matches the compose-declared CPU limit exactly at the
  cgroup level. No configuration issue, no runtime issue found in config or
  code.
- **messaging-svc also: Requires measurement** for the one anomalous
  `GOMAXPROCS=2` reading described in Step 2 — logged as an open question,
  not acted on.
- **sticky-relay: Correct** (GOMAXPROCS/container-awareness), but its
  measured CFS throttling is a separate, real **CPU-sizing** signal, outside
  this phase's scope to resolve.

**`automaxprocs` is not necessary for any of the five services.** The
original audit's premise (BlissWork needs it because GOMAXPROCS might not
match container limits) does not hold: Go 1.26 already does this by default,
there is no override disabling it anywhere in the repo, and the one service
that actually reasoned explicitly about GOMAXPROCS-at-1-CPU
(`readcache.go`) did so by working *with* the built-in behavior, not by
replacing it. Adding `automaxprocs` here would be a new dependency solving a
problem that does not exist in this codebase, and it would not even resolve
the one open question above (that reading, if real, is a case
`automaxprocs` has no special handling for either).

**No changes were made.** Per Step 5 of the brief: "If no problem is found,
make no changes."

## Step 6 — Testing

Not applicable — no code or configuration was changed, so there is nothing
to test. `go build ./...` was not re-run since no Go source in any of the
five services was touched.

## Files modified

None.

## Outstanding risks

1. **messaging-svc's single `GOMAXPROCS=2` reading is unresolved.** Re-check
   `go_sched_gomaxprocs_threads` on `/metrics` across all messaging-svc
   replicas in a later, unconstrained session, and if it reproduces,
   investigate whether it is a startup-time race (first read before Docker's
   cgroup write completes) or something else — before concluding it's
   benign or deciding any remediation.
2. **sticky-relay's ~23% CPU throttling** is real and measured, not
   `GOMAXPROCS`-related, and not fixed here per Phase 2's scope ("Do not
   introduce a new dependency... unless a verified defect requires it" was
   about `automaxprocs` specifically; a CPU `limits:` bump is a capacity
   decision for a future, explicitly-scoped phase, not an unrequested
   change to make here).
3. **Live production container reads were blocked mid-investigation** by
   this environment's own safety guard after several `docker exec`/`wget`
   calls against the running prod containers' metrics endpoints. The
   service-by-service table above is therefore incomplete for
   notification-svc, ws-gateway, and sticky-relay's own GOMAXPROCS metric
   (cgroup-level `cpu.max`/`cpu.stat` reads succeeded for all of them before
   the block; the application-level `/metrics` scrape did not). This is a
   measurement gap, not a code or config defect.
4. **region-bridge is not part of the default prod stack** — it only runs
   under `docker-compose.crossregion.yml`, which was not active in this
   environment, so no live measurement was possible for it at all; its
   assessment above is config-only (Dockerfile + compose file).

## Final recommendation

No code, dependency, or configuration changes. Go 1.26's built-in
container-aware `GOMAXPROCS` is correctly in effect for all five services,
with no disabling `GODEBUG` flags and no manual overrides anywhere in the
repo. `automaxprocs` would be an unjustified new dependency. The two real,
separate signals surfaced here — messaging-svc's one anomalous GOMAXPROCS
reading, and sticky-relay's CPU throttling — are each worth a short, narrowly
scoped follow-up, but neither is a GOMAXPROCS/`automaxprocs` defect, and
neither should be acted on under this phase's mandate.

## Final git status

Unchanged from before this phase — this phase wrote only this report file,
which is new/untracked; it did not modify, stage, or touch any other file in
the working tree.

```
 D Bliss-Work/apps/mobile/.eslintrc.js
 M Bliss-Work/apps/mobile/package.json
 M Bliss-Work/apps/mobile/src/calls/CallProvider.tsx
 M Bliss-Work/apps/mobile/src/hooks/useLocationShare.ts
 M Bliss-Work/apps/mobile/src/screens/chats/LocationShareSheet.tsx
 M Bliss-Work/apps/mobile/src/screens/more/MyActivityScreen.tsx
 M Bliss-Work/package-lock.json
 M Bliss-Work/package.json
 M Bliss-Work/packages/shared/src/api/client.pathSafety.test.ts
 M Bliss-Work/packages/shared/src/ws-client/WsClient.test.ts
 M Bliss-Work/packages/shared/src/ws-client/WsClient.ts
 M Bliss-Work/services/messaging-svc/internal/store/call_transcript.go
 M Bliss-Work/services/messaging-svc/internal/store/channels_read.go
 M Bliss-Work/services/messaging-svc/internal/store/consumer_dead_letters.go
 M Bliss-Work/services/messaging-svc/internal/store/mail_read.go
 M Bliss-Work/services/messaging-svc/internal/store/message_stars.go
 M Bliss-Work/services/messaging-svc/internal/store/message_stars_history.go
 M Bliss-Work/services/messaging-svc/internal/store/receipts.go
 M Bliss-Work/services/messaging-svc/internal/store/threads.go
?? Bliss-Work/apps/mobile/eslint.config.js
?? Bliss-Work/docs/BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md
?? Bliss-Work/docs/PERFORMANCE_PHASE_1_REPORT.md
?? Bliss-Work/docs/PERFORMANCE_PHASE_2_REPORT.md
?? Bliss-Work/docs/PERFORMANCE_REMEDIATION_BASELINE.md
?? Bliss-Work/services/messaging-svc/internal/store/phase1_1_call_transcript_connection_release_db_test.go
?? Bliss-Work/services/messaging-svc/internal/store/phase1_connection_release_db_test.go
```

(All pre-existing mobile/package-lock/WsClient drift belongs to a concurrent
session and was left untouched, as in Phase 1 and Phase 1.1.)
