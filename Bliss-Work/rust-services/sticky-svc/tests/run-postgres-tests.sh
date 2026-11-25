#!/usr/bin/env bash
# Runs sticky-svc's PostgreSQL/RLS test against a private throwaway Postgres.
# No host port is published and the test network has no route to production.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
suffix="$$"
name="sticky-pg-test-$suffix"
network="sticky-pg-test-net-$suffix"
label="bliss.rust.sticky.pgtest=1"
admin_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"
app_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"

cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cd "$root"
tools/dev/cargo.sh test -p sticky-svc --test postgres --locked --no-run
docker network create --internal --label "$label" "$network" >/dev/null
docker run -d --name "$name" --network "$network" --network-alias sticky-test \
  --label "$label" --memory 768m --cpus 2 --pids-limit 256 \
  --tmpfs /var/lib/postgresql/data:size=512m \
  -e POSTGRES_PASSWORD="$admin_pw" -e POSTGRES_DB=sticky_test_db \
  postgres:17-alpine -c fsync=off -c synchronous_commit=off -c full_page_writes=off \
  -c shared_buffers=64MB -c max_connections=120 >/dev/null
for _ in $(seq 1 60); do
  docker exec "$name" pg_isready -U postgres >/dev/null 2>&1 && break
  sleep 1
done
docker exec "$name" pg_isready -U postgres >/dev/null
docker exec -i "$name" psql -v ON_ERROR_STOP=1 -U postgres -q <<SQL
CREATE ROLE sticky_app_test LOGIN PASSWORD '$app_pw' NOSUPERUSER NOBYPASSRLS;
GRANT CONNECT ON DATABASE sticky_test_db TO sticky_app_test;
SQL

export BLISS_DOCKER_NET="$network"
export BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true BLISS_TEST_STICKY_ADMIN_URL=postgres://postgres:$admin_pw@sticky-test/sticky_test_db BLISS_TEST_STICKY_APP_URL=postgres://sticky_app_test:$app_pw@sticky-test/sticky_test_db"
tools/dev/cargo.sh test -p sticky-svc --test postgres --locked -- --ignored --test-threads=1
