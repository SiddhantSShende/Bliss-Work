#!/usr/bin/env bash
# Read-only preflight: for every per-service database this stack expects
# (infra/postgres/init/01-create-databases.sql's list), confirm the database
# AND its login role already exist on the target Postgres before a deploy
# proceeds.
#
# Why this exists: init/*.sql and init/*.sh run ONCE, only on a brand-new,
# empty data volume (the postgres image's entrypoint behavior — see
# 01-create-databases.sql's own header comment). Every database added after a
# host's first init needs a companion one-shot script (create-telemetry-db.sh,
# create-sticky-db.sh, ...) run manually, once, before
# that service's first deploy. Forgetting that step is invisible until the
# service container starts and fails — Postgres returns the SAME
# "password authentication failed" error for a nonexistent role as for a
# wrong password (it deliberately does not distinguish the two), so the
# resulting crash-loop looks like a credential problem even when the real gap
# is "nothing was ever created". This script turns that into a clear,
# pre-deploy failure instead of a mid-rollout crash-loop and automatic
# rollback.
#
# Never prints or compares actual passwords — existence checks only.
#
#   bash scripts/preflight-db-roles.sh
#
set -Eeuo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/lib/compose-job.sh"

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
COMPOSE_FILE="${COMPOSE_FILE:-$REPO_DIR/docker-compose.prod.yml}"
export COMPOSE_FILE
cd "$REPO_DIR"

# compose needs .env.prod to interpolate docker-compose.prod.yml.
export COMPOSE_ENV_FILES="${COMPOSE_ENV_FILES:-.env,.env.prod}"
COMPOSE_SUDO_ENV_VARS="${COMPOSE_SUDO_ENV_VARS:-} COMPOSE_ENV_FILES"

detect_docker_sudo

PG_USER="${POSTGRES_USER:-$(envval "$REPO_DIR/.env.prod" POSTGRES_USER || true)}"
PG_USER="${PG_USER:-taskboard}"

# database role
EXPECTED=(
  "authdb auth_user"
  "taskdb task_user"
  "messagingdb messaging_user"
  "notificationdb notification_user"
  "emaildb email_user"
  "integrationsdb integrations_user"
  "telemetrydb telemetry_user"
  "stickydb sticky_user"
  # billingdb / billing_user are deliberately NOT required any more: billing-svc is decommissioned and nothing
  # deployed depends on them. The database is KEPT on existing hosts (2 historical donation rows, restore point);
  # auth-svc's admin dashboard reads it opportunistically and reports "unavailable" if it is absent.
)

missing=0
for pair in "${EXPECTED[@]}"; do
  # shellcheck disable=SC2086
  set -- $pair
  db="$1"
  role="$2"

  db_exists="$(compose exec -T postgres psql -v ON_ERROR_STOP=1 -U "$PG_USER" -d postgres \
    -tAc "SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname='${db}');" | tr -d '[:space:]')"
  role_exists="$(compose exec -T postgres psql -v ON_ERROR_STOP=1 -U "$PG_USER" -d postgres \
    -tAc "SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='${role}');" | tr -d '[:space:]')"

  if [ "$db_exists" != "t" ] || [ "$role_exists" != "t" ]; then
    echo "MISSING: database=${db} (exists=${db_exists}) role=${role} (exists=${role_exists})" >&2
    missing=1
  else
    echo "ok: ${db} / ${role}"
  fi
done

if [ "$missing" -ne 0 ]; then
  echo
  echo "One or more per-service databases/roles are missing on this Postgres." >&2
  echo "Run the matching create-*-db.sh script before deploying the owning service." >&2
  exit 1
fi

echo "preflight-db-roles: all expected databases and roles exist"
