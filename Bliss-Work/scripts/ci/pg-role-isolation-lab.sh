#!/usr/bin/env bash
# Database-per-service role isolation, proven against the REAL init scripts in a disposable Postgres 17 (no network, nothing persists,
# no production anything):  bash scripts/ci/pg-role-isolation-lab.sh
#   1. runs infra/postgres/init/*.{sql,sh} exactly as the image entrypoint does on a first boot (dev-fallback passwords)
#   2. asserts every application role is NOSUPERUSER + NOBYPASSRLS (so RLS applies to it)
#   3. asserts the 9x9 CONNECT matrix: each role reaches ONLY its own database (so e.g. auth_user can never read messagingdb call tables)
#   4. asserts PUBLIC has no CONNECT on any service database
set -uo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
N="bwlab-roles-$$"; pass=0; fail=0
cleanup() { docker rm -f "$N" >/dev/null 2>&1 || true; }; trap cleanup EXIT
docker run -d --rm --name "$N" --network none --tmpfs /var/lib/postgresql/data:rw,size=256m \
  -v "$REPO/infra/postgres/init:/docker-entrypoint-initdb.d:ro" -e POSTGRES_USER=taskboard -e POSTGRES_PASSWORD=labadmin postgres:17-alpine -c fsync=off >/dev/null
for i in $(seq 1 90); do docker exec "$N" pg_isready -U taskboard >/dev/null 2>&1 && [ "$(docker logs "$N" 2>&1 | grep -c 'ready to accept connections')" -ge 2 ] && break; sleep 1; done
ok() { if [ "$2" = "$3" ]; then echo "PASS - $1"; pass=$((pass+1)); else echo "FAIL - $1 (got '$2', want '$3')"; fail=$((fail+1)); fi; }
adm() { docker exec -e PGPASSWORD=labadmin "$N" psql -h 127.0.0.1 -U taskboard -d postgres -qAt -v ON_ERROR_STOP=1 -c "$1"; }
ROLES="auth task messaging notification email integrations telemetry sticky billing"
DBS="authdb taskdb messagingdb notificationdb emaildb integrationsdb telemetrydb stickydb billingdb"
echo "== 2. role attributes"
for r in $ROLES; do ok "${r}_user is NOSUPERUSER NOBYPASSRLS NOCREATEROLE" "$(adm "select concat(rolsuper::int, rolbypassrls::int, rolcreaterole::int) from pg_roles where rolname='${r}_user'")" "000"; done
ok "the admin role 'taskboard' is the only superuser/bypass role (it must never be an application DSN)" "$(adm "select string_agg(rolname,',' order by rolname) from pg_roles where (rolsuper or rolbypassrls) and rolname !~ '^pg_'")" "taskboard"
echo "== 3. CONNECT matrix (row=role, column=database)"
for r in $ROLES; do
  for d in $DBS; do
    want=0; [ "${r}db" = "$d" ] && want=1
    got=$(docker exec -e PGPASSWORD="${r}_dev_pw" "$N" psql -h 127.0.0.1 -U "${r}_user" -d "$d" -qAt -c "select 1" 2>/dev/null | grep -c '^1$')
    ok "${r}_user -> $d $( [ $want = 1 ] && echo '(own: allowed)' || echo '(foreign: refused)')" "$got" "$want"
  done
done
echo "== 4. PUBLIC has no CONNECT on any service database"
for d in $DBS; do ok "PUBLIC cannot connect to $d" "$(adm "select has_database_privilege('public','$d','CONNECT')" )" "f"; done
echo "pass=$pass fail=$fail"; [ "$fail" = 0 ]
