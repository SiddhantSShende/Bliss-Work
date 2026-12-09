#!/usr/bin/env bash
# pg_stat_statements evaluation on a DISPOSABLE postgres:17-alpine (same image family as prod). Isolated net, tmpfs, CPU-bounded.
set -Eeuo pipefail
avail=$(awk '/MemAvailable/ {print $2}' /proc/meminfo); [ "$avail" -ge 10485760 ] || { echo "low memory" >&2; exit 75; }
ID=bw-pgss-$$; NET=$ID-net; OFF=$ID-off; ON=$ID-on
cleanup() { docker rm -f -v "$OFF" "$ON" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }
trap cleanup EXIT INT TERM
docker network create --internal "$NET" >/dev/null
COMMON=(-c fsync=off -c synchronous_commit=off -c full_page_writes=off -c shared_buffers=512MB -c max_connections=200 -c max_wal_size=4GB)
for n in OFF ON; do
  name=${!n}; extra=()
  [ "$n" = ON ] && extra=(-c shared_preload_libraries=pg_stat_statements -c pg_stat_statements.max=5000 -c pg_stat_statements.track=top -c pg_stat_statements.track_utility=on)
  docker run -d --name "$name" --network "$NET" --cpus 6 --tmpfs /var/lib/postgresql/data:rw,size=2g -e POSTGRES_PASSWORD=x postgres:17-alpine "${COMMON[@]}" "${extra[@]}" >/dev/null
done
for n in $OFF $ON; do for i in $(seq 1 60); do docker exec "$n" pg_isready -U postgres >/dev/null 2>&1 && [ "$(docker logs "$n" 2>&1 | grep -c 'ready to accept')" -ge 2 ] && break; sleep 1; done; done
q() { docker exec -i "$1" psql -U postgres -v ON_ERROR_STOP=1 -Atq "${@:2}"; }
echo "=== 1. availability / restart requirement"
q $OFF -c "select name, default_version from pg_available_extensions where name='pg_stat_statements'"
q $OFF -c "select name, context, setting from pg_settings where name in ('shared_preload_libraries','pg_stat_statements.max') order by 1"
q $OFF -c "create extension pg_stat_statements" 2>&1 | head -2 || true
q $ON  -c "create extension pg_stat_statements"; q $ON -c "select 'collecting on ON instance: ' || (select count(*) from pg_stat_statements) || ' statements'"
echo "=== 2. does it record secrets? (track_utility=on)"
q $ON -c "create role leak_test login password 'SuperSecret-12345'" -c "alter role leak_test password 'Another-Secret-67890'" >/dev/null
q $ON -c "select query from pg_stat_statements where query ilike '%secret%' limit 5"
echo "(rows above = literals stored in stats; empty = not stored)"
q $ON -c "alter system set pg_stat_statements.track_utility = off" -c "select pg_reload_conf()" >/dev/null; sleep 1
q $ON -c "select pg_stat_statements_reset()" >/dev/null
q $ON -c "alter role leak_test password 'Third-Secret-11111'" >/dev/null
echo "after track_utility=off (reloadable, no restart):"; q $ON -c "select count(*) from pg_stat_statements where query ilike '%secret%'"
q $ON -c "select name, context from pg_settings where name='pg_stat_statements.track_utility'"
echo "=== 3. overhead (pgbench, scale 20, 16 clients, 20 s per run, 3 alternating runs per mode)"
for n in $OFF $ON; do docker exec "$n" pgbench -i -s 20 -U postgres -q postgres >/dev/null 2>&1; done
bench() { docker exec "$1" pgbench -U postgres -c 16 -j 4 -T 20 "${@:2}" postgres 2>/dev/null | awk '/^tps/ {print $3} /latency average/ {print "lat_ms="$4}' | tr '\n' ' '; echo; }
for mode in "-S" ""; do
  label=${mode:-tpcb-like}; [ "$mode" = "-S" ] && label=select-only
  echo "--- $label"
  for r in 1 2 3; do
    echo -n "run $r  OFF: "; bench $OFF $mode
    echo -n "run $r  ON : "; bench $ON $mode
  done
done
echo "=== 4. memory of the extension"
q $ON -c "show pg_stat_statements.max" -c "select pg_size_pretty(sum(pg_column_size(s))::bigint) from pg_stat_statements s"
q $ON -c "select count(*) as tracked_after_bench from pg_stat_statements"
echo "=== 5. role needed to read others' queries"
q $ON -c "select has_function_privilege('public','pg_stat_statements(boolean)','execute')" -c "select rolname from pg_roles where rolname='pg_read_all_stats'"
