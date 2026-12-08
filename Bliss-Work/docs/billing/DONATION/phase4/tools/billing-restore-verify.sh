#!/usr/bin/env bash
# PROPOSED. Proves a billing backup is restorable by restoring it into a DISPOSABLE Postgres (internal Docker network, tmpfs data, destroyed on exit)
# and comparing the result with the baseline recorded at backup time. Never touches the production cluster.
#   BACKUP_DIR=... TS=<timestamp of the backup> PASS_FILE=... [PG_IMAGE=postgres:17-alpine] billing-restore-verify.sh
set -Eeuo pipefail
umask 077
: "${BACKUP_DIR:?}" "${TS:?}" "${PASS_FILE:?}"; DB="${DB:-billingdb}"; PGI="${PG_IMAGE:-postgres:17-alpine}"
F="$BACKUP_DIR/${DB}-${TS}.sql.enc"; G="$BACKUP_DIR/globals-${TS}.sql.enc"; B="$BACKUP_DIR/${DB}-${TS}.baseline.txt"; M="$BACKUP_DIR/${DB}-${TS}.manifest.sha256"
avail=$(awk '/MemAvailable/ {print $2}' /proc/meminfo); [ "$avail" -ge 8388608 ] || { echo "low memory ($avail kB); refusing" >&2; exit 75; }
( cd "$BACKUP_DIR" && sha256sum -c "$(basename "$M")" >/dev/null ) || { echo "FAIL manifest checksum mismatch" >&2; exit 1; }; echo "PASS manifest checksums match"
ID="bw-restore-verify-$$"; NET="$ID-net"; PG="$ID-pg"
cleanup(){ docker rm -f "$PG" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }; trap cleanup EXIT INT TERM
docker network create --internal "$NET" >/dev/null
docker run -d --name "$PG" --network "$NET" --memory 512m --cpus 1 --tmpfs /var/lib/postgresql/data:rw,size=1g -e POSTGRES_PASSWORD=verify-only "$PGI" -c fsync=off >/dev/null
for i in $(seq 1 60); do [ "$(docker logs "$PG" 2>&1 | grep -c 'ready to accept connections')" -ge 2 ] && docker exec "$PG" pg_isready -U postgres >/dev/null 2>&1 && break; sleep 1; done
dec(){ openssl enc -d -aes-256-cbc -pbkdf2 -pass "file:$PASS_FILE" -in "$1"; }
# globals first: the dump references the application role. A role that already exists in a fresh cluster (postgres) is skipped harmlessly.
dec "$G" | docker exec -i "$PG" psql -X -q -U postgres -d postgres >/dev/null 2>&1 || true
docker exec "$PG" psql -X -q -U postgres -d postgres -c "CREATE DATABASE \"$DB\"" 
dec "$F" | docker exec -i "$PG" psql -X -q -U postgres -d "$DB" -v ON_ERROR_STOP=1 --single-transaction >/dev/null || { echo "FAIL restore did not complete"; exit 1; }
echo "PASS dump restored in a single transaction"
Q(){ docker exec -i "$PG" psql -X -At -F'|' -U postgres -d "$DB" "$@"; }
Q -c "SELECT 'ledger_rows', count(*) FROM public.schema_migrations" -c "SELECT 'ledger_last', max(filename) FROM public.schema_migrations" \
  -c "SELECT 'donations:'||payment_provider||':'||status, count(*) FROM public.support_donations GROUP BY 1 ORDER BY 1" \
  -c "SELECT 'tables', count(*) FROM information_schema.tables WHERE table_schema='public'" > /tmp/restored.$$.txt
if diff -u "$B" /tmp/restored.$$.txt >/dev/null; then echo "PASS restored counts equal the baseline taken at backup time"; rc=0; else echo "FAIL restored data differs from the baseline:"; diff -u "$B" /tmp/restored.$$.txt || true; rc=1; fi
rm -f /tmp/restored.$$.txt; exit $rc
