#!/usr/bin/env bash
# Proves billing-backup.sh + billing-restore-verify.sh on a DISPOSABLE source cluster (never production). Passphrases here are throwaway test values.
set -Eeuo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"; REPO="${REPO:-/home/blisswork/projects/bliss-donation-candidate/Bliss-Work}"
IMG="${TEST_IMAGE:-bw-billing-test:scratch}"; SCR="${SCRATCH:?set SCRATCH to a scratch directory outside the repository}"
avail=$(awk '/MemAvailable/ {print $2}' /proc/meminfo); [ "$avail" -ge 10485760 ] || { echo "low memory; refusing" >&2; exit 75; }
ID="bw-bak-selftest-$$"; NET="$ID-net"; SRC="$ID-src"; W="$SCR/bak-$$"; mkdir -p "$W"; chmod 700 "$W"
cleanup(){ docker rm -f "$SRC" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }; trap cleanup EXIT INT TERM
docker network create --internal "$NET" >/dev/null
docker run -d --name "$SRC" --network "$NET" --memory 512m --cpus 1 --tmpfs /var/lib/postgresql/data:rw,size=512m -e POSTGRES_PASSWORD=sandbox-su postgres:17-alpine -c fsync=off >/dev/null
for i in $(seq 1 60); do [ "$(docker logs "$SRC" 2>&1 | grep -c 'ready to accept connections')" -ge 2 ] && docker exec "$SRC" pg_isready -U postgres >/dev/null 2>&1 && break; sleep 1; done
docker exec "$SRC" psql -X -q -U postgres -c "CREATE ROLE billing_app LOGIN NOSUPERUSER PASSWORD 'sandbox-app'"
docker run --rm --network "$NET" --memory 1g --cpus 2 --read-only --tmpfs /tmp:rw,size=256m --cap-drop ALL -v "$REPO:/repo:ro" -v "$HERE:/tools:ro" -w /repo/services/billing-svc \
  -e PYTHONDONTWRITEBYTECODE=1 -e PYTHONPATH="/repo/services/billing-svc:$(for d in "$REPO"/services/shared/*/; do [ -f "$d/pyproject.toml" ] && printf '/repo/services/shared/%s:' "$(basename "$d")"; done)" \
  --entrypoint python "$IMG" /tools/seed_states.py seed "$SRC" 5432 sandbox-su sandbox-app /repo/services/billing-svc/migrations billingdb 2>&1 | grep -E "seeded|Error" || true
head -c 48 /dev/urandom | base64 -w0 > "$W/pass"; chmod 400 "$W/pass"; cp "$W/pass" "$W/pass.644"; chmod 644 "$W/pass.644"; echo short > "$W/pass.short"; chmod 400 "$W/pass.short"
head -c 48 /dev/urandom | base64 -w0 > "$W/other.pass"; chmod 400 "$W/other.pass"
OUT="$W/backups"; echo "pre-existing backup that must survive" > "$W.keep"; mkdir -p "$OUT"; cp "$W.keep" "$OUT/OLD-BACKUP-DO-NOT-DELETE"; touch -d '2020-01-01' "$OUT/OLD-BACKUP-DO-NOT-DELETE"
PASS=0; FAIL=0; t(){ if [ "$2" = "$3" ]; then echo "PASS  $1"; PASS=$((PASS+1)); else echo "FAIL  $1  [expected $3 got $2]"; FAIL=$((FAIL+1)); fi; }
bk(){ env PG_EXEC="docker exec -i $SRC" PG_USER=postgres DB=billingdb BACKUP_DIR="$OUT" PASS_FILE="${PASS_FILE:-$W/pass}" "$@" "$HERE/billing-backup.sh"; }
rv(){ env BACKUP_DIR="$OUT" TS="$1" PASS_FILE="${2:-$W/pass}" "$HERE/billing-restore-verify.sh"; }
r(){ if "$@" >/dev/null 2>&1; then echo ran; else echo refused; fi; }
t "G1 refuses a world-readable passphrase file" "$(PASS_FILE=$W/pass.644 r bk)" refused
t "G2 refuses a short passphrase" "$(PASS_FILE=$W/pass.short r bk)" refused
t "G3 refuses a backup dir inside the repository" "$(r env PG_EXEC="docker exec -i $SRC" PG_USER=postgres BACKUP_DIR=/home/blisswork/projects/Bliss-Work/x PASS_FILE=$W/pass "$HERE/billing-backup.sh")" refused
t "G4 refuses when free space is insufficient" "$(r bk HEADROOM_KB=999999999999)" refused
RES="$(bk 2>&1)"; echo "$RES" | tail -6
TS="$(echo "$RES" | sed -n 's/^BACKUP_OK ts=\([0-9TZ]*\) .*/\1/p')"; t "B1 backup completes and reports BACKUP_OK" "$([ -n "$TS" ] && echo ok)" ok
t "B2 artefacts are mode 400 and the directory 700" "$(stat -c '%a' "$OUT/billingdb-$TS.sql.enc" "$OUT/globals-$TS.sql.enc" | tr '\n' ' ')$(stat -c '%a' "$OUT")" "400 400 700"
t "B3 the pre-existing backup was NOT deleted or modified" "$(cmp -s "$W.keep" "$OUT/OLD-BACKUP-DO-NOT-DELETE" && echo intact)" intact
t "B4 baseline recorded the 2 legacy rows" "$(grep -c 'donations:razorpay:pending|2' "$OUT/billingdb-$TS.baseline.txt")" 1
t "B5 compatible with scripts/restore-db.sh format (env passphrase decrypts it)" "$(KEY="$(head -n1 "$W/pass")" bash -c 'openssl enc -d -aes-256-cbc -pbkdf2 -pass env:KEY -in "$0" 2>/dev/null | head -c 300 | grep -c "PostgreSQL database dump"' "$OUT/billingdb-$TS.sql.enc")" 1
t "B6 plaintext is not on disk (no .sql file in the backup dir)" "$(ls "$OUT" | grep -c '\.sql$' || true)" 0
rv "$TS" 2>&1 | sed 's/^/      /'; t "V1 isolated restore + comparison against the baseline" "$(rv "$TS" >/dev/null 2>&1 && echo pass || echo fail)" pass
t "V2 a wrong passphrase cannot restore" "$(rv "$TS" "$W/other.pass" >/dev/null 2>&1 && echo restored || echo failed)" failed
cp "$OUT/billingdb-$TS.sql.enc" "$W/copy.bak"; chmod 600 "$OUT/billingdb-$TS.sql.enc"; printf 'x' >> "$OUT/billingdb-$TS.sql.enc"; chmod 400 "$OUT/billingdb-$TS.sql.enc"
t "V3 a tampered backup is caught by the manifest" "$(rv "$TS" >/dev/null 2>&1 && echo passed || echo caught)" caught
chmod 600 "$OUT/billingdb-$TS.sql.enc"; cp "$W/copy.bak" "$OUT/billingdb-$TS.sql.enc"; chmod 400 "$OUT/billingdb-$TS.sql.enc"
t "V4 the genuine file verifies again" "$(rv "$TS" >/dev/null 2>&1 && echo pass || echo fail)" pass
echo "--- $PASS passed, $FAIL failed"; chmod -R u+w "$W" 2>/dev/null; rm -rf "$W" "$W.keep"; [ "$FAIL" = 0 ]
