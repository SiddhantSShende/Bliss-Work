#!/usr/bin/env bash
# Keep the Build VM from filling up, and stop early — with a clear message — if
# it is about to.
#
#   disk-guard.sh <phase-label>
#
# Cleanup policy (deliberately narrow):
#   * stopped containers and DANGLING images only — tagged images are never
#     touched, so nothing a release or a running container needs is removed;
#   * the BuildKit cache is CAPPED, not wiped (the registry cache is the whole
#     point). The cap is tightened only when free space is already low.
#   * NEVER `docker system prune -a` / `docker image prune -a`.
#
# Thresholds (GB of free space on the Docker data dir and the workspace):
#   >= WARN_FREE_GB : fine
#   <  WARN_FREE_GB : prune the BuildKit cache down to TIGHT_KEEP_GB, re-check
#   <  MIN_FREE_GB  : exit 1 (a build now could fill the disk and take Docker down)
set -uo pipefail

phase="${1:-check}"
builder="${BUILDX_BUILDER:-blisswork}"
keep_gb="${BUILDKIT_CACHE_KEEP_GB:-20}"
tight_gb="${BUILDKIT_CACHE_TIGHT_GB:-8}"
min_gb="${MIN_FREE_GB:-15}"
warn_gb="${WARN_FREE_GB:-40}"

free_gb() { df -P -BG "$1" 2>/dev/null | awk 'NR==2{gsub("G","",$4); print $4+0}'; }
docker_root="$(docker info --format '{{.DockerRootDir}}' 2>/dev/null || true)"
[ -n "$docker_root" ] && [ -d "$docker_root" ] || docker_root="/var/lib/docker"
watch=("$docker_root" "$PWD")

lowest() {
  local low="" f d
  for d in "${watch[@]}"; do
    f="$(free_gb "$d")"; [ -n "$f" ] || continue
    if [ -z "$low" ] || [ "$f" -lt "$low" ]; then low="$f"; fi
  done
  echo "${low:-0}"
}

prune_cache() { # $1 = GB to keep
  docker buildx prune --builder "$builder" -f --reserved-space "${1}GB" 2>/dev/null \
    || docker buildx prune --builder "$builder" -f --keep-storage "${1}GB" 2>/dev/null \
    || docker builder prune -f --keep-storage "${1}GB" 2>/dev/null \
    || echo "  (could not prune the BuildKit cache; continuing)"
}

echo "===== disk guard (${phase}) ====="
docker container prune -f >/dev/null 2>&1 || true
docker image prune -f >/dev/null 2>&1 || true   # dangling only
prune_cache "$keep_gb"

free="$(lowest)"
if [ "$free" -lt "$warn_gb" ]; then
  echo "WARNING: only ${free} GB free (warn < ${warn_gb} GB) — tightening the BuildKit cache to ${tight_gb} GB"
  prune_cache "$tight_gb"
  free="$(lowest)"
fi

df -h "${watch[@]}" 2>/dev/null || df -h
docker system df 2>/dev/null || true

if [ "$free" -lt "$min_gb" ]; then
  {
    echo ""
    echo "BUILD VM DISK CRITICALLY LOW: ${free} GB free (minimum ${min_gb} GB) on ${docker_root} / ${PWD}."
    echo "Stopping before any build so Docker is not taken down mid-push. Nothing in production was touched,"
    echo "and no image or release was removed. Free space on the Build VM (old Jenkins workspaces,"
    echo "build logs, /var/lib/docker) and re-run. Thresholds: MIN_FREE_GB / WARN_FREE_GB."
  } >&2
  exit 1
fi
echo "disk OK (${free} GB free, minimum ${min_gb} GB)"
