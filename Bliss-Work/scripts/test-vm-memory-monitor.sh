#!/usr/bin/env bash
# Tests for scripts/vm-memory-monitor.sh using fake /proc trees. No Docker, no
# journald, no root: `logger` and `docker` are shimmed, state lives in a temp dir.
#   bash scripts/test-vm-memory-monitor.sh
set -Eeuo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MON="$HERE/vm-memory-monitor.sh"
W="$(mktemp -d)"; trap 'rm -rf "$W"' EXIT
mkdir -p "$W/bin"
printf '#!/bin/sh\n# shim: record priority + message\nshift; shift; p=$2; shift; shift; echo "$p $*" >> "%s/alerts.log"\n' "$W" > "$W/bin/logger"
# real shim: logger -t TAG -p daemon.PRIO -- MSG
cat > "$W/bin/logger" <<EOF
#!/bin/sh
prio=""; msg=""
while [ \$# -gt 0 ]; do case "\$1" in -t) shift 2;; -p) prio=\$2; shift 2;; --) shift; msg="\$*"; break;; *) shift;; esac; done
echo "\$prio \$msg" >> "$W/alerts.log"
EOF
printf '#!/bin/sh\nexit 0\n' > "$W/bin/docker"
chmod +x "$W/bin/logger" "$W/bin/docker"

pass=0; fail=0
ok()   { pass=$((pass+1)); echo "  ok   - $1"; }
bad()  { fail=$((fail+1)); echo "  FAIL - $1"; }
eq()   { [[ "$1" == "$2" ]] && ok "$3" || bad "$3 (got '$1', want '$2')"; }
has()  { grep -q -- "$2" <<<"$1" && ok "$3" || bad "$3 (missing '$2' in: $1)"; }

# mk <total_gib> <avail_gib> <oom_kill> <psi_some60> <psi_full60> [balloon_inflate_pages] [balloon_deflate_pages]
mk() {
  local d="$W/proc"; rm -rf "$d"; mkdir -p "$d/pressure"
  awk -v t="$1" -v a="$2" 'BEGIN{printf "MemTotal: %d kB\nMemFree: %d kB\nMemAvailable: %d kB\nShmem: 1024 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n", t*1048576, a*1048576/2, a*1048576}' > "$d/meminfo"
  printf 'oom_kill %s\nballoon_inflate %s\nballoon_deflate %s\npswpin 0\npswpout 0\n' "$3" "${6:-0}" "${7:-0}" > "$d/vmstat"
  printf 'some avg10=0.00 avg60=%s avg300=0.00 total=0\nfull avg10=0.00 avg60=%s avg300=0.00 total=0\n' "$4" "$5" > "$d/pressure/memory"
}
run() { PATH="$W/bin:$PATH" PROC_ROOT="$W/proc" CGROUP_ROOT="$W/cg" STATE_DIR="$W/state" TMPFS_MOUNTS="" NOW_EPOCH="${NOW:-1000000}" bash "$MON" "$@"; }
level() { grep '^level=' "$W/state/vm-memory.state" | cut -d= -f2; }
reset() { rm -rf "$W/state" "$W/alerts.log"; touch "$W/alerts.log"; NOW=1000000; }

echo "levels by MemAvailable (defaults warn<16 crit<8)"
reset; mk 32 20 0 0 0; run; eq "$(level)" 0 "20 GiB available -> ok (0)"
[[ ! -s "$W/alerts.log" ]] && ok "no alert while ok" || bad "unexpected alert while ok"
reset; mk 32 15.9 0 0 0; run; eq "$(level)" 1 "15.9 GiB -> warning (1)"
has "$(cat "$W/alerts.log")" "daemon.warning WARNING (degraded)" "warning is logged at syslog warning"
reset; mk 32 8.0 0 0 0; run; eq "$(level)" 1 "exactly 8.0 GiB is still warning, not critical"
reset; mk 32 7.9 0 0 0; run; eq "$(level)" 2 "7.9 GiB -> critical (2)"
has "$(cat "$W/alerts.log")" "daemon.crit CRITICAL" "critical is logged at syslog crit"

echo "emergency conditions"
reset; mk 32 20 0 0 0; run; mk 32 20 3 0 0; NOW=1000060 run; eq "$(level)" 3 "OOM kill since last run -> emergency (3)"
has "$(cat "$W/alerts.log")" "daemon.emerg EMERGENCY" "emergency is logged at syslog emerg"
has "$(cat "$W/alerts.log")" "kernel OOM kill x3" "OOM count appears in the message"
reset; mk 32 20 5 0 0; run; eq "$(level)" 0 "first run with a non-zero historical OOM counter is NOT an emergency"
reset; mk 32 20 0 50 0; run; NOW=1000060 run; eq "$(level)" 0 "severe PSI for 2 runs is not yet sustained"
NOW=1000120 run; eq "$(level)" 3 "severe PSI for 3 consecutive runs -> emergency"
mk 32 20 0 0 0; NOW=1000180 run; eq "$(level)" 0 "pressure clearing resets the streak and recovers"
has "$(cat "$W/alerts.log")" "daemon.info RECOVERED" "recovery is announced"
reset; mk 32 20 0 0 12; run; NOW=1000060 run; NOW=1000120 run; eq "$(level)" 3 "PSI full60 >= 10 sustained -> emergency"
reset; mk 32 20 9 0 0; run; mk 32 20 0 0 0; NOW=1000060 run; eq "$(level)" 0 "OOM counter going backwards (reboot) is not an emergency"

echo "alert throttling and transitions"
reset; mk 32 5 0 0 0; run; : > "$W/alerts.log"; NOW=1000600 run
[[ ! -s "$W/alerts.log" ]] && ok "no repeat alert inside ALERT_REPEAT_MINUTES (30)" || bad "repeated alert too soon"
NOW=$((1000000+31*60)) run; has "$(cat "$W/alerts.log")" "still-degraded" "repeat alert after 30 minutes while degraded"
mk 32 20 0 0 0; NOW=$((1000000+40*60)) run; has "$(cat "$W/alerts.log")" "RECOVERED to ok (was critical)" "recovery from critical"
reset; mk 32 12 0 0 0; run; mk 32 5 0 0 0; NOW=1000060 run; eq "$(level)" 2 "escalation warning -> critical re-alerts"
has "$(cat "$W/alerts.log")" "CRITICAL (degraded)" "escalation alert emitted"

echo "de-escalation that is still degraded (regression: logged 'RECOVERED to critical' at info during a real OOM storm)"
reset; mk 32 5 0 0 0; run; mk 32 5 2 0 0; NOW=1000060 run; eq "$(level)" 3 "setup: OOM kill -> emergency"
: > "$W/alerts.log"; mk 32 5 2 0 0; NOW=1000120 run; eq "$(level)" 2 "next run eases to critical"
has "$(cat "$W/alerts.log")" "daemon.crit CRITICAL (improved)" "easing to critical is alerted at crit priority as 'improved'"
grep -q 'RECOVERED' "$W/alerts.log" && bad "easing to critical is wrongly called a recovery" || ok "easing to critical is not called a recovery"
: > "$W/alerts.log"; mk 32 20 2 0 0; NOW=1000180 run; has "$(cat "$W/alerts.log")" "daemon.info RECOVERED to ok (was critical)" "only a return to ok is a recovery"

echo "configurable thresholds"
reset; mk 32 20 0 0 0; MEM_WARN_AVAIL_GIB=24 MEM_CRIT_AVAIL_GIB=22 run; eq "$(level)" 2 "env thresholds override the defaults"
reset; mk 32 1.5 0 0 0; MEM_EMERG_AVAIL_GIB=2 run; eq "$(level)" 3 "optional MEM_EMERG_AVAIL_GIB makes very low memory an emergency"
reset; mk 32 20 0 0 0; if MEM_WARN_AVAIL_GIB=4 MEM_CRIT_AVAIL_GIB=8 run 2>/dev/null; then bad "warn < crit accepted"; else ok "warn < crit is rejected"; fi
reset; mk 32 20 0 0 0; if MEM_WARN_AVAIL_GIB=abc run 2>/dev/null; then bad "non-numeric accepted"; else ok "non-numeric threshold is rejected"; fi
reset; mk 32 5 0 0 0; set +e; run --check; rc=$?; set -e; eq "$rc" 2 "--check exits with the level (2)"

echo "balloon"
reset; mk 40 30 0 0 0 7000000 700000; run; mk 20 12 0 0 0 7000000 700000; NOW=1000060 run
has "$(cat "$W/alerts.log")" "VM memory SHRANK: MemTotal 40.00 -> 20.00 GiB" "balloon shrink >= 10% is reported"
reset; mk 40 30 0 0 0 0 0; run; mk 39 30 0 0 0 0 0; NOW=1000060 run
grep -q 'SHRANK' "$W/alerts.log" && bad "2.5% change reported as a resize" || ok "small MemTotal change is ignored"
reset; mk 16 12 0 0 0 6291456 0; run
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_balloon_held_bytes 25769803776" "balloon-held bytes exported (6291456 pages * 4 KiB)"
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_memory_implied_max_bytes 42949672960" "implied maximum = total + held (16+24 GiB)"

echo "thresholds scale with a balloon-shrunk VM (reference 32 GiB: warn 16 / crit 8 at 32 GiB, proportionally less below)"
reset; mk 14 9 0 0 0; run; eq "$(level)" 0 "REGRESSION: a healthy 14 GiB VM with 9 GiB available is ok (was a permanent warning)"
reset; mk 14 6 0 0 0; run; eq "$(level)" 1 "14 GiB VM, 6 GiB available -> warning (warn scales to 7.0)"
reset; mk 14 3 0 0 0; run; eq "$(level)" 2 "14 GiB VM, 3 GiB available -> critical (crit scales to 3.5)"
has "$(cat "$W/alerts.log")" "scaled x0.4375 for a 14.00 GiB VM" "alert says the thresholds were scaled"
reset; mk 14.7 2.39 0 0 0; run; eq "$(level)" 2 "the 2026-11-26 incident numbers (14.7 GiB, 2.39 GiB avail) are critical"
reset; mk 64 17 0 0 0; run; eq "$(level)" 0 "a 64 GiB VM does not scale thresholds UP (17 GiB is ok)"
reset; mk 64 15 0 0 0; run; eq "$(level)" 1 "a 64 GiB VM still warns below the absolute 16 GiB"
reset; mk 14 12 0 0 0; MEM_THRESHOLD_REFERENCE_GIB=0 run; eq "$(level)" 1 "reference 0 disables scaling (absolute thresholds)"
reset; mk 16 12 0 0 0; run; M="$(cat "$W/state/vm_memory.prom")"
has "$M" "blisswork_vm_memory_warn_threshold_bytes 8589934592" "effective warn threshold exported (16 GiB VM -> 8 GiB)"
has "$M" "blisswork_vm_memory_critical_threshold_bytes 4294967296" "effective critical threshold exported (16 GiB VM -> 4 GiB)"
has "$M" "blisswork_vm_memory_threshold_scale 0.5000" "scale exported"
has "$M" "blisswork_vm_memory_available_ratio 0.7500" "available percentage exported as a ratio"
reset; mk 14 6 0 0 0; run; : > "$W/alerts.log"; mk 14 9 0 0 0; NOW=1000060 run; eq "$(level)" 0 "recovery on a small VM once available rises above the scaled warn"
has "$(cat "$W/alerts.log")" "RECOVERED to ok (was warning)" "recovery announced for the scaled case"

echo "balloon reclamation rate (1 GiB = 262144 pages)"
reset; mk 32 30 0 0 0 0 0; NOW=1000000 run; mk 32 30 0 0 0 262144 0; NOW=1000060 run
eq "$(level)" 1 "balloon taking 1 GiB/min raises a warning even though memory is plentiful"
has "$(cat "$W/alerts.log")" "balloon reclaiming 1.000 GiB/min, ~22 min until MemAvailable reaches critical" "alert states the rate and an ETA to critical"
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_balloon_reclaiming_fast 1" "fast-reclaim flag exported"
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_balloon_reclaim_bytes_per_second 17895697" "reclaim rate exported (1 GiB/min in bytes/s)"
mk 32 30 0 0 0 262144 0; NOW=1000120 run; eq "$(level)" 1 "one idle minute is not recovery: the 5-minute window still sees the growth (smoothing)"
mk 32 30 0 0 0 262144 0; NOW=1000400 run; eq "$(level)" 0 "reclaim stopped for the whole window -> back to ok"
has "$(cat "$W/alerts.log")" "RECOVERED to ok (was warning)" "balloon warning recovers"
reset; mk 32 30 0 0 0 0 0; NOW=1000000 run; mk 32 30 0 0 0 13107 0; NOW=1000060 run; eq "$(level)" 0 "a slow 0.05 GiB/min reclaim stays below the 0.25 threshold"
reset; mk 32 30 0 0 0 262144 0; NOW=1000000 run; mk 32 30 0 0 0 0 262144; NOW=1000060 run; eq "$(level)" 0 "deflation (balloon giving memory back) is not a warning"
reset; mk 32 30 0 0 0 0 0; NOW=1000000 run; mk 32 30 0 0 0 262144 0; NOW=1000010 run; eq "$(level)" 0 "a sample interval under 30s yields no rate"
reset; mk 32 30 0 0 0 0 0; NOW=1000000 run; mk 32 30 0 0 0 52428 0; NOW=1000060 run; eq "$(level)" 0 "0.2 GiB/min is below the default 0.25"
BALLOON_RATE_WARN_GIB_PER_MIN=0.1 NOW=1000120 run; mk 32 30 0 0 0 104856 0; BALLOON_RATE_WARN_GIB_PER_MIN=0.1 NOW=1000180 run; eq "$(level)" 1 "the rate threshold is configurable"
reset; mk 32 30 0 0 0 9000000 0; NOW=1000000 run; mk 32 30 0 0 0 100 0; NOW=1000060 run; eq "$(level)" 0 "counter reset after a reboot gives no rate"

echo "balloon alert does not flap (window + hysteresis); minute-by-minute series, 1 GiB = 262144 pages"
step() { mk 32 30 0 0 0 "$1" 0; NOW=$((1000000 + 60*$2)) run; }
reset; held=0; levels=""
step 0 0; levels+="$(level)"
for t in 1 2 3; do held=$((held+78643)); step $held $t; levels+="$(level)"; done        # ~0.30 GiB/min
eq "${levels:1:1}" 1 "0.30 GiB/min raises the warning at the first measurable interval"
for t in 4 5 6 7 8 9; do held=$((held+39322)); step $held $t; levels+="$(level)"; done  # ~0.15 GiB/min: between floor and threshold
eq "$(level)" 1 "0.15 GiB/min stays raised (above half the threshold: hysteresis)"
for t in 10 11 12 13 14 15 16 17; do held=$((held+13107)); step $held $t; levels+="$(level)"; done  # ~0.05 GiB/min
eq "$(level)" 0 "0.05 GiB/min clears once the window has moved past the faster period"
eq "$(grep -c 'balloon reclaiming' "$W/alerts.log")" 1 "exactly one balloon warning over 17 minutes (no flapping)"
eq "$(grep -c 'RECOVERED to ok' "$W/alerts.log")" 1 "exactly one recovery"
reset; held=0; step 0 0
for t in 1 2 3 4 5 6 7 8 9; do held=$((held+39322)); step $held $t; done     # 0.15 GiB/min from the start
eq "$(level)" 0 "0.15 GiB/min WITHOUT a prior raise does not alert (hysteresis only holds, never starts)"

echo "capacity signal: VM smaller than expected (separate from the pressure level)"
reset; mk 20 18 0 0 0; MEM_EXPECTED_TOTAL_GIB=40 run; eq "$(level)" 0 "a roomy but shrunk VM is still level ok"
has "$(cat "$W/alerts.log")" "CAPACITY: VM has 20.00 GiB, below 70% of the expected 40 GiB" "capacity alert names the shortfall"
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_memory_below_expected 1" "below-expected flag exported"
: > "$W/alerts.log"; NOW=1000060 MEM_EXPECTED_TOTAL_GIB=40 run
grep -q CAPACITY "$W/alerts.log" && bad "capacity alert repeated after 1 minute" || ok "capacity alert is throttled"
NOW=$((1000000+31*60)) MEM_EXPECTED_TOTAL_GIB=40 run; has "$(cat "$W/alerts.log")" "CAPACITY" "capacity alert repeats after 30 minutes"
: > "$W/alerts.log"; mk 38 30 0 0 0; NOW=$((1000000+40*60)) MEM_EXPECTED_TOTAL_GIB=40 run
grep -q CAPACITY "$W/alerts.log" && bad "capacity alert fired at 95% of expected" || ok "no capacity alert once the VM is back near expected"
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_memory_below_expected 0" "below-expected flag clears"
reset; mk 20 18 0 0 0; run; grep -q CAPACITY "$W/alerts.log" && bad "capacity alert without MEM_EXPECTED_TOTAL_GIB" || ok "capacity signal is off unless configured"

echo "container figures survive a docker outage (cgroup fallback)"
reset; mk 32 20 0 0 0; CID=aaaaaaaaaaaabbbbbbbbbbbbccccccccccccddddddddddddeeeeeeeeeeeeffff
mkdir -p "$W/cg/system.slice/docker-$CID.scope"; echo 1073741824 > "$W/cg/system.slice/docker-$CID.scope/memory.current"; echo 2147483648 > "$W/cg/system.slice/docker-$CID.scope/memory.peak"
run; M="$(cat "$W/state/vm_memory.prom")"
has "$M" 'blisswork_container_memory_bytes{name="aaaaaaaaaaaa"} 1073741824' "container listed by short id when docker gives nothing"
has "$M" "blisswork_containers_memory_bytes_total 1073741824" "container total exported"
rm -rf "$W/cg"

echo "memory reservations: configured is not effective unless system.slice covers them"
mkscope() { # mkscope <hex-id> <current-bytes> <low-bytes>
  mkdir -p "$W/cg/system.slice/docker-$1.scope"; echo "$2" > "$W/cg/system.slice/docker-$1.scope/memory.current"; echo "$3" > "$W/cg/system.slice/docker-$1.scope/memory.low"; }
A1=aaaaaaaaaaaa11112222333344445555666677778888999900001111222233
B1=bbbbbbbbbbbb11112222333344445555666677778888999900001111222233
reset; mk 32 20 0 0 0; rm -rf "$W/cg"; mkscope $A1 1073741824 1073741824; mkscope $B1 536870912 536870912; echo 0 > "$W/cg/system.slice/memory.low"
run; M="$(cat "$W/state/vm_memory.prom")"
has "$M" "blisswork_vm_reservations_configured_bytes 1610612736" "configured reservations summed (1 GiB + 512 MiB)"
has "$M" "blisswork_vm_system_slice_memory_low_bytes 0" "system.slice memory.low exported"
has "$M" "blisswork_vm_reservations_effective 0" "INACTIVE when system.slice memory.low (0) < the sum"
has "$M" 'blisswork_container_memory_low_bytes{name="aaaaaaaaaaaa"} 1073741824' "per-container memory.low exported"
has "$(cat "$W/alerts.log")" "RESERVATIONS INACTIVE: containers carry 1.50 GiB of memory.low but system.slice memory.low is 0.00 GiB" "inactive reservations raise a warning"
eq "$(level)" 0 "inactive reservations do not change the pressure level (separate signal)"
: > "$W/alerts.log"; NOW=1000060 run
grep -q 'RESERVATIONS INACTIVE' "$W/alerts.log" && bad "inactive-reservation alert repeated after 1 minute" || ok "inactive-reservation alert is throttled"
NOW=$((1000000+31*60)) run; has "$(cat "$W/alerts.log")" "RESERVATIONS INACTIVE" "inactive-reservation alert repeats after 30 minutes"
echo 1610612736 > "$W/cg/system.slice/memory.low"; : > "$W/alerts.log"; NOW=$((1000000+40*60)) run
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_reservations_effective 1" "EFFECTIVE once system.slice memory.low covers the sum"
grep -q 'RESERVATIONS INACTIVE' "$W/alerts.log" && bad "alert still firing when effective" || ok "no alert while effective"
echo 1000000000 > "$W/cg/system.slice/memory.low"; NOW=$((1000000+41*60)) run
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_reservations_effective 0" "partially covered (1.0 GB < 1.5 GiB) is still INACTIVE"
echo max > "$W/cg/system.slice/memory.low"; NOW=$((1000000+42*60)) run
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_reservations_effective 1" "system.slice memory.low=max counts as covering everything"
rm -rf "$W/cg"; mkscope $A1 1073741824 0; echo 0 > "$W/cg/system.slice/memory.low"; NOW=$((1000000+43*60)) run
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_reservations_effective 1" "no reservations configured -> nothing to be ineffective"
has "$(cat "$W/state/vm_memory.prom")" "blisswork_vm_reservations_configured_bytes 0" "zero configured when no container has memory.low"
rm -rf "$W/cg"

echo "metrics file"
reset; mk 32 5 0 0 0; run; M="$(cat "$W/state/vm_memory.prom")"
has "$M" "blisswork_vm_memory_available_bytes 5368709120" "available bytes exported"
has "$M" "blisswork_vm_memory_level 2" "level exported"
has "$M" "blisswork_vm_memory_warn_threshold_bytes 17179869184" "warn threshold exported (16 GiB)"
has "$M" "blisswork_vm_memory_critical_threshold_bytes 8589934592" "critical threshold exported (8 GiB)"
has "$M" 'blisswork_vm_memory_pressure_ratio{kind="full",window="60s"}' "PSI exported"
[[ -z "$(find "$W/state" -name '.*' -type f 2>/dev/null)" ]] && ok "no temp files left behind" || bad "temp files left behind"

echo; echo "passed: $pass  failed: $fail"
[[ $fail -eq 0 ]]
