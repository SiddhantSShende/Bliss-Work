# Docker & Container Optimization Report

Date: 2026-11-04 · Branch: `Prod-Sid` · Scope: repository files only. **Nothing was deployed, committed, pushed, restarted, pruned or deleted** on the production stack. All runtime tests used scratch containers with `bwopt-*` names or `bw-opt/*` image tags (since removed), on a network-less or isolated setup.

Legend: **[M]** measured on this host · **[P]** projected from a measurement (arithmetic shown) · **[–]** not measured.

---

## 1. Executive summary

The images and Compose files were already in good shape: digest-pinned bases, multi-stage builds, non-root uid 10001, `cap_drop: ALL`, read-only root filesystems, per-service memory/CPU limits that track real usage. The remaining waste was concentrated in a few specific places, and I changed only those.

| # | Finding | Change | Result |
|---|---|---|---|
| 1 | `COPY` followed by `RUN chown -R` stores every binary twice | `COPY --chown` in 4 Go Dockerfiles | messaging-svc 241→129 MB, notification-svc 107→62 MB, sticky-relay 42.5→30.1 MB **[M]** |
| 2 | graph-gw installed every workspace's dependencies (React, exceljs, koffi, …) and then duplicated them with `chown -R` | scoped `npm ci --workspace` + `COPY --chown` | **1.04 GB → 385 MB [M]**, same behaviour under prod flags |
| 3 | **No log rotation anywhere.** 4.6 GB of logs on a 97 %-full disk, one container at 1.8 GB | `json-file` 10 MB × 3 on app + observability services | bounded at 30 MB/container; rotation proven on this Docker **[M]** |
| 4 | Python healthcheck spawns a shell + a Python importing `urllib` every 10 s: ~70–80 % of each Python replica's lifetime CPU | exec-form socket probe, same pass/fail contract | 410 → 191 ms CPU per probe (−60 % net of exec overhead) **[M]**; ≈0.26 core fleet-wide **[P]** |

Not done, and why, is in §13. Headline: `no-new-privileges` **cannot** be enabled on this host (§13.1), and the host disk is at 97 % for reasons that are outside what this task was allowed to touch (§12).

## 2. Container inventory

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

## 3. Image sizes before / after

| Image | Before | After | Δ |
|---|---|---|---|
| graph-gw | 1,044,360,353 B | 385,388,824 B | **−628 MiB (−63 %)** |
| messaging-svc | 240,523,421 B | 129,131,865 B | −106 MiB (−46 %) |
| notification-svc | 106,677,382 B | 62,186,036 B | −42 MiB (−42 %) |
| sticky-relay | 42,489,068 B | 30,088,169 B | −11 MiB (−29 %) |
| **Sum of the four deployed** | 1,434 MB | 607 MB | **−787 MiB** |

"Before" is the deployed `99244974` image; its Dockerfile is identical to `HEAD` for these services (`git diff 99244974 HEAD` shows only `apps/web/Dockerfile` differs), so the comparison is like-for-like. Not built or compared: all Python images, ws-gateway, doc-converter, caddy, web (unchanged).

## 4. Memory — before / after

No production container was changed, so there is no production "after". Scratch comparison, same flags as prod (`--read-only --tmpfs /tmp --cap-drop ALL`), no network:

| graph-gw | Old image | New image |
|---|---|---|
| Idle RSS after 10 s | 93.1 MiB | 88.4 MiB (**within noise; not claimed as a win**) |
| PIDs | 44 | 44 |
| First healthy probe | 3.70 s | 3.67 s |
| `/healthz`, `/metrics`, `/graphql` 400 | identical | identical |

Memory limits were **not** lowered anywhere (§13).

## 5. CPU — before / after

**Finding [M]:** for auth-svc-1, task-svc-1 and integrations-svc-1 (uptime 32 h), cgroup CPU was 5,123 / 5,951 / 5,403 s, of which the main process used only 945 / 1,772 / 1,222 s. The remaining **~4,180 s is identical in all three** — a fixed per-replica cost. That matches the healthcheck: 115,000 s ÷ 10 s ≈ 11,500 probes × ~0.36 s. I attribute it to the probe by that arithmetic and by the benchmark below; I did not isolate it with a profiler.

| Probe (against real uvicorn, 60 runs, 0 failures) | CPU / probe |
|---|---|
| no-op `docker exec` (floor) | 43 ms |
| **current** `CMD-SHELL python -c "import urllib.request…"` | **410 ms** |
| **new** `CMD python -I -S -c <socket>` | **191 ms** |

Net of the floor: 367 → 148 ms (−60 %). At a 10 s interval that is 2.2 % of a core per replica; × 12 replicas on the `readyz` probe ≈ **0.26 core [P]**. Not yet observed in prod.

Idle CPU otherwise: in 4 samples ~6 s apart, one Python replica at a time spiked to 11–42 % while the rest sat near 1 % (a periodic job; cadence not measured, source not investigated).

## 6. Build time

graph-gw (new Dockerfile, warm base layers): 28.8 s wall. The four Go builds: 76 / 49 / 27 / 35 s. **No "before" build was run**, so no build-time improvement is claimed. Build disk cost is a real constraint (§12).

## 7. Dockerfile modifications

All paths under `Bliss-Work/`. Risk common to all five: none functional — ownership/permissions verified identical by hash (`ls -ldn` of `/app`, binaries, media volume matched the deployed image).

| File | Previous | New | Reason / measured benefit |
|---|---|---|---|
| `services/messaging-svc/Dockerfile` | `COPY` ×4 binaries, then `RUN chown -R app:app /app` | `adduser … && mkdir -p /app && chown app:app /app`; `COPY --chown=app:app` ×4; trailing chown removed | chown layer was 82.1 MB of duplicate data. −106 MiB **[M]**. Media-volume `chown` untouched; verified writable as uid 10001. |
| `services/notification-svc/Dockerfile` | same pattern | same fix | −42 MiB **[M]** |
| `services/sticky-relay/Dockerfile` | same pattern | same fix | −11 MiB **[M]** |
| `services/region-bridge/Dockerfile` | same pattern | same fix | Same mechanism; not deployed so no baseline |
| `services/graph-gw/Dockerfile` | `npm ci --omit=dev --ignore-scripts` (all workspaces); `RUN chown -R appuser /workspace` after 4 `COPY` | `npm ci … --workspace=@taskboard/graph-gw`; `COPY --chown=appuser:appuser`; `/workspace` created+owned with the user | `node_modules` 309 → 100 MB, 202 → 63 packages; chown layer was 344 MB. −628 MiB **[M]**. Lockfile still authoritative, versions unchanged. |

graph-gw extra risk: a scoped install could drop a dependency that only loads lazily. I tested tracing-enabled and `/graphql` paths specifically. The one failure found (`module-details-from-path`, §12.4) is **identical in the old image**.

## 8. Compose modifications

| File | Previous | New | Reason / benefit / risk |
|---|---|---|---|
| `docker-compose.prod.yml` | no `logging:` anywhere; daemon default `json-file`, no cap | `x-logging` anchor (`json-file`, 10m × 3) applied via `x-svc-defaults` (app services, incl. profile-gated `delivery-svc`) + `doc-converter` + 11 observability services = 24 resolved | Bounds each at 30 MB. Rotation proven on this Docker: ~20 MB of output → 3 files, 2.6 MB **[M]**. No consumer reads raw log files (no promtail/filelog) — grepped. **Risk:** changing `logging:` makes `compose up` recreate that container; app services already recreate every deploy (`IMAGE_TAG`). Observability containers recreate only if someone runs `up` for them (stateless, named volumes kept). |
| `docker-compose.prod.yml` | 6 × `CMD-SHELL python -c "import urllib.request…"` (auth, task, integrations, billing, telemetry, sticky-svc) | exec-form `CMD python -I -S -c <socket GET /readyz, pass only on 200>`; explanatory comment added | −60 % CPU per probe **[M]**. Semantics verified against real uvicorn: ready → 0, 503 → 1, wrong port → 1. Resolved string checked through `compose config` (CRLF literal intact, parses). **Risk:** a probe bug would show as unhealthy and stall `depends_on`; mitigated by the real-uvicorn test. |
| `docker-compose.yml` (dev) | same | same logging scope (12 of 17 services; stateful infra untouched) + same probe for 5 services | Dev stack has a 1.8 GB integrations-svc log on this host. |

Validated with `docker compose --env-file .env [--env-file .env.prod] -f … config -q` (exit 0 for both; output not printed because `config` emits real secrets).

## 9. Dependency reductions

- graph-gw: 139 packages removed from the image (202 → 63), all belonging to `apps/web`, `apps/desktop`, `packages/{app,ui}`: `emoji-picker-react` 41 MB, `lucide-react` 37, `koffi` 28, `exceljs` 23, `livekit-client` 15, `react-dom` 8, among others. Verified by listing the old image, not by import-grepping.
- Python: venv is 178 MB; largest are sqlalchemy 22, grpc 19, uvloop 16, cryptography 16, pillow 14+7, asyncpg 14. All are used by declared requirements. Only `pip` (13 MB) is removable; not done (§13).

## 10. Security

No control was weakened. Improvements: bounded logs remove a disk-exhaustion/availability risk; unchanged: non-root uid 10001, `cap_drop ALL`, read-only rootfs, tmpfs `/tmp`, digest-pinned bases, `--ignore-scripts` on the Node install. graph-gw now ships ~139 fewer packages, which shrinks supply-chain surface. **Not performed:** image vulnerability scan, SBOM, provenance (no scanner was run; none was verified present).

## 11. Tests executed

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

## 12. Failed tests and unresolved issues (all pre-existing or environmental)

1. **Host disk 97 % (6.9 GB free at start, ~4.3 GB now).** `docker system df`: build cache 19.8 GB, volumes 30.8 GB (25 GB reclaimable, 356 volumes, 23 active), images 22 GB (11 GB reclaimable). Each Go build cost ≈0.7 GB. I did **not** prune (forbidden). This needs an operator decision and is the largest operational risk found.
2. **4.6 GB of container logs.** Largest: dev integrations-svc 1.8 GB, prod cadvisor 1.6 GB, telemetry-svc (dev) 313 MB, prod postgres 205 MB. The Compose fix only takes effect when each container is recreated; existing files are not truncated.
3. Dev `task-board-sticky-relay-1` is crash-looping (`Restarting (1)`, running an untagged image). Not investigated.
4. graph-gw: `tracing_start_failed … Cannot find module 'module-details-from-path'` when `OTEL_EXPORTER_OTLP_ENDPOINT` is set. The lockfile has no entry for it. Latent: prod runs `tracing_disabled`, so nobody sees it yet. Needs a lockfile fix (out of scope).
5. `services/messaging-svc/migrations`: two files numbered `0034` (`0034_idempotency_state.sql`, `0034_message_stars.sql`), committed. Fails `check-migrations`; may trip a deploy gate.
6. Jenkins `IMAGES` map: `billing-svc` is deployed but never built/pushed by Jenkins; `services/shared/db_pool_metrics`, `kafka_stuck_metrics` and `patches/` aren't in any image's change-detection paths.
7. Per-service `.dockerignore` files (auth, task, … ) are inert: builds use the repo root as context, so only the root `.dockerignore` applies. Left in place.

## 13. Changes intentionally not implemented

1. **`no-new-privileges`** — on this host (snap Docker + AppArmor) it makes *every* container fail at exec, including bare `alpine sh` **[M]**. Enabling it would crash-loop the stack at the next deploy. The repo already warned about this in a comment; now verified host-wide. Re-test before any Docker reinstall.
2. **`pids_limit`** — no peak-PID data; graph-gw alone runs 44–45 PIDs and the stack has had `RLIMIT_NPROC` trouble before. A guessed limit is exactly what the brief prohibits.
3. **Lowering memory limits** — all services run at 2–60 % of limit except caddy (59 % of 128 MiB) and kafka (54 %). No peak data, so no reductions. Postgres (`shared_buffers` 1.5 GB) and Redis (AOF, 2 GB, `noeviction`) are deliberately tuned; left alone.
4. **`logging:` on postgres, redis, kafka, livekit, coturn, caddy, nginx** — would force their recreation on the next `deploy_core` (postgres has a known cert-owner trap on recreate). Use daemon-level `log-opts` instead.
5. **Healthcheck interval 10 s → 30 s with `start_interval`** — would cut probe CPU another ~3× but changes failure-detection latency; operator decision. Recommended follow-up.
6. **Python images**: no safe large win. `__pycache__` is kept deliberately (`PYTHONDONTWRITEBYTECODE=1`, so deleting it just moves compile cost to every start); removing `pip` saves 13 MB (3 %); no distroless Python matches 3.13. `chown -R /app` there is 1.8 MB.
7. **doc-converter (816 MB)** — LibreOffice + metric-compatible fonts are the product; trimming risks rendering fidelity.
8. **Go binaries / ws-gateway** — already `-trimpath -ldflags="-s -w"`, `CGO_ENABLED=0`; merging binaries would change behaviour.
9. Base-image swaps to distroless/scratch — images already use alpine 8 MB; wget is needed by healthchecks.

## 14. Remaining opportunities

Highest value first: (a) free disk (§12.1) and recreate cadvisor/postgres-exporter etc. so rotation applies; (b) daemon-level `log-opts`; (c) healthcheck interval/`start_interval`; (d) add BuildKit cache mounts for `pip`/Go modules (`PIP_NO_CACHE_DIR=1` currently re-downloads on every dependency change — not measured); (e) fix the graph-gw lockfile gap; (f) investigate the 10–40 % periodic CPU bursts across Python replicas; (g) check whether `nginx:1.27-alpine` is still a supported line (not verified); (h) run an image scanner.

## 15. Production deployment readiness

**Ready to deploy via the normal path, with caveats.** Every change is a file edit that takes effect at the next `make prod-deploy`; app containers are recreated by that anyway. Before deploying: resolve §12.5 (duplicate migration `0034`) and confirm free disk (builds need ~1 GB). First post-deploy checks: all six Python services reach `healthy` (new probe), `docker inspect … LogConfig` shows `max-size 10m`, graph-gw `/healthz`. **Rollback:** the seven edited files had no prior uncommitted changes, so `git checkout HEAD -- <file>` restores each exactly.

### Files changed by this work
`docker-compose.prod.yml`, `docker-compose.yml`, `services/graph-gw/Dockerfile`, `services/messaging-svc/Dockerfile`, `services/notification-svc/Dockerfile`, `services/sticky-relay/Dockerfile`, `services/region-bridge/Dockerfile`, and this report.
