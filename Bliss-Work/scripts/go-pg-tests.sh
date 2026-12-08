#!/usr/bin/env bash
# Run a Go service's real-PostgreSQL tests against a throwaway Postgres 17 on a Docker `--internal` network (no egress to the
# test DB's side; Go modules are fetched by the golang image first, online, then tests run).
#
#   scripts/go-pg-tests.sh messaging-svc [package-pattern] [go test flags...]     e.g.  messaging-svc ./internal/store/ -run 'Drain|Outbox'
#   scripts/go-pg-tests.sh notification-svc [package-pattern] [go test flags...]
#
# [package-pattern] is ONE argument; several patterns may be given as a single quoted, space-separated string
# (e.g. 'messaging-svc "./internal/extmail/... ./internal/api"'). Everything after it is a `go test` flag.
#
# Every database variable a service's tests read is exported, each pointing at its OWN database (a package's test binary
# migrates the schema, and two migrators on one database collide). A variable that is NOT exported makes its tests
# t.Skip silently, so a green run would not mean they ran: messaging-svc reads MESSAGING_TEST_DATABASE_URL (store, ...),
# MESSAGING_MW_TEST_DATABASE_URL (middleware) and MESSAGING_API_TEST_DATABASE_URL (the ~80 HTTP/DB tests in internal/api).
# Tests that need other infrastructure (ClamAV, S3, Kafka, LiveKit) still skip; those skips are not passes.
#
# The database role is a plain NOSUPERUSER NOBYPASSRLS owner (the tests refuse a role that would skip RLS). Cleans up after itself.
set -euo pipefail
svc="${1:?service (messaging-svc|notification-svc)}"; shift || true
pkgs="${1:-./...}"; shift || true
flags=""; [ $# -eq 0 ] || flags="$(printf '%q ' "$@")"   # remaining args are go test flags, e.g. -run 'Drain|Outbox' (none => nothing: an empty '' arg is a bogus "." package)
# GOPG_ROOT=<dir containing services/ and packages/shared/> runs the same tests against another tree (e.g. a `git archive HEAD` export, for baselines).
repo="${GOPG_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
avail=$(awk '/MemAvailable/ {print int($2/1048576)}' /proc/meminfo); [ "${BLISS_NO_MEMGUARD:-}" = 1 ] || [ "$avail" -ge 6 ] || { echo "memguard: ${avail} GiB" >&2; exit 75; }
id=$$; net="gopg-net-$id"; pgc="gopg-pg-$id"
cleanup() { docker rm -f -v "$pgc" >/dev/null 2>&1 || true; docker network rm "$net" >/dev/null 2>&1 || true; }
trap cleanup EXIT
docker network create --internal "$net" >/dev/null
docker run -d --name "$pgc" --network "$net" -e POSTGRES_PASSWORD=admin -e POSTGRES_DB=postgres postgres:17-alpine -c fsync=off -c max_connections=200 >/dev/null
# The postgres image runs a temporary init server (unix socket only) and then RESTARTS; pg_isready can succeed against the
# init server a moment before it is replaced, so wait for the second "ready to accept connections" line instead.
for _ in $(seq 1 90); do
  [ "$(docker logs "$pgc" 2>&1 | grep -c 'database system is ready to accept connections')" -ge 2 ] && docker exec "$pgc" pg_isready -U postgres >/dev/null 2>&1 && break
  sleep 1
done
case "$svc" in
  messaging-svc)    role=messaging_user;    envvars=(MESSAGING_TEST_DATABASE_URL:testdb MESSAGING_MW_TEST_DATABASE_URL:mwtestdb MESSAGING_API_TEST_DATABASE_URL:apitestdb) ;;
  notification-svc) role=notification_user; envvars=(NOTIFICATION_TEST_DATABASE_URL:testdb) ;;
  *) echo "unknown service" >&2; exit 2 ;;
esac
docker exec -i "$pgc" psql -v ON_ERROR_STOP=1 -U postgres -q <<SQL
CREATE ROLE $role LOGIN PASSWORD 'pw' NOSUPERUSER NOBYPASSRLS CREATEDB;
CREATE DATABASE testdb OWNER $role;
SQL
# 1) modules are downloaded ONLINE into a named cache volume; 2) tests run on the internal network with that cache, offline.
# Every package gets a FRESH database: packages apply their own migrations and must not see each other's schema.
docker volume create gopg-modcache >/dev/null; docker volume create gopg-buildcache >/dev/null
# packages/shared is mounted where a test's ../../../../packages/shared/fixtures lookup lands inside the copied /w tree (i.e. /packages/shared).
common=(-v "$repo/services:/src:ro" -v "$repo/packages/shared:/packages/shared:ro" -v gopg-modcache:/gm -v gopg-buildcache:/gc -w /tmp -e GOCACHE=/gc -e GOMODCACHE=/gm)
docker run --rm "${common[@]}" golang:1.26-alpine sh -ec "cp -r /src /w && cd /w/$svc && go mod download" >/dev/null
list=$(docker run --rm "${common[@]}" -e GOFLAGS=-mod=mod golang:1.26-alpine sh -ec "cp -r /src /w && cd /w/$svc && go list $pkgs")
rc=0
for pkg in $list; do
  rel=${pkg#*/$svc}; rel=./${rel#/}
  envargs=()
  for ev in "${envvars[@]}"; do
    name=${ev%%:*}; db=${ev##*:}
    docker exec "$pgc" psql -U postgres -q -c "DROP DATABASE IF EXISTS $db" -c "CREATE DATABASE $db OWNER $role" >/dev/null
    envargs+=(-e "$name=postgres://$role:pw@$pgc:5432/$db?sslmode=disable")
  done
  docker run --rm --network "$net" "${common[@]}" -e GOFLAGS=-mod=mod -e GOPROXY=off \
    "${envargs[@]}" golang:1.26-alpine sh -ec "
      cp -r /src /w && cd /w/$svc && go test -count=1 -p 1 $rel $flags 2>&1" || rc=1
done
exit $rc
