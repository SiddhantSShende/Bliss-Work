# Proxmox memory policy for the production VM — analysis and recommendation

Status: **recommendation only.** Nothing on Proxmox was inspected or changed (out of scope
for this host; no access). Everything below the "Measured" heading was read from inside the guest.
Anything that needs the hypervisor is listed under "Needs the infrastructure owner".

## Measured from inside the guest
| Fact | Value | How |
|---|---|---|
| Hypervisor | KVM, `qemu-guest-agent` running, one `virtio-balloon` device (virtio0, id 0x0005) | `systemd-detect-virt`, `/sys/bus/virtio` |
| **Configured memory** | **40 GiB** (SMBIOS: one 40 GB device, max capacity 40 GB) | `dmidecode`; kernel boot line `Memory: 37.58G/40.0G available` identical at **all four** boots (2026-11-25 04:21, 06:51; 2026-11-26 04:42, 06:16) |
| Actual MemTotal now | moves; see below | `/proc/meminfo` |
| Balloon activity | `balloon_inflate` / `balloon_deflate` page counters since boot; held = (inflate - deflate) x 4 KiB | `/proc/vmstat` |
| CPU steal | ~0% (max 0.04% over 2026-11-24..26) | `sar -u` |
| Swap | none | `/proc/swaps` |

### Reclamation history
Every boot starts with the full 40 GiB; the hypervisor then takes memory back while the guest runs.

| When (UTC) | MemTotal | Balloon holds | Note |
|---|---|---|---|
| 2026-11-26 04:42 boot | ~38 GiB | ~0 | |
| 06:00 | 14.7 GiB | 24.4 GiB | MemAvailable 2.4 GiB |
| **06:07:33** | **13.35 GiB** (lowest seen) | 25.8 GiB | kernel OOM killed Kafka's JVM (also 06:12:14) |
| 06:15:59 | | | clean `poweroff` issued by someone, VM restarted |
| 06:16 boot | 38.7 GiB | 0.5 GiB | |
| 06:35 | 28.5 GiB | 10.8 GiB | reclaiming ~0.6 GiB/min |
| 06:50 | 21.2 GiB | 18.0 GiB | ~0.25-0.30 GiB/min |
| 06:59 | 19.6 GiB | 19.5 GiB | |

So the same pattern has now played out twice in one day, and the guest has no say: a balloon reclaim
of 0.3-0.6 GiB/min removes about 12 GiB in 20 minutes, faster than a person can react.
`sysstat` also shows MemAvailable dipping below 0.5 GiB on 18, 20, 23 and 26 Nov (10-minute samples),
so near-exhaustion is not unique to today.

## Inferences (reasonable, not proven from here)
- **The balloon minimum is at most ~13.3 GiB** (about a third of 40 GiB): MemTotal reached 13.35 GiB. The
  real configured minimum may be lower.
- **Memory is dynamically allocated, not guaranteed.** 63% of the configured RAM was reclaimed.
- **The host is under memory pressure.** Proxmox's automatic ballooning (pvestatd) only inflates balloons when the
  host's memory use is high (default threshold ~80%), so reclaim implies the host, not this VM, is short. That
  suggests overcommit across guests; the guest cannot see by how much.
- Each reboot restored the full 40 GiB, which is consistent with the balloon target being re-evaluated after start.

## Why this is dangerous for this VM specifically
- **No swap**, so reclaimed memory is not paged out, it is gone, and the OOM killer is the only relief valve.
- The victim is chosen by size, not blame: Kafka's JVM (largest, `oom_score_adj` 0) was killed twice while a
  build container elsewhere was the cause.
- Per-container limits were removed deliberately (the VM is the boundary). That is only safe if the boundary
  is **stable**. A boundary that moves 25 GiB in 90 minutes is not a boundary.
- Workloads that must not be OOM-killed share the VM: Postgres, Kafka, Redis.

## Options
| | 1. Fixed memory | 2. Ballooning with a guaranteed minimum | 3. Current (dynamic, low/unknown floor) |
|---|---|---|---|
| Proxmox setting (verify names for your version) | `memory: 40960`, **ballooning off** (`balloon: 0`) | `memory: 40960`, `balloon: <min MiB>` with min >= 24576 | as is |
| Guest sees | constant 40 GiB | between min and 40 GiB | 13-40 GiB, observed |
| OOM risk from reclaim | none from the hypervisor | only below the minimum | **proven (2 kills in one day)** |
| Host flexibility | none: 40 GiB is reserved | host may reclaim down to the minimum | maximum |
| Cost to the host | highest | medium | lowest |
| Fits "VM is the boundary" | yes | **yes if min covers the working set (chosen: min 24 GiB)** | no |

### Decision recorded (2026-11-26): ballooning stays enabled; the recommended minimum is 24 GiB
Direction from the platform owner: keep Proxmox ballooning **enabled**, keep the existing maximum (40 GiB) and the rest of the VM configuration, and put a
recommended balloon **minimum of 24 GiB** in front of the infrastructure owner. This is Option 2 below. Nothing on Proxmox was changed.
- **Ask for:** `balloon` minimum **>= 24576 MiB** (the figure that covers production's ~12 GiB worst case + kernel/page cache + the ~8 GiB of non-production
  work that still runs on this VM), with `memory` (maximum) unchanged at 40960 MiB. Once builds are off the VM a floor of ~16 GiB would cover production alone.
- **Why a floor matters even with every other mitigation in place:** with ballooning on and no swap, a VM that the hypervisor shrinks below its working set
  gets processes OOM-killed. Reservations, `oom_score_adj` and monitoring change *which* process dies and how early we know; only a floor stops it
  (`memory-reservations.md`). Observed: **Kafka's JVM OOM-killed at 06:07:30, 06:12:14 and 10:06:17, `clamd` at 10:08:14**, MemTotal as low as 11 GiB.
- Option 1 (fixed memory, ballooning off) remains the safest technically and is unchanged as an alternative if the host can spare it; it was **not** chosen.
- Verify after a change from this host: `scripts/vm-memory-monitor.sh --status` and expect MemTotal not to fall below 24 GiB, `balloon_inflate` to stop growing, and the CAPACITY alert
  (configured as "MemTotal below 24 GiB") to stay silent. It fires today.

### Sizing basis (production only)
- Containers now: 4-5 GiB total. Observed peaks: ClamAV 1.65 GiB, Kafka 1.39 GiB (heap `-Xmx1G` + off-heap), Postgres 0.88 GiB.
- Bounded growth by design: Redis `maxmemory` 2 GiB, ws-gateway ~0.8 GiB at its 12,000-connection cap, ~25 Go/Rust/Python
  service containers at 0.1-0.25 GiB each. Worst-case simultaneous sum ~12 GiB.
- Kernel, slab and page cache: 3-5 GiB. => **~16 GiB** is the floor for production alone.
- Today's non-production load on the same VM adds up to 12 GiB for a Rust build (`rtc-rust-gate` was allowed 12 GiB),
  4.4 GiB of RAM-backed `/tmp`, ~2 GiB of editors/agents. => **>= 24 GiB** while that continues.

## Needs the infrastructure owner (cannot be read from the guest)
Ask for the output of, on the Proxmox host (do not run these from the guest):
```
qm config <vmid>                       # memory, balloon (min), shares, hotplug, numa
pvesh get /nodes/<node>/status         # host memory total/used, KSM
cat /etc/pve/datacenter.cfg            # any cluster-wide ballooning settings
journalctl -u pvestatd | grep -i balloon   # when/why targets were changed
```
and: host RAM total vs the sum of all guests' `memory`, whether other VMs have higher `shares`, and
whether the 06:15:59 `poweroff` was automatic (a watchdog/HA fence) or manual. After a change, verify from here:
`scripts/vm-memory-monitor.sh --status` (implied VM maximum, balloon-held GiB), and expect `balloon_inflate` to stop
growing.

## Detection already in place
`blisswork-vm-memory.timer` alerts on balloon reclaim rate (with an ETA to critical), on the VM being below
70% of the expected 40 GiB (CAPACITY), on low MemAvailable (thresholds scaled to the VM's current size), on
sustained pressure and on OOM kills. Details: `vm-memory-monitoring.md`.
