# VM memory monitoring

Per-container CPU/memory limits were removed from production on purpose (policy
2026-11-25: the VM is the resource boundary). That makes VM memory the only backstop,
and this VM's memory is not fixed. This page explains the monitor that watches it.

## Why it is needed (what actually happened)
On 2026-11-26 the hypervisor's **virtio balloon** shrank this VM from ~38 GiB to
~14 GiB in about 90 minutes (`MemTotal` 38.7 -> 14.4 GiB; the balloon held ~25 GiB).
There is no swap, and `/tmp` is a RAM-backed tmpfs that other work was filling
(4.4 GiB). `MemAvailable` fell to ~1 GiB, the kernel OOM-killed Kafka's JVM twice
(06:07:30 and 06:12:14), pressure stalls hit ~30%, and load reached 117 before the VM
was powered off and back on. Kafka, Postgres and Redis recovered with no data loss.
The monitor logged CRITICAL four minutes before the first kill.

## What it measures
`scripts/vm-memory-monitor.sh` samples `/proc` and cgroups once a minute (Docker is only used for container names; if it is unavailable or times out the figures fall back to scanning the cgroups, labelled by short id): MemTotal, MemAvailable, swap, PSI memory
pressure, kernel OOM kills (`/proc/vmstat oom_kill`), balloon activity
(`balloon_inflate`/`balloon_deflate`: pages held = inflate - deflate; `MemTotal` +
held ~ the VM's configured maximum, an inference), RAM-backed tmpfs, and per-container
`memory.current`/`memory.peak`.

## Levels and thresholds
| Level | Condition (defaults) |
|---|---|
| 1 warning | MemAvailable < **16 GiB** (scaled, see below), **or** the balloon is reclaiming >= **0.25 GiB/min** |
| 2 critical | MemAvailable < **8 GiB** (scaled) |
| 3 emergency | a kernel OOM kill since the last run, **or** sustained severe pressure (PSI some60 >= 40% or full60 >= 10% for 3 consecutive runs) |

All thresholds are configurable in `/etc/default/blisswork-vm-memory` (template:
`infra/systemd/blisswork-vm-memory.default`); the timer re-reads it every run, no restart.
They are **alert thresholds only**; nothing here limits any container.

### Thresholds scale with the VM (fixes a permanent warning)
The 16/8 GiB values describe a VM of `MEM_THRESHOLD_REFERENCE_GIB` (default 32). When the balloon makes the VM
**smaller**, they scale down proportionally (never up): at 14 GiB, warn = 7 GiB and critical = 3.5 GiB. At or above
32 GiB they apply as written. Before this, any VM under 16 GiB was "warning" forever, which is noise, not a signal.
The incident's numbers (14.7 GiB total, 2.39 GiB available) are still **critical**. `MEM_THRESHOLD_REFERENCE_GIB=0` restores fixed absolute thresholds.

### The shrink itself is a separate, always-visible signal
- **CAPACITY alert**: `MemTotal` below `MEM_EXPECTED_MIN_PCT` of `MEM_EXPECTED_TOTAL_GIB` repeats every
  `ALERT_REPEAT_MINUTES` until fixed. Configured on this host as **24 GiB at 100%**: "the hypervisor took the VM below the 24 GiB balloon floor we recommended" (ballooning stays on; see `proxmox-memory-policy.md`). The code default is off (0). It does not change the level (a small but healthy VM is still `ok`).
- **Balloon reclaim rate** (GiB/min) is measured over `BALLOON_RATE_WINDOW_MIN` (5) minutes from the earliest sample in the window, and, once raised,
  clears only below half the threshold. A one-minute rate bounced around 0.25 and flapped WARNING/RECOVERED in production; the window plus
  hysteresis fixed that (regression-tested). The alert includes an ETA: "reclaiming 0.28 GiB/min, ~25 min until MemAvailable reaches critical".
- A **balloon resize** notice fires when MemTotal moves by >= `BALLOON_CHANGE_PCT` (10%).

### Memory reservations are watched too
Compose reservations become cgroup `memory.low`, but a container's protection is capped by its parent (`system.slice`), which is 0 on this host, so they do nothing under
VM-wide pressure (`memory-reservations.md`). The monitor exports `blisswork_container_memory_low_bytes{name}`, `blisswork_vm_reservations_configured_bytes`,
`blisswork_vm_system_slice_memory_low_bytes` and `blisswork_vm_reservations_effective` (0 when configured > covered), logs `RESERVATIONS INACTIVE` every `ALERT_REPEAT_MINUTES`
(not a pressure level), and the rule `VMReservationsInactive` fires after 10 minutes.

## Where alerts go
- **journald** (the only sink today): `journalctl -t blisswork-vm-memory`. Syslog
  priorities warning / crit / emerg. Alerts fire on a level change, every 30 minutes
  while degraded, on recovery, and when MemTotal moves by >= 10% (balloon resize).
- **Prometheus textfile** `/var/lib/blisswork-alerts/vm_memory.prom` (metrics
  `blisswork_vm_*`, `blisswork_container_memory_*`), for node_exporter's textfile
  collector. Rules: `infra/observability/prometheus/rules/vm_memory.yml`. Production
  runs neither Prometheus nor node_exporter today, so these rules are **unexercised**.
- **Optional hook**: set `ALERT_COMMAND` in the defaults file (gets `LEVEL`,
  `LEVEL_NAME`, `MESSAGE`). There is no pager integration yet.

## Install / status / rollback
```bash
sudo install -m 0755 scripts/vm-memory-monitor.sh /usr/local/sbin/blisswork-vm-memory-monitor
sudo install -m 0644 infra/systemd/blisswork-vm-memory.{service,timer} /etc/systemd/system/
sudo install -m 0644 infra/systemd/blisswork-vm-memory.default /etc/default/blisswork-vm-memory   # first time only
sudo systemctl daemon-reload && sudo systemctl enable --now blisswork-vm-memory.timer

scripts/vm-memory-monitor.sh --status      # human report, writes nothing
bash scripts/test-vm-memory-monitor.sh     # 99 fixture tests, no root/Docker needed

# rollback (removes only what this installed; state/metrics in /var/lib/blisswork-alerts are left):
sudo systemctl disable --now blisswork-vm-memory.timer
sudo rm /etc/systemd/system/blisswork-vm-memory.{service,timer} /usr/local/sbin/blisswork-vm-memory-monitor
sudo rm -f /etc/default/blisswork-vm-memory && sudo systemctl daemon-reload
```

## Runbook
- **Warning/critical**: `scripts/vm-memory-monitor.sh --status` shows the top containers
  and RAM-backed tmpfs. Usual culprits: build/test scratch in `/tmp`, builds running on
  this host, a balloon shrink. Do **not** add per-container caps as the fix.
- **Balloon shrink**: the guest cannot prevent it. Ask the infrastructure owner for a
  balloon floor (minimum memory) or to disable ballooning for this VM. Do not change
  Proxmox from the guest.
- **Emergency / OOM kill**: `journalctl -k | grep -i 'Out of memory'` names victims. The
  kernel picks the largest process, which on this host is Kafka/ClamAV/Postgres, not the
  offender. Check every container is healthy, then compare Kafka offsets (see
  `kafka-persistence-migration-2026-11-25.md`).
- **Swap**: not configured. It is not a fix for balloon shrinkage (a 14 GiB VM would just
  page), but a small swapfile with `vm.swappiness<=10` would give the kernel room to evict
  cold pages instead of killing a database. Needs an owner decision; not applied.
