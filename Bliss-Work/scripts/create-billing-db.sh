#!/usr/bin/env bash
# RETIRED: billing-svc is decommissioned, so `make prod-deploy` no longer runs this script (see BILLING_SVC_DECOMMISSIONING_REPORT.md).
# It is kept only to recreate an EMPTY billingdb + role if the legacy service is ever restored from source (rollback). It never
# drops anything; do NOT run it to "fix" a deploy: nothing deployed needs billingdb any more.
# One-shot: create billingdb + its least-privilege role on a LIVE Postgres.
#
# billingdb backs billing-svc, which owns the credit ledger, purchase orders and
# the Razorpay webhook ledger.
#
#   bash scripts/create-billing-db.sh            # reads .env.prod
#   DRY_RUN=1 bash scripts/create-billing-db.sh  # report only, change nothing
#
# `make prod-deploy` runs this automatically (deploy_provision_db) BEFORE any
# service is rolled, so billing-svc never boots against a missing role. It is
# idempotent: every step is guarded and the role password is re-synced to the
# authoritative secret on each run. It never drops or recreates anything, so
# existing billing data is untouched.
#
# The authoritative credentials are the ones billing-svc itself will use:
# user, password and database name are all parsed out of BILLING_DATABASE_URL
# (environment first, then .env.prod). BILLING_DB_PASSWORD, if also set, must
# agree with it — a mismatch aborts rather than silently picking one.
# Passwords are only ever sent over psql's stdin, never on a command line, and
# never printed.
#
# ── Why a script and not just the init files ─────────────────────────────────
# infra/postgres/init/*.sql and *.sh run ONCE, on an EMPTY data volume, via the
# postgres image's entrypoint. This host's Postgres was initialized long ago, so
# adding billingdb to 01-create-databases.sql (done) does nothing here — only
# running this once (to do) creates it. Forgetting this is the single most
# likely way for the first billing-svc deploy to fail: the container
# crash-loops on a database that was never created, and every billing request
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
ENV_FILE="${ENV_FILE:-$REPO_DIR/.env.prod}"
export COMPOSE_FILE
cd "$REPO_DIR"

# Without these, compose cannot interpolate docker-compose.prod.yml (required
# variables live in .env.prod) and every `compose exec` fails before reaching
# Postgres. `make prod-deploy` passes the same pair via --env-file.
export COMPOSE_ENV_FILES="${COMPOSE_ENV_FILES:-.env,.env.prod}"
COMPOSE_SUDO_ENV_VARS="${COMPOSE_SUDO_ENV_VARS:-} COMPOSE_ENV_FILES"

PG_USER="${POSTGRES_USER:-$(envval "$ENV_FILE" POSTGRES_USER || true)}"
PG_USER="${PG_USER:-taskboard}"

detect_docker_sudo

# Parse the authoritative role / database / password out of BILLING_DATABASE_URL.
# The URL travels in the environment, not argv, and only user + db name are
# ever echoed.
BILLING_DATABASE_URL="${BILLING_DATABASE_URL:-$(envval "$ENV_FILE" BILLING_DATABASE_URL || true)}"
export BILLING_DATABASE_URL
[ -n "$BILLING_DATABASE_URL" ] || {
  echo "BILLING_DATABASE_URL is not set in the environment or $ENV_FILE" >&2
  exit 1
}
parsed="$(python3 -I -c '
import os, sys
from urllib.parse import urlsplit, unquote
u = urlsplit(os.environ["BILLING_DATABASE_URL"])
print(unquote(u.username or ""))
print(unquote((u.path or "/").lstrip("/")))
print(unquote(u.password or ""))
')" || { echo "BILLING_DATABASE_URL is not a parseable URL" >&2; exit 1; }
BILLING_ROLE="$(printf '%s\n' "$parsed" | sed -n 1p)"
BILLING_DB="$(printf '%s\n' "$parsed" | sed -n 2p)"
BILLING_PW="$(printf '%s\n' "$parsed" | sed -n 3p)"
unset parsed

ident_re='^[a-z_][a-z0-9_]{0,62}$'
[[ "$BILLING_ROLE" =~ $ident_re ]] || { echo "BILLING_DATABASE_URL: unsupported role name" >&2; exit 1; }
[[ "$BILLING_DB"   =~ $ident_re ]] || { echo "BILLING_DATABASE_URL: unsupported database name" >&2; exit 1; }
[ -n "$BILLING_PW" ] || { echo "BILLING_DATABASE_URL has no password" >&2; exit 1; }
[ "$BILLING_ROLE" != "$PG_USER" ] || {
  echo "REFUSING: BILLING_DATABASE_URL uses the superuser '$PG_USER'; billing-svc must run as a non-superuser role" >&2
  exit 1
}

# Optional second source of the same secret: must agree with the URL.
explicit_pw="${BILLING_DB_PASSWORD:-$(envval "$ENV_FILE" BILLING_DB_PASSWORD || true)}"
if [ -n "$explicit_pw" ] && [ "$explicit_pw" != "$BILLING_PW" ]; then
  echo "BILLING_DB_PASSWORD and the password inside BILLING_DATABASE_URL differ." >&2
  echo "billing-svc authenticates with the URL; make both identical in $ENV_FILE, then re-run." >&2
  exit 1
fi
unset explicit_pw

psql_super() {
  # Piped over stdin, never `docker cp`: the prod containers run with a read-only
  # root filesystem, so there is nowhere to copy a file to.
  compose exec -T postgres psql -v ON_ERROR_STOP=1 -U "$PG_USER" "$@"
}

if [ -n "${DRY_RUN:-}" ]; then
  echo "DRY_RUN: would ensure database $BILLING_DB and role $BILLING_ROLE"
  psql_super -d postgres -tAc \
    "SELECT 'database exists: ' || EXISTS (SELECT 1 FROM pg_database WHERE datname='$BILLING_DB');"
  psql_super -d postgres -tAc \
    "SELECT 'role exists: ' || EXISTS (SELECT 1 FROM pg_roles WHERE rolname='$BILLING_ROLE');"
  exit 0
fi

echo "==> ensuring database $BILLING_DB"
# CREATE DATABASE accepts neither IF NOT EXISTS nor a transaction block, and
# psql's \gexec is a META-command that only exists when psql is reading a
# script — it is not SQL, so it cannot ride in on `-c`. Ask, then act.
if [ "$(psql_super -d postgres -tAc \
        "SELECT 1 FROM pg_database WHERE datname='$BILLING_DB'" | tr -d '[:space:]')" = "1" ]; then
  echo "    already exists"
else
  psql_super -d postgres -c "CREATE DATABASE \"$BILLING_DB\""
fi

echo "==> ensuring role $BILLING_ROLE and syncing its password to the production secret"
# The password is embedded in SQL that goes over STDIN only (never argv, so it
# is not visible in `ps`). Single quotes are doubled, which is the complete
# escape under standard_conforming_strings=on (the default). Statement logging
# is switched off for this session so the secret cannot land in the server log
# even if the statement errors.
pw_sql="${BILLING_PW//\'/\'\'}"
psql_super -d postgres -q >/dev/null <<SQL
SET log_statement = 'none';
SET log_min_error_statement = 'panic';
DO \$\$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '$BILLING_ROLE') THEN
        CREATE ROLE "$BILLING_ROLE" LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION;
    END IF;
END \$\$;
ALTER ROLE "$BILLING_ROLE" LOGIN PASSWORD '$pw_sql';
SQL
unset pw_sql

psql_super -d postgres -q \
  -c "REVOKE ALL ON DATABASE \"$BILLING_DB\" FROM PUBLIC;" \
  -c "GRANT CONNECT ON DATABASE \"$BILLING_DB\" TO \"$BILLING_ROLE\";"

echo "==> handing the public schema to $BILLING_ROLE (so RLS enforces)"
owner="$(psql_super -d "$BILLING_DB" -tAc \
  "SELECT pg_get_userbyid(nspowner) FROM pg_namespace WHERE nspname='public';" | tr -d '[:space:]')"
psql_super -d "$BILLING_DB" -q \
  -c "CREATE EXTENSION IF NOT EXISTS citext;" \
  -c "GRANT ALL ON SCHEMA public TO \"$BILLING_ROLE\";"
if [ "$owner" != "$BILLING_ROLE" ]; then
  psql_super -d "$BILLING_DB" -q -c "ALTER SCHEMA public OWNER TO \"$BILLING_ROLE\";"
fi

echo "==> verifying"
owner=$(psql_super -d "$BILLING_DB" -tAc \
  "SELECT pg_get_userbyid(nspowner) FROM pg_namespace WHERE nspname='public';" | tr -d '[:space:]')
super=$(psql_super -d postgres -tAc \
  "SELECT rolsuper FROM pg_roles WHERE rolname='$BILLING_ROLE';" | tr -d '[:space:]')
echo "    public schema owner: $owner"
echo "    $BILLING_ROLE is superuser: $super"
if [ "$owner" != "$BILLING_ROLE" ] || [ "$super" != "f" ]; then
  echo "REFUSING to report success: RLS would not enforce with this configuration" >&2
  exit 1
fi

# The check that matters: log in the way billing-svc will (password, over TCP,
# TLS), not as the superuser over the local socket. It must use the container's
# non-loopback address: pg_hba.conf trusts 127.0.0.1 and ::1 outright, so a
# loopback login would succeed with ANY password and prove nothing. The password reaches the
# container through the inherited environment (`-e PGPASSWORD` with no value),
# never on a command line.
export PGPASSWORD="$BILLING_PW"
if (( USE_SUDO )); then
  auth_cmd=(sudo --preserve-env=PGPASSWORD,COMPOSE_FILE,COMPOSE_ENV_FILES env COMPOSE_FILE="$COMPOSE_FILE" COMPOSE_ENV_FILES="$COMPOSE_ENV_FILES" docker compose)
else
  auth_cmd=(docker compose)
fi
if ! "${auth_cmd[@]}" exec -T -e PGPASSWORD -e PGSSLMODE=require postgres \
      sh -c 'exec psql -h "$(hostname -i | cut -d" " -f1)" -U "$1" -d "$2" -tAc "SELECT current_user"' _ \
      "$BILLING_ROLE" "$BILLING_DB" >/dev/null 2>&1; then
  unset PGPASSWORD
  echo "AUTH CHECK FAILED: $BILLING_ROLE cannot log in to $BILLING_DB with the password in BILLING_DATABASE_URL" >&2
  echo "after the password was synced. Check the role (VALID UNTIL, LOGIN) and pg_hba.conf/TLS in infra/postgres — this is no" >&2
  echo "longer a missing-role or wrong-password problem." >&2
  exit 1
fi
unset PGPASSWORD
echo "    $BILLING_ROLE authenticates to $BILLING_DB with the production secret"

echo
echo "$BILLING_DB is ready. billing-svc runs its own migrations on boot (serialised by an"
echo "advisory lock, so two replicas are safe). Razorpay stays disabled"
echo "(RAZORPAY_ENABLED=false) until real gateway credentials are set."
