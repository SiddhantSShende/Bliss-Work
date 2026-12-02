#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
suffix="$$"
name="telemetry-pg-test-$suffix"
network="telemetry-pg-test-net-$suffix"
admin_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"
app_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"

cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cd "$root"
tools/dev/cargo.sh test -p telemetry-svc --test postgres --test settings --test beacon --test analytics --test timeline --test consumer --locked --no-run
docker network create --internal --label bliss.rust.telemetry.pgtest=1 "$network" >/dev/null
docker run -d --name "$name" --network "$network" --network-alias telemetry-test \
  --label bliss.rust.telemetry.pgtest=1 --memory 1g --cpus 2 --pids-limit 256 \
  --tmpfs /var/lib/postgresql/data:size=768m \
  -e POSTGRES_PASSWORD="$admin_pw" -e POSTGRES_DB=telemetry_test_db \
  postgres:17-alpine -c fsync=off -c synchronous_commit=off -c full_page_writes=off \
  -c shared_buffers=64MB -c max_connections=120 >/dev/null
for _ in $(seq 1 60); do
  if docker exec "$name" pg_isready -U postgres >/dev/null 2>&1; then
    pg_ready=1
    break
  fi
  sleep 1
done
[ "${pg_ready:-0}" = "1" ] || {
  docker logs --tail 80 "$name" >&2 || true
  exit 1
}
docker exec -i "$name" psql -v ON_ERROR_STOP=1 -U postgres -q <<SQL
CREATE ROLE telemetry_app_test LOGIN PASSWORD '$app_pw' NOSUPERUSER NOBYPASSRLS;
GRANT CONNECT ON DATABASE telemetry_test_db TO telemetry_app_test;
SQL
export BLISS_DOCKER_NET="$network"
export BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true BLISS_TEST_TELEMETRY_ADMIN_URL=postgres://postgres:$admin_pw@telemetry-test/telemetry_test_db BLISS_TEST_TELEMETRY_APP_URL=postgres://telemetry_app_test:$app_pw@telemetry-test/telemetry_test_db"
tools/dev/cargo.sh test --no-fail-fast -p telemetry-svc --test postgres --test settings --test beacon --test analytics --test timeline --test consumer --locked -- --ignored --test-threads=1
