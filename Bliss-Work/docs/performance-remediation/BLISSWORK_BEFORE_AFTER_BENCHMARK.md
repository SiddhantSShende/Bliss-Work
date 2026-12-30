# Before / after benchmark (stage-2 performance remediation, 2026-12-07)

**Audience:** engineers and operators who need the measured numbers behind the stage-2 performance changes, and the method that produced each. **Purpose:** the single record of every before/after value, how it was obtained, and what was never measured. Decisions, implementation and release status are in [BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md](BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md) (the master report; this file is cited by `packages/app/src/lib/livekitBoundary.test.ts`, so the path is an interface).

Date of measurement 2026-12-07. At that date the changes were local, uncommitted and undeployed; nothing was measured on production after the change. Status 2026-12-30: the changed files are in `HEAD` (first commit `b99459f9`, 2026-12-08); the numbers below are unchanged records of the 2026-12-07 runs, not re-measured. Every value is labelled with how it was obtained. Anything not obtained is **UNVERIFIED**; no value was estimated or interpolated.

Status legend: **Runtime verified** (observed in a running isolated system) · **Tested** (assertion in an executed automated test) · **Build-graph measured** (computed from a production build's files) · **Unverified** · **Deferred** · **Blocked**.

## 1. Environment and method

* **Host.** The production VM (shared); heavy work run one task at a time, Kafka latency runs not overlapped with builds or tests. Memory available at start of builds ≈ 15.8 GB.
* **Bundles.** Two scratch copies of the web workspaces under `/home/blisswork/.cache/bliss-perf/{before,after}` (the directories still exist on this VM, checked 2026-12-30, with `after2`): *before* = the pre-edit snapshot of every changed file overlaid on the working tree (other sessions' uncommitted work present in both); *after* = the working tree. Both built with `npx vite build` in `apps/web`, placeholder service URLs (`https://app.example.test`, `VITE_GRAPH_BASE` set as in the deployed bundle). "Static closure" = the entry plus the chunks it reaches through static `from"./x.js"` / `import"./x.js"` edges (what the browser must download before the route renders); dynamic `import()` edges are **not** followed. Gzip is level 6 per file (a proxy for transfer size, not a measured network transfer). Scripts `closure.py` (shell closure) and `routes.py` (per-route table) lived in the session scratchpad and are gone.
* **Final-review rebuild.** After the last source edits (error boundaries around the lazy emoji picker and browser stickies, `usersByIds` concurrency cap) the *after* bundle was rebuilt from the then-current tree into `/home/blisswork/.cache/bliss-perf/after2` (same placeholder URLs; 20.3 s). The tables use the **earlier** `after` build; the rebuild differs by ≤ 0.4 kB (shell 1565.7 vs 1565.4 kB raw; first paint 1284.8 vs 1284.6; gzip identical).
* **Kafka.** Disposable `apache/kafka:3.9.0`, 1 broker, KRaft, data on tmpfs, 6 topics × 12 partitions, Docker `--internal` network with no route off the host; container memory/CPU limits on the rig only. Consumers are the real `kafka-go v0.4.48` reader in the ws-gateway topology (5-topic group reader + 1 revoke reader) or the notification topology (4-topic group reader). Harness sources were scratchpad programs (`kexp`, `kexp2`, `kexp3`) and are gone; the tables in §4 are the record.
* **Telemetry.** Same test body run on both trees with fake timers.
* **task-svc client.** Micro-benchmark in `python:3.13-slim` with the service's pinned `httpx 0.28.1`, 200 iterations.

## 2. Summary table

| Metric | Before | After | Δ | How measured | Status |
|---|---|---|---|---|---|
| Signed-in shell static closure (entry + `AppShell`), raw | 2139.3 kB | 1565.4 kB | **−573.9 kB (−26.8 %)** | static closure walk of both builds | Build-graph measured |
| Signed-in shell static closure, gzip | 604.9 kB | 455.2 kB | **−149.7 kB (−24.7 %)** | same | Build-graph measured |
| Login/entry static closure, raw / gzip | 1407.7 / 397.8 kB | 1284.6 / 357.8 kB (rebuild `after2`: 1284.8 / 357.8) | −123.1 / −40.0 kB | same | Build-graph measured |
| `charts` chunk (framer-motion, 111.7 kB raw / 36.8 kB gz) in the first-paint closure | **yes** | **no** | removed from login/first paint | same; cause in §3.2 | Build-graph measured; browser network log **Unverified** |
| `livekit-client` in the shell closure | **yes** (inside a 577.8 kB / 152.4 kB gz chunk) | **no** (now in the lazily loaded `CallRoom` chunk, 649 kB) | removed from shell | file sizes + import edges | Build-graph measured |
| Chat channel-view route closure, raw / gzip | 2773.6 / 787.4 kB | 1873.2 / 557.3 kB | **−900.4 / −230.1 kB** | per-route closure | Build-graph measured |
| Emoji picker (327 kB) in chat route closure | yes | no (loads when the picker opens) | removed | per-route closure | Build-graph measured |
| Hidden-tab telemetry beacons per 30 min | 66 (max gap 30 s) | 20 (max gap 90 s) | **−70 %** | fake-timer test, both trees | Tested (real browser **Unverified**) |
| Idle Kafka traffic, ws-gateway topology, RX / TX | 79.7 / 80.3 KB/s (250 ms) | 20.1 / 20.1 KB/s (1 s) | **−75 %** | isolated broker, 60 s (§4.1) | Runtime verified (non-prod) |
| Idle Kafka traffic, notification topology, RX / TX | 27.0 / 27.1 KB/s (500 ms) | 13.5 / 13.6 KB/s (1 s) | **−50 %** | isolated broker, 60 s (§4.1) | Runtime verified (non-prod) |
| Broker CPU, ws-gateway topology | 9.37 % of a core | 3.47 % | −63 % (noisy) | `docker stats`-style sampling | Runtime verified, **indicative** |
| Kafka delivery latency p50 / p95 / p99 (steady) | 3.29 / 3.95 / 4.81 ms and 2.92 / 3.43 / 3.93 ms (250 ms, two runs) | 2.89 / 3.36 / 3.71 ms and 2.84 / 3.37 / 3.53 ms (1 s, two runs) | none beyond run-to-run spread | isolated broker, 5 msg/s (§4.2) | Runtime verified (non-prod) |
| Message loss / duplicates / final lag | 0 / 0 / 0 | 0 / 0 / 0 | none | sequence-numbered, 8 runs | Runtime verified (non-prod) |
| Graceful consumer `Close()` (ws-gateway topology) | 0.16–0.19 s (250 ms) | **0.40–0.75 s** (1 s) | **+0.2–0.55 s** | rebalance harness, §4.3 | Runtime verified (non-prod) |
| New member's first message after joining the group | 0.29–1.40 s (250 ms) | 1.77–1.83 s (1 s) | ≈ +0.4–1.5 s | same | Runtime verified (non-prod) |
| Longest delivery gap after a member leaves | 0.46–0.60 s | 0.40–1.29 s | up to +0.7 s | same | Runtime verified (non-prod) |
| Duplicates on rebalance (at-least-once) | 0–1 | 0–2 | +≤ 1 per rebalance | same | Runtime verified (non-prod) |
| task-svc → messaging-svc client cost per call | 10.48 ms event-loop CPU | 0.052 ms | −10.4 ms per call | micro-benchmark (§5) | Runtime verified (isolated) |
| Directory downloads on scoped label screens (no gateway) | 1 per screen | 0 (a request for the named ids only) | −1 | assertion in `userLabel.test.tsx` | Tested; production **Unverified** |
| Chat-message cache refetches per message | not measured | not changed | – | – | **Deferred / Unverified** |
| Task-list (`/tasks/assigned`) queries and bytes | not measured | not changed | – | – | **Deferred / Unverified** |
| API p50 / p95 / p99 (any service) | **UNVERIFIED** | **UNVERIFIED** | – | no non-production load environment and no Prometheus on this host | **Unverified / Blocked** |
| Container RAM / CPU after change | **UNVERIFIED** | **UNVERIFIED** | – | not deployed at measurement time | **Blocked** |
| WebSocket / notification delivery latency end to end | **UNVERIFIED** | **UNVERIFIED** | – | harness measures Kafka produce → reader return only | **Unverified** |

Broker CPU depended on JVM warm-up: a repeat of the notification 500 ms configuration read 3.68 % and 11.74 % (memory 904 vs 409 MiB). Use traffic, not CPU, as the headline.

## 3. Bundle detail

### 3.1 All JS (not just what loads first)

| | Before | After |
|---|---|---|
| JS chunks | 328 | 335 |
| Total JS, raw | 5312.1 kB | 5315.3 kB (+3.2 kB, chunk-split overhead; final rebuild 5315.7 kB) |

The change moves bytes **out of the shell**; it does not reduce total bytes shipped to a user who does open a meeting or the emoji picker (they download the same code, later).

### 3.2 Largest chunks, signed-in shell

| Before (raw / gz kB) | After (raw / gz kB) |
|---|---|
| `index` 864.2 / 245.0 | `index` 852.7 / 241.8 |
| **`AddPeopleDialog` 577.8 / 152.4** (contains `livekit-client`) | `AddPeopleDialog` 13.1 / 4.8 |
| `react` 258.5 / 81.9 | `react` 258.5 / 81.9 |
| `charts` 111.7 / 36.8 | `charts` 111.7 / 36.8 |
| `AppShell` 109.2 / 31.1 | `AppShell` 109.1 / 31.1 |
| – | (`CallRoom` 649 kB: **not** in the shell closure) |

**Why `charts` left first paint (established in the final review).** `apps/web/vite.config.ts` `manualChunks` puts `framer-motion` in `charts` (still true 2026-12-30: `if (id.includes("framer-motion")) return "charts"`); `App.tsx` statically imported the browser-stickies component, which statically imports `framer-motion`, so the chunk sat in the entry's static closure for every visitor including the login screen. `BrowserStickiesGate` now loads it lazily; it still loads when a screen that shows sticky notes mounts. This was a side effect of the lazy-loading change, not a separate fix. Verified on a rebuild from the then-current tree: first-paint closure files 5 → 4, `charts-*.js` absent. A real-browser network log of `/login` was **not** taken.

### 3.3 Per-route static closure (entry + `AppShell` + the route chunks)

| Route | Before raw / gz (kB) | After raw / gz (kB) | Δ raw / gz |
|---|---|---|---|
| Signed-in shell | 2139.3 / 604.9 | 1565.4 / 455.2 | −573.9 / −149.7 |
| + Tasks | 2428.9 / 699.9 | 1856.0 / 550.9 | −572.9 / −149.0 |
| + Chat channel view | 2773.6 / 787.4 | 1873.2 / 557.3 | −900.4 / −230.1 |
| + Mail | 2226.7 / 636.6 | 1652.8 / 486.9 | −573.9 / −149.7 |
| + Meetings list / calendar | 2307.1 / 662.2 | 1733.2 / 512.5 | −573.9 / −149.7 |
| + Meeting detail | 2180.3 / 619.9 | 1606.3 / 470.2 | −574.0 / −149.7 |
| + Search | 2143.5 / 606.7 | 1569.5 / 457.0 | −574.0 / −149.7 |

(After, a few routes still list a 13 kB `AddPeopleDialog` chunk: the dialog itself, no longer carrying the SDK.)

### 3.4 Meeting code is not downloaded during ordinary signed-in navigation

* **Source level (Tested).** `packages/app/src/lib/livekitBoundary.test.ts` fails if any module outside `useCallRoom.ts`, `rtcTuningLivekit.ts`, `rtcQuality.ts`, `micDiagnostics.ts` value-imports `livekit-client`, and if `rtcTuning.ts` imports it at all. A negative control (a probe module importing the SDK) made it fail; the probe was removed.
* **Build level (Build-graph measured).** In the *after* build the only reference to the `CallRoom` chunk is a dynamic `import("./CallRoom-CaGmS1Mz.js")` inside `React.lazy` in `index-*.js` (via Vite's preload map, which only runs when the import runs). No `from"./CallRoom-…"` static edge exists in `index-*` or `AppShell-*`, and `CallRoom` appears in none of the seven closures above.
* **Loads when needed (Tested).** `features/CallRoomChunk.test.tsx` (3 tests) evaluates the real `CallRoom` module graph with real `livekit-client` through the same dynamic `import("./CallRoom")` the app uses, plus the lazy wrapper and the SDK-derived publish defaults. With the four existing `CallRoom*.test.tsx` files: `npx vitest run src/features/CallRoom` = 5 files, 67 tests (64 existing + 3).
* **Not verified (Unverified).** A real meeting join in a browser (media devices, LiveKit server, screen share, picture-in-picture): no browser or LiveKit server was available. Needs a manual check on a dev host (master report §10, gap A).

A later independent static check (2026-12, [../performance/OPTIMISATION_2026-12_FINDINGS.md](../performance/OPTIMISATION_2026-12_FINDINGS.md), frontend section) records `CallRoom` (livekit-client) at 664,649 B raw / 176,794 B gzip as lazy with no `livekit` string in the entry; the 649 kB above is in kB (1 kB = 1024 B reading) and is consistent within rounding.

## 4. Kafka consumer MaxWait measurements

Mechanism (confirmed): `segmentio/kafka-go` v0.4.48 runs one fetch goroutine per assigned partition; each Fetch is parked by the broker for at most `MaxWait` when nothing is new, then reissued. Idle cost ≈ assigned partitions ÷ MaxWait requests/s. `MinBytes: 1`, so the broker answers immediately when data exists: MaxWait is an idle-polling cost knob, not a delivery-latency floor.

### 4.1 Idle traffic and broker CPU (60 s window after a 30 s settle, no messages produced)

ws-gateway topology:

| MaxWait | Kafka RX KB/s | Kafka TX KB/s | Broker CPU (% of one core) |
|---|---|---|---|
| no consumers (floor) | 0.0 | 0.0 | 2.68 |
| **250 ms (before)** | **79.7** | **80.3** | 9.37 |
| 500 ms | 40.0 | 40.3 | 4.25 |
| **1 s (selected)** | **20.1** | **20.1** | 3.47 |
| 2 s | 15.1 | 15.1 | 2.71 |
| 5 s | 3.9 | 3.8 | 1.87 |

Notification topology:

| MaxWait | RX KB/s | TX KB/s | Broker CPU % |
|---|---|---|---|
| **500 ms (before)** | **27.0** | **27.1** | 3.68 (a re-run measured 11.74) |
| **1 s (selected)** | **13.5** | **13.6** | 3.09 |
| 2 s | 10.2 | 10.2 | 2.03 |

The 250 ms row reproduces the stage-1 production observation (≈ 80 KB/s from ws-gateway, ≈ 125 KB/s total broker network, ≈ 33 % of a core, single-digit events per topic; Docker stats API, read-only, 60 s) within 1 %, which is the evidence that the mechanism is the cause.

### 4.2 Delivery latency, loss, duplication, lag

Each run: 15 s settle, 5 msg/s for 60 s (≈ 296 messages), a 200-message burst, 5 s drain. Every message carries a unique sequence number. Latency = producer timestamp → `FetchMessage` return. ws-gateway topology, single broker, same host.

| MaxWait | run | steady p50 / p95 / p99 / max (ms) | burst p50 / p95 / p99 / max (ms) | missing | dup. | lag at end |
|---|---|---|---|---|---|---|
| 250 ms | 1 | 3.29 / 3.95 / 4.81 / 71.6 | 2.61 / 3.20 / 3.56 / 6.25 | 0 | 0 | 0 |
| 250 ms | 2 | 2.92 / 3.43 / 3.93 / 8.25 | 2.50 / 3.16 / 3.34 / 3.34 | 0 | 0 | 0 |
| 500 ms | 1 | 2.89 / 3.43 / 3.66 / 6.88 | 2.47 / 2.97 / 3.27 / 3.65 | 0 | 0 | 0 |
| 500 ms | 2 | 2.83 / 3.34 / 3.65 / 7.04 | 2.39 / 2.91 / 3.07 / 3.50 | 0 | 0 | 0 |
| **1 s** | 1 | 2.89 / 3.36 / 3.71 / 6.49 | 2.40 / 2.88 / 3.09 / 3.22 | 0 | 0 | 0 |
| **1 s** | 2 | 2.84 / 3.37 / 3.53 / 6.58 | 2.42 / 2.89 / 3.07 / 3.27 | 0 | 0 | 0 |
| 2 s | 1 | 2.81 / 3.39 / 3.55 / 7.19 | 2.38 / 2.95 / 3.08 / 3.13 | 0 | 0 | 0 |
| 2 s | 2 | 2.92 / 3.47 / 6.82 / 10.8 | 2.41 / 2.96 / 3.57 / 6.21 | 0 | 0 | 0 |

An earlier, simpler harness (5 msg/s ≈ 65 s, 324 messages, one run each) agrees: 250 ms p50 3.17 / p95 3.79 / p99 4.56 / max 22.9 ms; 2 s 3.17 / 4.01 / 4.48 / 9.64 ms; 5 s 2.94 / 3.68 / 5.09 / 9.32 ms (5 s: idle figure and this single run only).

Reading: latency does not move with MaxWait (p50 ≈ 2.8–3.3 ms at every setting; spread between settings is smaller than between two runs of the same setting). Zero loss, duplicates and lag in all 8 runs.

### 4.3 Rebalance and graceful shutdown vs MaxWait

Rig as §1, ws-gateway topology (5 topics × 12 partitions, one group, `kafka.LastOffset`, `CommitInterval` 1 s), 12 partitions of `task.events.v1` carrying 5 msg/s. Consumer **A** alone 20 s; **B** joins the group (rebalance); after 30 s **A** calls `Close()`; 25 s later B closes. Two series: 250 ms, 1 s, 5 s × 2, and 250 ms, 1 s × 3 instrumented to list missing sequence numbers. Times in ms.

| MaxWait | run | A `Close()` | B `Close()` | B first msg after join | max gap during join | max gap after A leaves | dup. | missing |
|---|---|---|---|---|---|---|---|---|
| 250 ms | s1-1 | 172 | 181 | 292 | 288 | 461 | 0 | 26 † |
| 250 ms | s1-2 | 182 | 161 | 1402 | 213 | 599 | 1 | 0 |
| 250 ms | s2-1 | 190 | 157 | 404 | 201 | 594 | 1 | 25 † |
| 250 ms | s2-2 | 189 | 182 | 1274 | 272 | 600 | 1 | 0 |
| 250 ms | s2-3 | 180 | 176 | 1213 | 211 | 601 | 0 | 0 |
| 1 s | s1-1 | 654 | 750 | 1772 | 770 | 401 | 2 | 0 |
| 1 s | s1-2 | 401 | 753 | 1779 | 401 | 1288 | 2 | 0 |
| 1 s | s2-1 | 704 | 746 | 1827 | 824 | 800 | 1 | 0 |
| 1 s | s2-2 | 604 | 750 | 1790 | 600 | 915 | 1 | 0 |
| 1 s | s2-3 | 653 | 751 | 1779 | 775 | 928 | 0 | 0 |
| 5 s | s1-1 | 3806 | 3796 | 4824 | 1400 | 2616 | 6 | 0 |
| 5 s | s1-2 | 3404 | 4000 | 4694 | 2492 | 1600 | 4 | 0 |

† **Not a loss.** The instrumented rerun shows the missing sequence numbers are exactly `0…24` (the first ≈ 5 s of the stream): messages produced before the *first* group join completed on brand-new topics, when the reader starts at `LastOffset`. It occurs only in the first run on a fresh broker and never after a rebalance.

Reading:

* **`Close()` scales with MaxWait**: ≈ 0.16–0.19 s at 250 ms, 0.40–0.75 s at 1 s, 3.4–4.0 s at 5 s. The earlier expectation "kafka-go cancels fetches on `Close`, so no stall" was **wrong**; the mechanism (`Close()` waits out the parked fetch) is inferred from timings, not from reading kafka-go.
* The delivery gap after a member leaves and the number of duplicated deliveries (at-least-once; un-committed offsets at close) also grow with MaxWait. At 1 s: worst gap 1.29 s, ≤ 2 duplicates in ≈ 378 messages; at 250 ms: ≤ 0.6 s, ≤ 1. The new member's first message arrives ≈ 1.8 s after joining at 1 s vs 0.3–1.4 s at 250 ms; the group-wide pause during the join was ≤ 0.82 s at 1 s.
* No message was lost at any setting after the initial join; every duplicate is the at-least-once replay of un-committed offsets. Whether every downstream handler (ws-gateway outbox, notification-svc) is idempotent for such replays was **not re-verified**.

## 5. Other measurement methods

* **Telemetry (fake timers, 30 minutes hidden, same test body on both trees):** original `telemetry.tsx` 66 beacons, longest gap 30 s; updated 20 beacons, longest gap 90 s (< the 180 s server session timeout). Chromium intensive throttling aligns hidden timers to ≈ one wake-up per minute after ≈ 5 minutes hidden, so a 90 s timer can fire at ≈ 120 s there, still inside 180 s; real-browser behaviour **Unverified**.
* **task-svc client:** constructing and closing an `httpx.AsyncClient` (SSL context + CA bundle load, synchronous on the event loop even for `http://` URLs) = **10.48 ms** per construct-and-close vs **0.052 ms** to build a request on an existing client (httpx 0.28.1, CPython 3.13, `python:3.13-slim`, 200 iterations). This is the avoided per-call cost, not a measured p95 change; end-to-end task-creation latency was not measured (no live messaging-svc in the sandbox).

## 6. Re-run

Original scratchpad scripts are gone; the procedure is:

```
# bundles (placeholder URLs; non-secret)
cd /home/blisswork/.cache/bliss-perf/<before|after>/apps/web && npx vite build
# then walk static `from"./x.js"` / `import"./x.js"` edges from index-*.js (+ AppShell-*.js), summing raw and gzip -6 sizes
# telemetry probe: same test body in both trees, `--reporter=verbose --silent=false`
# kafka: disposable apache/kafka:3.9.0 on an `--internal` network; refuse to start below 8 GB MemAvailable;
#   harnesses: idle traffic (60 s window), latency (5 msg/s + 200 burst), rebalance/shutdown (A/B consumers)
```

The scratch build directories are not part of the repository and may be cleared by a reboot; the numbers above are the record.

## Related documentation

* [BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md](BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md): decisions, implementation, release status (also holds the former API, Kafka, microservice-efficiency, readiness and regression reports).
* [../performance/OPTIMISATION_2026-12_FINDINGS.md](../performance/OPTIMISATION_2026-12_FINDINGS.md) and [../performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md](../performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md): later and wider audits and measurement plans.
* **Former documents** (inner-repo paths; recover with `git show 275ae9a5:Bliss-Work/<path>`): none retired into this file except the Kafka measurement tables from `docs/performance-remediation/BLISSWORK_KAFKA_OPTIMIZATION_REPORT.md` §3 and §8 (see the master report's Former documents).

Last verified 2026-12-30: numbers are the 2026-12-07 measurements (not re-run); file/config references checked against the tree on 2026-12-30.
