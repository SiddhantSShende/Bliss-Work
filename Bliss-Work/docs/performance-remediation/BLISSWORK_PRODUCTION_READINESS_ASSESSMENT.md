# Production readiness assessment

Date 2026-12-07 (stage 2; revised by the final review the same day) · Branch `Prod-Sid` · **Verdict: NOT DEPLOYABLE AS-IS; the code is READY FOR OWNER REVIEW, the release path is not.** Nothing in either stage was committed, pushed, deployed or applied to production. Status legend: **Implemented** · **Tested** · **Runtime verified** (observed in a running, isolated, non-production system) · **Deferred** · **Unverified** · **Blocked**.

## 1. Verdict by change

| Change | Code | Tests | Runtime (non-prod) | Production effect | Release risk |
|---|---|---|---|---|---|
| Kafka MaxWait → 1 s (ws-gateway, delivery-svc, notification-svc), `KAFKA_CONSUMER_MAX_WAIT_MS`, startup log | Implemented | Tested (Go, `-race`; ws-gateway real Kafka + Redis 258 ×2, 0 skips) | Verified at reader level and through the gateway fan-out → Redis → WebSocket path; rebalance/shutdown measured | **Unverified** | Low. Default changes on deploy; `Close()` ≈ 0.4–0.75 s longer; one env var restores the old values. **Do not raise the knob above ≈ 2.5 s without `stop_grace_period`** |
| task-svc shared HTTP client | Implemented | Tested (14 targeted, 618-pass suite, migration test via real Postgres) | Micro-benchmarked only | **Unverified** | Low–medium: first reuse of pooled connections to messaging-svc in production |
| livekit / emoji / browser-stickies out of the shell and first paint | Implemented | Tested (3017 app tests, boundary, chunk-load, chunk-failure) | Build graph measured and rebuilt | **Unverified** | **Medium**: a lazy-chunk failure would affect joining a meeting; a real join has **not** been run (gap A) |
| Scoped user labels (REST fallback), bounded to 4 requests in flight | Implemented | Tested (boundaries 199–401, peak ≤ 4, five strengthened tests) | Not run live | **Unverified** | Low–medium |
| Hidden-tab telemetry 30 s → 90 s | Implemented | Tested (fake clock) | Not run in a browser | **Unverified** | Low; 90 s leaves a 90 s margin against the 180 s session timeout |
| `/tasks/assigned` pagination | **Deferred** | – | – | – | – |
| Chat invalidation | **Deferred** | – | – | – | – |
| billing-svc retirement | **Blocked** (approval) | – | – | – | see isolation plan |

## 2. Deployment coupling analysis

Facts below were read from `Makefile` (`deploy_run`, `deploy_web_publish`, `deploy_rollback`), `.github/workflows/deploy-prod.yml`, `docker-compose.prod.yml`, the service `Dockerfile`s and `docs/billing/BILLING_SVC_DEPLOYMENT_ISOLATION_PLAN.md`. Nothing was executed against production.

### 2.1 How a release actually happens

* **Push is deploy.** `deploy-prod.yml` runs on CI success for a push to `Prod-Sid`. Pushing any commit ships everything on the branch.
* **One tag, all services.** `make prod-deploy` builds every built service image tagged with the checkout's commit (`IMAGE_TAG`), recreates the services, health-checks, smoke-tests, then writes `.deploy/last-good`. There is no per-service partial release in this path. (A digest-pinned "release" mode exists in `Makefile rel_*` and `scripts/ci`, built in an earlier session; it has never run in a real Jenkins.)
* **The web bundle is built from the live working tree, not from the image tag** (`web-builder` in `docker-compose.prod.yml`), then published to the nginx volume: new hashed files are added beside the old ones, `index.html` is swapped last, **then files the new build no longer ships are deleted**.
* **Currently deployed:** `.deploy/last-good` = `3d28c0ce`; HEAD is six commits ahead and the working tree carries other sessions' uncommitted work (including edits arriving while this review ran, §6 of the regression report). `.deploy/rust-active` lists `doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker`: **ws-gateway, notification-svc, task-svc, auth-svc and messaging-svc run their Go/Python implementations**, so the changes here are the code that actually runs.

### 2.2 What each change touches

| Change | Artifact that changes | Services rebuilt by the single-tag deploy | Services whose **behaviour** changes | Runtime dependency on another release |
|---|---|---|---|---|
| MaxWait + startup log | Go image(s) | `ws-gateway` (also builds `delivery-svc`, profile `routed`, not default), `notification-svc`; **also** `messaging-svc`, `sticky-relay`†, `region-bridge`, because they import `services/shared/kafkaauth` and every Go image copies that module | `ws-gateway`, `notification-svc` (and `delivery-svc` if the routed profile is on) | None. Reads one optional env var; no topic, group or broker change |
| task-svc client | Python image | `task-svc` | `task-svc` (connection reuse to messaging-svc; OTel httpx instrumentation is global and unchanged) | messaging-svc reachability only, as before |
| Frontend (lazy chunks, labels, telemetry) | Web bundle (and any desktop/mobile build that includes `packages/app`/`packages/shared`) | `web-builder` → nginx (web is not an image-tag artifact) | Browser clients | Labels: `GET /auth/users?ids=` (≤ 200 ids, org-scoped) **exists in the deployed revision `3d28c0ce`** (checked in git), so no backend release is required. Telemetry: server session timeout 180 s (`telemetry-svc`, Rust, active) needs no change |

† `sticky-relay` runs its **Rust** implementation in production (`rust-active`), so the rebuilt Go image is not in use there.

Consequences:

* The four change groups are **independent and backward compatible with each other and with the deployed backend**: new web ↔ old backend works (the endpoint already exists); old web ↔ new consumers works (Kafka-side only); task-svc is independent. There is no ordering constraint *between these changes*.
* The coupling that matters is **the pipeline, not the code**: shipping any of this ships the other six commits and the dirty working tree (§2.4).
* `packages/app` and `packages/shared` are also consumed by `apps/desktop` and `apps/mobile`. Their `tsc` passes (exit 0); their unit suites were **not run**. Those clients get the changes only when their own releases (desktop updater / EAS Update channel) are cut — a web deploy does not touch them.
* The three non-consumer Go services (`messaging-svc`, `sticky-relay`, `region-bridge`) pass build, vet and tests against the changed module; none calls the new API.

### 2.3 Frontend vs backend requirements

| Layer | Requires before it ships | Notes |
|---|---|---|
| Backend Go (MaxWait) | nothing; optional `KAFKA_CONSUMER_MAX_WAIT_MS` | Startup log line confirms the value in effect. Raising above ≈ 2.5 s needs `stop_grace_period` on `ws-gateway`/`notification-svc` (Docker default 10 s; `ws-gateway` drains ≤ 8 s then waits ≤ 5 s for the consumer) |
| Backend Python (task-svc) | nothing | Image rebuild only |
| Web | a clean source tree that matches the commit (rollback of the web bundle refuses otherwise); gap A and G browser checks passed on non-prod | **Stale-tab hazard:** the publish deletes old hashed chunks, so a tab opened before the deploy 404s any chunk it had not yet loaded. Route chunks are handled by `chunkReloadRecovery`/`lazyRoute`; `CallRoomLazy` has its own boundary; **the emoji picker and browser stickies, now lazy, did not — fixed in the final review (local `ErrorBoundary`) and tested** |

### 2.4 Rollback implications

* **Backend:** `make prod-rollback` redeploys the `.deploy/last-good` tag (images) and resets the checkout; with a dirty tree it uses `git reset --keep` and warns. Code rollback therefore also re-creates every service (single tag).
* **Web:** the rollback only rebuilds the bundle when the checked-out commit equals the rollback tag **and the tree is clean** (`deploy_rollback` refuses otherwise). The current checkout is dirty with other sessions' work, so a web rollback would need that work committed, stashed or moved first. Rolling the web back deletes the *new* hashed chunks, which gives open tabs the same stale-chunk 404 as above in reverse; the new boundaries and recovery code cover the lazy parts of this change.
* **MaxWait:** the fastest rollback is the env var (`250` ws-gateway / `500` notification-svc) — but that is an `.env.prod` edit plus a container recreate, i.e. a production change that needs the owner's authorization. Reverting the code requires a full release.
* **No data rollback exists:** no migration, schema, topic, consumer-group id or env file is part of this work. Consumer group ids are unchanged, so committed offsets carry over; a restart replays only un-committed offsets (≤ 2 duplicates in the rebalance experiment).

### 2.5 Safe release sequence (for the owner to run, **when authorized**)

0. **Separate the work.** Commit this patch on its own (patch file in §5) or carry it as a reviewed change set; resolve or fence the other sessions' work and the auth-svc hazard in the isolation plan (an `auth-svc` change in the six unshipped commits would suspend an organization whose trial ended 2026-12-04). Get a clean tree so rollback is possible.
1. **Non-production proof** of what is still Unverified: gap A (real meeting join), G (browser network log of `/login`), B/C (end-to-end latency), D at service level (§7 of the regression report). Do not release until A passes.
2. **Release in the narrowest unit the pipeline allows.** With today's single-tag deploy that is "everything"; prefer the digest-pinned release mode or a one-service-at-a-time path (isolation plan) so a problem is attributable.
3. **Within the release, order of observation** (all independent, listed lowest risk first): task-svc → notification-svc → ws-gateway (one replica at a time if more than one runs) → web bundle last, off-peak, because a web publish is the one step that invalidates open tabs.
4. **Per step, verify before continuing:** `docker logs <svc> | grep "kafka consumer MaxWait"` shows `max_wait_ms=1000 source=default valid=true`; consumer lag stays at 0; a WebSocket message reaches a client; Kafka container network falls toward ≈ 20 KB/s (ws-gateway) and ≈ 13.5 KB/s (notification); no chunk-load errors in browser telemetry; a test meeting joins from a fresh tab **and** from a tab opened before the web publish.
5. **Stop conditions:** consumer lag growing, startup line showing `valid=false`, shutdown logs showing "fan-out consumer did not stop within 5s", any `ChunkLoadError` outside the lazy boundaries, a meeting join failure.

## 3. Hard blockers to shipping

1. **Authorization.** The brief authorizes no commit, push or deploy; none was made.
2. **Deploy mechanism ships everything.** Single tag, push-is-deploy (§2.1): this work **cannot ship alone** through the normal path, and **pushing `Prod-Sid` today is unsafe** for reasons independent of this work (isolation plan §2).
3. **Shared working tree.** The production checkout is the deploy source and contains uncommitted work from other sessions that changes while others work (a compile break in `ws-gateway/internal/durable/retrier.go` appeared and was repaired by its owner during this review). My changes are isolated as a 53-file patch (34 modified, 19 new; §5).
4. **No non-production environment** with metrics, load or a browser exists on this host, so production-equivalent latency, memory, end-to-end delivery and meeting-join checks are **Unverified**.

## 4. Pre-release checklist

| # | Check | Owner | State |
|---|---|---|---|
| 1 | Review the patch (§5) and decide which parts ride the next release | owner | open |
| 2 | Real meeting join from the built *after* bundle (camera, mic, screen share, PiP); `CallRoom` loads on first join and not before; chunk-failure shows its own error UI (gap A) | engineer | **not done** |
| 3 | Emoji picker opens without layout shift; browser stickies still work; network log of `/login` has no `charts-*.js` (gap G) | engineer | not done (build-graph part done) |
| 4 | ws-gateway and notification-svc through the real binaries on a disposable broker: startup line, `docker stop` timing, no loss (gap D service level) | engineer | not done (reader level and gateway tests done) |
| 5 | messaging-svc → Kafka → ws-gateway → browser latency; notification Kafka → DB → push (gaps B, C) | engineer | not done |
| 6 | task-svc against a live messaging-svc: create task with channel assignees, create project, link channel; watch for connection-reset errors after idle periods | engineer | not done |
| 7 | Hide a tab for 10 min in a real browser; the session stays open (server `last_seen`) | engineer | not done |
| 8 | Decide whether to add `stop_grace_period` to `ws-gateway`/`notification-svc` (needed only if the knob is raised above ≈ 2.5 s) | owner | open |
| 9 | Resolve the single-tag/dirty-tree release problem (isolation plan) | owner | open |
| 10 | After deploy (when authorized): compare Kafka network (`docker stats`), consumer lag, web shell size against the benchmark report | operator | blocked |

## 5. Carry-forward and rollback of the work itself

Patch of only this work (generated from pre-edit snapshots, outside the repository): `/home/blisswork/projects/Bliss-Work-perf-remediation-2026-12-07.patch` — **53 files (34 modified, 19 new), documentation excluded**; the stage-2 version (46 files) is kept beside it as `….patch.stage2-superseded`. Paths begin `Bliss-Work/…`: `git apply` / `patch -p1` from the git root.

* `git apply -R --check` against the current working tree: **succeeds** (the patch exactly matches what was tested).
* `git apply --cached --check` against pristine `HEAD` (temporary index, worktree untouched): **52 of 53 files apply; `packages/shared/src/api/client.ts` does not**, because another session's uncommitted edits sit in the same region of that file. The patch therefore applies cleanly on top of the working tree it was made from, not on a bare checkout; carrying it elsewhere needs that one hunk re-based.
* Five modified files also contain other sessions' uncommitted edits relative to `HEAD` (`App.tsx`, `WorkspaceOverview.tsx`, `queryKeys.ts`, `client.ts`, `ws-gateway/cmd/ws-gateway/main.go`); the patch contains **only my** hunks, taken against the snapshot made before my first edit.

| Change | Rollback |
|---|---|
| MaxWait | `KAFKA_CONSUMER_MAX_WAIT_MS=250` (ws-gateway) / `500` (notification-svc) + recreate those services; or revert the files |
| task-svc client | revert `app/http_clients.py` (delete), `main.py`, `projects.py`, `routes/tasks_write.py` |
| Frontend | revert the listed files; rebuild web. Lazy chunks need no data migration |
| Telemetry | revert two constants / the file |
| Whole work | `git apply -R` using the patch file (it contains only this work's changes) |

## 6. Residual risks and known gaps

* Production figures for every improvement are projections from isolated reproductions, not observations.
* End-to-end latency through ws-gateway to a browser and through notification-svc (DB + push) was not measured; only the gateway's real-broker lifecycle tests ran.
* `httpx` shared client: connection reuse across messaging-svc restarts relies on httpx's keep-alive expiry (5 s) and stale-connection detection; a restart during a request maps to the same 503 as before; no retry policy was added.
* The scoped lookup moves a label upgrade one request later on report-driven screens (a username shows briefly, then the display name).
* Chromium's intensive throttling could stretch the hidden beacon to ≈ 120 s; still < 180 s.
* `Close()` and the delivery gap after a member leaves scale with MaxWait (§8 of the Kafka report); the allowed range tops out well above what the default 10 s Docker grace period tolerates.
* The earlier "ws-gateway tests ok" included skipped broker tests; corrected, and the skipped tests now ran (regression report §3.2).
* `test-pg`'s owner is unknown; `bliss-itest-*` remain running on the production VM (≈ 567 MiB total).
* Scratch build copies remain under `~/.cache/bliss-perf/{before,after,after2}` (≈ 3.3 GB); **not deleted** (no approval).

## 7. Is deployment advisable?

**No — not as the release path stands.** The code changes are individually low-to-medium risk, independently reversible and tested to the extent stated; the blockers are the single-tag/push-is-deploy mechanism, the dirty shared tree, and the Unverified meeting join (the one medium-risk item). Deploy only after: the owner authorizes it; the work is separated from the other six commits and the auth-svc trial hazard; gap A and G browser checks pass on non-production; and the post-deploy verification and stop conditions in §2.5 are agreed.
