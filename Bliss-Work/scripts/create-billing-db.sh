#!/usr/bin/env bash
# One-shot: create billingdb + its least-privilege role on a LIVE Postgres.
#
# billingdb backs billing-svc, which owns donation/purchase orders and the
# Razorpay webhook ledger.
#
#   BILLING_DB_PASSWORD='…' bash scripts/create-billing-db.sh
#   BILLING_DB_PASSWORD='…' DRY_RUN=1 bash scripts/create-billing-db.sh
#
# ── Why a script and not just the init files ─────────────────────────────────
# infra/postgres/init/*.sql and *.sh run ONCE, on an EMPTY data volume, via the
# postgres image's entrypoint. This host's Postgres was initialized long ago, so
# adding billingdb to 01-create-databases.sql (done) does nothing here — only
# running this once (to do) creates it. Forgetting this is the single most
# likely way for the first billing-svc deploy to fail: the container
# crash-loops on a database that was never created, and every donation request
# fails before billing-svc's own CORS/route logic is ever reached.
#
# ── The part that actually matters ───────────────────────────────────────────
# The role must be a NON-SUPERUSER that OWNS the database's public schema. Not a
# detail: Postgres lets a superuser bypass Row-Level Security entirely, so a
# service connecting as `taskboard` would read across orgs with the per-org
# policies silently doing nothing. FORCE RLS then covers the owner case.
# This mirrors infra/postgres/init/02-create-roles.sh and
# scripts/create-sticky-db.sh exactly.
#
# Safe to re-run: every step is guarded.
set -Eeuo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/lib/compose-job.sh"

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
COMPOSE_FILE="${COMPOSE_FILE:-$REPO_DIR/docker-compose.prod.yml}"
export COMPOSE_FILE
cd "$REPO_DIR"

: "${BILLING_DB_PASSWORD:?set BILLING_DB_PASSWORD (must match BILLING_DATABASE_URL in .env.prod)}"
PG_USER="${POSTGRES_USER:-taskboard}"

detect_docker_sudo

psql_super() {
  # Piped over stdin, never `docker cp`: the prod containers run with a read-only
  # root filesystem, so there is nowhere to copy a file to.
  compose exec -T postgres psql -v ON_ERROR_STOP=1 -U "$PG_USER" "$@"
}

if [ -n "${DRY_RUN:-}" ]; then
  echo "DRY_RUN: would create database billingdb and role billing_user"
  psql_super -d postgres -tAc \
    "SELECT 'billingdb exists: ' || EXISTS (SELECT 1 FROM pg_database WHERE datname='billingdb');"
  psql_super -d postgres -tAc \
    "SELECT 'billing_user exists: ' || EXISTS (SELECT 1 FROM pg_roles WHERE rolname='billing_user');"
  exit 0
fi

echo "==> creating database billingdb (if absent)"
# CREATE DATABASE accepts neither IF NOT EXISTS nor a transaction block, and
# psql's \gexec is a META-command that only exists when psql is reading a
# script — it is not SQL, so it cannot ride in on `-c`. Ask, then act.
if [ "$(psql_super -d postgres -tAc \
        "SELECT 1 FROM pg_database WHERE datname='billingdb'" | tr -d '[:space:]')" = "1" ]; then
  echo "    already exists"
else
  psql_super -d postgres -c "CREATE DATABASE billingdb"
fi

echo "==> creating role billing_user (if absent) + granting CONNECT"
psql_super -d postgres -v pw="$BILLING_DB_PASSWORD" <<'SQL'
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'billing_user') THEN
        CREATE ROLE billing_user LOGIN;
    END IF;
END $$;
SQL
# Set the password separately so re-running the script rotates it, and pipe it
# through STDIN rather than `-c`: psql substitutes :'pw' only when reading a
# script. With `-c` the literal `:'pw'` reaches the parser and is a syntax error
# — which is the safe way to fail, but still a failure.
#
# :'pw' (not :pw) is what single-quotes and escapes the value, so a password
# containing a quote cannot terminate the statement.
psql_super -d postgres -v pw="$BILLING_DB_PASSWORD" <<'SQL'
ALTER ROLE billing_user LOGIN PASSWORD :'pw';
SQL
psql_super -d postgres \
  -c "REVOKE ALL ON DATABASE billingdb FROM PUBLIC;" \
  -c "GRANT CONNECT ON DATABASE billingdb TO billing_user;"

echo "==> handing the public schema to billing_user (so RLS enforces)"
psql_super -d billingdb \
  -c "CREATE EXTENSION IF NOT EXISTS citext;" \
  -c "GRANT ALL ON SCHEMA public TO billing_user;" \
  -c "ALTER SCHEMA public OWNER TO billing_user;"

echo "==> verifying"
owner=$(psql_super -d billingdb -tAc \
  "SELECT pg_get_userbyid(nspowner) FROM pg_namespace WHERE nspname='public';")
super=$(psql_super -d postgres -tAc \
  "SELECT rolsuper FROM pg_roles WHERE rolname='billing_user';")
echo "    public schema owner: $owner"
echo "    billing_user is superuser: $super"
if [ "$owner" != "billing_user" ] || [ "$super" != "f" ]; then
  echo "REFUSING to report success: RLS would not enforce with this configuration" >&2
  exit 1
fi

echo
echo "billingdb is ready. Next:"
echo "  1. BILLING_DATABASE_URL in .env.prod must use billing_user with this password."
echo "  2. Deploy billing-svc; it runs its own migrations on boot."
echo "  3. Razorpay stays disabled (RAZORPAY_ENABLED=false) until real gateway"
echo "     credentials are set — donations will initialize but billing-svc"
echo "     returns 503 rather than starting a real checkout until then."
