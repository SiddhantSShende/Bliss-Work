#!/usr/bin/env bash
# Apply the compose memory RESERVATIONS to the RUNNING containers, without recreating anything.
# DRY RUN unless --apply. Reservations are memory.low floors, not limits; they never cap memory.
#
#   scripts/apply-memory-reservations.sh                  # show what would change
#   scripts/apply-memory-reservations.sh --apply          # docker update --memory-reservation (no restart)
#   sudo scripts/apply-memory-reservations.sh --apply --system-slice            # + persistent MemoryLow on system.slice
#   sudo scripts/apply-memory-reservations.sh --apply --system-slice-runtime    # + MemoryLow until next reboot
#   sudo scripts/apply-memory-reservations.sh --apply --oom-adjust              # + oom_score_adj -300 on the stateful services (live)
#
# WHY --system-slice MATTERS. Measured 2026-11-26 (docs/operations/memory-reservations.md): a container's
# memory.low is capped by its parent's effective protection. Docker containers sit under system.slice,
# whose memory.low is 0, so on their own the reservations do NOTHING under VM-wide memory pressure. They
# only take effect once system.slice has MemoryLow >= the sum of its children's lows. This script computes
# that sum from the running containers' desired reservations.
#
# What none of this does: it does not prevent an OOM kill, it does not protect anonymous memory (there is
# no swap, so anonymous pages are never reclaimed anyway), and it limits nothing.
#
# Revert: docker update --memory-reservation 0 <container>;  systemctl revert system.slice;
#         echo 0 | sudo tee /proc/<pid>/oom_score_adj   (a container restart re-reads compose).
set -Eeuo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; REPO="$(cd "$HERE/.." && pwd)"
APPLY=0; SLICE=none; OOMADJ=0
while (( $# )); do case "$1" in
  --apply) APPLY=1 ;; --system-slice) SLICE=persistent ;; --system-slice-runtime) SLICE=runtime ;; --oom-adjust) OOMADJ=1 ;;
  -h|--help) sed -n '2,22p' "$0"; exit 0 ;; *) echo "unknown option: $1" >&2; exit 64 ;; esac; shift; done
if (( APPLY )) && { [[ $SLICE != none ]] || (( OOMADJ )); } && [[ $EUID -ne 0 ]]; then echo "--system-slice*/--oom-adjust need root (sudo)" >&2; exit 1; fi

cd "$REPO"
# Same invocation as the deploy (compose files from .deploy/rust-active, IMAGE_TAG from .deploy/last-good).
F=(-f docker-compose.prod.yml)
# Rollback compatibility only (see the Makefile's rust_apply_args): a checkout from before 2026-12-07 still has the overlay.
[[ -f docker-compose.extmail.yml ]] && F+=(-f docker-compose.extmail.yml)
[[ -f .deploy/rust-active ]] && for s in $(cat .deploy/rust-active); do F+=(-f "docker-compose.rust.d/$s.yml"); done
TAG="$(cat .deploy/last-good 2>/dev/null || echo latest)"
CFG="$(mktemp)"; trap 'rm -f "$CFG"' EXIT
docker compose --env-file .env --env-file .env.prod "${F[@]}" config --format json > "$CFG" 2>/dev/null \
  || IMAGE_TAG="$TAG" REGISTRY_PREFIX=task-board docker compose --env-file .env --env-file .env.prod "${F[@]}" config --format json > "$CFG"

python3 -I - "$CFG" <<'PY' > /tmp/.amr.$$
import json,sys
d=json.load(open(sys.argv[1]))
for n,s in sorted(d["services"].items()):
    r=(((s.get("deploy") or {}).get("resources") or {}).get("reservations") or {}).get("memory")
    print(n, int(r) if r else 0, s.get("oom_score_adj", ""))
PY
declare -A WANT OOM; while read -r svc bytes adj; do WANT[$svc]=$bytes; [[ -n "${adj:-}" ]] && OOM[$svc]=$adj; done < /tmp/.amr.$$; rm -f /tmp/.amr.$$

printf '%-34s %12s %12s  %s\n' container "current(MiB)" "desired(MiB)" action
sum=0; changes=0
while read -r name; do
  svc=$(docker inspect -f '{{index .Config.Labels "com.docker.compose.service"}}' "$name")
  want=${WANT[$svc]:-0}; cur=$(docker inspect -f '{{.HostConfig.MemoryReservation}}' "$name")
  sum=$(( sum + want ))
  act="same"
  if [[ "$cur" != "$want" ]]; then
    act="docker update --memory-reservation $((want/1048576))m"; changes=$((changes+1))
    (( APPLY )) && docker update --memory-reservation "$want" "$name" >/dev/null && act="$act  [done]"
  fi
  printf '%-34s %12s %12s  %s\n' "${name#task-board-prod-}" "$((cur/1048576))" "$((want/1048576))" "$act"
  if (( OOMADJ )) && [[ -n "${OOM[$svc]:-}" ]]; then
    cg=/sys/fs/cgroup/system.slice/docker-$(docker inspect -f '{{.Id}}' "$name").scope/cgroup.procs
    if (( APPLY )); then for p in $(cat "$cg"); do echo "${OOM[$svc]}" > /proc/$p/oom_score_adj 2>/dev/null || true; done; echo "    oom_score_adj ${OOM[$svc]} written to all processes of $svc"
    else echo "    would write oom_score_adj ${OOM[$svc]} to all processes of $svc"; fi
  fi
done < <(docker ps --format '{{.Names}}' | grep '^task-board-prod-' | sort)

slice_now=$(cat /sys/fs/cgroup/system.slice/memory.low)
echo; echo "container reservations to be in force: $((sum/1048576)) MiB   |   system.slice memory.low now: $([[ $slice_now == max ]] && echo max || echo $((slice_now/1048576)))MiB"
if [[ "$slice_now" != max ]] && (( slice_now < sum )); then
  echo "!! system.slice memory.low ($((slice_now/1048576)) MiB) < the sum ($((sum/1048576)) MiB): the reservations are NOT effective under global memory pressure."
fi
case "$SLICE" in
  none) (( slice_now < sum )) && echo "   (pass --system-slice or --system-slice-runtime to set it; nothing was changed)" ;;
  persistent|runtime)
    flag=""; [[ $SLICE == runtime ]] && flag="--runtime"
    if (( APPLY )); then systemctl set-property $flag system.slice MemoryLow="$sum" && echo "system.slice MemoryLow=$((sum/1048576))M set ($SLICE)"
    else echo "would run: systemctl set-property $flag system.slice MemoryLow=$sum   ($((sum/1048576)) MiB)"; fi ;;
esac
(( APPLY )) || echo "DRY RUN: nothing changed ($changes container(s) differ). Re-run with --apply."
