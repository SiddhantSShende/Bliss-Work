#!/usr/bin/env bash
# Self-test of preflight.sql + manual-apply-0012.sh on a DISPOSABLE Postgres (internal Docker network, no production data, no secrets).
# Usage: REPO=<candidate>/Bliss-Work migration-selftest.sh      (REPO defaults to the Phase 3 candidate worktree)
set -Eeuo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="${REPO:-/home/blisswork/projects/bliss-donation-candidate/Bliss-Work}"
IMG="${TEST_IMAGE:-bw-billing-test:scratch}"; PGI="${PG_IMAGE:-postgres:17-alpine}"
MIG="$REPO/services/billing-svc/migrations"; F12="$MIG/0012_donations_blisswork_razorpay.sql"; DOWN="$REPO/services/billing-svc/rollback/0012_donations_blisswork_razorpay_down.sql"
avail=$(awk '/MemAvailable/ {print $2}' /proc/meminfo); [ "$avail" -ge 10485760 ] || { echo "low memory ($avail kB); refusing" >&2; exit 75; }
ID="bw-mig-selftest-$$"; NET="$ID-net"; PG="$ID-pg"; SUPW=sandbox-su; APPW=sandbox-app
cleanup(){ docker rm -f "$PG" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; }; trap cleanup EXIT INT TERM
docker network create --internal "$NET" >/dev/null
docker run -d --name "$PG" --network "$NET" --memory 512m --cpus 1 --tmpfs /var/lib/postgresql/data:rw,size=512m -e POSTGRES_PASSWORD=$SUPW \
  "$PGI" -c fsync=off -c max_connections=60 >/dev/null
for i in $(seq 1 60); do [ "$(docker logs "$PG" 2>&1 | grep -c 'ready to accept connections')" -ge 2 ] && docker exec "$PG" pg_isready -U postgres >/dev/null 2>&1 && break; sleep 1; done
docker exec "$PG" psql -X -q -U postgres -c "CREATE ROLE billing_app LOGIN NOSUPERUSER PASSWORD '$APPW'"
EXP12="$(python3 -I -c 'import hashlib,sys;from pathlib import Path;print(hashlib.sha256(Path(sys.argv[1]).read_text(encoding="utf-8").encode("utf-8")).hexdigest())' "$F12")"
EXP11="$(python3 -I -c 'import hashlib,sys;from pathlib import Path;print(hashlib.sha256(Path(sys.argv[1]).read_text(encoding="utf-8").encode("utf-8")).hexdigest())' "$MIG/0011_donations_via_aeiv.sql")"
PYRUN=(docker run --rm --network "$NET" --memory 1g --cpus 2 --read-only --tmpfs /tmp:rw,size=256m --cap-drop ALL -v "$REPO:/repo:ro" -v "$HERE:/tools:ro" -w /repo/services/billing-svc
  -e PYTHONDONTWRITEBYTECODE=1 -e PYTHONPATH="/repo/services/billing-svc:$(for d in "$REPO"/services/shared/*/; do [ -f "$d/pyproject.toml" ] && printf '/repo/services/shared/%s:' "$(basename "$d")"; done)" --entrypoint python "$IMG")
DBS=(s_none s_rehearse s_apply s_partial s_ledger s_mismatch s_nolegder s_0013 s_rollback s_ro)
"${PYRUN[@]}" /tools/seed_states.py seed "$PG" 5432 $SUPW $APPW /repo/services/billing-svc/migrations "${DBS[@]}" | tr '\n' ' '; echo
psq(){ docker exec -i "$PG" psql -X -q -U postgres -d "$1" "${@:2}"; }
state(){ psq "$1" -At -F'|' -v ON_ERROR_STOP=1 -v expected_checksum="$EXP12" -v expected_checksum_0011="$EXP11" < "$HERE/preflight.sql" 2>&1; }
statename(){ state "$1" | grep -E '^(NOT_APPLIED|APPLIED_COMPLETE|APPLIED_DIFFERENT_CHECKSUM|LEDGER_WITHOUT_ALL_OBJECTS|COMPLETE_BUT_NOT_IN_LEDGER|PARTIAL_OUTSIDE_RUNNER)\|' | cut -d'|' -f1; }
manual(){ env PSQL_PREFIX="docker exec -i $PG psql -X -q -U postgres -d $1" DB="$1" BILLING_ROLE=billing_app MIGRATION_FILE="$F12" EXPECTED_SHA256="$EXP12" "${@:2}" "$HERE/manual-apply-0012.sh"; }
PASS=0; FAIL=0; t(){ if [ "$2" = "$3" ]; then echo "PASS  $1  (= $3)"; PASS=$((PASS+1)); else echo "FAIL  $1  expected [$3] got [$2]"; FAIL=$((FAIL+1)); fi; }

t "S1 0011-state database is classified NOT_APPLIED" "$(statename s_none)" NOT_APPLIED
t "S1b ledger 0011 checksum equals the repo file" "$(state s_none | grep -xF '0011_donations_via_aeiv.sql|t')" "0011_donations_via_aeiv.sql|t"
t "S1c baseline counts show the 2 legacy pending rows" "$(state s_none | grep -E '^razorpay\|pending\|' )" "razorpay|pending|2"
# read-only proof: a write appended inside the same transaction must fail
RO="$( (sed '/^ROLLBACK;/d' "$HERE/preflight.sql"; echo "INSERT INTO public.schema_migrations VALUES ('x','y');") | psq s_ro -At -v expected_checksum=$EXP12 -v expected_checksum_0011=$EXP11 2>&1 | grep -c 'read-only transaction' || true)"
t "S2 preflight transaction is READ ONLY (a write inside it is refused)" "$([ "$RO" -ge 1 ] && echo refused || echo allowed)" refused
manual s_rehearse MODE=rehearse >/dev/null
t "S3 rehearsal (ROLLBACK) leaves the database exactly NOT_APPLIED" "$(statename s_rehearse)" NOT_APPLIED
manual s_apply MODE=apply CONFIRM=APPLY_0012 >/dev/null
t "S4 manual apply -> APPLIED_COMPLETE (checksum matches)" "$(statename s_apply)" APPLIED_COMPLETE
t "S4b all donation tables owned by the billing role" "$(psq s_apply -At -c "SELECT string_agg(DISTINCT pg_get_userbyid(relowner), ',') FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND relkind='r' AND relname LIKE 'support_donation%'")" billing_app
t "S4c the billing role can ALTER a table 0012 created" "$(psq s_apply -At -c "SET ROLE billing_app; ALTER TABLE support_donation_refunds ADD COLUMN _probe int; ALTER TABLE support_donation_refunds DROP COLUMN _probe; SELECT 'ok'" 2>&1 | tail -1)" ok
t "S4d legacy rows untouched" "$(psq s_apply -At -c "SELECT count(*) FROM support_donations WHERE payment_provider='razorpay' AND status='pending'")" 2
OUT="$("${PYRUN[@]}" /tools/seed_states.py runner "$PG" 5432 $APPW /repo/services/billing-svc/migrations s_apply 2>&1 | grep -E 'migrations_complete|running_migration|Traceback' | tr '\n' ' ')"
t "S5 the real runner (new image) finds 0012 applied and runs nothing" "$(echo "$OUT" | grep -o 'applied=[0-9]*' | head -1)" "applied=0"
t "S5b ...and the state is still APPLIED_COMPLETE" "$(statename s_apply)" APPLIED_COMPLETE
if manual s_apply MODE=apply CONFIRM=APPLY_0012 >/dev/null 2>&1; then r=applied-again; else r=refused; fi
t "S6 a second manual apply is refused" "$r" refused
if manual s_none MODE=apply >/dev/null 2>&1; then r=ran; else r=refused; fi
t "S7 MODE=apply without CONFIRM is refused" "$r" refused
if env PSQL_PREFIX="docker exec -i $PG psql -X -q -U postgres -d s_none" DB=s_none BILLING_ROLE=billing_app MIGRATION_FILE="$F12" EXPECTED_SHA256=0000 "$HERE/manual-apply-0012.sh" >/dev/null 2>&1; then r=ran; else r=refused; fi
t "S8 a wrong approved checksum is refused" "$r" refused
# non-clean states
python3 -I - "$F12" > /tmp/part.sql <<'PY'
import sys; s=open(sys.argv[1]).read(); print(s.split("-- 2. Provider facts")[0])
PY
psq s_partial -v ON_ERROR_STOP=1 < /tmp/part.sql >/dev/null 2>&1 || true
t "S9 half-applied (outside the runner) -> PARTIAL_OUTSIDE_RUNNER" "$(statename s_partial)" PARTIAL_OUTSIDE_RUNNER
psq s_ledger -c "INSERT INTO schema_migrations(filename, checksum) VALUES ('0012_donations_blisswork_razorpay.sql','$EXP12')" >/dev/null
t "S10 ledger row but no objects -> LEDGER_WITHOUT_ALL_OBJECTS" "$(statename s_ledger)" LEDGER_WITHOUT_ALL_OBJECTS
psq s_mismatch -v ON_ERROR_STOP=1 < "$F12" >/dev/null; psq s_mismatch -c "INSERT INTO schema_migrations(filename, checksum) VALUES ('0012_donations_blisswork_razorpay.sql','deadbeef')" >/dev/null
t "S11 objects present, ledger checksum differs -> APPLIED_DIFFERENT_CHECKSUM" "$(statename s_mismatch)" APPLIED_DIFFERENT_CHECKSUM
psq s_nolegder -v ON_ERROR_STOP=1 < "$F12" >/dev/null
t "S12 objects present, no ledger row -> COMPLETE_BUT_NOT_IN_LEDGER" "$(statename s_nolegder)" COMPLETE_BUT_NOT_IN_LEDGER
psq s_0013 -c "INSERT INTO schema_migrations(filename, checksum) VALUES ('0013_outbox_publish_leases.sql','x')" >/dev/null
t "S13 a 0013 ledger row is reported (rows|has_0012|after_0012|has_0013)" "$(state s_0013 | grep -E '^[0-9]+\|[tf]\|[tf]\|[tf]$')" "12|f|t|t"
manual s_rollback MODE=apply CONFIRM=APPLY_0012 >/dev/null
psq s_rollback -v ON_ERROR_STOP=1 < "$DOWN" >/dev/null; psq s_rollback -c "DELETE FROM schema_migrations WHERE filename='0012_donations_blisswork_razorpay.sql'" >/dev/null
t "S14 rollback script + ledger delete -> back to NOT_APPLIED" "$(statename s_rollback)" NOT_APPLIED
t "S14b legacy rows still intact after rollback" "$(psq s_rollback -At -c "SELECT count(*) FROM support_donations WHERE payment_provider='razorpay'")" 2
echo "--- $PASS passed, $FAIL failed"; [ "$FAIL" = 0 ]
