#!/usr/bin/env bash
set -Eeuo pipefail
ID=bw-pgl-$$; NET=$ID-net; C=$ID-pg
trap 'docker rm -f -v $C >/dev/null 2>&1; docker network rm $NET >/dev/null 2>&1' EXIT
docker network create --internal $NET >/dev/null
docker run -d --name $C --network $NET --tmpfs /var/lib/postgresql/data:rw,size=512m -e POSTGRES_PASSWORD=x postgres:17-alpine -c shared_preload_libraries=pg_stat_statements -c fsync=off >/dev/null
for i in $(seq 1 60); do docker exec $C pg_isready -U postgres >/dev/null 2>&1 && [ "$(docker logs $C 2>&1 | grep -c 'ready to accept')" -ge 2 ] && break; sleep 1; done
q() { docker exec -i $C psql -U postgres -v ON_ERROR_STOP=1 -Atq "$@"; }
q -c "create extension pg_stat_statements"
for mode in on off; do
  q -c "alter system set pg_stat_statements.track_utility = $mode" -c "select pg_reload_conf()" >/dev/null; sleep 2
  q -c "select pg_stat_statements_reset()" >/dev/null
  q -c "create role leak_$mode login password 'PlainTextPw-$mode-111'"
  q -c "alter role leak_$mode password 'AnotherPw-$mode-222'"
  echo "--- track_utility=$mode (effective: $(q -c 'show pg_stat_statements.track_utility')): stored statements containing 'role':"
  q -c "select left(query,90) from pg_stat_statements where query ~* '^(create|alter) role'"
done
