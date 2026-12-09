#!/usr/bin/env bash
# Run a Python service's pytest suite (auth|billing|sticky|integrations|task) in a disposable, network-isolated sandbox.
#
#   tools/dev/python-svc-sandbox.sh <auth-svc|billing-svc|sticky-svc|integrations-svc|task-svc> [pytest args...]
#
# Two steps, same pattern as services/task-svc/scripts/wheelhouse.sh:
#   1. CONNECTED (first run only): `pip install --target` of the service's pinned requirements*.txt into
#      $BLISS_SVC_SITE/<svc>-cp313 using python:3.13-slim (the services' runtime CPython; the host is 3.14 and has no pytest).
#   2. ISOLATED: a Docker `--internal` network (no route off-host) with a throwaway Postgres 17 (tmpfs, fsync off) and Redis 7.4;
#      the test container has the repo mounted READ-ONLY, the target dir read-only, no host environment, no docker socket
#      (so testcontainers-based tests cannot start containers — they are reported as skipped/errored, never hidden).
# Current services/shared/* go first on PYTHONPATH so an installed copy cannot mask a change. Everything is removed on exit.
# Refuses to start below $MIN_AVAIL_KB of MemAvailable (the production VM was powered off twice under load).
# Resource policy: the VM is the boundary, so no container here carries a memory, swap, CPU or pids flag
# (scripts/check-resource-policy.py scans this file). The MemAvailable guard above is the only protection.
set -Eeuo pipefail
SERVICE="${1:?service (auth-svc|billing-svc|sticky-svc|integrations-svc|task-svc)}"; shift || true
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SITE_ROOT="${BLISS_SVC_SITE:-$HOME/.cache/bliss-svc-site}"
SITE="$SITE_ROOT/$SERVICE-cp313"
IMG="${BLISS_PYTHON_IMAGE:-python:3.13-slim}"
MIN_AVAIL_KB="${MIN_AVAIL_KB:-10485760}"
avail_kb=$(awk '/MemAvailable/ {print $2}' /proc/meminfo)
[ "$avail_kb" -ge "$MIN_AVAIL_KB" ] || { echo "refusing to start: MemAvailable ${avail_kb} kB < ${MIN_AVAIL_KB} kB" >&2; exit 75; }
[ -d "$REPO/services/$SERVICE" ] || { echo "no such service $SERVICE" >&2; exit 2; }

if [ ! -f "$SITE/.complete" ]; then
  mkdir -p "$SITE"
  req=(-r requirements.txt); [ -f "$REPO/services/$SERVICE/requirements-dev.txt" ] && req+=(-r requirements-dev.txt)
  # requirements*.txt reference ../shared/* by relative path and setuptools writes into the source dir: install from a copy.
  docker run --rm -v "$REPO/services:/src:ro" -v "$SITE:/site" -w /tmp \
    -e PIP_DISABLE_PIP_VERSION_CHECK=1 "$IMG" sh -ec "cp -r /src /tmp/services && cd /tmp/services/$SERVICE && pip install -q --no-cache-dir --target /site ${req[*]} && touch /site/.complete"
fi

ID="bw-pysvc-$SERVICE-$$"; NET="$ID-net"; PG="$ID-pg"; RD="$ID-redis"
cleanup() { docker rm -f -v "$PG" "$RD" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT INT TERM
SHARED=""
for d in "$REPO"/services/shared/*/; do [ -f "$d/pyproject.toml" ] && SHARED="/repo/services/shared/$(basename "$d"):$SHARED"; done
PYPATH="/repo/services/$SERVICE:${SHARED%:}:/site:/repo"   # /repo: some tests import "services.<svc>.tests..." as plugins

docker network create --internal "$NET" >/dev/null
docker run -d --name "$PG" --network "$NET" \
  --tmpfs /var/lib/postgresql/data:rw,size=512m -e POSTGRES_PASSWORD=sandbox -e POSTGRES_DB=svc_test \
  postgres:17-alpine -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c max_connections=100 >/dev/null
docker run -d --name "$RD" --network "$NET" redis:7.4-alpine --save "" --appendonly no >/dev/null
for i in $(seq 1 60); do
  n=$(docker logs "$PG" 2>&1 | grep -c "ready to accept connections" || true)
  [ "$n" -ge 2 ] && docker exec "$PG" pg_isready -U postgres -d svc_test >/dev/null 2>&1 && break
  sleep 1; [ "$i" = 60 ] && { echo "postgres did not become ready" >&2; exit 1; }
done
docker exec "$PG" psql -U postgres -qc "CREATE DATABASE svc_admin_test" >/dev/null
docker exec "$PG" psql -U postgres -qc "CREATE DATABASE svc_telemetry_test" >/dev/null   # auth-svc telemetrydb_engine fixture (no Docker socket here)
ARGS=("$@"); [ ${#ARGS[@]} -eq 0 ] && ARGS=(tests)
# SANDBOX_EXTRA_ARGS (optional, word-split): extra `docker run` flags for the TEST container only, e.g. a read-only mount of backup evidence
# (scripts/ci/backup-restore-selftest.sh uses it to run auth-svc as uid 10001 against the real backup directory). Empty = unchanged behaviour.
EXTRA=(); [ -n "${SANDBOX_EXTRA_ARGS:-}" ] && read -r -a EXTRA <<< "$SANDBOX_EXTRA_ARGS"
docker run --rm --network "$NET" \
  --read-only --tmpfs /tmp:rw,size=256m --cap-drop ALL --security-opt no-new-privileges "${EXTRA[@]}" \
  -v "$REPO:/repo:ro" -v "$SITE:/site:ro" -w "/repo/services/$SERVICE" \
  -e PYTHONDONTWRITEBYTECODE=1 -e PYTHONPATH="$PYPATH" \
  -e TEST_DATABASE_URL="postgresql://postgres:sandbox@$PG:5432/svc_test" \
  -e ADMIN_TEST_DATABASE_URL="postgresql://postgres:sandbox@$PG:5432/svc_admin_test" \
  -e TELEMETRY_TEST_DATABASE_URL="postgresql://postgres:sandbox@$PG:5432/svc_telemetry_test" \
  -e AUTHZ_TEST_REDIS_URL="redis://$RD:6379/0" \
  -e OUTBOX_PG_DSN="postgresql+asyncpg://postgres:sandbox@$PG:5432/svc_test" \
  "$IMG" python -m pytest -p no:cacheprovider "${ARGS[@]}"
