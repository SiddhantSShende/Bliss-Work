# Kafka consumer long-poll optimization (MaxWait)

Date 2026-12-07 · Branch `Prod-Sid` · **Local, uncommitted, not deployed.** Nothing on the production host, its Kafka, or its configuration was touched.

Status legend used in every report in this folder: **Implemented** (code written) · **Tested** (automated test executed and passed) · **Runtime verified** (observed in a running system) · **Deferred** · **Unverified** (no measurement exists) · **Blocked** (needs authorization or infrastructure).

## 1. Problem

Production measurement (stage 1, read-only, Docker stats API over 60 s): the Kafka broker used about a third of a core and about 125 KB/s of network with single-digit events in every topic. ws-gateway alone accounted for about 80 KB/s of traffic to the broker while idle.

## 2. Root cause (hypothesis stated in the audit, now reproduced)

`segmentio/kafka-go` (v0.4.48) runs one fetch goroutine per assigned partition. Each issues a Fetch that the broker parks for at most `MaxWait` when the partition has nothing new, then reissues it. Idle cost ≈ **assigned partitions ÷ MaxWait** requests per second.

| Consumer | Where | Partitions | MaxWait (before) | Idle fetches/s |
|---|---|---|---|---|
| ws-gateway broadcast (fanout) | `services/ws-gateway/internal/fanout/fanout.go` | 5 topics × 12 | 250 ms | ≈ 240 |
| ws-gateway session-revoke | `internal/revoke/consumer.go` | 12 | 250 ms | ≈ 48 |
| ws-gateway `router` package (shared group; used by routed fan-out mode, `WS_FANOUT_MODE=routed`, instead of the broadcast consumer) | `internal/router/consumer.go` | 5 topics × 12 (once per group, not per node) | 250 ms | ≈ 240 for the group |
| notification-svc | `services/notification-svc/internal/consumer/consumer.go` | 4 topics × 12 | 500 ms | ≈ 96 |

The broker answers a Fetch **immediately** when data exists (`MinBytes: 1`), so MaxWait is an idle-polling cost knob, not a delivery-latency floor. That second half is the part that had to be measured, not assumed.

## 3. Experiments (isolated, disposable, non-production)

Rig: `apache/kafka:3.9.0`, 1 broker, KRaft, data on tmpfs, 6 topics × 12 partitions, on a Docker `--internal` network with no route off the host. Consumers are the real `kafka-go v0.4.48` reader with the ws-gateway topology (5-topic group reader + 1 revoke reader) or the notification topology (4-topic group reader). Container memory/CPU limits applied to the rig only. Harness sources: `/tmp/claude-1000/s/045785489622/scratchpad/kexp/main.go`, `.../kexp2/main.go`; raw output `.../kexp/results.txt`, `.../kexp/results3.txt`, `.../kexp2/results.txt` (scratch; contents reproduced below).

### 3.1 Idle traffic and broker CPU (60 s window, after 30 s settle, no messages produced)

ws-gateway topology:

| MaxWait | Kafka RX KB/s | Kafka TX KB/s | Broker CPU (% of one core) |
|---|---|---|---|
| no consumers (floor) | 0.0 | 0.0 | 2.68 |
| **250 ms (current)** | **79.7** | **80.3** | 9.37 |
| 500 ms | 40.0 | 40.3 | 4.25 |
| **1 s (selected)** | **20.1** | **20.1** | 3.47 |
| 2 s | 15.1 | 15.1 | 2.71 |
| 5 s | 3.9 | 3.8 | 1.87 |

Notification topology:

| MaxWait | RX KB/s | TX KB/s | Broker CPU % |
|---|---|---|---|
| **500 ms (current)** | **27.0** | **27.1** | 3.68 (a re-run measured 11.74) |
| **1 s (selected)** | **13.5** | **13.6** | 3.09 |
| 2 s | 10.2 | 10.2 | 2.03 |

The 250 ms row reproduces the production observation (80 KB/s) within 1 %, which is the evidence that the mechanism is the cause. **Broker CPU is noisy** (the same notification 500 ms configuration read 3.68 % and 11.74 % in two runs on a fresh JVM; memory also differed 904 vs 409 MiB). Treat the traffic columns as the result and the CPU column as indicative only.

### 3.2 Delivery latency, loss, duplication, lag (`kexp2`, two runs per setting)

Each run: 15 s settle, 5 msg/s for 60 s (steady, ≈ 296 messages), then a 200-message burst, then 5 s drain. Every message has a unique sequence number. Latency is producer timestamp → `FetchMessage` return. ws-gateway topology, single broker, same host.

| MaxWait | run | steady p50 / p95 / p99 / max (ms) | burst p50 / p95 / p99 / max (ms) | missing | duplicates | lag at end |
|---|---|---|---|---|---|---|
| 250 ms | 1 | 3.29 / 3.95 / 4.81 / 71.6 | 2.61 / 3.20 / 3.56 / 6.25 | 0 | 0 | 0 |
| 250 ms | 2 | 2.92 / 3.43 / 3.93 / 8.25 | 2.50 / 3.16 / 3.34 / 3.34 | 0 | 0 | 0 |
| 500 ms | 1 | 2.89 / 3.43 / 3.66 / 6.88 | 2.47 / 2.97 / 3.27 / 3.65 | 0 | 0 | 0 |
| 500 ms | 2 | 2.83 / 3.34 / 3.65 / 7.04 | 2.39 / 2.91 / 3.07 / 3.50 | 0 | 0 | 0 |
| **1 s** | 1 | 2.89 / 3.36 / 3.71 / 6.49 | 2.40 / 2.88 / 3.09 / 3.22 | 0 | 0 | 0 |
| **1 s** | 2 | 2.84 / 3.37 / 3.53 / 6.58 | 2.42 / 2.89 / 3.07 / 3.27 | 0 | 0 | 0 |
| 2 s | 1 | 2.81 / 3.39 / 3.55 / 7.19 | 2.38 / 2.95 / 3.08 / 3.13 | 0 | 0 | 0 |
| 2 s | 2 | 2.92 / 3.47 / 6.82 / 10.8 | 2.41 / 2.96 / 3.57 / 6.21 | 0 | 0 | 0 |

An earlier, simpler harness (`kexp`, 5 msg/s ≈ 65 s, 324 messages, one run each) agrees: 250 ms p50 3.17 / p95 3.79 / p99 4.56 / max 22.9 ms; 2 s p50 3.17 / p95 4.01 / p99 4.48 / max 9.64 ms; 5 s p50 2.94 / p95 3.68 / p99 5.09 / max 9.32 ms.

**Reading:** latency does not move with MaxWait (p50 ≈ 2.8–3.3 ms at every setting; the spread between settings is smaller than the spread between two runs of the same setting). Zero loss, zero duplicates, zero lag in all 8 runs.

## 4. Selection: **1 second**

* 250 ms → 1 s removes **75 %** of ws-gateway idle traffic (80 → 20 KB/s) and **50 %** of notification-svc's (27 → 13.5 KB/s) with no measured latency, loss or lag change.
* 2 s saves a further 5 KB/s (ws) / 3 KB/s (notification); 5 s saves 16 KB/s more but only the idle figure was measured there (latency in `kexp` only, single run). Past 1 s the saving is small against a cost that is now **measured** (§8): graceful `Close()` takes roughly 0.4–0.75 × MaxWait, and the post-leave delivery gap and duplicate count grow with it. 1 s takes about 80 % of the available saving at the lowest-risk point.
* It is also a single value for both services, and operators can raise or lower it without a rebuild (§5).

This choice rests on measured latency **and** resource data. It was not chosen on CPU savings.

## 5. Implementation (Implemented, Tested)

| File | Change |
|---|---|
| `services/shared/kafkaauth/maxwait.go` (new) | `ResolveMaxWait(def)` returns a `MaxWaitSetting{Value, Source, DefaultSelected, Valid, RawLen}`; `MaxWait(def)` is the one-line form every reader uses; `LogMaxWait(log)` writes the startup line (§6). `KAFKA_CONSUMER_MAX_WAIT_MS`: whole milliseconds in **[50, 10000]**; anything else selects `def`. The integer is parsed with `ParseInt(…, 64)` and range-checked **before** it becomes a `time.Duration` (found in review: `18446744073760` ms wrapped to ≈ 50.4 ms and would have been accepted). |
| `services/shared/kafkaauth/maxwait_test.go` (new) | 18 table cases for the resolver (unset, both bounds, just outside each bound, zero, negative, garbage, unit suffix, leading space, int64-max, a value that wraps `Duration` into range, beyond-int64), an env round trip, a default/range pin, four startup-log tests and a "log and reader agree" test. |
| `services/ws-gateway/internal/{fanout/fanout.go,router/consumer.go,revoke/consumer.go}` | reader config extracted to `readerConfig(...)` so a test can inspect it; `MaxWait: kafkaauth.MaxWait(kafkaauth.DefaultMaxWait)`. The per-package `defaultMaxWait` constants were removed in the final review: there is one default, in `kafkaauth`. |
| `services/notification-svc/internal/consumer/consumer.go` | Same (`readerConfig(brokers, topics)`); `CommitInterval: 0` (synchronous commit) unchanged. |
| `services/ws-gateway/cmd/ws-gateway/main.go`, `cmd/delivery-svc/main.go`, `services/notification-svc/cmd/server/main.go` | `kafkaauth.LogMaxWait(log)` before the consumer is constructed (final review, §6). |
| `.../readerconfig_test.go` ×4, `.../cmd/*/maxwait_wiring_test.go` ×3 (new) | Readers: default = 1 s, env override applied, invalid falls back, `MinBytes == 1`, group id/topics/commit interval unchanged. Mains: a tripwire that fails if the startup call is removed from `main`. |

Not changed: `internal/durable/redrive.go` (one-shot bounded replay reader; MaxWait only matters at its end), the rdkafka/aiokafka consumers (Python, Rust) which multiplex per broker, Kafka broker configuration (not authorized), compose files and env files.

Operator control: `KAFKA_CONSUMER_MAX_WAIT_MS` (process-wide for that service). **Not added to any `.env` or compose file**: the code default applies on deploy.

## 6. Startup configuration logging (final review; Implemented, Tested)

Each of the three Go entry points that own a consumer (`ws-gateway`, `delivery-svc`, `notification-svc`) logs, **once per process**, the effective value and where it came from. One `slog` JSON record; `sync.Once` makes repeated calls no-ops; all three services call the same function, so parsing and logging cannot diverge.

```
INFO  kafka consumer MaxWait  max_wait_ms=1000 source=default default_selected=true  valid=true default_ms=1000 min_ms=50 max_ms=10000
INFO  kafka consumer MaxWait  max_wait_ms=250  source=env     default_selected=false valid=true default_ms=1000 min_ms=50 max_ms=10000
WARN  kafka consumer MaxWait  max_wait_ms=1000 source=default default_selected=true  valid=false reason="outside the allowed range 50..10000 ms" raw_len=5 default_ms=1000 …
```

* **No secret or arbitrary text is echoed.** A rejected value is never logged; only `raw_len` and a fixed `reason` string (`not a whole number of milliseconds` / `outside the allowed range 50..10000 ms`). `TestStartupLog_RejectedValueWarnsAndNeverEchoesIt` feeds a secret-looking value and asserts it appears nowhere in the output.
* Default stays 1000 ms; the 50–10000 window and the overflow protection are unchanged and pinned by the same table.
* `TestLogAndReadersAgree` asserts the logged `max_wait_ms` equals the `MaxWait` an actual `kafka.ReaderConfig` receives.
* The wiring tests are tripwires (they inspect `main`), not a run of the binary: starting each real service needs its full environment and is **Not run**.
* Because the value is logged only at startup, an operator sees in `docker logs` which setting a deployed container actually uses; this closes the earlier follow-up "the value in effect is not logged".

## 7. Tests executed (final run, 2026-12-07)

All Go runs: `golang:1.26`, `--network none` (except §7.2), repo mounted read-only, writable module-cache volume `bw-ws-gm`, `GOFLAGS=-buildvcs=false`, `CGO_ENABLED=1`, `-race`.

| Module | Command | Result |
|---|---|---|
| `services/shared/kafkaauth` | `go build ./… && go vet ./… && go test -count=1 -race ./…` | **PASS** (8 tests / 18 resolver cases) |
| `services/ws-gateway` | same | **PASS**: build, vet; 16 packages `ok` incl. `cmd/delivery-svc`, `cmd/ws-gateway` (the earlier "14 packages" omitted the two `cmd` packages) |
| `services/notification-svc` | same | **PASS**: 6 packages `ok` incl. `cmd/server` |
| `services/messaging-svc`, `sticky-relay`, `region-bridge` | same (they import the changed `kafkaauth` module) | **PASS** (build, vet, tests) |
| new tests, `-v` | `-run 'MaxWait\|ReaderConfig\|LogsEffective'` over the cmd + reader packages | every named test `--- PASS` |

`gofmt -l` reports only `ws-gateway/cmd/ws-gateway/main.go`; the same file is already flagged in the pre-edit snapshot (import order of `internal/metrics`), so it was left alone.

**Correction of an earlier statement.** The earlier report said "14 test packages `ok`" for ws-gateway. Several of those packages contain real-broker and real-Redis tests that **skip** unless `WS_GATEWAY_TEST_KAFKA_BROKERS` / `WS_GATEWAY_TEST_REDIS_URL` are set, and they were not set, so `ok` there did not exercise Kafka or Redis. The next section runs them.

### 7.1 Real-broker and Redis integration / end-to-end tests (now run)

Disposable, isolated infrastructure: Docker `--internal` network, `apache/kafka:3.9.0` (KRaft, tmpfs, 1 broker) + `redis:7-alpine`, removed afterwards (verified: no `bw-e2e-*` container or network remains). Runner `/tmp/claude-1000/s/045785489622/scratchpad/run_e2e.sh`, raw output `…/e2e_results.txt`. Command per pass:

`go test -count=1 -race -v -timeout 600s ./internal/durable ./internal/server ./internal/store ./internal/wsticket ./internal/fanout ./internal/revoke ./internal/router` with `WS_GATEWAY_TEST_KAFKA_BROKERS=bw-e2e-kafka:9092` and `WS_GATEWAY_TEST_REDIS_URL=redis://bw-e2e-redis:6379/0`.

| Pass | Result | Skips |
|---|---|---|
| default MaxWait (1 s) | **PASS**, 258 `--- PASS`, 0 FAIL, 7/7 packages `ok` | **0** |
| `KAFKA_CONSUMER_MAX_WAIT_MS=250` | **PASS**, 258 `--- PASS`, 0 FAIL, 7/7 packages `ok` | **0** |

Includes `TestLifecycle_ProduceConsumePushAckDisconnectReplay` (real Kafka producer → real fan-out consumer with a real group and commits → real Redis outbox → real WebSocket clients → disconnect → replay), `TestLifecycle_RedisOutageThenProcessRestart`, `TestLifecycle_ParkedRecipientIsRedriven`, `TestBroker_ParkThenRedrive_EndToEndAndIdempotent`. This covers the **gateway** half of end-to-end WebSocket delivery on both MaxWait settings. It does **not** cover messaging-svc's Postgres outbox poller, notification-svc's DB/push path, TLS/Caddy, or a browser client (gaps B-remainder and C in `BLISSWORK_REGRESSION_TEST_REPORT.md` §7).

## 8. Rebalance and graceful-shutdown behaviour vs MaxWait (measured; closes the earlier UNVERIFIED)

Rig as §3, ws-gateway topology (5 topics × 12 partitions, one group, `kafka.LastOffset`, `CommitInterval` 1 s), 12 partitions of `task.events.v1` carrying 5 msg/s. Consumer **A** runs alone 20 s; **B** joins the same group (rebalance); after 30 s **A** calls `Close()` (graceful shutdown); 25 s later B closes. Harness `kexp3/main.go` (scratch). Two series: `results.txt` (250 ms, 1 s, 5 s × 2) and `results5.txt` (250 ms, 1 s × 3, instrumented to list missing sequence numbers). Times in ms.

| MaxWait | run | A `Close()` | B `Close()` | B first msg after join | max gap during join | max gap after A leaves | dup. (at-least-once) | missing |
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

† **Not a loss.** The instrumented rerun shows the missing sequence numbers are exactly `0…24` (the first ≈ 5 s of the stream), i.e. messages produced before the *first* group join completed on brand-new topics, when the reader starts at `LastOffset`. It occurs only in the first run on a fresh broker and never after a rebalance (`first_seq_received` = 0 and `missing` = 0 in every other run).

Reading:

* **`Close()` scales with MaxWait**: ≈ 0.16–0.19 s at 250 ms, 0.40–0.75 s at 1 s, 3.4–4.0 s at 5 s. The earlier expectation "kafka-go cancels fetches on `Close`, so no stall" was **wrong**: the measured times show `Close()` waiting out the parked fetch (mechanism inferred from the timings, not from reading kafka-go).
* The delivery gap after a member leaves and the number of duplicated deliveries (at-least-once; the reader had un-committed offsets when closed) also grow with MaxWait. At 1 s the worst gap observed was 1.29 s and ≤ 2 duplicates in ≈ 378 messages; at 250 ms, ≤ 0.6 s and ≤ 1.
* Join: the new member's first message arrives ≈ 1.8 s after joining at 1 s vs 0.3–1.4 s at 250 ms. The group-wide pause during the join (max gap) was ≤ 0.82 s at 1 s.
* No message was lost at any setting after the initial join; every duplicate is the at-least-once replay of un-committed offsets that Kafka's contract allows. Whether every downstream handler (ws-gateway outbox, notification-svc) is idempotent for such replays was **not re-verified here**.

**Service shutdown budget (read from code and compose, not measured in the services).** `ws-gateway` drains sockets for up to 8 s, then waits up to 5 s for the consumer to stop (`gracefulShutdown`, `cmd/ws-gateway/main.go`). Neither `ws-gateway` nor `notification-svc` sets `stop_grace_period` in `docker-compose.prod.yml` (only `graph-gw` does), so Docker's 10 s default applies. At 1 s, `Close()` ≤ 0.75 s fits inside the 5 s consumer wait and, even after a full 8 s drain, inside 10 s. **At the top of the allowed range (10 s) `Close()` would take ≈ 7–8 s: it would exceed the 5 s wait (warning logged, process proceeds) and, after a long drain, risk SIGKILL.** Practical safe ceiling with the default grace period is about 2.5 s. The 10000 ms validation bound was kept as instructed; an operator who raises the knob above ≈ 2500 ms should also set `stop_grace_period`.

## 9. Remaining risks

1. Single local broker, no replication, tiny payloads. A replicated broker adds produce-side latency but the consumer-side long-poll behaviour is the same. Production values after the change are **UNVERIFIED** (not deployed).
2. Default changes on deploy for ws-gateway (250 ms → 1 s) and notification-svc (500 ms → 1 s) without any env edit. Intended; name it in the release notes. Effective cost: graceful restart of either consumer takes ≈ 0.5 s longer; a rolling restart briefly shows up to ≈ 1.3 s of delivery gap for the partitions that move.
3. The revoke reader (≈ 48 fetch/s at 250 ms) follows the same setting, as does the routed-mode consumer used by `delivery-svc`, whose 250 ms default also moved to 1 s. Which fan-out mode production runs was not checked (`WS_FANOUT_MODE` default `broadcast`; `delivery-svc` is the compose `routed` profile and does not run by default).
4. A value outside 50–10000 silently selects 1 s (chosen over failing startup so a typo cannot stop a consumer); it is now visible as a WARN at startup, which is **Tested** but only observable in a deployed container after the fact.
5. End-to-end latency through ws-gateway to a browser, and Kafka → DB → push for notification-svc, were not measured (B-remainder, C).

## 10. Rollback

Set `KAFKA_CONSUMER_MAX_WAIT_MS=250` (ws-gateway) / `500` (notification-svc) for the exact previous behaviour with no rebuild — the startup line then reads `source=env` and confirms it; or revert the files in §5 (`git checkout -- <file>` for modified files; delete the new ones).

## 11. Acceptance

| Item | State |
|---|---|
| Hypothesis proven/disproven in non-prod | **Runtime verified** (80 KB/s reproduced; scales as 1/MaxWait) |
| Delivery latency unchanged | **Runtime verified** at the Kafka-consumer level (8 + 3 runs) and through the real fan-out → Redis → WebSocket path (§7.1, pass/fail only, latency not recorded) |
| Loss / duplication / lag | **Runtime verified** 0 / 0 / 0 steady-state; rebalance run: 0 lost, ≤ 2 at-least-once duplicates at 1 s |
| Rebalance / shutdown at 1 s | **Runtime verified** (non-prod, §8): `Close()` ≤ 0.75 s |
| Startup logging | **Implemented, Tested** (unit + tripwire); not observed in a running service |
| Go build, vet, tests | **Tested** (§7) |
| Production effect | **Unverified**, **Blocked** on deploy authorization |
