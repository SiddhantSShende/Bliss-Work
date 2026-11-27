#!/usr/bin/env bash
# Run messaging-svc's PostgreSQL integration tests (tests/meeting_pg.rs) against a THROWAWAY Postgres.
#
#   messaging-svc/tests/run-pg-tests.sh [cargo test args...]      # e.g.  -- --nocapture   or   a test-name filter
#
# Isolation (same conventions as crates/bliss-db/tests/run-db-tests.sh): its own docker network with NO route out (internal), no
# published ports, capped CPU/memory, random passwords, unique container name. It never touches the production postgres.
# Everything is removed on exit (container, its data volume, the network). The data directory is on disk, not tmpfs: every test gets
# its own COPY of a migrated template database (the cross-call sweeps would otherwise end each other's calls), roughly 30 copies, which
# overflows a small tmpfs ("No space left on device" - observed, not guessed).
#
# CARGO_RUNNER overrides how cargo is run (default tools/dev/cargo.sh, which runs it in the pinned toolchain image).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."          # rust-services/
RUN="${CARGO_RUNNER:-tools/dev/cargo.sh}"
N=msg-pg-test; NET=msg-pg-test-net
pw() { head -c 18 /dev/urandom | base64 | tr -dc 'A-Za-z0-9'; }
ADMIN_PW=$(pw); APP_PW=$(pw)
cleanup() { docker rm -fv $N >/dev/null 2>&1 || true; docker network rm $NET >/dev/null 2>&1 || true; }
trap cleanup EXIT; cleanup

echo "== build the tests (online, before the network is cut off)"
$RUN test -p messaging-svc --features pg-tests --test meeting_pg --no-run 2>&1 | tail -2

echo "== start an isolated Postgres"
docker network create --internal --label bliss.rust.pgtest=1 $NET >/dev/null
docker run -d --name $N --network $NET --label bliss.rust.pgtest=1 --memory 1g --cpus 2 --pids-limit 256 --cap-drop ALL \
  --cap-add CHOWN --cap-add SETUID --cap-add SETGID --cap-add FOWNER --cap-add DAC_OVERRIDE --security-opt no-new-privileges \
  -e POSTGRES_PASSWORD="$ADMIN_PW" postgres:17-alpine \
  -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c shared_buffers=64MB -c max_connections=200 >/dev/null
for _ in $(seq 1 180); do docker exec $N pg_isready -U postgres >/dev/null 2>&1 && break; sleep 1; done
docker exec $N pg_isready -U postgres >/dev/null
# The service role is NOT a superuser and does NOT bypass RLS - the harness refuses to run otherwise.
docker exec -i $N psql -v ON_ERROR_STOP=1 -U postgres -q <<SQL
CREATE ROLE messaging_user LOGIN PASSWORD '$APP_PW' NOSUPERUSER NOBYPASSRLS;
SQL

echo "== run the tests on the isolated network (offline)"
export BLISS_DOCKER_NET=$NET
export BLISS_EXTRA_ENV="CARGO_NET_OFFLINE=true MSG_PG_HOST=$N MSG_PG_ADMIN_PW=$ADMIN_PW MSG_PG_APP_PW=$APP_PW MSG_PG_MIGRATIONS=/services/messaging-svc/migrations"
$RUN test -p messaging-svc --features pg-tests --test meeting_pg "$@"
