#!/usr/bin/env bash
# Disposable, network-isolated sandbox for the billing-svc / auth-svc test suites (donation validation, phase 2).
#
#   BLISSWORK_REMEDIATION/DONATION/tools/sandbox-test.sh [pytest args...]
#   SERVICE=auth-svc ... tests/integration/test_aeiv_billing.py
#
# What it guarantees:
#   * a Docker network created with --internal: no route off the host, so no Razorpay, no PyPI, no production service;
#   * a throwaway Postgres 17 (tmpfs data, fsync off, 512 MB RAM, 1 CPU) and Redis 7.4 (128 MB) holding no customer data;
#   * the test container: 1 GB RAM, 2 CPUs, read-only root fs, repo mounted READ-ONLY, all capabilities dropped, and NO host
#     environment inherited (so no .env.prod / RAZORPAY_* can leak in; the suites install their own Razorpay/AEIV fakes);
#   * the CURRENT shared/* sources go first on PYTHONPATH, so a stale installed copy cannot mask a change;
#   * everything is removed on exit (success, failure or Ctrl-C). Reset = run it again.
#   * refuses to start if the host is short of memory (the production VM was powered off twice under load).
#
# Images: billing-svc -> bw-billing-test:scratch (pytest etc. baked in, pins match requirements*.txt).
#         auth-svc    -> a runtime image of the service PLUS a pytest overlay directory (OVERLAY=/path, built once with network:
#                        pip install --target <dir> pytest==8.3.4 pytest-asyncio==0.25.2), mounted read-only.
set -Eeuo pipefail

REPO="${REPO:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)}"
SERVICE="${SERVICE:-billing-svc}"
case "$SERVICE" in
  billing-svc) DEFAULT_IMAGE="bw-billing-test:scratch" ;;
  auth-svc)    DEFAULT_IMAGE="task-board/auth-svc:${AUTH_IMAGE_TAG:-3d28c0ce}" ;;
  *) echo "unsupported SERVICE=$SERVICE (billing-svc | auth-svc)" >&2; exit 2 ;;
esac
TEST_IMAGE="${TEST_IMAGE:-$DEFAULT_IMAGE}"
PG_IMAGE="${PG_IMAGE:-postgres:17-alpine}"
REDIS_IMAGE="${REDIS_IMAGE:-redis:7.4-alpine}"
OVERLAY="${OVERLAY:-}"
MIN_AVAIL_KB="${MIN_AVAIL_KB:-10485760}"   # 10 GiB
ID="bw-donation-sbx-$$"
NET="$ID-net"; PG="$ID-pg"; RD="$ID-redis"

avail_kb=$(awk '/MemAvailable/ {print $2}' /proc/meminfo)
if [ "$avail_kb" -lt "$MIN_AVAIL_KB" ]; then
  echo "refusing to start: MemAvailable ${avail_kb} kB < ${MIN_AVAIL_KB} kB" >&2
  exit 75
fi

cleanup() {
  docker rm -f "$PG" "$RD" >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
}
trap cleanup EXIT INT TERM

SHARED=""
for d in "$REPO"/services/shared/*/; do
  [ -f "$d/pyproject.toml" ] && SHARED="/repo/services/shared/$(basename "$d"):$SHARED"
done
PYPATH="/repo/services/$SERVICE:${SHARED%:}"
MOUNTS=(-v "$REPO:/repo:ro")
if [ -n "$OVERLAY" ]; then MOUNTS+=(-v "$OVERLAY:/overlay:ro"); PYPATH="$PYPATH:/overlay"; fi

docker network create --internal "$NET" >/dev/null
docker run -d --name "$PG" --network "$NET" --memory 512m --memory-swap 512m --cpus 1 \
  --tmpfs /var/lib/postgresql/data:rw,size=512m -e POSTGRES_PASSWORD=sandbox -e POSTGRES_DB=svc_test \
  "$PG_IMAGE" -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c max_connections=100 >/dev/null
docker run -d --name "$RD" --network "$NET" --memory 128m --memory-swap 128m --cpus 0.5 "$REDIS_IMAGE" \
  --save "" --appendonly no >/dev/null

# The official image starts a temporary init server, stops it, then starts the real one: wait for the SECOND
# "ready to accept connections" (pg_isready alone can pass during the init phase and then the server restarts).
for i in $(seq 1 60); do
  n=$(docker logs "$PG" 2>&1 | grep -c "ready to accept connections" || true)
  [ "$n" -ge 2 ] && docker exec "$PG" pg_isready -U postgres -d svc_test >/dev/null 2>&1 && break
  sleep 1
  [ "$i" = 60 ] && { echo "postgres did not become ready" >&2; exit 1; }
done
docker exec "$PG" psql -U postgres -qc "CREATE DATABASE svc_admin_test" >/dev/null

ARGS=("$@")
[ ${#ARGS[@]} -eq 0 ] && ARGS=(tests)

docker run --rm --network "$NET" --memory 1g --memory-swap 1g --cpus 2 \
  --read-only --tmpfs /tmp:rw,size=256m --cap-drop ALL --security-opt no-new-privileges \
  "${MOUNTS[@]}" -w "/repo/services/$SERVICE" \
  -e PYTHONDONTWRITEBYTECODE=1 -e PYTHONPATH="$PYPATH" \
  -e TEST_DATABASE_URL="postgresql://postgres:sandbox@$PG:5432/svc_test" \
  -e ADMIN_TEST_DATABASE_URL="postgresql://postgres:sandbox@$PG:5432/svc_admin_test" \
  -e AUTHZ_TEST_REDIS_URL="redis://$RD:6379/0" \
  --entrypoint python "$TEST_IMAGE" -m pytest -p no:cacheprovider "${ARGS[@]}"
