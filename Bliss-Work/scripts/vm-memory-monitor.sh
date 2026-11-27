#!/usr/bin/env bash
# VM memory monitor: total/available memory, virtio-balloon activity, swap, memory
# pressure (PSI), kernel OOM kills, RAM-backed tmpfs and per-container memory.
#
#   scripts/vm-memory-monitor.sh            # one sample; log + write metrics (timer mode)
#   scripts/vm-memory-monitor.sh --status   # human-readable report, writes nothing
#   scripts/vm-memory-monitor.sh --check    # like timer mode, but exit 0/1/2/3 = ok/warn/crit/emergency
#
# ── Why this exists ──────────────────────────────────────────────────────────
# Per-container memory caps were removed on purpose (the VM is the resource
# boundary), so nothing bounds a container except the kernel OOM killer. And the
# boundary is not fixed: this VM's RAM is a virtio balloon that the hypervisor
# inflates and deflates (observed 14 -> 38 -> 32 -> 15 GiB in a few hours). With
# no swap, RAM-backed /tmp (tmpfs) is unreclaimable. This watches the one number
# that matters — MemAvailable — plus the signals that say it is getting worse.
#
# ── Levels (all thresholds are environment variables; see the .default file) ─
#   0 ok         MemAvailable >= MEM_WARN_AVAIL_GIB
#   1 warning    MemAvailable <  MEM_WARN_AVAIL_GIB   (default 16)
#   2 critical   MemAvailable <  MEM_CRIT_AVAIL_GIB   (default 8)
#   3 emergency  a kernel OOM kill since the last run, OR sustained severe memory
#                pressure: PSI "full" avg60 >= PSI_FULL_AVG60_EMERG (default 10) or
#                PSI "some" avg60 >= PSI_SOME_AVG60_EMERG (default 40) for
#                PSI_SUSTAINED_RUNS (default 3) consecutive runs.
#                (Optionally MEM_EMERG_AVAIL_GIB > 0 makes very low MemAvailable an
#                emergency too; disabled by default.)
#
# ── Outputs ──────────────────────────────────────────────────────────────────
#   * journald (tag blisswork-vm-memory) on a level change, every
#     ALERT_REPEAT_MINUTES while degraded, on recovery, and on a balloon resize.
#     Priorities: warning->warning, critical->crit, emergency->emerg.
#   * Prometheus textfile metrics at $METRICS_FILE (default
#     /var/lib/blisswork-alerts/vm_memory.prom), written atomically. Point
#     node_exporter's textfile collector at that directory, or copy the file, to
#     feed rules/vm_memory.yml. Production does not run Prometheus today.
#   * Optional ALERT_COMMAND, run on every alert with LEVEL, LEVEL_NAME, MESSAGE.
#
# It never changes any limit, setting or container. Read-only except its own
# state/metrics files.
set -Eeuo pipefail

PROC="${PROC_ROOT:-/proc}"
CGROOT="${CGROUP_ROOT:-/sys/fs/cgroup}"
STATE_DIR="${STATE_DIR:-/var/lib/blisswork-alerts}"
STATE_FILE="${STATE_FILE:-$STATE_DIR/vm-memory.state}"
METRICS_FILE="${METRICS_FILE:-$STATE_DIR/vm_memory.prom}"
WARN_GIB="${MEM_WARN_AVAIL_GIB:-16}"
CRIT_GIB="${MEM_CRIT_AVAIL_GIB:-8}"
EMERG_GIB="${MEM_EMERG_AVAIL_GIB:-0}"
PSI_FULL_EMERG="${PSI_FULL_AVG60_EMERG:-10}"
PSI_SOME_EMERG="${PSI_SOME_AVG60_EMERG:-40}"
PSI_RUNS="${PSI_SUSTAINED_RUNS:-3}"
REPEAT_MIN="${ALERT_REPEAT_MINUTES:-30}"
BALLOON_PCT="${BALLOON_CHANGE_PCT:-10}"
TOP_N="${TOP_CONTAINERS:-5}"
# The absolute thresholds above describe a VM of REFERENCE_GIB. If the balloon makes the
# VM SMALLER, they scale down proportionally (so a healthy 14 GiB VM is not "warning"
# forever); at or above the reference they apply as written. 0 disables scaling.
REFERENCE_GIB="${MEM_THRESHOLD_REFERENCE_GIB:-32}"
# Separate capacity signal: the VM is smaller than it should be (balloon). 0 = off.
EXPECTED_GIB="${MEM_EXPECTED_TOTAL_GIB:-0}"
EXPECTED_MIN_PCT="${MEM_EXPECTED_MIN_PCT:-70}"
# Balloon taking memory faster than this (GiB/minute) is itself a warning, with an ETA.
RATE_WARN="${BALLOON_RATE_WARN_GIB_PER_MIN:-0.25}"
# The rate is measured over this many minutes (a single one-minute sample bounces around the
# threshold and made the alert flap), and once raised it clears only below half the threshold.
RATE_WINDOW_MIN="${BALLOON_RATE_WINDOW_MIN:-5}"
TMPFS_MOUNTS="${TMPFS_MOUNTS:-/tmp /dev/shm}"
NOW="${NOW_EPOCH:-$(date +%s)}"
PAGE_KIB=4

mode=run
case "${1:-}" in --status) mode=status ;; --check) mode=check ;; "") ;; -h|--help) sed -n '2,12p' "$0"; exit 0 ;; *) echo "unknown option: $1" >&2; exit 64 ;; esac

for v in WARN_GIB CRIT_GIB EMERG_GIB PSI_FULL_EMERG PSI_SOME_EMERG PSI_RUNS REPEAT_MIN BALLOON_PCT TOP_N REFERENCE_GIB EXPECTED_GIB EXPECTED_MIN_PCT RATE_WARN RATE_WINDOW_MIN; do
  [[ "${!v}" =~ ^[0-9]+([.][0-9]+)?$ ]] || { echo "invalid $v='${!v}' (must be a non-negative number)" >&2; exit 64; }
done
awk -v w="$WARN_GIB" -v c="$CRIT_GIB" 'BEGIN{exit !(w+0 >= c+0)}' || { echo "MEM_WARN_AVAIL_GIB ($WARN_GIB) must be >= MEM_CRIT_AVAIL_GIB ($CRIT_GIB)" >&2; exit 64; }

# ── Sample ───────────────────────────────────────────────────────────────────
mi() { awk -v k="$1:" '$1==k{print $2; f=1} END{if(!f) print 0}' "$PROC/meminfo"; }
vm() { awk -v k="$1" '$1==k{print $2; f=1} END{if(!f) print 0}' "$PROC/vmstat" 2>/dev/null || echo 0; }
total_kib=$(mi MemTotal); avail_kib=$(mi MemAvailable); free_kib=$(mi MemFree)
swap_total_kib=$(mi SwapTotal); swap_free_kib=$(mi SwapFree); shmem_kib=$(mi Shmem)
oom_kill=$(vm oom_kill); b_inflate=$(vm balloon_inflate); b_deflate=$(vm balloon_deflate)
pswpin=$(vm pswpin); pswpout=$(vm pswpout)
(( total_kib > 0 )) || { echo "cannot read MemTotal from $PROC/meminfo" >&2; exit 70; }
swap_used_kib=$(( swap_total_kib - swap_free_kib ))

psi() { # psi <some|full> <field>
  awk -v t="$1" -v f="$2" '$1==t{for(i=2;i<=NF;i++){split($i,a,"="); if(a[1]==f){print a[2]; found=1}}} END{if(!found) print 0}' "$PROC/pressure/memory" 2>/dev/null || echo 0
}
some60=$(psi some avg60); full60=$(psi full avg60); some10=$(psi some avg10); full10=$(psi full avg10)
some300=$(psi some avg300); full300=$(psi full avg300)

# Balloon: pages the hypervisor currently holds = inflate - deflate. MemTotal already
# excludes them (the driver adjusts managed pages), so MemTotal + held ~ the VM's
# configured maximum (an inference; the guest cannot read the hypervisor's value).
balloon_held_kib=$(( (b_inflate - b_deflate) * PAGE_KIB )); (( balloon_held_kib < 0 )) && balloon_held_kib=0
implied_max_kib=$(( total_kib + balloon_held_kib ))

# ── Previous state ───────────────────────────────────────────────────────────
prev_level=0; prev_oom=$oom_kill; prev_total=$total_kib; prev_alert_ts=0; psi_streak=0; have_state=0
prev_cap_ts=0; prev_hist=""; prev_fast=0; prev_resv_ts=0
if [[ -r "$STATE_FILE" ]]; then
  # shellcheck disable=SC1090
  while IFS='=' read -r k v; do case "$k" in
    level) prev_level=$v ;; oom_kill) prev_oom=$v ;; total_kib) prev_total=$v ;;
    alert_ts) prev_alert_ts=$v ;; psi_streak) psi_streak=$v ;;
    cap_alert_ts) prev_cap_ts=$v ;; resv_alert_ts) prev_resv_ts=$v ;; hist) prev_hist=$v ;; balloon_fast) prev_fast=$v ;; esac; done < "$STATE_FILE"
  have_state=1
fi
for v in prev_cap_ts prev_resv_ts prev_alert_ts psi_streak; do [[ "${!v}" =~ ^[0-9]+$ ]] || printf -v "$v" 0; done
[[ "$prev_fast" == 1 ]] || prev_fast=0
[[ "$prev_hist" =~ ^[0-9:,]*$ ]] || prev_hist=""

# Balloon reclamation rate (GiB/minute, positive = the hypervisor is taking memory), measured from
# the EARLIEST remembered sample inside the window (at least 30 s old), not from the last minute:
# a one-minute rate bounces around any threshold. History is "epoch:held_kib" pairs, newest last.
# Held memory going DOWN (deflation, or a counter reset after a reboot) discards the history.
read -r rate_gib_min new_hist < <(awk -v now="$NOW" -v held="$balloon_held_kib" -v win="$RATE_WINDOW_MIN" -v hist="$prev_hist" 'BEGIN{
  n=split(hist, e, ","); m=0
  for (i=1;i<=n;i++){ split(e[i], p, ":"); if (p[1]=="" || p[1]+0>now) continue; m++; ts[m]=p[1]+0; h[m]=p[2]+0 }
  if (m>0 && h[m] > held) m=0                       # went backwards: reset
  start=now-win*60; rate=0
  for (i=1;i<=m;i++) if (ts[i]>=start) { if (now-ts[i]>=30 && held>h[i]) rate=(held-h[i])/1048576*60/(now-ts[i]); break }
  out=""; c=0
  for (i=1;i<=m;i++) if (ts[i]>=start-60) { out=out (out==""?"":",") ts[i] ":" h[i]; c++ }
  out=out (out==""?"":",") now ":" held
  printf "%.3f %s\n", rate, out }')
[[ -n "${new_hist:-}" ]] || new_hist="$NOW:$balloon_held_kib"
[[ "$prev_level" =~ ^[0-3]$ ]] || prev_level=0
# A counter that went backwards means a reboot: do not report a negative/odd OOM delta.
(( oom_kill < prev_oom )) && prev_oom=0
oom_delta=$(( oom_kill - prev_oom ))
(( have_state == 0 )) && oom_delta=0

# ── Level ────────────────────────────────────────────────────────────────────
gib() { awk -v k="$1" 'BEGIN{printf "%.2f", k/1048576}'; }
lt()  { awk -v a="$1" -v b="$2" 'BEGIN{exit !(a+0 < b+0)}'; }
ge()  { awk -v a="$1" -v b="$2" 'BEGIN{exit !(a+0 >= b+0)}'; }
avail_gib=$(gib "$avail_kib")

severe=0
if ge "$full60" "$PSI_FULL_EMERG" || ge "$some60" "$PSI_SOME_EMERG"; then severe=1; fi
if (( severe )); then psi_streak=$(( psi_streak + 1 )); else psi_streak=0; fi

total_gib=$(gib "$total_kib")
avail_pct=$(awk -v a="$avail_kib" -v t="$total_kib" 'BEGIN{printf "%.1f", 100*a/t}')
# Scale the thresholds down (never up) when the VM is smaller than the reference size.
scale=1
if awk -v r="$REFERENCE_GIB" -v t="$total_gib" 'BEGIN{exit !(r+0 > 0 && t+0 < r+0)}'; then
  scale=$(awk -v r="$REFERENCE_GIB" -v t="$total_gib" 'BEGIN{printf "%.4f", t/r}')
fi
sc() { awk -v g="$1" -v s="$scale" 'BEGIN{printf "%.2f", g*s}'; }
warn_eff=$(sc "$WARN_GIB"); crit_eff=$(sc "$CRIT_GIB"); emerg_eff=$(sc "$EMERG_GIB")
scale_note=""; awk -v s="$scale" 'BEGIN{exit !(s+0 < 1)}' && scale_note=" (scaled x${scale} for a ${total_gib} GiB VM)"

level=0; reasons=()
if lt "$avail_gib" "$warn_eff"; then level=1; reasons+=("MemAvailable ${avail_gib} GiB < warn ${warn_eff} GiB${scale_note}"); fi
if lt "$avail_gib" "$crit_eff"; then level=2; reasons[${#reasons[@]}-1]="MemAvailable ${avail_gib} GiB < critical ${crit_eff} GiB${scale_note}"; fi
# The balloon taking memory quickly is a warning on its own, with a time-to-critical estimate:
# today's incident went from healthy to OOM kills in about 25 minutes.
balloon_fast=0; eta_min=""
# Hysteresis: once raised, stay raised until the rate falls below half the threshold.
fast_floor="$RATE_WARN"; (( prev_fast )) && fast_floor=$(awk -v t="$RATE_WARN" 'BEGIN{printf "%.4f", t/2}')
if ge "$rate_gib_min" "$fast_floor" && awk -v r="$rate_gib_min" 'BEGIN{exit !(r+0 > 0)}'; then
  balloon_fast=1
  eta_min=$(awk -v a="$avail_gib" -v c="$crit_eff" -v r="$rate_gib_min" 'BEGIN{x=(a-c)/r; if(x<0)x=0; printf "%.0f", x}')
  (( level < 1 )) && level=1
  reasons+=("balloon reclaiming ${rate_gib_min} GiB/min, ~${eta_min} min until MemAvailable reaches critical")
fi
below_expected=0
if awk -v e="$EXPECTED_GIB" -v p="$EXPECTED_MIN_PCT" -v t="$total_gib" 'BEGIN{exit !(e+0 > 0 && t+0 < e*p/100)}'; then below_expected=1; fi
if (( oom_delta > 0 )); then level=3; reasons+=("kernel OOM kill x${oom_delta} since last run"); fi
if (( psi_streak >= PSI_RUNS )); then level=3; reasons+=("sustained memory pressure (psi some60=${some60} full60=${full60}, ${psi_streak} runs)"); fi
if awk -v e="$EMERG_GIB" 'BEGIN{exit !(e+0 > 0)}' && lt "$avail_gib" "$emerg_eff"; then level=3; reasons+=("MemAvailable ${avail_gib} GiB < emergency ${emerg_eff} GiB${scale_note}"); fi
names=(ok warning critical emergency); level_name=${names[$level]}
prios=(info warning crit emerg); prio=${prios[$level]}

# ── Context: tmpfs and containers ────────────────────────────────────────────
tmpfs_lines=""
for m in $TMPFS_MOUNTS; do
  [[ -d "$m" ]] || continue
  fs=$(stat -f -c '%T' "$m" 2>/dev/null || echo ?)
  [[ "$fs" == tmpfs || "$fs" == ramfs ]] || continue
  used_kib=$(df -k --output=used "$m" 2>/dev/null | tail -1 | tr -d ' ' || echo 0)
  tmpfs_lines+="$m $used_kib"$'\n'
done

# memory.low in KiB: a number, or 0 when unset ("0") / unreadable. "max" is handled separately.
low_kib() { local v; v=$(cat "$1/memory.low" 2>/dev/null || echo 0); [[ "$v" =~ ^[0-9]+$ ]] && echo $(( v / 1024 )) || echo 0; }
cont_lines=""   # "name current_kib peak_kib low_kib"
if command -v docker >/dev/null 2>&1; then
  while read -r id name; do
    [[ -n "$id" ]] || continue
    d=""; for cand in "$CGROOT/system.slice/docker-$id.scope" "$CGROOT/docker/$id"; do [[ -r "$cand/memory.current" ]] && { d=$cand; break; }; done
    [[ -n "$d" ]] || continue
    cur=$(( $(cat "$d/memory.current") / 1024 )); pk=0; [[ -r "$d/memory.peak" ]] && pk=$(( $(cat "$d/memory.peak") / 1024 ))
    cont_lines+="$name $cur $pk $(low_kib "$d")"$'\n'
  done < <(timeout 10 docker ps --no-trunc --format '{{.ID}} {{.Names}}' 2>/dev/null || true)
fi
# Under severe memory pressure `docker ps` can time out (it did in the 2026-11-26 incident,
# which reported "containers 0.00 GiB"). Fall back to scanning the cgroups directly,
# labelling containers by short id, so the figures never silently vanish.
cont_source=docker
if [[ -z "$cont_lines" ]]; then
  cont_source=cgroup
  for d in "$CGROOT"/system.slice/docker-*.scope; do
    [[ -r "$d/memory.current" ]] || continue
    sid=${d##*/docker-}; sid=${sid%.scope}; sid=${sid:0:12}
    cur=$(( $(cat "$d/memory.current") / 1024 )); pk=0; [[ -r "$d/memory.peak" ]] && pk=$(( $(cat "$d/memory.peak") / 1024 ))
    cont_lines+="$sid $cur $pk $(low_kib "$d")"$'\n'
  done
fi
cont_total_kib=$(printf '%s' "$cont_lines" | awk '{s+=$2} END{print s+0}')
# Reservations (Compose reservations.memory -> cgroup memory.low) are capped by the PARENT's protection:
# measured 2026-11-26, a container's memory.low does nothing under VM-wide pressure unless system.slice
# has memory.low >= the sum of its children's. So "configured" is not "effective".
resv_sum_kib=$(printf '%s' "$cont_lines" | awk 'NF>=4{s+=$4} END{print s+0}')
sys_low_raw=$(cat "$CGROOT/system.slice/memory.low" 2>/dev/null || echo 0)
if [[ "$sys_low_raw" == max ]]; then sys_low_kib=$resv_sum_kib; elif [[ "$sys_low_raw" =~ ^[0-9]+$ ]]; then sys_low_kib=$(( sys_low_raw / 1024 )); else sys_low_kib=0; fi
resv_effective=1; (( resv_sum_kib > 0 && sys_low_kib < resv_sum_kib )) && resv_effective=0
swap_used_pct=0; (( swap_total_kib > 0 )) && swap_used_pct=$(awk -v u="$swap_used_kib" -v t="$swap_total_kib" 'BEGIN{printf "%.1f", 100*u/t}')
reasons_txt=""; for r in "${reasons[@]}"; do reasons_txt+="${reasons_txt:+; }$r"; done

summary="MemAvailable ${avail_gib}/${total_gib} GiB (${avail_pct}%), swap used $(gib "$swap_used_kib") GiB (${swap_used_pct}%), balloon holds $(gib "$balloon_held_kib") GiB (reclaim ${rate_gib_min} GiB/min), psi some60=${some60} full60=${full60}, oom_kill=${oom_kill}, containers $(gib "$cont_total_kib") GiB [${cont_source}], tmpfs $(printf '%s' "$tmpfs_lines" | awk '{s+=$2} END{printf "%.2f", s/1048576}') GiB"

if [[ "$mode" == status ]]; then
  echo "level: $level ($level_name)${reasons_txt:+ — $reasons_txt}"
  echo "thresholds (effective): warn<${warn_eff}GiB crit<${crit_eff}GiB${scale_note} emergency=OOM kill | sustained psi (some60>=${PSI_SOME_EMERG} or full60>=${PSI_FULL_EMERG}, ${PSI_RUNS} runs) | balloon rate >= ${RATE_WARN} GiB/min"
  (( below_expected )) && echo "capacity: VM is ${total_gib} GiB, below ${EXPECTED_MIN_PCT}% of the expected ${EXPECTED_GIB} GiB (balloon)"
  echo "$summary"
  echo "implied VM maximum (MemTotal + balloon-held, inference): $(gib "$implied_max_kib") GiB"
  echo "psi: some avg10/60/300 = $some10/$some60/$some300   full = $full10/$full60/$full300"
  echo "swap: total $(gib "$swap_total_kib") GiB used $(gib "$swap_used_kib") GiB (pswpin=$pswpin pswpout=$pswpout)"
  echo "RAM-backed filesystems (unreclaimable without swap):"; printf '%s' "$tmpfs_lines" | awk '{printf "  %s %.2f GiB\n",$1,$2/1048576}'
  echo "memory reservations (memory.low): configured $(gib "$resv_sum_kib") GiB, system.slice memory.low $(gib "$sys_low_kib") GiB -> $( ((resv_effective)) && echo effective || echo 'INACTIVE under VM-wide pressure (system.slice memory.low < sum)')"
  echo "top containers by memory:"; printf '%s' "$cont_lines" | sort -k2 -n -r | head -n "$TOP_N" | awk '{printf "  %-34s %7.0f MiB (peak %.0f MiB)\n",$1,$2/1024,$3/1024}'
  exit 0
fi

# ── Persist state + metrics ──────────────────────────────────────────────────
mkdir -p "$STATE_DIR"
should_alert=0; event=""
if (( level != prev_level )); then
  should_alert=1
  # Only a return to ok is a "recovery". Easing from emergency to critical is still
  # a degraded state and must keep alerting at its own priority ("improved").
  if (( level > prev_level )); then event="degraded"
  elif (( level == 0 )); then event="recovered"
  else event="improved"; fi
elif (( level > 0 )) && (( NOW - prev_alert_ts >= REPEAT_MIN * 60 )); then
  should_alert=1; event="still-degraded"
fi
alert_ts=$prev_alert_ts; (( should_alert )) && alert_ts=$NOW

# Balloon resize notice (independent of level): MemTotal moved by >= BALLOON_PCT.
balloon_note=""
if (( have_state )) && (( prev_total > 0 )); then
  pct=$(awk -v a="$total_kib" -v b="$prev_total" 'BEGIN{d=a-b; if(d<0)d=-d; printf "%.1f", 100*d/b}')
  if ge "$pct" "$BALLOON_PCT"; then
    dir=resized; (( total_kib < prev_total )) && dir=SHRANK || dir=grew
    balloon_note="VM memory $dir: MemTotal $(gib "$prev_total") -> $(gib "$total_kib") GiB (${pct}%), balloon holds $(gib "$balloon_held_kib") GiB"
  fi
fi

tmp_state=$(mktemp "$STATE_DIR/.vm-memory.state.XXXXXX")
cap_alert_ts=$prev_cap_ts; cap_alert=0
if (( below_expected )) && (( NOW - prev_cap_ts >= REPEAT_MIN * 60 )); then cap_alert=1; cap_alert_ts=$NOW; fi
(( below_expected == 0 )) && cap_alert_ts=0
resv_alert_ts=$prev_resv_ts; resv_alert=0
if (( resv_effective == 0 )) && (( NOW - prev_resv_ts >= REPEAT_MIN * 60 )); then resv_alert=1; resv_alert_ts=$NOW; fi
(( resv_effective )) && resv_alert_ts=0
{ echo "level=$level"; echo "oom_kill=$oom_kill"; echo "total_kib=$total_kib"; echo "alert_ts=$alert_ts"; echo "psi_streak=$psi_streak"
  echo "resv_alert_ts=$resv_alert_ts"; echo "hist=$new_hist"; echo "balloon_fast=$balloon_fast"; echo "cap_alert_ts=$cap_alert_ts"; echo "updated=$NOW"; } > "$tmp_state"
mv -f "$tmp_state" "$STATE_FILE"

tmp_m=$(mktemp "$STATE_DIR/.vm_memory.prom.XXXXXX")
{
  g() { printf '# HELP %s %s\n# TYPE %s %s\n%s %s\n' "$1" "$2" "$1" "${4:-gauge}" "$1" "$3"; }
  b() { awk -v k="$1" 'BEGIN{printf "%.0f", k*1024}'; }
  g blisswork_vm_memory_total_bytes "MemTotal (excludes pages held by the balloon)" "$(b "$total_kib")"
  g blisswork_vm_memory_available_bytes "MemAvailable" "$(b "$avail_kib")"
  g blisswork_vm_memory_free_bytes "MemFree" "$(b "$free_kib")"
  g blisswork_vm_memory_shmem_bytes "Shmem (tmpfs, unreclaimable without swap)" "$(b "$shmem_kib")"
  g blisswork_vm_swap_total_bytes "SwapTotal" "$(b "$swap_total_kib")"
  g blisswork_vm_swap_used_bytes "Swap in use" "$(b "$swap_used_kib")"
  g blisswork_vm_swap_in_pages_total "pswpin" "$pswpin" counter
  g blisswork_vm_swap_out_pages_total "pswpout" "$pswpout" counter
  g blisswork_vm_balloon_held_bytes "Memory currently held by the virtio balloon (inflate - deflate)" "$(b "$balloon_held_kib")"
  g blisswork_vm_balloon_inflate_pages_total "balloon_inflate" "$b_inflate" counter
  g blisswork_vm_balloon_deflate_pages_total "balloon_deflate" "$b_deflate" counter
  g blisswork_vm_memory_implied_max_bytes "MemTotal + balloon-held (inferred VM maximum)" "$(b "$implied_max_kib")"
  g blisswork_vm_oom_kill_total "Kernel OOM kills since boot" "$oom_kill" counter
  printf '# HELP blisswork_vm_memory_pressure_ratio PSI memory stall, percent of time\n# TYPE blisswork_vm_memory_pressure_ratio gauge\n'
  printf 'blisswork_vm_memory_pressure_ratio{kind="some",window="10s"} %s\nblisswork_vm_memory_pressure_ratio{kind="some",window="60s"} %s\nblisswork_vm_memory_pressure_ratio{kind="some",window="300s"} %s\n' "$some10" "$some60" "$some300"
  printf 'blisswork_vm_memory_pressure_ratio{kind="full",window="10s"} %s\nblisswork_vm_memory_pressure_ratio{kind="full",window="60s"} %s\nblisswork_vm_memory_pressure_ratio{kind="full",window="300s"} %s\n' "$full10" "$full60" "$full300"
  g blisswork_vm_memory_level "0 ok, 1 warning, 2 critical, 3 emergency" "$level"
  g blisswork_vm_memory_warn_threshold_bytes "Effective warning threshold on MemAvailable (configured value x scale)" "$(awk -v g="$warn_eff" 'BEGIN{printf "%.0f", g*1073741824}')"
  g blisswork_vm_memory_critical_threshold_bytes "Effective critical threshold on MemAvailable (configured value x scale)" "$(awk -v g="$crit_eff" 'BEGIN{printf "%.0f", g*1073741824}')"
  g blisswork_vm_memory_threshold_scale "Threshold scale: MemTotal / reference size, capped at 1" "$scale"
  g blisswork_vm_memory_available_ratio "MemAvailable / MemTotal" "$(awk -v a="$avail_kib" -v t="$total_kib" 'BEGIN{printf "%.4f", a/t}')"
  g blisswork_vm_swap_used_ratio "Swap used / swap total (0 when no swap)" "$(awk -v p="$swap_used_pct" 'BEGIN{printf "%.4f", p/100}')"
  g blisswork_vm_balloon_reclaim_bytes_per_second "Rate the balloon is taking memory (0 when deflating or steady)" "$(awk -v r="$rate_gib_min" 'BEGIN{printf "%.0f", r*1073741824/60}')"
  g blisswork_vm_balloon_reclaiming_fast "1 when the balloon reclaim rate is at or above BALLOON_RATE_WARN_GIB_PER_MIN" "$balloon_fast"
  g blisswork_vm_memory_below_expected "1 when MemTotal is below MEM_EXPECTED_MIN_PCT of MEM_EXPECTED_TOTAL_GIB (0 if unset)" "$below_expected"
  g blisswork_vm_reservations_configured_bytes "Sum of container memory.low (Compose reservations)" "$(b "$resv_sum_kib")"
  g blisswork_vm_system_slice_memory_low_bytes "memory.low of system.slice (the parent that caps containers' protection)" "$(b "$sys_low_kib")"
  g blisswork_vm_reservations_effective "1 when reservations are zero or system.slice memory.low covers their sum, else 0 (inactive under global pressure)" "$resv_effective"
  g blisswork_containers_memory_bytes_total "Sum of container cgroup memory.current" "$(b "$cont_total_kib")"
  g blisswork_vm_memory_monitor_last_run_timestamp_seconds "Unix time of the last monitor run" "$NOW"
  printf '# HELP blisswork_vm_tmpfs_used_bytes Used bytes on a RAM-backed filesystem\n# TYPE blisswork_vm_tmpfs_used_bytes gauge\n'
  printf '%s' "$tmpfs_lines" | awk '{printf "blisswork_vm_tmpfs_used_bytes{mount=\"%s\"} %.0f\n",$1,$2*1024}'
  printf '# HELP blisswork_container_memory_bytes Container cgroup memory.current\n# TYPE blisswork_container_memory_bytes gauge\n'
  printf '%s' "$cont_lines" | awk 'NF>=3{printf "blisswork_container_memory_bytes{name=\"%s\"} %.0f\n",$1,$2*1024}'
  printf '# HELP blisswork_container_memory_low_bytes Container cgroup memory.low (reservation)\n# TYPE blisswork_container_memory_low_bytes gauge\n'
  printf '%s' "$cont_lines" | awk 'NF>=4{printf "blisswork_container_memory_low_bytes{name=\"%s\"} %.0f\n",$1,$4*1024}'
  printf '# HELP blisswork_container_memory_peak_bytes Container cgroup memory.peak\n# TYPE blisswork_container_memory_peak_bytes gauge\n'
  printf '%s' "$cont_lines" | awk 'NF>=3{printf "blisswork_container_memory_peak_bytes{name=\"%s\"} %.0f\n",$1,$3*1024}'
} > "$tmp_m"
chmod 0644 "$tmp_m"; mv -f "$tmp_m" "$METRICS_FILE"

# ── Alerts ───────────────────────────────────────────────────────────────────
emit() { # emit <priority> <message>
  if command -v logger >/dev/null 2>&1; then logger -t blisswork-vm-memory -p "daemon.$1" -- "$2" || true; else echo "[$1] $2"; fi
  if [[ -n "${ALERT_COMMAND:-}" ]]; then LEVEL="$level" LEVEL_NAME="$level_name" MESSAGE="$2" bash -c "$ALERT_COMMAND" || true; fi
}
if (( should_alert )); then
  top=$(printf '%s' "$cont_lines" | sort -k2 -n -r | head -n "$TOP_N" | awk '{printf "%s=%.0fMiB ",$1,$2/1024}')
  case "$event" in
    recovered) emit info "RECOVERED to $level_name (was ${names[$prev_level]}). $summary" ;;
    *) emit "$prio" "${level_name^^} ($event): ${reasons_txt}. $summary. top: $top" ;;
  esac
fi
[[ -n "$balloon_note" ]] && emit notice "$balloon_note"
(( resv_alert )) && emit warning "RESERVATIONS INACTIVE: containers carry $(gib "$resv_sum_kib") GiB of memory.low but system.slice memory.low is $(gib "$sys_low_kib") GiB, so under VM-wide memory pressure they are NOT protected (a parent caps its children). Apply with scripts/apply-memory-reservations.sh --system-slice (docs/operations/memory-reservations.md)."
(( cap_alert )) && emit warning "CAPACITY: VM has ${total_gib} GiB, below ${EXPECTED_MIN_PCT}% of the expected ${EXPECTED_GIB} GiB; the hypervisor balloon holds $(gib "$balloon_held_kib") GiB. Ask the infrastructure owner for a balloon floor (docs/operations/proxmox-memory-policy.md)."

if [[ "$mode" == check ]]; then exit "$level"; fi
exit 0
