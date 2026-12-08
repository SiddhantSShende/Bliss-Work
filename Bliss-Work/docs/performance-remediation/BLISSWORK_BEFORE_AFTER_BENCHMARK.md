# Before / after benchmark

Date 2026-12-07 · **Local, uncommitted, not deployed.** Nothing here was measured on production after the change, because nothing is deployed. Every value is labelled with how it was obtained. Anything not obtained is marked **UNVERIFIED**; no value was estimated or interpolated.

Status legend: **Runtime verified** (observed in a running isolated system) · **Tested** (assertion in an executed automated test) · **Build-graph measured** (computed from a production build's files) · **Unverified** · **Deferred** · **Blocked**.

## 1. Environment and method

* Host: the production VM (shared); heavy work run one task at a time, and Kafka latency runs were not overlapped with builds or tests. Memory available at start of builds ≈ 15.8 GB.
* **Bundles.** Two scratch copies of the web workspaces under `/home/blisswork/.cache/bliss-perf/{before,after}`: *before* = the pre-edit snapshot of every file I changed overlaid on the working tree (other sessions' uncommitted work present in both), *after* = the working tree. Both built with `npx vite build` in `apps/web`, placeholder service URLs (`https://app.example.test`, `VITE_GRAPH_BASE` set as in the deployed bundle). "Static closure" = the entry plus the chunks it reaches through static `from"./x.js"` / `import"./x.js"` edges (what the browser must download before the route renders); dynamic `import()` edges are **not** followed (loaded on demand). Script: `/tmp/claude-1000/s/045785489622/scratchpad/closure.py`, per-route driver `routes.py`. Gzip is level 6 per file (a proxy for transfer size, not a measured network transfer).
* **Final-review rebuild.** After the last source edits (error boundaries around the lazy emoji picker and browser stickies, usersByIds concurrency cap) the *after* bundle was rebuilt from the then-current tree into a new scratch copy `/home/blisswork/.cache/bliss-perf/after2` (same placeholder URLs; 20.3 s) and re-measured. The numbers in the tables are the **earlier** `after` build; the rebuild differs by ≤ 0.4 kB (shell 1565.7 vs 1565.4 kB raw; first paint 1284.8 vs 1284.6; gzip identical), so nothing was re-stated except where noted. `after` and `before` copies were left in place (no approval to delete).
* **Kafka.** Disposable `apache/kafka:3.9.0` on an internal Docker network; details and raw numbers in `BLISSWORK_KAFKA_OPTIMIZATION_REPORT.md`.
* **Telemetry.** Same test body run on both trees with fake timers.
* **task-svc client.** Micro-benchmark in `python:3.13-slim` with the service's pinned `httpx 0.28.1` (`task-svc-cp313` site dir), 200 iterations.

## 2. The table the brief asked for

| Metric | Before | After | Δ | How measured | Status |
|---|---|---|---|---|---|
| Signed-in shell static closure (entry + `AppShell`), raw | 2139.3 kB | 1565.4 kB | **−573.9 kB (−26.8 %)** | static closure walk of both builds | Build-graph measured |
| Signed-in shell static closure, gzip | 604.9 kB | 455.2 kB | **−149.7 kB (−24.7 %)** | same | Build-graph measured |
| Login/entry static closure, raw / gzip | 1407.7 / 397.8 kB | 1284.6 / 357.8 kB (rebuild `after2`: 1284.8 / 357.8) | −123.1 / −40.0 kB | same | Build-graph measured |
| `charts` chunk (framer-motion, 111.7 kB raw / 36.8 kB gz) in the first-paint closure | **yes** | **no** | removed from login/first paint | same; cause identified (§3.2) | Build-graph measured; browser network log **Unverified** |
| `livekit-client` in the shell closure | **yes** (inside a 577.8 kB / 152.4 kB gz chunk) | **no** (now in the lazily loaded `CallRoom` chunk, 649 kB) | removed from shell | file sizes + import edges | Build-graph measured |
| Chat channel-view route closure, raw / gzip | 2773.6 / 787.4 kB | 1873.2 / 557.3 kB | **−900.4 / −230.1 kB** | per-route closure | Build-graph measured |
| Emoji picker (327 kB) in chat route closure | yes | no (loads when the picker opens) | removed | per-route closure | Build-graph measured |
| Hidden-tab telemetry beacons per 30 min | 66 (max gap 30 s) | 20 (max gap 90 s) | **−70 %** | fake-timer test, both trees | Tested (real browser **Unverified**) |
| Idle Kafka traffic, ws-gateway topology, RX / TX | 79.7 / 80.3 KB/s (250 ms) | 20.1 / 20.1 KB/s (1 s) | **−75 %** | isolated broker, 60 s | Runtime verified (non-prod) |
| Idle Kafka traffic, notification topology, RX / TX | 27.0 / 27.1 KB/s (500 ms) | 13.5 / 13.6 KB/s (1 s) | **−50 %** | isolated broker, 60 s | Runtime verified (non-prod) |
| Broker CPU, ws-gateway topology | 9.37 % of a core | 3.47 % | −63 % (noisy, see note) | `docker stats`-style sampling | Runtime verified, **indicative** |
| Kafka delivery latency p50 / p95 / p99 (steady) | 3.29 / 3.95 / 4.81 ms and 2.92 / 3.43 / 3.93 ms (250 ms, two runs) | 2.89 / 3.36 / 3.71 ms and 2.84 / 3.37 / 3.53 ms (1 s, two runs) | no change beyond run-to-run spread | isolated broker, 5 msg/s | Runtime verified (non-prod) |
| Message loss / duplicates / final lag | 0 / 0 / 0 | 0 / 0 / 0 | none | sequence-numbered, 8 runs | Runtime verified (non-prod) |
| Graceful consumer `Close()` (ws-gateway topology) | 0.16–0.19 s (250 ms) | **0.40–0.75 s** (1 s) | **+0.2–0.55 s** | rebalance harness, 5 runs at 250 ms, 5 at 1 s | Runtime verified (non-prod) |
| New member's first message after joining the group | 0.29–1.40 s (250 ms) | 1.77–1.83 s (1 s) | ≈ +0.4–1.5 s | same | Runtime verified (non-prod) |
| Longest delivery gap after a member leaves | 0.46–0.60 s | 0.40–1.29 s | up to +0.7 s | same | Runtime verified (non-prod) |
| Duplicates on rebalance (at-least-once) | 0–1 | 0–2 | +≤ 1 per rebalance | same | Runtime verified (non-prod) |
| task-svc → messaging-svc client cost per call | 10.48 ms event-loop CPU | 0.052 ms | −10.4 ms per call | micro-benchmark | Runtime verified (isolated) |
| Directory downloads on scoped label screens (no gateway) | 1 per screen | 0 (a request for the named ids only) | −1 | assertion in `userLabel.test.tsx` | Tested; production **Unverified** |
| Chat-message cache refetches per message | not measured | not changed | – | – | **Deferred / Unverified** |
| Task-list (`/tasks/assigned`) queries and bytes | not measured | not changed | – | – | **Deferred / Unverified** |
| API p50 / p95 / p99 (any service) | **UNVERIFIED** | **UNVERIFIED** | – | no non-production load environment and no Prometheus on this host | **Unverified / Blocked** |
| Container RAM / CPU after change | **UNVERIFIED** | **UNVERIFIED** | – | not deployed | **Blocked** (needs deploy authorization) |
| WebSocket delivery latency end to end | **UNVERIFIED** | **UNVERIFIED** | – | harness measures Kafka produce → reader return only | **Unverified** |
| Notification delivery latency end to end | **UNVERIFIED** | **UNVERIFIED** | – | same | **Unverified** |

Notes on the Kafka CPU row: broker CPU depended on JVM warm-up. A repeat of the notification 500 ms configuration read 3.68 % and 11.74 % (memory 904 vs 409 MiB). Use traffic, not CPU, as the headline.

## 3. Bundle detail

### 3.1 All JS (not just what loads first)

| | Before | After |
|---|---|---|
| JS chunks | 328 | 335 |
| Total JS, raw | 5312.1 kB | 5315.3 kB (+3.2 kB, chunk-split overhead; final rebuild 5315.7 kB) |

The change moves bytes **out of the shell**; it does not reduce total bytes shipped to a user who does open a meeting or the emoji picker (they download the same code, later).

### 3.2 Largest chunks, signed-in shell

| Before (raw / gz) | After (raw / gz) |
|---|---|
| `index` 864.2 / 245.0 | `index` 852.7 / 241.8 |
| **`AddPeopleDialog` 577.8 / 152.4** (contains `livekit-client`) | `AddPeopleDialog` 13.1 / 4.8 |
| `react` 258.5 / 81.9 | `react` 258.5 / 81.9 |
| `charts` 111.7 / 36.8 | `charts` 111.7 / 36.8 |
| `AppShell` 109.2 / 31.1 | `AppShell` 109.1 / 31.1 |
| – | (`CallRoom` 649 kB: **not** in the shell closure) |

The first-paint (entry-only) closure also lost the 111.7 kB `charts` chunk. **Cause (established in the final review, no longer "unexplained"):** `apps/web/vite.config.ts` `manualChunks` puts `framer-motion` in `charts`; `App.tsx` statically imported the browser-stickies component, which statically imports `framer-motion`, so the chunk sat in the entry's static closure for every visitor including the login screen. `BrowserStickiesGate` now loads it lazily, so it leaves first paint; it still loads when a screen that shows sticky notes mounts. This was a side effect of the lazy-loading change, not a separate fix. Verified on a rebuild from the current tree: first-paint closure files 5 → 4, `charts-*.js` absent. A real-browser network log of `/login` was **not** taken.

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

(After, a few routes still list a 13 kB `AddPeopleDialog` chunk: it is the dialog itself, no longer carrying the SDK.)

### 3.4 Meeting code is not downloaded during ordinary signed-in navigation

* **Source level (Tested).** `packages/app/src/lib/livekitBoundary.test.ts` fails if any module outside `useCallRoom.ts`, `rtcTuningLivekit.ts`, `rtcQuality.ts`, `micDiagnostics.ts` value-imports `livekit-client`, and if `rtcTuning.ts` imports it at all. A negative control (a probe module importing the SDK) made it fail; the probe was removed.
* **Build level (Build-graph measured).** In the *after* build, the only reference to the `CallRoom` chunk is a dynamic `import("./CallRoom-CaGmS1Mz.js")` inside `React.lazy` in `index-*.js` (via Vite's preload map, which only runs when the import runs). There is no `from"./CallRoom-…"` static edge in `index-*` or `AppShell-*`, and `CallRoom` appears in none of the seven closures above.
* **Loads when needed (Tested).** `features/CallRoomChunk.test.tsx` (3 tests) evaluates the real `CallRoom` module graph with real `livekit-client` through the same dynamic `import("./CallRoom")` the app uses, plus the lazy wrapper and the SDK-derived publish defaults. The four existing `CallRoom*.test.tsx` files pass with it (`npx vitest run src/features/CallRoom`: 5 files, 67 tests, i.e. 64 existing + these 3).
* **Not verified (Unverified).** A real meeting join in a browser (media devices, LiveKit server, screen share, picture-in-picture). No browser or LiveKit server is available in this environment. This needs a manual check on a dev host before release.

## 4. Re-run

```
# bundles (placeholder URLs; non-secret)
cd /home/blisswork/.cache/bliss-perf/<before|after>/apps/web && npx vite build
python3 …/scratchpad/closure.py <dist> AppShell      # shell closure
python3 …/scratchpad/routes.py                       # per-route table
# telemetry probe: same test body in both trees, `--reporter=verbose --silent=false`
# kafka: …/scratchpad/kexp/run_exp.sh, kexp/run_exp3.sh, run_exp2.sh   (refuses below 8 GB MemAvailable)
# rebalance / shutdown (final review): …/scratchpad/run_exp4.sh (250 ms/1 s/5 s ×2) and run_exp5.sh (250 ms/1 s ×3, lists missing sequence numbers)
# rebuild of the current tree: …/scratchpad/mkwc.sh after2 && (cd ~/.cache/bliss-perf/after2/apps/web && npx vite build)
```

The scratch directories are not part of the repository and may be cleared by a reboot; the numbers above are the record.
