#!/usr/bin/env bash
# Run cargo (or any command) inside the pinned toolchain image. Nothing is
# installed on the host, and the container is resource-capped so a build cannot
# starve co-located services.
#
#   tools/dev/cargo.sh build --workspace
#   tools/dev/cargo.sh test -p doc-converter
#   BLISS_RUN='cargo deny check' tools/dev/cargo.sh      # arbitrary command
#
# Environment:
#   BLISS_RUST_IMAGE    toolchain image            (default bliss-rust-toolchain:1.100.0)
#   BLISS_RUST_CPUS     CPU cap                    (default 8)
#   BLISS_RUST_MEM      memory cap                 (default 10g)
#   BLISS_CARGO_CACHE   host dir used as CARGO_HOME (default ~/.cache/bliss-cargo)
#   BLISS_DOCKER_NET    docker network to join     (default: the default bridge)
#   BLISS_EXTRA_ENV     space-separated NAME=value passed into the container
#   BLISS_NO_SERVICES_MOUNT=1  do not mount ../services (read-only, at /services)
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"          # rust-services/
image="${BLISS_RUST_IMAGE:-bliss-rust-toolchain:1.100.0}"
cache="${BLISS_CARGO_CACHE:-$HOME/.cache/bliss-cargo}"
mkdir -p "$cache"

args=(run --rm -i
  --user "$(id -u):$(id -g)"
  --cpus "${BLISS_RUST_CPUS:-8}"
  --cpu-shares 256                         # yield to the services on this host under contention
  --memory "${BLISS_RUST_MEM:-10g}" --memory-swap "${BLISS_RUST_MEM:-10g}"
  --pids-limit 4096
  --security-opt no-new-privileges
  -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/work/target -e HOME=/tmp
  -e CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-auto}"
  -v "$root:/work" -v "$cache:/cargo"
  -w /work)
[ -t 1 ] && args+=(-t)
# The legacy service trees, READ-ONLY at /services, for tests that compare against the real
# migration files and legacy sources. Source only (checked: no credentials live under
# services/); set BLISS_NO_SERVICES_MOUNT=1 to leave it out.
if [ -z "${BLISS_NO_SERVICES_MOUNT:-}" ] && [ -d "$root/../services" ]; then
  args+=(-v "$(cd "$root/.." && pwd)/services:/services:ro")
fi
# Memory guard. This host also runs production, its RAM is ballooned by the hypervisor (seen as low as 9.4 GiB, with NO swap), and on
# 2026-11-27 11:11 and 2026-11-28 05:10 UTC the VM was shut down (qemu-guest-agent `guest-shutdown`) after it ran short of memory while
# builds/tests were running. Refuse to start a container while headroom is thin: wait up to BLISS_MEMGUARD_WAIT seconds (default 600) for
# MemAvailable >= BLISS_MIN_AVAIL_GIB (default 12) and MemTotal >= BLISS_MIN_TOTAL_GIB (default 14), then give up with exit 75.
# Set BLISS_NO_MEMGUARD=1 on a dedicated build machine / CI runner to skip it.
if [ -z "${BLISS_NO_MEMGUARD:-}" ] && [ -r /proc/meminfo ]; then
  min_avail=$(( ${BLISS_MIN_AVAIL_GIB:-12} * 1048576 )); min_total=$(( ${BLISS_MIN_TOTAL_GIB:-14} * 1048576 ))
  deadline=$(( $(date +%s) + ${BLISS_MEMGUARD_WAIT:-600} ))
  while :; do
    avail=$(awk '/^MemAvailable:/ {print $2}' /proc/meminfo); total=$(awk '/^MemTotal:/ {print $2}' /proc/meminfo)
    if [ "${avail:-0}" -ge "$min_avail" ] && [ "${total:-0}" -ge "$min_total" ]; then break; fi
    if [ "$(date +%s)" -ge "$deadline" ]; then
      echo "cargo.sh: refusing to start: MemAvailable $((avail/1024)) MiB / MemTotal $((total/1024)) MiB is below the guard ($((min_avail/1024)) / $((min_total/1024)) MiB). The VM is shared with production; try again later (or BLISS_NO_MEMGUARD=1 on a dedicated build host)." >&2
      exit 75
    fi
    sleep 15
  done
fi
[ -n "${BLISS_DOCKER_NET:-}" ] && args+=(--network "$BLISS_DOCKER_NET" --dns-search=.)
for kv in ${BLISS_EXTRA_ENV:-}; do args+=(-e "$kv"); done

if [ -n "${BLISS_RUN:-}" ]; then
  exec docker "${args[@]}" "$image" bash -c "$BLISS_RUN"
fi
exec docker "${args[@]}" "$image" cargo "$@"
