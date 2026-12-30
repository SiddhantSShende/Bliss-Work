# ─────────────────────────────────────────────────────────────────────────────
# Custom Postgres build with pgBackRest, for WAL archiving / PITR (A7 in the
# scaling roadmap).
#
# archive_command runs INSIDE the postgres server process, so the pgbackrest
# binary has to be in this image — a sidecar container cannot satisfy
# archive_command, only stanza-create/backup/restore/expire can run from one.
# Stock postgres:17-alpine has no pgbackrest; this adds it via apk, same
# approach infra/caddy/Dockerfile uses to add Coraza to stock Caddy.
#
# Build (mirrors the caddy build, once wired into docker-compose.prod.yml):
#     docker compose -f docker-compose.prod.yml build postgres
# or standalone:
#     docker build -t task-board/postgres-pgbackrest:17 infra/postgres
#
# NOT YET REFERENCED BY docker-compose.prod.yml. Activating this means
# recreating the live postgres container (archive_mode is not reloadable —
# see docs/BACKUPS.md and docs/BACKUPS.md (section "Merged record: Activating WAL archiving / PITR (A7) — prepared, not yet applied")), which is a
# brief outage for every service. Left as a prepared, reviewable artifact
# rather than applied automatically.
# ─────────────────────────────────────────────────────────────────────────────
FROM postgres:17-alpine@sha256:dc17045ccfd343b49600570ea734b9c4991cf1c3f3302e67df51e3b402dd55c4

RUN apk add --no-cache pgbackrest

# Sanity: fail the build rather than ship an image that silently lacks the
# binary archive_command depends on.
RUN pgbackrest version

# The base image's own entrypoint already drops from root to `postgres` via
# gosu for every server/init path; declaring it here too costs nothing extra
# and makes a `docker inspect` of this image report a non-root default user.
# Verified in disposable volumes (fresh volume, restart, a data directory made
# by the stock root-entrypoint image, SIGTERM shutdown) — see
# docs/security/SECURITY_PHASE_B_VALIDATION_2026-12-29.md. KNOWN LIMIT: a
# bind-mounted data directory NOT already owned by uid 70 now fails to start
# (the root-run entrypoint used to chown it); named volumes are unaffected.
USER postgres
