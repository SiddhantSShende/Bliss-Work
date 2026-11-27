# Memory reservations without maximum limits

Policy (2026-11-26): **no CPU or memory limits** on any production service (the VM is the boundary; `doc-converter`,
the untrusted-document sandbox, keeps its security limits) and **minimum memory reservations** measured from real usage.
Proxmox ballooning stays enabled; the recommended balloon minimum is **24 GiB** (for the infrastructure owner to review,
see `proxmox-memory-policy.md`). Nothing in this change was deployed or recreated: it is compose-file edits plus an
apply script that is dry-run by default.

## Read this first: what a reservation does and does not do
| Verified how | Fact |
|---|---|
| Throwaway Compose project, 2026-11-26 | `deploy.resources.reservations.memory` -> `HostConfig.MemoryReservation` -> cgroup v2 **`memory.low`**, byte-exact (192M -> 201326592). `memory.max` stays `max`. |
| same test | **`reservations.cpus` does nothing at all**: `NanoCpus=0`, `cpu.weight=100`, identical to a container with no resources. It was only implying protection that did not exist, so it was removed everywhere. |
| Isolated cgroup experiment (below) | **A container's `memory.low` is ignored under VM-wide pressure unless its parent (`system.slice`) has `memory.low` covering it.** On this host `system.slice` is 0, so the reservations on postgres/redis/livekit have been **inert since they were added**. |
| kernel semantics | `memory.low` is best-effort and only steers *reclaim* (page cache, file-backed pages). It does **not** prevent an OOM kill, and it **cannot protect anonymous memory when there is no swap** (anonymous pages are never reclaimed anyway). Prod containers here are 85-99% anonymous. |
| `docker update --memory-reservation` | changes `memory.low` on a running container in place; `restarts=0`, `StartedAt` unchanged. |
| Compose `oom_score_adj` | applied to the container's init and **inherited by every child** (`-300` on init and a child). |

So reservations are worth having for exactly one thing: when something has to be reclaimed, take page cache from build and
batch work first and from production last. They are a priority hint, **not a guarantee of physical RAM**, and not OOM protection.

### The experiment (`/home/blisswork/backups/resource-limits-2026-11-25/memory-low-experiment.sh`)
Isolated throwaway cgroup tree capped at 320 MiB, mirroring root > system.slice > containers. A reserved container A (low=128M) and an
unreserved neighbour B each hold 100 MiB of page cache; C allocates 200 MiB of anonymous memory, forcing ~80 MiB of reclaim.

| Variant | A (reserved) cache | B (unreserved) cache |
|---|---|---|
| V0 control, no protection | 103 -> 38 MiB | 100 -> 79 MiB |
| V1/V3 **Docker-like: parent low = 0** | 103 -> 37 MiB | 100 -> 80 MiB (**A not protected**) |
| V2/V4 parent low = 256M | **100-103 -> 100-103 MiB** | 100 -> 14-18 MiB |

Reproduced twice. It touched no production cgroup; cleanup verified (no cgroup, no files, no OOM).

## Method for the values (no invented numbers)
`reservation = median of the observed memory.current (anon + file), rounded up to 16 MiB`, taken **per container, then the maximum across
replicas** (Compose applies one value to every replica). Observations per container (n = 18): 16 samples over 4 minutes at 07:2x, the 07:11
snapshot, and the 2026-11-25 mid-day snapshot. Peaks (`memory.peak`, this boot and the previous ~26 h) are shown as a sanity bound: no reservation
exceeds any observed peak. Median, not peak, because a reservation is a *minimum*: it should cover the footprint the service always has, not a spike.
Limitation: production traffic is low right now (3 websockets, 42 DB connections), so these are **idle-load** floors; revisit under load.

| Service (x replicas) | normal (median MiB) | peak seen (MiB) | **reservation** | was | per-container sum |
|---|---|---|---|---|---|
| kafka | 1161 (anon 1052: `-Xms1G` heap pre-touched) | 1389 | **1168M** + oom_adj -300 | none | 1168 |
| clamav (extmail overlay) | 952 (anon 946) | 1647 | **960M** | none | 960 |
| postgres | 385 (file+shmem 235 of 280 MB DB) | 881 | **400M** + oom_adj -300 | 2048M | 400 |
| graph-gw x2 | 149 / 111 | 275 | **160M** | none | 320 |
| auth-svc x2 | 114 / 122 | 257 | **128M** | none | 256 |
| task-svc x2 | 97 / 115 | 189 | **128M** | none | 256 |
| caddy | 112 | 163 | **128M** | none | 128 |
| billing-svc x2 | 85 / 91 | 164 | **96M** | none | 192 |
| livekit | 53 | 171 | **64M** | 256M | 64 |
| ws-gateway | 35 (3 sockets; ~64 KiB each, 12,000 cap => ~770 MiB) | 58 | **48M** | none | 48 |
| email-worker | 34 | 57 | **48M** | none | 48 |
| notification-svc x2 | 32 / 22 | 49 | **48M** | none | 96 |
| coturn | 25 | 50 | **32M** | none | 32 |
| nginx | 26 | 128 | **32M** | none | 32 |
| messaging-svc x2 | 29 / 22 | 200 | **32M** | none | 64 |
| integrations-svc x2 | 18 / 14 | 71 | **32M** | none | 64 |
| telemetry-svc x2 | 17 / 23 | 71 | **32M** | none | 64 |
| sticky-svc x2 | 14 / 18 | 26 | **32M** | none | 64 |
| sticky-relay | 17 | 32 | **32M** | none | 32 |
| redis | 20 (dataset 2 MiB of a 2 GiB cap) | 86 | **32M** + oom_adj -300 | 1G | 32 |
| doc-converter | 5 | 13 | *none* (sandbox keeps its 2 CPU / 1280M / 256 pids) | | |
| **Total** | | | | | **4320 MiB (4.2 GiB)** |

Changes to earlier values, and why: **postgres 2048M -> 400M**, **redis 1G -> 32M**, **livekit 256M -> 64M**. The old values were design guesses (they assumed a
22 GiB host and Redis at its 2 GiB cap) and were never effective anyway. The whole database is **280 MB** and Redis holds **2 MiB**, so a 2 GiB Postgres floor
could never be used. **If Redis's dataset grows toward its cap, or Postgres's cache does, re-measure**: `blisswork_container_memory_bytes{name=...}` is exported every minute.
Not measured (services not running here), so left alone: `delivery-svc`, the observability stack, the `recording` overlay (512M) and the `crossregion` NATS nodes (256M/64M) keep
their previous guesses, now labelled UNMEASURED in the file.

## Effective configuration (from `docker compose config`, deploy set)
34 services. Reservations: memory-only on 20 of them; **limits: only doc-converter**; **no `cpus`, `cpu_*`, `pids`, `mem_limit` anywhere else**; `oom_score_adj: -300` only on kafka, postgres, redis.
Machine-checked by `scripts/check-resource-policy.py` (18 checks, mutation-tested, now also in CI): fails on any CPU reservation, any non-memory reservation key, any limit outside
doc-converter, and `oom_score_adj` outside those three. Kafka persistence, Redis `maxmemory 2gb` + `noeviction`, Postgres `max_connections=200`, `WS_MAX_CONNECTIONS=12000`
and the otel `memory_limiter` are asserted too.

## Actual cgroup verification
| What | Result |
|---|---|
| Live prod containers today | `memory.low`: postgres 2048 MiB, redis 1024, livekit 256 (the old values); **all other containers 0**; `memory.max=max`, `cpu.max=max`, `pids.max` default (44066), everywhere except doc-converter (1280 MiB, 2 CPU, 256 pids) |
| New values on prod | **not applied** (needs a recreate or `scripts/apply-memory-reservations.sh --apply`, both awaiting your go-ahead). Dry run lists the 29 containers that differ |
| New values, mechanism | proven on throwaway containers: byte-exact `memory.low`, live `docker update`, `oom_score_adj` inheritance |
| `system.slice` | `memory.low=0`, `memory_recursiveprot` mounted => **reservations are not effective today**. The monitor reports this every 30 min (journald) and as `blisswork_vm_reservations_effective 0` |

## Priority evaluation
* **CPU: no mechanism needed.** The VM is 92-97% idle with ~0% steal (sysstat 2026-11-24..26); the load of 117-163 during the OOM incident was thrash, not CPU shortage.
  No CPU reservation/quota/weight is set. (Another session's builds already run with `--cpu-shares 256`, i.e. below prod's default.)
* **Memory reclaim priority:** reservations + `system.slice MemoryLow` (one host change, **needs your authorization**) make reclaim take page cache from unprotected cgroups first.
  `user.slice` (editors, agents, native builds) holds ~7.5 GiB and has low=0.
* **OOM victim ordering is the real exposure, and it is not about reservations.** Measured today with default adjustments, the kernel's order is: another session's browser containers
  (adj 300), then **Kafka (1.08 GiB RSS)**, then **ClamAV (0.95 GiB)**, then editors/agents. That is exactly what happened:
  Kafka's JVM was OOM-killed at 06:07:30, 06:12:14 and again at **10:06:17**; `clamd` at **10:08:14** (the kernel did also kill builds' `clippy-driver`/`rustc` at 08:19-08:28).
  `oom_score_adj: -300` on the three stateful services moves them below every observed non-prod process. It is a judgment value (not a measurement); it is **not a limit**
  and does not stop a genuine leak in those services, only stops them being picked *because they are big*.
* Background build/batch workloads should not run here at all (`production-workload-isolation.md`). Nobody else's processes were touched.

## Apply (needs authorization; none of it was run)
```bash
scripts/apply-memory-reservations.sh                   # dry run: per-container current -> desired, and whether system.slice covers the sum
sudo scripts/apply-memory-reservations.sh --apply --system-slice-runtime   # no restarts; protection until next reboot (try this first)
sudo scripts/apply-memory-reservations.sh --apply --system-slice --oom-adjust   # persistent MemoryLow; live oom_score_adj on kafka/postgres/redis
# the compose edits take effect on containers at their next recreate (make prod-deploy); until then the script above is how to apply them now.
```
Rollback: `docker update --memory-reservation 0 <c>`; `systemctl revert system.slice`; `echo 0 | sudo tee /proc/<pid>/oom_score_adj`; or the compose files in `/home/blisswork/backups/resource-limits-2026-11-25/files-before-reservations/`.
`MemoryLow` on `system.slice` is a protection, not a limit, but it is a host-wide systemd setting, hence the authorization gate.

## Remaining memory risks
1. **No reservation prevents an OOM kill.** With ballooning on and no swap, a VM that the hypervisor shrinks below the working set will still kill processes. Today it killed Kafka's JVM a third time and `clamd`. The mitigation is the balloon **minimum (24 GiB recommended)** and moving builds off the VM.
2. **ClamAV is currently dead inside a running container** (`unhealthy`, `OOMKilled=true`; Docker did not restart it because PID 1 survived). External-mail attachments are **fail-closed** (blocked, not served), so this is user-visible but safe. It needs a restart; that was deferred because ClamAV needs ~1 GiB (peak 1.6 GiB) and restarting it at 2.4 GiB available risked another OOM kill of Kafka.
3. Reservations are idle-load floors; under real traffic revisit.
4. `user.slice` memory (~7.5 GiB) is unmanaged by design.
5. Redis/Postgres floors will under-state their needs if their data grows (alert via the exported per-container series).

## Monitoring (continues working; extended)
`blisswork-vm-memory.timer` now also exports per-container `memory.low`, the configured sum, `system.slice`'s `memory.low` and `blisswork_vm_reservations_effective`, with a journald warning and the Prometheus rule `VMReservationsInactive`. 99 fixture tests pass (the effectiveness logic is mutation-tested).
