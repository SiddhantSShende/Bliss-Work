#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
suffix="$$"
name="integrations-pg-test-$suffix"
network="integrations-pg-test-net-$suffix"
admin_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"
app_pw="$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 22)"

cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker network rm "$network" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cd "$root"
tools/dev/cargo.sh test -p integrations-svc --test postgres --test oauth_flow --test lifecycle --test delivery --locked --no-run
docker network create --internal --label bliss.rust.integrations.pgtest=1 "$network" >/dev/null
docker run -d --name "$name" --network "$network" --network-alias integrations-test \
  --label bliss.rust.integrations.pgtest=1 --memory 768m --cpus 2 --pids-limit 256 \
  --tmpfs /var/lib/postgresql/data:size=512m \
  -e POSTGRES_PASSWORD="$admin_pw" -e POSTGRES_DB=integrations_test_db \
  postgres:17-alpine -c fsync=off -c synchronous_commit=off -c full_page_writes=off \
  -c shared_buffers=64MB -c max_connections=120 >/dev/null
for _ in $(seq 1 60); do
  if docker exec "$name" pg_isready -U postgres >/dev/null 2>&1; then
    pg_ready=1
    break
  fi
  sleep 1
done
[ "${pg_ready:-0}" = "1" ] || exit 1
docker exec -i "$name" psql -v ON_ERROR_STOP=1 -U postgres -q <<SQL
CREATE ROLE integrations_app_test LOGIN PASSWORD '$app_pw' NOSUPERUSER NOBYPASSRLS;
GRANT CONNECT ON DATABASE integrations_test_db TO integrations_app_test;
SQL
export BLISS_DOCKER_NET="$network"
export BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true BLISS_TEST_INTEGRATIONS_ADMIN_URL=postgres://postgres:$admin_pw@integrations-test/integrations_test_db BLISS_TEST_INTEGRATIONS_APP_URL=postgres://integrations_app_test:$app_pw@integrations-test/integrations_test_db"
tools/dev/cargo.sh test -p integrations-svc --test postgres --test oauth_flow --test lifecycle --test delivery --locked --no-fail-fast -- --ignored --test-threads=1 "$@"
