#!/usr/bin/env bash
# Runs auth-svc's real-PostgreSQL integration tests (tests/postgres.rs) against a private throwaway Postgres.
#
#   * own `--internal` docker network (no route to anything, production included); no host port is published;
#   * data on tmpfs, random passwords, containers/networks prefixed `auth-itest-` and removed on exit;
#   * the tests build ONLINE first (--no-run), then run OFFLINE inside the isolated network;
#   * AEIV and billing-svc are in-process fakes on loopback; nothing here reads a secret or talks to production.
#
# Usage: auth-svc/tests/run-postgres-tests.sh [test-name-filter ...]
# Honors CARGO_RUNNER (e.g. `flock -w 7200 /home/blisswork/.cache/bliss-cargo.lock tools/dev/cargo.sh`), BLISS_RUST_CPUS/MEM.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
suffix="$$"
name="auth-itest-pg-$suffix"
network="auth-itest-net-$suffix"
label="bliss.rust.auth.itest=1"
admin_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"
app_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"
runner="${CARGO_RUNNER:-tools/dev/cargo.sh}"

# Host guard (the production VM has been shut down by its hypervisor when memory ran out): do not start a container or a build unless at
# least 12 GiB is available; wait up to 30 minutes, then give up (exit 75), never bypass.
need_kib=$((12 * 1024 * 1024))
for _ in $(seq 1 180); do
  avail="$(awk '/MemAvailable/ {print $2}' /proc/meminfo)"
  [ "${avail:-0}" -ge "$need_kib" ] && break
  sleep 10
done
if [ "${avail:-0}" -lt "$need_kib" ]; then
  echo "auth-itest: MemAvailable ${avail:-0} kB < 12 GiB after waiting; not starting" >&2
  exit 75
fi

cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cd "$root"
$runner test -p auth-svc --test postgres --locked --no-run
docker network create --internal --label "$label" "$network" >/dev/null
docker run -d --name "$name" --network "$network" --network-alias auth-test \
  --label "$label" --memory 1g --cpus 2 --pids-limit 512 \
  --tmpfs /var/lib/postgresql/data:size=768m \
  -e POSTGRES_PASSWORD="$admin_pw" -e POSTGRES_DB=postgres \
  postgres:17-alpine -c fsync=off -c synchronous_commit=off -c full_page_writes=off \
  -c shared_buffers=96MB -c max_connections=200 >/dev/null
for _ in $(seq 1 60); do
  docker exec "$name" pg_isready -U postgres >/dev/null 2>&1 && break
  sleep 1
done
docker exec "$name" pg_isready -U postgres >/dev/null
# The service role: NOT a superuser and NOT BYPASSRLS, so FORCE RLS applies to it (it owns the tables, as in production).
docker exec -i "$name" psql -v ON_ERROR_STOP=1 -U postgres -q <<SQL
CREATE ROLE auth_user LOGIN PASSWORD '$app_pw' NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE;
SQL

export BLISS_DOCKER_NET="$network"
export BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true BLISS_TEST_AUTH_HOST=auth-test BLISS_TEST_AUTH_ADMIN_PW=$admin_pw BLISS_TEST_AUTH_APP_PW=$app_pw"
$runner test -p auth-svc --test postgres --locked -- --ignored --test-threads=1 "$@"
