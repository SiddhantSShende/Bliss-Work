#!/usr/bin/env bash
# Run Python tests (or any command) inside a Python container with pre-installed dependencies.
# Dependencies are installed ONLINE first (on the default network), then tests run OFFLINE
# on an internal network with the cached packages.
#
# Usage:
#   tools/dev/python-test.sh services/task-svc "pytest tests/integration/test_outbox_poison_row.py -v"
#   BLISS_RUN='pytest tests/integration/ -v' tools/dev/python-test.sh services/task-svc
#
# Environment:
#   BLISS_PYTHON_IMAGE    Python image            (default python:3.13-slim)
#   BLISS_PYTHON_CACHE    host dir for pip cache  (default ~/.cache/bliss-pip)
#   BLISS_DOCKER_NET      docker network to join  (default: the default bridge)
#   BLISS_EXTRA_ENV       space-separated NAME=value passed into the container
#   BLISS_RUN             command to run (default: pytest)
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"          # Bliss-Work/
service="${1:-}"
cmd="${2:-}"
image="${BLISS_PYTHON_IMAGE:-python:3.13-slim}"
cache="${BLISS_PYTHON_CACHE:-$HOME/.cache/bliss-pip}"
mkdir -p "$cache"

if [ -z "$service" ]; then
  echo "Usage: $0 <service-dir> [command]" >&2
  exit 1
fi

service_path="$root/$service"
if [ ! -d "$service_path" ]; then
  echo "Service directory not found: $service_path" >&2
  exit 1
fi

# Default command
if [ -z "$cmd" ]; then
  cmd="pytest"
fi
if [ -n "${BLISS_RUN:-}" ]; then
  cmd="$BLISS_RUN"
fi

# Check for requirements files
req_file="$service_path/requirements.txt"
dev_req_file="$service_path/requirements-dev.txt"
if [ ! -f "$req_file" ]; then
  echo "requirements.txt not found: $req_file" >&2
  exit 1
fi

# Build args for the container (mount repo root at /work like cargo.sh)
# Resource policy: the VM is the boundary, so no memory, swap, CPU or pids flag is passed
# (scripts/check-resource-policy.py scans this file).
args=(run --rm -i
  --security-opt no-new-privileges
  -e PIP_CACHE_DIR=/pip-cache
  -e PYTHONDONTWRITEBYTECODE=1
  -e PYTHONUNBUFFERED=1
  -e HOME=/tmp
  -v "$root:/work:ro"
  -v "$cache:/pip-cache"
  -w "/work/$service")

[ -t 1 ] && args+=(-t)

# If BLISS_DOCKER_NET is set, we run in two phases:
# 1. Install dependencies ONLINE (default network)
# 2. Run tests OFFLINE (internal network)
if [ -n "${BLISS_DOCKER_NET:-}" ]; then
  echo "=== Phase 1: Installing dependencies ONLINE ===" >&2
  docker "${args[@]}" "$image" sh -c "
    pip install --upgrade pip >/dev/null 2>&1 &&
    pip install -r requirements.txt -r requirements-dev.txt 2>&1 | tail -20
  " || { echo "Dependency installation failed" >&2; exit 1; }

  echo "=== Phase 2: Running tests OFFLINE on internal network ===" >&2
  args+=(--network "$BLISS_DOCKER_NET" --dns-search=.)
  for kv in ${BLISS_EXTRA_ENV:-}; do args+=(-e "$kv"); done
  exec docker "${args[@]}" "$image" sh -c "$cmd"
else
  # No internal network: just run with internet access
  for kv in ${BLISS_EXTRA_ENV:-}; do args+=(-e "$kv"); done
  exec docker "${args[@]}" "$image" sh -c "
    pip install --upgrade pip >/dev/null 2>&1 &&
    pip install -r requirements.txt -r requirements-dev.txt 2>&1 | tail -20 &&
    $cmd
  "
fi