# Production incident: Kafka down after disk exhaustion; consumers stuck on name resolution

> **Update 2026-11-26 (verified against the repository).** The open risk below that Kafka data is not on a volume has been addressed: `docker-compose.prod.yml` now sets `KAFKA_LOG_DIRS=/var/lib/kafka/data` and mounts the `kafkadata` volume there. The migration is described in [`kafka-persistence-migration-2026-11-25.md`](./kafka-persistence-migration-2026-11-25.md). The sections below, including the recommendations marked "not implemented", describe the situation on 2026-11-20.


Date: 2026-11-20 (UTC). Host: `Blisswork-prod`. Compose project: `task-board-prod`
(`/home/blisswork/projects/Bliss-Work/Bliss-Work/docker-compose.prod.yml`). Network: `task-board-prod_taskboard`.

Status key: PASS = verified, FAIL = verified bad, BLOCKED = could not be done, NOT VERIFIED = no evidence gathered.

## 1. Summary

The root filesystem hit 100% at about 04:50 UTC. The cause was Rust build artifacts
(`rust-services/target`, 29-37 GB) produced by the integrations-svc migration work **running on the
production host**. The Kafka broker could not write its checkpoint file (`No space left on device`)
and exited at 04:50:45. Docker's automatic restart then failed with
`failed to mount ...: no space left on device`, which left the container stopped, detached from the
network (no IP) and its `kafka` alias unresolvable.

Every Kafka client then failed with `Temporary failure in name resolution` for the broker
(`kafka:9092`). That is the symptom first reported for integrations-svc and email-worker; task-svc,
telemetry-svc, sticky-svc and auth-svc-2 were affected identically.

Recovery: free disk (`cargo clean` of generated artifacts), then `docker start` the existing Kafka
container. All consumers re-resolved the name and rejoined on their own. No consumer was restarted.

The broker was **down for 1 h 12 min** (04:50:46 to 06:02:43). During that window `docker ps` still
showed Kafka as `Up About an hour (healthy)`: a stale view. Anything that trusts `docker ps` would
have reported green.

## 2. Timeline (UTC)

| Time | Event | Evidence |
|---|---|---|
| ~04:49:55 | Kafka container (re)started, restart count 2 | `.State.StartedAt` |
| 04:50:16-35 | Normal rebalances as clients reconnect | Kafka log |
| 04:50:45 | `ERROR Error while writing to checkpoint file /tmp/kafka-logs/replication-offset-checkpoint ... No space left on device`; broker stops | Kafka log |
| 04:50:46 | Container `exited`, exit 1; restart attempt failed: `failed to mount : mkdir /var/lib/docker/rootfs/overlayfs/<id>: no space left on device` | `.State.Error` |
| 04:50 to 06:02 | Broker down. Clients log `[Errno -3] Temporary failure in name resolution`, about 20k `NodeNotReadyError` lines per hour per consumer | consumer logs |
| (earlier, same session) | `target/debug/incremental` (9 GB) deleted; disk 100% to ~95% | prior report |
| ~06:00 | Investigation started. `docker ps` reported Kafka healthy; `docker inspect` reported `Running=false`, `Pid=0` | this investigation |
| 06:01 | `cargo clean` through `tools/dev/cargo.sh`: 30.2 GiB removed; disk 95% to 64% | `df` |
| 06:02:43 | `docker start task-board-prod-kafka-1` | |
| 06:02:50 | Kafka log recovery of unflushed segments (normal after an unclean stop); 0 ERROR lines | Kafka log |
| 06:03:02 | Clients' last errors: `Connection refused` / `Connect call failed ('172.20.0.19', 9092)` (name now resolves; broker still booting) | consumer logs |
| 06:03:02-06 | All Python groups rejoin and are assigned partitions | Kafka + consumer logs |
| 06:03:21 | Kafka health check `healthy` | |
| 06:03:22 | Go consumers (messaging, ws-gateway, notification) rejoin | Kafka log |
| 06:05 | 0 connection errors across 18 Kafka client containers since 06:03:30 | log scan |

The consumers' own logs only reach back about an hour, so the first-failure time per consumer in the
logs (05:12-05:39) is the start of retained log, not the true first failure. The broker death time
(04:50:45) is authoritative.

## 3. Affected services

Python (aiokafka): integrations-svc-1/-2, email-worker-1 (groups `email-worker`, `email-worker-relay`),
task-svc-1/-2, telemetry-svc-1/-2, sticky-svc-1/-2, auth-svc-2.
Go (kafka-go) services showed no matching error lines, but their groups also lost the broker and
rejoined at 06:03:22.
Producers that publish through a transactional outbox (integrations-svc and others) could not
publish during the window; their backlog depends on each service's outbox drain (not inspected).

## 4. Root cause

Confirmed: **disk exhaustion on the production host, caused by Rust build output in
`rust-services/target`, killed the Kafka broker; the failed automatic restart left the container
stopped and detached from the Docker network, so the `kafka` DNS alias had no address.**

Per consumer (integrations-svc and email-worker are identical in cause):

| Question | Finding |
|---|---|
| Failed hostname | `kafka` (port 9092), from `KAFKA_BROKERS=kafka:9092` |
| DNS resolution failed? | Yes: `[Errno -3] Temporary failure in name resolution` |
| Why | Container had no network endpoint IP (`ip=invalid IP`); the alias vanishes with the endpoint |
| TCP failed? | Not reachable while stopped; `Connection refused` while booting; fine once up |
| Metadata / group membership | Failed while the broker was down; restored on rejoin |
| Advertised-listener mismatch? | Ruled out: `KAFKA_ADVERTISED_LISTENERS=PLAINTEXT://kafka:9092` is consistent with the bootstrap name |
| Stale Docker DNS / network recreation? | Ruled out: network created 2026-10-26, not recreated; the endpoint was absent, not stale |
| Consumer defect? | No: aiokafka retried and rejoined unaided once the broker returned |

Hypotheses not tested: why Docker did not keep retrying the start after the failed mount (restart
policy is `unless-stopped`); why `docker ps` kept reporting `running/healthy`.

## 5. Kafka health

- Broker: healthy since 06:03:21; 0 ERROR lines since start.
- Image `apache/kafka:3.9.0`, single node (id 1), listeners `PLAINTEXT://:9092`, `CONTROLLER://:9093`.
- Data survived: group generations continued (task-svc 100 to 102/103, integrations-svc 137 to 138),
  so committed offsets were intact.
- **Latent critical risk (new finding):** the named volume `task-board-prod_kafkadata` is mounted at
  `/var/lib/kafka/data` and is **0 B**. The broker actually writes to `/tmp/kafka-logs`, inside the
  container's writable layer (388 MB). All topics and consumer offsets are in that layer. Recreating
  the container (`docker compose up` after a config change, `--force-recreate`, `docker rm`) would
  destroy them. This incident was recoverable only because the container was restarted, not recreated.

## 6. Disk findings

Before: 90 GB used of 96 GB (95%), 5.7 GB free. After `cargo clean`: 61 GB used (64%), 35 GB free.

| Consumer | Size |
|---|---|
| `rust-services/target` | 29 GB (`debug` 29 GB, `release` 152 MB), git-ignored |
| Docker images | 37.3 GB (26.2 GB reclaimable) |
| Docker build cache | 24.5 GB (5 GB reclaimable) |
| Docker volumes | 7.6 GB (6.5 GB reclaimable; **not touched**) |
| Journals / `/var/log` | 3.0 GB / 3.3 GB |
| `~/.cargo` | 345 MB |

Not touched: images, build cache, volumes, journals, container logs.

## 7. Actions performed

1. Read-only diagnosis (`docker ps/inspect/logs/system df`, `df`, `du`, `ps`). No `docker exec`.
2. `tools/dev/cargo.sh clean` in `rust-services/` (verified no build running, path git-ignored,
   no tracked changes affected). Removed 30.2 GiB of generated artifacts.
3. `docker start task-board-prod-kafka-1` (existing container; not recreated, network untouched).

Not done: no consumer restarted; no offsets reset; no topic, group, secret, volume, network or
configuration change; no Rust service deployed; no legacy source modified. Services restarted: **Kafka only**.
The only production-side process touched was Kafka; no unrelated container restarted (checked via
`StartedAt`).

## 8. Recovery verification

| Check | Status | Evidence |
|---|---|---|
| Kafka healthy | PASS | health `healthy` 06:03:21; 0 ERROR lines |
| DNS resolution of `kafka` | PASS | alias `kafka` -> 172.20.0.19; errors changed from `-3` to `Connection refused` to none |
| integrations-svc rejoined, partitions assigned | PASS | group `integrations-svc` generation 137/138, 2 members; "Setting newly assigned partitions" 06:03:06 |
| email-worker rejoined, partitions assigned | PASS | groups `email-worker` gen 69 and `email-worker-relay` gen 109 |
| No repeated connection errors | PASS | 0 matching lines in 18 containers from 06:03:30 to 06:05 |
| Message processing and offset advancement | NOT VERIFIED | needs `kafka-consumer-groups --describe`, which requires exec into the production Kafka container; not run |
| Consumer lag stable or decreasing | NOT VERIFIED | same |
| Email processing operational | NOT VERIFIED | no business log lines yet; needs lag/offset or a delivery observation |
| No duplicate processing / message loss | NOT VERIFIED | at-least-once semantics: messages consumed but not yet committed before the crash may be redelivered; downstream idempotency was not examined |
| Stability over time | PARTIAL | about 2 minutes observed; re-check over a longer window |

## 9. Current production health (06:05 UTC)

Kafka healthy; all other containers healthy; root filesystem 64% (35 GB free); only Kafka was
started after 04:45. Consumer lag, outbox backlog drain and email delivery are not yet confirmed.

## 10. Remaining risks

1. **Kafka data is not on a volume** (section 5). Highest risk; any recreate loses all topics and offsets.
2. **Disk will refill** if Rust builds continue on this host (29 GB `debug` per full build).
3. `docker ps` can report a dead container as healthy; alerting based on it will miss this failure.
4. Single-node Kafka, `restart: unless-stopped`: a failed restart leaves it down indefinitely.
5. Outbox backlogs accumulated during the 72 minutes outage; confirm they drain without dead-lettering.
6. Messages in flight at the crash may be redelivered; verify consumer idempotency for email-worker.

## 11. Recommendations (not implemented; need approval)

1. **Move Kafka data onto the volume** (`KAFKA_LOG_DIRS=/var/lib/kafka/data`) with a planned,
   backed-up migration. Until then, never recreate the Kafka container.
2. **Do not build on the production host.** Run Cargo/Docker builds on a separate builder, or in a
   build container with its own size-capped volume or filesystem; never share the production root.
3. **Disk alerts** at 80% (warn), 90% (page), 95% (critical, stop builds); also alert on free inodes.
4. **Build-cache policy:** `cargo clean` (or `cargo sweep`) after each release build; cap `target/` at 10 GB;
   keep `CARGO_INCREMENTAL=0` for CI-style builds; `docker builder prune --filter until=168h` weekly
   (builder cache only, never `--volumes`).
5. **Log rotation:** set `max-size`/`max-file` in the Docker `json-file` logging options (consumers
   emit about 20k error lines per hour while disconnected) and cap journald (`SystemMaxUse=1G`).
6. **Broker-aware health checks:** consumer `/readyz` currently returns 200 while the broker is
   unreachable (observed). Make readiness fail (or export a gauge) when the consumer has no
   assigned partitions or the last fetch is older than N seconds.
7. **Lag and group monitoring:** alert on consumer lag growth and on group member count dropping to 0.
8. **Monitor Kafka by process/endpoint,** not `docker ps`: check `State.Running` via inspect or a
   TCP/metadata probe from outside.
9. **Bounded reconnect backoff** with jitter on the clients (aiokafka defaults already retry; add
   log throttling to avoid 20k lines/hour).
10. **Docker DNS diagnostics runbook:** on name-resolution errors check `docker inspect <kafka>`
    for an empty `IPAddress`/`EndpointID` before touching consumers.
