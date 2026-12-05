#!/usr/bin/env bash
# PROPOSED (not run against production). One verified, encrypted logical backup of billingdb (+ cluster globals) taken BEFORE migration 0012.
# Same on-disk format as scripts/backup-db.sh (plain SQL through openssl AES-256-CBC + PBKDF2) so scripts/restore-db.sh can restore it,
# but: one database only, the passphrase comes from a FILE (never an env var or argv), and there is NO deletion or retention logic at all.
#
#   PG_EXEC="docker exec -i task-board-prod-postgres-1" PG_USER=<cluster superuser> DB=billingdb \
#   BACKUP_DIR=/home/blisswork/backups/billingdb-pre-0012 PASS_FILE=<0400 file holding the passphrase> billing-backup.sh
# A pg_dump runs in ONE repeatable-read snapshot, so the dump is internally consistent without stopping the service.
set -Eeuo pipefail
umask 077
: "${PG_USER:?}" "${BACKUP_DIR:?}" "${PASS_FILE:?}"
DB="${DB:-billingdb}"; PG_EXEC="${PG_EXEC:-docker exec -i task-board-prod-postgres-1}"; read -r -a PGX <<<"$PG_EXEC"
MIN_BYTES="${MIN_BYTES:-2048}"; HEADROOM_KB="${HEADROOM_KB:-1048576}"; SIZE_FACTOR="${SIZE_FACTOR:-4}"
[[ "$DB" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || { echo "unsupported database name" >&2; exit 2; }
case "$BACKUP_DIR" in /*) ;; *) echo "BACKUP_DIR must be absolute" >&2; exit 2 ;; esac
case "$BACKUP_DIR" in */projects/Bliss-Work*) echo "refusing: BACKUP_DIR must be outside the repository" >&2; exit 2 ;; esac
[ -f "$PASS_FILE" ] && [ -s "$PASS_FILE" ] || { echo "PASS_FILE missing or empty" >&2; exit 2; }
perm="$(stat -c '%a' "$PASS_FILE")"; case "$perm" in 400|600) ;; *) echo "PASS_FILE must be mode 400 or 600 (is $perm)" >&2; exit 2 ;; esac
[ "$(wc -c < "$PASS_FILE")" -ge 24 ] || { echo "PASS_FILE passphrase is too short (need >= 24 bytes)" >&2; exit 2; }
mkdir -p "$BACKUP_DIR"; chmod 700 "$BACKUP_DIR"
TS="$(date -u +%Y%m%dT%H%M%SZ)"; BASE="$BACKUP_DIR/${DB}-${TS}"
[ ! -e "$BASE.sql.enc" ] || { echo "refusing to overwrite $BASE.sql.enc" >&2; exit 2; }

# 1. disk space: free >= SIZE_FACTOR x database size + headroom (database size read from the server; one SELECT)
dbsize_kb=$(( $("${PGX[@]}" psql -X -At -U "$PG_USER" -d "$DB" -c "SELECT pg_database_size(current_database())/1024") ))
avail_kb=$(df --output=avail -k "$BACKUP_DIR" | tail -1 | tr -d ' ')
need_kb=$(( dbsize_kb * SIZE_FACTOR + HEADROOM_KB ))
echo "db size ${dbsize_kb} kB, free ${avail_kb} kB, required ${need_kb} kB"
[ "$avail_kb" -ge "$need_kb" ] || { echo "refusing: not enough free space" >&2; exit 3; }

# 2. baseline taken immediately before the dump (counts only; no identifiers)
"${PGX[@]}" psql -X -At -F'|' -U "$PG_USER" -d "$DB" -c "SELECT 'ledger_rows', count(*) FROM public.schema_migrations" \
  -c "SELECT 'ledger_last', max(filename) FROM public.schema_migrations" \
  -c "SELECT 'donations:'||payment_provider||':'||status, count(*) FROM public.support_donations GROUP BY 1 ORDER BY 1" \
  -c "SELECT 'tables', count(*) FROM information_schema.tables WHERE table_schema='public'" > "$BASE.baseline.txt"

# 3. dump -> encrypt to .part, verify, then rename (an interrupted run never leaves something that looks usable)
enc(){ openssl enc -aes-256-cbc -pbkdf2 -salt -pass "file:$PASS_FILE"; }
dec(){ openssl enc -d -aes-256-cbc -pbkdf2 -pass "file:$PASS_FILE" "$@"; }
verify(){ local f="$1" want="$2" size head; size=$(wc -c < "$f")
  [ "$size" -ge "$3" ] || { echo "FAILED: $f is only $size bytes" >&2; return 1; }
  head=$( { dec -in "$f" 2>/dev/null || true; } | head -c 4096 || true )
  printf '%s' "$head" | grep -q "$want" || { echo "FAILED: $f does not decrypt to the expected PostgreSQL dump" >&2; return 1; }; }
"${PGX[@]}" pg_dump -U "$PG_USER" -d "$DB" | enc > "$BASE.sql.enc.part" || { rm -f "$BASE.sql.enc.part"; echo "FAILED: pg_dump/openssl" >&2; exit 4; }
verify "$BASE.sql.enc.part" "PostgreSQL database dump" "$MIN_BYTES" || { rm -f "$BASE.sql.enc.part"; exit 4; }
mv "$BASE.sql.enc.part" "$BASE.sql.enc"
"${PGX[@]}" pg_dumpall -U "$PG_USER" --globals-only | enc > "$BACKUP_DIR/globals-${TS}.sql.enc.part" || { rm -f "$BACKUP_DIR/globals-${TS}.sql.enc.part"; echo "FAILED: pg_dumpall" >&2; exit 4; }
verify "$BACKUP_DIR/globals-${TS}.sql.enc.part" "PostgreSQL database cluster dump" 512 || { rm -f "$BACKUP_DIR/globals-${TS}.sql.enc.part"; exit 4; }
mv "$BACKUP_DIR/globals-${TS}.sql.enc.part" "$BACKUP_DIR/globals-${TS}.sql.enc"

# 4. manifest (sha256 of every artefact); read-only afterwards. Nothing is ever deleted by this script.
( cd "$BACKUP_DIR" && sha256sum "${DB}-${TS}.sql.enc" "globals-${TS}.sql.enc" "${DB}-${TS}.baseline.txt" > "${DB}-${TS}.manifest.sha256" )
chmod 400 "$BASE.sql.enc" "$BACKUP_DIR/globals-${TS}.sql.enc" "$BASE.baseline.txt" "$BACKUP_DIR/${DB}-${TS}.manifest.sha256"
echo "BACKUP_OK ts=$TS dir=$BACKUP_DIR"; ls -l "$BACKUP_DIR" | grep "$TS" | awk '{print $1, $5, $9}'
