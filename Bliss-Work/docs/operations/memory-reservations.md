# Production VM memory: reservations, balloon policy and monitoring

## Purpose
Single reference for how production memory is protected and watched on `Blisswork-prod`: the no-limits policy, minimum memory
reservations (cgroup `memory.low`), the `system.slice` finding, OOM-victim ordering, the hypervisor (Proxmox) balloon policy and
recommended floor, and the VM memory monitor with its alert thresholds. (Filename is kept because compose files, scripts, alert
rules and infra comments cite it.)

## Scope
Guest-side only. Nothing on Proxmox was inspected or changed (no access). Everything marked "Needs the infrastructure owner" requires the hypervisor.
Incident history (disk, OOM kills, edge stall, Kafka persistence) is in [INCIDENTS_AND_HARDENING.md](./INCIDENTS_AND_HARDENING.md).

## Current implementation (status as of the sources, 2026-11-26)
| Item | Status |
|---|---|
| Policy: **no CPU or memory limits** on any production service; the VM is the boundary. `doc-converter` (untrusted-document sandbox) keeps `limits: { cpus: "2.00", memory: 1280M, pids: 256 }` | **Implemented in `docker-compose.prod.yml`** (limit still present in the tree, 2026-12-04); **not deployed/recreated** per the source |
| Memory-only `deploy.resources.reservations.memory` on 20 services, `oom_score_adj: -300` on kafka, postgres, redis | **Implemented in compose source (verified in tree 2026-12-04: three `oom_score_adj: -300`)**; **not applied on running prod containers** (needs a recreate via `make prod-deploy`, or the apply script) |
| `reservations.cpus` removed everywhere (it does nothing) | Implemented in compose |
| `scripts/check-resource-policy.py` (18 checks, mutation-tested, in CI) | Implemented / verified locally then; also in `infra-policy.yml` |
| `scripts/apply-memory-reservations.sh` (dry run by default) | Implemented; **no `--apply` run on prod** (awaits authorization) |
| `system.slice` `MemoryLow` | **Not set** (0): reservations are currently **inert** under VM-wide pressure |
| VM memory monitor `blisswork-vm-memory.timer` | Source implemented, 99 fixture tests pass; described as running on this host (alerts to journald; it logged CRITICAL four minutes before the first kill) |
| Proxmox balloon floor (24 GiB recommended) | **Proposed**; owner of the hypervisor has not confirmed anything in the sources |
| Swap | None; a small swapfile is an **undecided** option |

## Read this first: what a reservation does and does not do
| Verified how | Fact |
|---|---|
| Throwaway Compose project, 2026-11-26 | `deploy.resources.reservations.memory` -> `HostConfig.MemoryReservation` -> cgroup v2 **`memory.low`**, byte-exact (192M -> 201326592). `memory.max` stays `max` |
| same test | **`reservations.cpus` does nothing**: `NanoCpus=0`, `cpu.weight=100`, identical to a container with no resources. It only implied protection that did not exist, so it was removed everywhere |
| Isolated cgroup experiment (below) | **A container's `memory.low` is ignored under VM-wide pressure unless its parent (`system.slice`) has `memory.low` covering it.** On this host `system.slice` is 0, so the reservations on postgres/redis/livekit have been **inert since they were added** |
| kernel semantics | `memory.low` is best-effort and only steers *reclaim* (page cache, file-backed pages). It does **not** prevent an OOM kill and **cannot protect anonymous memory when there is no swap**. Prod containers here are 85-99% anonymous |
| `docker update --memory-reservation` | changes `memory.low` on a running container in place; `restarts=0`, `StartedAt` unchanged |
| Compose `oom_score_adj` | applied to the container's init and **inherited by every child** (`-300` on init and a child) |

Reservations are worth having for one thing: when something has to be reclaimed, take page cache from build and batch work first and from production last.
They are a priority hint, **not a guarantee of physical RAM**, and not OOM protection.

### The experiment (`/home/blisswork/backups/resource-limits-2026-11-25/memory-low-experiment.sh`, outside the repo)
Isolated throwaway cgroup tree capped at 320 MiB mirroring root > system.slice > containers. Reserved container A (low=128M) and unreserved neighbour B each hold 100 MiB of page cache; C allocates 200 MiB anonymous, forcing ~80 MiB of reclaim.

| Variant | A (reserved) cache | B (unreserved) cache |
|---|---|---|
| V0 control, no protection | 103 -> 38 MiB | 100 -> 79 MiB |
| V1/V3 **Docker-like: parent low = 0** | 103 -> 37 MiB | 100 -> 80 MiB (**A not protected**) |
| V2/V4 parent low = 256M | **100-103 -> 100-103 MiB** | 100 -> 14-18 MiB |

Reproduced twice; touched no production cgroup; cleanup verified.

## Technical details

### Method for the reservation values (no invented numbers)
`reservation = median of observed memory.current (anon + file), rounded up to 16 MiB`, taken **per container, then the maximum across replicas** (Compose applies one value to every replica).
Observations per container (n = 18): 16 samples over 4 minutes at 07:2x, the 07:11 snapshot, and the 2026-11-25 mid-day snapshot. Peaks (`memory.peak`, this boot and the previous ~26 h) are a sanity bound: no reservation exceeds any observed peak.
Median, not peak, because a reservation is a minimum. **Limitation:** traffic was low (3 websockets, 42 DB connections), so these are **idle-load floors**; revisit under load.

| Service (x replicas) | normal (median MiB) | peak seen (MiB) | **reservation** | was |
|---|---|---|---|---|
| kafka | 1161 (anon 1052: `-Xms1G` heap pre-touched) | 1389 | **1168M** + oom_adj -300 | none |
| clamav (extmail overlay) | 952 (anon 946) | 1647 | **960M** | none |
| postgres | 385 (file+shmem 235 of 280 MB DB) | 881 | **400M** + oom_adj -300 | 2048M |
| graph-gw x2 | 149 / 111 | 275 | **160M** | none |
| auth-svc x2 | 114 / 122 | 257 | **128M** | none |
| task-svc x2 | 97 / 115 | 189 | **128M** | none |
| caddy | 112 | 163 | **128M** | none |
| billing-svc x2 | 85 / 91 | 164 | **96M** | none |
| livekit | 53 | 171 | **64M** | 256M |
| ws-gateway | 35 (3 sockets; ~64 KiB each, 12,000 cap => ~770 MiB) | 58 | **48M** | none |
| email-worker | 34 | 57 | **48M** | none |
| notification-svc x2 | 32 / 22 | 49 | **48M** | none |
| coturn | 25 | 50 | **32M** | none |
| nginx | 26 | 128 | **32M** | none |
| messaging-svc x2 | 29 / 22 | 200 | **32M** | none |
| integrations-svc x2 | 18 / 14 | 71 | **32M** | none |
| telemetry-svc x2 | 17 / 23 | 71 | **32M** | none |
| sticky-svc x2 | 14 / 18 | 26 | **32M** | none |
| sticky-relay | 17 | 32 | **32M** | none |
| redis | 20 (dataset 2 MiB of a 2 GiB cap) | 86 | **32M** + oom_adj -300 | 1G |
| doc-converter | 5 | 13 | *none* (sandbox keeps its 2 CPU / 1280M / 256 pids) | |
| **Total (per-container sum, one replica each)** | | | **4320 MiB (4.2 GiB)** | |

**Update 2026-12-07:** `billing-svc x2` (96M each) was decommissioned from `docker-compose.prod.yml`; that 192M floor is no longer reserved and the per-container **Total** above is not recalculated (the measurements are a dated record).

Changes to earlier values: **postgres 2048M -> 400M**, **redis 1G -> 32M**, **livekit 256M -> 64M**. The old values were design guesses (assumed a 22 GiB host and Redis at its 2 GiB cap) and were never effective. The whole database is **280 MB** and Redis holds **2 MiB**.
**If Redis's dataset grows toward its cap, or Postgres's cache does, re-measure**: `blisswork_container_memory_bytes{name=...}` is exported every minute.
Not measured (services not running at the time), so left at their previous guesses and labelled UNMEASURED in the files: `delivery-svc`, the observability stack, the `recording` overlay (512M), the `crossregion` NATS nodes (256M/64M).

Tree check 2026-12-04: `docker-compose.prod.yml` contains reservation lines for 32M, 48M, 64M, 96M, 128M, 160M, 400M and 1168M, consistent with the table; the per-service mapping was not re-derived.

### Effective configuration (from `docker compose config`, deploy set, 2026-11-26)
34 services. Reservations: memory-only on 20; **limits: only doc-converter**; no `cpus`, `cpu_*`, `pids`, `mem_limit` anywhere else; `oom_score_adj: -300` only on kafka, postgres, redis.
`scripts/check-resource-policy.py` fails on any CPU reservation, any non-memory reservation key, any limit outside doc-converter, and `oom_score_adj` outside those three; it also asserts Kafka persistence, Redis `maxmemory 2gb` + `noeviction`, Postgres `max_connections=200`, `WS_MAX_CONNECTIONS=12000` and the otel `memory_limiter`.

### Actual cgroup verification (2026-11-26)
| What | Result |
|---|---|
| Live prod containers | `memory.low`: postgres 2048 MiB, redis 1024, livekit 256 (the **old** values); all other containers 0; `memory.max=max`, `cpu.max=max`, `pids.max` default (44066) everywhere except doc-converter (1280 MiB, 2 CPU, 256 pids) |
| New values on prod | **not applied**; dry run listed the 29 containers that differ |
| New values, mechanism | proven on throwaway containers: byte-exact `memory.low`, live `docker update`, `oom_score_adj` inheritance |
| `system.slice` | `memory.low=0`, `memory_recursiveprot` mounted => reservations not effective. The monitor reports this every 30 min (journald) and as `blisswork_vm_reservations_effective 0` |

### Priority evaluation
- **CPU: no mechanism needed.** VM 92-97% idle, ~0% steal (sysstat 2026-11-24..26); load 117-163 during the OOM incident was thrash, not CPU shortage. No CPU reservation/quota/weight set (another session's builds already ran with `--cpu-shares 256`, below prod's default).
- **Memory reclaim priority:** reservations + `system.slice MemoryLow` (one host change, needs authorization) make reclaim take page cache from unprotected cgroups first. `user.slice` (editors, agents, native builds) holds ~7.5 GiB, low=0.
- **OOM victim ordering is the real exposure, and it is not about reservations.** With default adjustments the kernel's order was: another session's browser containers (adj 300), then **Kafka (1.08 GiB RSS)**, **ClamAV (0.95 GiB)**, then editors/agents.
  That is what happened: Kafka's JVM OOM-killed at 06:07:30, 06:12:14 and **10:06:17**; `clamd` at **10:08:14** (the kernel also killed builds' `clippy-driver`/`rustc` at 08:19-08:28). `oom_score_adj: -300` on the three stateful services moves them below every observed non-prod process.
  It is a judgment value (not a measurement), not a limit, and does not stop a genuine leak; it only stops them being picked *because they are big*.
- Background build/batch workloads should not run on this VM at all (policy in [INCIDENTS_AND_HARDENING.md](./INCIDENTS_AND_HARDENING.md) section 4).

## Hypervisor memory (Proxmox) policy

### Measured from inside the guest
| Fact | Value | How |
|---|---|---|
| Hypervisor | KVM, `qemu-guest-agent` running, one `virtio-balloon` device | `systemd-detect-virt`, `/sys/bus/virtio` |
| **Configured memory** | **40 GiB** (SMBIOS one 40 GB device); kernel boot line `Memory: 37.58G/40.0G available` identical at all four boots (2026-11-25 04:21, 06:51; 2026-11-26 04:42, 06:16) | `dmidecode` |
| Balloon activity | `balloon_inflate`/`balloon_deflate` counters; held = (inflate - deflate) x 4 KiB | `/proc/vmstat` |
| CPU steal | ~0% (max 0.04% over 2026-11-24..26) | `sar -u` |
| Swap | none | `/proc/swaps` |

Reclamation history (every boot starts with the full 40 GiB; the hypervisor takes memory back while the guest runs):

| When (UTC, 2026-11-26) | MemTotal | Balloon holds | Note |
|---|---|---|---|
| 04:42 boot | ~38 GiB | ~0 | |
| 06:00 | 14.7 GiB | 24.4 GiB | MemAvailable 2.4 GiB |
| **06:07:33** | **13.35 GiB** (lowest in the 06:xx series; later notes cite as low as 11 GiB) | 25.8 GiB | OOM killed Kafka's JVM (also 06:12:14) |
| 06:15:59 | | | clean `poweroff` issued by someone; VM restarted |
| 06:16 boot | 38.7 GiB | 0.5 GiB | |
| 06:35 | 28.5 GiB | 10.8 GiB | reclaiming ~0.6 GiB/min |
| 06:50 | 21.2 GiB | 18.0 GiB | ~0.25-0.30 GiB/min |
| 06:59 | 19.6 GiB | 19.5 GiB | |

The pattern played out twice in one day; the guest has no say (0.3-0.6 GiB/min removes ~12 GiB in 20 minutes). `sysstat` also shows MemAvailable below 0.5 GiB on 18, 20, 23 and 26 Nov (10-minute samples).

Inferences (not proven from here): the balloon minimum is at most ~13.3 GiB; memory is dynamically allocated, not guaranteed (63% reclaimed); the host is under memory pressure (Proxmox automatic ballooning only inflates when host use is high, default ~80%), suggesting overcommit across guests; each reboot restored the full 40 GiB.

Why it is dangerous here: **no swap** (reclaimed memory is gone; the OOM killer is the only relief valve); the victim is chosen by size, not blame (Kafka's JVM, `oom_score_adj` 0 then, was killed twice while a build container elsewhere was the cause);
per-container limits were removed deliberately, which is only safe if the boundary is **stable** (25 GiB moved in 90 minutes); Postgres, Kafka and Redis share the VM.

### Options
| | 1. Fixed memory | 2. Ballooning with a guaranteed minimum | 3. Current (dynamic, unknown floor) |
|---|---|---|---|
| Proxmox setting (verify names for your version) | `memory: 40960`, `balloon: 0` | `memory: 40960`, `balloon: <min MiB>` with min >= 24576 | as is |
| Guest sees | constant 40 GiB | between min and 40 GiB | 13-40 GiB observed |
| OOM risk from reclaim | none from the hypervisor | only below the minimum | **proven (kills in one day)** |
| Host flexibility / cost | none / highest | floor reserved / medium | maximum / lowest |
| Fits "VM is the boundary" | yes | **yes if min covers the working set (chosen: min 24 GiB)** | no |

### Decision recorded 2026-11-26: ballooning stays enabled; recommended minimum 24 GiB (**Proposed** to the infrastructure owner)
Direction from the platform owner: keep Proxmox ballooning **enabled**, keep the maximum (40 GiB) and other VM configuration, and put a recommended balloon **minimum of 24 GiB** in front of the infrastructure owner (Option 2). Nothing on Proxmox was changed.
- **Ask for:** `balloon` minimum **>= 24576 MiB** (covers production's ~12 GiB worst case + kernel/page cache + the ~8 GiB of non-production work still on the VM), `memory` unchanged at 40960 MiB. Once builds are off the VM a floor of ~16 GiB would cover production alone.
- **Why a floor matters even with every other mitigation:** with ballooning on and no swap, a VM shrunk below its working set gets processes OOM-killed. Reservations, `oom_score_adj` and monitoring change *which* process dies and how early we know; only a floor stops it.
- Option 1 remains technically safest and an alternative if the host can spare it; it was **not** chosen.
- Verify after a change: `scripts/vm-memory-monitor.sh --status`; expect MemTotal not below 24 GiB, `balloon_inflate` to stop growing, and the CAPACITY alert (configured "MemTotal below 24 GiB") to stay silent. It fired in the sources.

Sizing basis (production only): containers 4-5 GiB total; peaks ClamAV 1.65 GiB, Kafka 1.39 GiB (heap `-Xmx1G` + off-heap), Postgres 0.88 GiB; bounded growth Redis `maxmemory` 2 GiB, ws-gateway ~0.8 GiB at its 12,000-connection cap, ~25 Go/Rust/Python containers at 0.1-0.25 GiB; worst-case simultaneous sum ~12 GiB;
kernel/slab/page cache 3-5 GiB => **~16 GiB** floor for production alone. Non-production load on the same VM added up to 12 GiB (Rust build allowance), 4.4 GiB RAM-backed `/tmp`, ~2 GiB editors/agents => **>= 24 GiB** while that continues.

### Needs the infrastructure owner (run on the Proxmox host, not the guest)
```
qm config <vmid>                       # memory, balloon (min), shares, hotplug, numa
pvesh get /nodes/<node>/status         # host memory total/used, KSM
cat /etc/pve/datacenter.cfg            # cluster-wide ballooning settings
journalctl -u pvestatd | grep -i balloon   # when/why targets were changed
```
Also ask: host RAM total vs the sum of guests' `memory`, whether other VMs have higher `shares`, and whether the 06:15:59 `poweroff` was automatic (watchdog/HA fence) or manual (**Unknown**).

## VM memory monitor

### What it measures
`scripts/vm-memory-monitor.sh` samples `/proc` and cgroups once a minute (Docker only for container names; if unavailable or timing out, it scans cgroups and labels by short id): MemTotal, MemAvailable, swap, PSI memory pressure, kernel OOM kills (`/proc/vmstat oom_kill`),
balloon activity (held = inflate - deflate; MemTotal + held ~ configured maximum, an inference), RAM-backed tmpfs, per-container `memory.current`/`memory.peak`.

### Levels and thresholds (alert thresholds only; nothing limits any container)
| Level | Condition (defaults) |
|---|---|
| 1 warning | MemAvailable < **16 GiB** (scaled), **or** balloon reclaiming >= **0.25 GiB/min** |
| 2 critical | MemAvailable < **8 GiB** (scaled) |
| 3 emergency | a kernel OOM kill since the last run, **or** sustained severe pressure (PSI some60 >= 40% or full60 >= 10% for 3 consecutive runs) |

Configurable in `/etc/default/blisswork-vm-memory` (template `infra/systemd/blisswork-vm-memory.default`); re-read every run, no restart.
- **Scaling with the VM:** 16/8 GiB describe a VM of `MEM_THRESHOLD_REFERENCE_GIB` (default 32); a smaller VM scales them down proportionally (never up): at 14 GiB warn = 7, critical = 3.5. At or above 32 GiB they apply as written. (Fixes a permanent warning on small VMs.) The incident's 14.7 GiB total / 2.39 GiB available is still critical. `MEM_THRESHOLD_REFERENCE_GIB=0` restores fixed absolute thresholds.
- **CAPACITY alert:** MemTotal below `MEM_EXPECTED_MIN_PCT` of `MEM_EXPECTED_TOTAL_GIB`, repeated every `ALERT_REPEAT_MINUTES` until fixed. Configured on this host as **24 GiB at 100%** ("the hypervisor took the VM below the 24 GiB balloon floor we recommended"); code default is off (0). It does not change the level.
- **Balloon reclaim rate** (GiB/min) is measured over `BALLOON_RATE_WINDOW_MIN` (5) minutes from the earliest sample in the window, and once raised clears only below half the threshold (a 1-minute rate flapped WARNING/RECOVERED in production; regression-tested). The alert includes an ETA ("reclaiming 0.28 GiB/min, ~25 min until MemAvailable reaches critical").
- **Balloon resize notice** when MemTotal moves >= `BALLOON_CHANGE_PCT` (10%).
- **Reservations watched:** exports `blisswork_container_memory_low_bytes{name}`, `blisswork_vm_reservations_configured_bytes`, `blisswork_vm_system_slice_memory_low_bytes`, `blisswork_vm_reservations_effective` (0 when configured > covered); logs `RESERVATIONS INACTIVE` every `ALERT_REPEAT_MINUTES` (not a pressure level); rule `VMReservationsInactive` fires after 10 minutes. 99 fixture tests pass (effectiveness logic mutation-tested).

### Where alerts go
- **journald** (the only sink today): `journalctl -t blisswork-vm-memory`; syslog priorities warning/crit/emerg; alerts on level change, every 30 min while degraded, on recovery, and on a >= 10% MemTotal move.
- **Prometheus textfile** `/var/lib/blisswork-alerts/vm_memory.prom` (`blisswork_vm_*`, `blisswork_container_memory_*`) for node_exporter's textfile collector. Rules in `infra/observability/prometheus/rules/vm_memory.yml`: `VMMemoryAvailableLow`, `VMMemoryAvailableCritical`, `VMMemoryEmergency`, `VMOomKill`, `VMMemoryBalloonShrinking`, `VMBalloonReclaimingFast`, `VMMemoryBelowExpectedSize`, `VMReservationsInactive`, `VMSwapHeavilyUsed`, `VMTmpfsHoldingMemory`, `VMMemoryMonitorStale`, `VMMemoryMonitorAbsent` (names verified in the tree). Production ran neither Prometheus nor node_exporter, so these rules are **unexercised**.
- **Optional hook:** `ALERT_COMMAND` in the defaults file (receives `LEVEL`, `LEVEL_NAME`, `MESSAGE`). No pager integration.

## Operational instructions

### Apply reservations (needs authorization; none of it was run) [WRITE]
```bash
scripts/apply-memory-reservations.sh                   # dry run: per-container current -> desired, and whether system.slice covers the sum
sudo scripts/apply-memory-reservations.sh --apply --system-slice-runtime   # no restarts; protection until next reboot (try this first)
sudo scripts/apply-memory-reservations.sh --apply --system-slice --oom-adjust   # persistent MemoryLow; live oom_score_adj on kafka/postgres/redis
# the compose edits take effect on containers at their next recreate (make prod-deploy); until then the script is how to apply them now.
```
Rollback: `docker update --memory-reservation 0 <c>`; `systemctl revert system.slice`; `echo 0 | sudo tee /proc/<pid>/oom_score_adj`; or the pre-change compose files in `/home/blisswork/backups/resource-limits-2026-11-25/files-before-reservations/`.
`MemoryLow` on `system.slice` is a protection, not a limit, but it is a host-wide systemd setting, hence the authorization gate.

### Install / status / rollback of the monitor [WRITE except status/test]
```bash
sudo install -m 0755 scripts/vm-memory-monitor.sh /usr/local/sbin/blisswork-vm-memory-monitor
sudo install -m 0644 infra/systemd/blisswork-vm-memory.{service,timer} /etc/systemd/system/
sudo install -m 0644 infra/systemd/blisswork-vm-memory.default /etc/default/blisswork-vm-memory   # first time only
sudo systemctl daemon-reload && sudo systemctl enable --now blisswork-vm-memory.timer

scripts/vm-memory-monitor.sh --status      # human report, writes nothing
bash scripts/test-vm-memory-monitor.sh     # 99 fixture tests, no root/Docker needed

# rollback (state/metrics in /var/lib/blisswork-alerts are left):
sudo systemctl disable --now blisswork-vm-memory.timer
sudo rm /etc/systemd/system/blisswork-vm-memory.{service,timer} /usr/local/sbin/blisswork-vm-memory-monitor
sudo rm -f /etc/default/blisswork-vm-memory && sudo systemctl daemon-reload
```

### Runbook
- **Warning/critical:** `scripts/vm-memory-monitor.sh --status` shows top containers and RAM-backed tmpfs. Usual culprits: build/test scratch in `/tmp`, builds on this host, a balloon shrink. **Do not add per-container caps as the fix.**
- **Balloon shrink:** the guest cannot prevent it. Ask the infrastructure owner for a balloon floor or to disable ballooning for this VM. Do not change Proxmox from the guest.
- **Emergency / OOM kill:** `journalctl -k | grep -i 'Out of memory'` names victims (the kernel picks the largest process: Kafka/ClamAV/Postgres, not the offender). Check every container is healthy, then compare Kafka offsets (procedure in [INCIDENTS_AND_HARDENING.md](./INCIDENTS_AND_HARDENING.md) section 2).
- **Swap:** none. Not a fix for balloon shrinkage (a 14 GiB VM would just page), but a small swapfile with `vm.swappiness<=10` would let the kernel evict cold pages instead of killing a database. Needs an owner decision; not applied.
- **Before any build on this VM** (discouraged, see workload isolation): `scripts/vm-memory-monitor.sh --status`; do not start unless level is `ok` and reclaim is 0 GiB/min.

## Known limitations / remaining memory risks
1. **No reservation prevents an OOM kill.** With ballooning on and no swap, a VM the hypervisor shrinks below its working set still kills processes (Kafka's JVM three times and `clamd` on 2026-11-26). Mitigation: balloon minimum (24 GiB recommended) and moving builds off the VM.
2. **ClamAV was dead inside a running container** at the time (`unhealthy`, `OOMKilled=true`; Docker did not restart it because PID 1 survived). External-mail attachments are **fail-closed** (blocked, not served), so user-visible but safe. Restart was deferred (needs ~1 GiB, peak 1.6 GiB; restarting at 2.4 GiB available risked another Kafka kill). Current state **Unknown**.
3. Reservations are idle-load floors; revisit under real traffic.
4. `user.slice` (~7.5 GiB) is unmanaged by design.
5. Redis/Postgres floors under-state needs if their data grows (alert via the per-container series).
6. A fleet-wide no-caps policy removed the only guard that stopped a runaway container; the monitor, `oom_score_adj` and the balloon floor are the substitutes. Edge (Caddy) cap history: [INCIDENTS_AND_HARDENING.md](./INCIDENTS_AND_HARDENING.md) section 6.1.
7. Recreate pitfalls for the 2026-11-26 caps removal are **not stated in these sources** (only: use the same compose file set and `IMAGE_TAG` as the last deploy; recreate one service at a time with `--no-deps`).
8. Stale references: `docker-compose.prod.yml` (line 18), `infra/systemd/blisswork-vm-memory.default`, `infra/observability/prometheus/rules/vm_memory.yml` still cite the old file names `vm-memory-monitoring.md` / `proxmox-memory-policy.md`; they should point here.

## Related documentation
Merged from `proxmox-memory-policy` and `vm-memory-monitoring`. Related: [INCIDENTS_AND_HARDENING.md](./INCIDENTS_AND_HARDENING.md), [DEPLOYMENT_AND_INFRASTRUCTURE.md](./DEPLOYMENT_AND_INFRASTRUCTURE.md), [../OBSERVABILITY-ALERTS.md](../OBSERVABILITY-ALERTS.md), [../../infra/systemd/README.md](../../infra/systemd/README.md).
Code: `scripts/apply-memory-reservations.sh`, `scripts/vm-memory-monitor.sh`, `scripts/test-vm-memory-monitor.sh`, `scripts/check-resource-policy.py`, `infra/systemd/blisswork-vm-memory.{service,timer,default}`, `infra/observability/prometheus/rules/vm_memory.yml`, `infra/observability/tests/rules/vm_memory_rules.test.yml` (all present, 2026-12-04).

## Last verified
2026-12-04 - consolidated from 3 source documents (memory-reservations, proxmox-memory-policy, vm-memory-monitoring); measured numbers are from 2026-11-24..26 and were not re-measured; not re-verified against a live system.
Checked in the tree only: cited scripts/units/rules exist, `oom_score_adj: -300` appears on three services, doc-converter retains its limits, alert rule names listed above exist.
