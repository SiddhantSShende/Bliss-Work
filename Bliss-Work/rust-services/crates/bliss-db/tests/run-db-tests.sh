#!/usr/bin/env bash
# Run bliss-db's (and bliss-crypto's Postgres) integration tests against a THROWAWAY Postgres.
#
#   crates/bliss-db/tests/run-db-tests.sh [cargo test args...]
#
# Isolation: its own docker network with NO route out (internal), no published ports, data
# directory on tmpfs, low CPU/memory caps, random passwords, unique container name. It
# never touches the production postgres. Everything is removed on exit.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../../.."          # rust-services/
N=bliss-pg-test; NET=bliss-pg-test-net
ADMIN_PW=$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9'); APP_PW=$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9'); BYP_PW=$(head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9')
cleanup() { docker rm -f $N >/dev/null 2>&1 || true; docker network rm $NET >/dev/null 2>&1 || true; }
trap cleanup EXIT; cleanup
export BLISS_RUST_CPUS="${BLISS_RUST_CPUS:-4}" BLISS_RUST_MEM="${BLISS_RUST_MEM:-6g}"

echo "== build the tests (online, before the network is cut off)"
CARGO_BUILD_JOBS=3 BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3" tools/dev/cargo.sh test -p bliss-db --features pg-tests --no-run 2>&1 | tail -1
BLISS_EXTRA_ENV="CARGO_BUILD_JOBS=3" tools/dev/cargo.sh test -p bliss-crypto --features pg-tests --no-run 2>&1 | tail -1 || true

echo "== start an isolated Postgres"
docker network create --internal --label bliss.rust.pgtest=1 $NET >/dev/null
docker run -d --name $N --network $NET --label bliss.rust.pgtest=1 --memory 768m --cpus 2 --pids-limit 256 --cap-drop ALL \
  --cap-add CHOWN --cap-add SETUID --cap-add SETGID --cap-add FOWNER --cap-add DAC_OVERRIDE --security-opt no-new-privileges \
  --tmpfs /var/lib/postgresql/data:size=512m -e POSTGRES_PASSWORD="$ADMIN_PW" postgres:17-alpine \
  -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c shared_buffers=64MB -c max_connections=120 >/dev/null
for _ in $(seq 1 60); do docker exec $N pg_isready -U postgres >/dev/null 2>&1 && break; sleep 1; done
docker exec $N pg_isready -U postgres >/dev/null
# Roles: the service role is NOT a superuser and does NOT bypass RLS; one role does bypass (to prove it is refused).
docker exec -i $N psql -v ON_ERROR_STOP=1 -U postgres -q <<SQL
CREATE ROLE bliss_app    LOGIN PASSWORD '$APP_PW' NOSUPERUSER NOBYPASSRLS CREATEDB;
CREATE ROLE bliss_bypass LOGIN PASSWORD '$BYP_PW' NOSUPERUSER BYPASSRLS;
SQL

echo "== run the tests on the isolated network (offline)"
export BLISS_DOCKER_NET=$NET
export BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true BLISS_TEST_PG_HOST=$N BLISS_TEST_ADMIN_PW=$ADMIN_PW BLISS_TEST_APP_PW=$APP_PW BLISS_TEST_BYPASS_PW=$BYP_PW"
# Arguments narrow the run to bliss-db (e.g. `--test rls`); with none, both crates run.
if [ $# -gt 0 ]; then
  tools/dev/cargo.sh test -p bliss-db --features pg-tests "$@"
else
  tools/dev/cargo.sh test -p bliss-db --features pg-tests
  tools/dev/cargo.sh test -p bliss-crypto --features pg-tests
fi
