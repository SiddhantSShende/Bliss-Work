#!/usr/bin/env bash
# PROPOSED (not run against production). Applies migration 0012 BY HAND so that "apply the migration" and "deploy the image" can be
# approved separately. It reproduces exactly what billing-svc's runner (app/db.py run_migrations) does for one file:
#   one transaction; the same advisory lock key; the file executed as the BILLING ROLE (so the new tables are owned by the role that runs
#   the service); then the schema_migrations row with sha256(file text). The new image then finds it applied and does nothing.
#
# Usage (all values supplied by the operator; nothing is read from or written to any env file; no secret is needed):
#   PG_CONTAINER=task-board-prod-postgres-1 DB=billingdb BILLING_ROLE=<role from BILLING_DATABASE_URL> \
#   MIGRATION_FILE=<candidate>/services/billing-svc/migrations/0012_donations_blisswork_razorpay.sql \
#   EXPECTED_SHA256=3b06bdab94ea7d3abcede496f9bd58b5aa05c39f189af7eeb1d4b13a27289934 \
#   MODE=rehearse|apply   manual-apply-0012.sh
# MODE=rehearse (default) runs everything and ends with ROLLBACK (still takes the DDL locks: it is NOT read-only).
# MODE=apply commits and requires CONFIRM=APPLY_0012.   PSQL_PREFIX may override how psql is reached (default: docker exec -i).
set -Eeuo pipefail
: "${DB:?}" "${BILLING_ROLE:?}" "${MIGRATION_FILE:?}" "${EXPECTED_SHA256:?}"
MODE="${MODE:-rehearse}"; NAME=0012_donations_blisswork_razorpay.sql
[ "$(basename "$MIGRATION_FILE")" = "$NAME" ] || { echo "refusing: file is not $NAME" >&2; exit 2; }
[[ "$BILLING_ROLE" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || { echo "refusing: unsupported role name" >&2; exit 2; }
[[ "$DB" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || { echo "refusing: unsupported database name" >&2; exit 2; }
ACTUAL="$(python3 -I -c 'import hashlib,sys;from pathlib import Path;print(hashlib.sha256(Path(sys.argv[1]).read_text(encoding="utf-8").encode("utf-8")).hexdigest())' "$MIGRATION_FILE")"
[ "$ACTUAL" = "$EXPECTED_SHA256" ] || { echo "refusing: file checksum $ACTUAL differs from the approved $EXPECTED_SHA256" >&2; exit 2; }
case "$MODE" in rehearse) END=ROLLBACK ;; apply) [ "${CONFIRM:-}" = "APPLY_0012" ] || { echo "refusing: MODE=apply needs CONFIRM=APPLY_0012" >&2; exit 2; }; END=COMMIT ;; *) echo "MODE must be rehearse|apply" >&2; exit 2 ;; esac
if [ -n "${PSQL_PREFIX:-}" ]; then read -r -a PSQL <<<"$PSQL_PREFIX"; else PSQL=(docker exec -i "${PG_CONTAINER:?}" psql -X -q -U "${PG_SUPERUSER:-postgres}" -d "$DB"); fi
{
  cat <<SQL
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL lock_timeout = '10s';
SET LOCAL statement_timeout = '60s';
SELECT pg_advisory_xact_lock(hashtext('billing-svc:migrations')::bigint);
SET LOCAL ROLE "$BILLING_ROLE";
DO \$\$ BEGIN
  IF EXISTS (SELECT 1 FROM public.schema_migrations WHERE filename = '$NAME') THEN RAISE EXCEPTION 'refusing: 0012 is already in the ledger'; END IF;
  IF EXISTS (SELECT 1 FROM public.schema_migrations WHERE filename LIKE '0013%') THEN RAISE EXCEPTION 'refusing: a 0013 migration is in the ledger'; END IF;
  IF to_regclass('public.support_donation_refunds') IS NOT NULL THEN RAISE EXCEPTION 'refusing: 0012 objects already exist'; END IF;
END \$\$;
SQL
  cat "$MIGRATION_FILE"
  cat <<SQL
INSERT INTO public.schema_migrations (filename, checksum) VALUES ('$NAME', '$ACTUAL');
SELECT 'ledger row written for $NAME' AS result;
$END;
SQL
} | "${PSQL[@]}"
echo "done: MODE=$MODE (sha256 verified $ACTUAL)"
