#!/usr/bin/env bash
# Encrypted logical backups of every service database, plus the chat media volume.
#
# Each pg_dump is streamed through AES-256-CBC (openssl, PBKDF2) so plaintext
# never touches disk. Encrypted columns stay ciphertext inside the dump; the
# org_keys rows (also dumped) are what make them readable on restore — so a
# crypto-shredded org stays unreadable even from a backup.
#
#   BACKUP_ENCRYPTION_KEY=<strong-passphrase> ./scripts/backup-db.sh
#   # restore: ./scripts/restore-db.sh backups/<db>-<ts>.sql.enc <targetdb>
#
# Runs against the running compose stack (pg_dump inside the postgres container).
#
# Env: BACKUP_DIR (default ./backups), BACKUP_KEEP_DAYS (default 14, 0 = keep
# everything), COMPOSE_FILE, POSTGRES_USER.
#
# bash, not sh, and `pipefail` specifically: under `sh -e` a failing pg_dump in
# `pg_dump | openssl > out` is INVISIBLE — the pipeline's status is openssl's,
# which succeeds at encrypting nothing. That wrote a valid-looking 0-byte
# backup and reported success. A backup that fails loudly is worth something; a
# backup that fails silently is worse than none, because you stop looking.
set -Eeuo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/lib/compose-job.sh"
source "$SCRIPT_DIR/lib/backup-trust.sh"

: "${BACKUP_ENCRYPTION_KEY:?set BACKUP_ENCRYPTION_KEY (the dump encryption passphrase)}"
PG_USER="${POSTGRES_USER:-taskboard}"
OUT_DIR="${BACKUP_DIR:-backups}"
KEEP_DAYS="${BACKUP_KEEP_DAYS:-14}"
TS="$(date -u +%Y%m%dT%H%M%SZ)"

# ── Backup EVIDENCE (the manifest the application's deletion safeguards verify) ───────────────────────────────
# A successful exit status and the mere existence of files are NOT proof of a backup. After every leg below has verified, this run writes
# a signed MANIFEST (<backup_id>.manifest.json + .sig: identity, UTC times, every artifact's size and SHA-256, coverage), signed with the
# backup host's Ed25519 key (scripts/backup-keygen.sh). scripts/restore-test.sh later proves the set actually RESTORES and signs that too.
# Both are verified, never trusted blindly, by auth-svc (services/auth-svc/app/billing/backup_verification.py), which holds only the public key.
# No manifest is written for a failed or partial run, so a failed run can never look like a good backup. Exit 3 = artifacts fine, manifest not.
DATABASES="authdb taskdb messagingdb notificationdb emaildb integrationsdb telemetrydb stickydb billingdb"
MANIFEST_KEY="${BACKUP_MANIFEST_SIGNING_KEY:-/etc/blisswork/backup-signing/manifest-ed25519.pem}"
READ_GID="${BACKUP_READ_GID:-}"        # numeric group allowed to READ backups (auth-svc's read-only mount; see docs/BACKUPS.md). Unset = no change.
STARTED_AT="$(date -u +%Y-%m-%dT%H:%M:%S.000Z)"
STARTED_EPOCH="$(date +%s)"
BACKUP_ID="bk-${TS}-$(openssl rand -hex 4)"
media_status="failed"                   # included | not_applicable | failed
manifest_ok=0

backup_metrics() {  # called from the EXIT trap with the final exit status
  local rc="$1" now ok=0; now="$(date +%s)"
  [ "$rc" -eq 0 ] && ok=1
  {
    echo "blisswork_backup_last_run_timestamp_seconds $now"
    echo "blisswork_backup_last_run_ok $ok"
    echo "blisswork_backup_artifacts_ok $([ "${failed:-1}" -eq 0 ] && echo 1 || echo 0)"
    echo "blisswork_backup_manifest_ok $manifest_ok"
    echo "blisswork_backup_duration_seconds $((now - STARTED_EPOCH))"
    [ "$ok" -eq 1 ] && echo "blisswork_backup_last_success_timestamp_seconds $now"
    [ "$manifest_ok" -eq 1 ] && echo "blisswork_backup_manifest_last_success_timestamp_seconds $now"
    # storage the backups live on (a full disk is the commonest way backups silently stop; see the 2026-11-20 incident)
    df -B1 --output=avail,size "$OUT_DIR" 2>/dev/null | awk 'NR==2 {print "blisswork_backup_dir_free_bytes " $1; print "blisswork_backup_dir_size_bytes " $2}'
    echo "blisswork_backup_dir_used_bytes $(du -sb "$OUT_DIR" 2>/dev/null | cut -f1)"
  } | push_metrics blisswork_backup
}
cleanup_parts() {  # an interrupted run must leave nothing that looks like a backup; only THIS run's partial files
  find "$OUT_DIR" -maxdepth 1 -type f \( -name "*-${TS}.*.part" -o -name "${BACKUP_ID}.*.part" \) -delete 2>/dev/null || true
}
on_exit() { local rc=$?; trap - EXIT; set +e; cleanup_parts; backup_metrics "$rc"; exit "$rc"; }
trap on_exit EXIT
trap 'echo "interrupted" >&2; exit 130' INT TERM

# Production is the `task-board-prod` project in docker-compose.prod.yml. A bare
# `docker compose` picks up the DEV docker-compose.yml, whose postgres isn't
# running here — so the default has to be explicit or every scheduled run fails.
REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
COMPOSE_FILE="${COMPOSE_FILE:-$REPO_DIR/docker-compose.prod.yml}"
export COMPOSE_FILE

# Docker may need sudo depending on the invoking user's groups; under systemd
# this runs as root and needs neither. Detect rather than assume. (compose()
# in lib/compose-job.sh documents the COMPOSE_FILE/sudo-env trap this avoids.)
detect_docker_sudo

# A dump smaller than this is not a real database — it's a connection error that
# got encrypted. Even an empty schema-only dump is several KB of DDL.
MIN_BYTES=2048

mkdir -p "$OUT_DIR"
failed=0

for db in $DATABASES; do
  out="$OUT_DIR/${db}-${TS}.sql.enc"
  part="$out.part"
  echo "backing up $db -> $out"

  # Write to .part and rename only after verification, so an interrupted or
  # failed run never leaves something that looks like a usable backup.
  if ! compose exec -T postgres pg_dump -U "$PG_USER" -d "$db" \
      | openssl enc -aes-256-cbc -pbkdf2 -salt -pass env:BACKUP_ENCRYPTION_KEY \
      > "$part"; then
    echo "  FAILED: pg_dump/openssl pipeline returned non-zero" >&2
    rm -f "$part"
    failed=1
    continue
  fi

  size=$(wc -c < "$part")
  if [ "$size" -lt "$MIN_BYTES" ]; then
    echo "  FAILED: only ${size} bytes — treating as a failed dump, not a small one" >&2
    rm -f "$part"
    failed=1
    continue
  fi

  # Prove it decrypts and that what comes out is actually a pg_dump, not
  # ciphertext of an error message. Cheap: only the first lines are decrypted.
  #
  # Capture first, match second. Matching inside the pipeline lets `grep -q`
  # exit early, SIGPIPE openssl, and — under pipefail — report a perfectly good
  # backup as failed. That raced on dump size: small DBs passed, large ones
  # didn't. `|| true` on both stages keeps the expected SIGPIPE from failing it.
  header=$( { openssl enc -d -aes-256-cbc -pbkdf2 -pass env:BACKUP_ENCRYPTION_KEY \
                -in "$part" 2>/dev/null || true; } | head -c 4096 || true )
  if ! printf '%s' "$header" | grep -q "PostgreSQL database dump"; then
    echo "  FAILED: decrypted output is not a PostgreSQL dump" >&2
    rm -f "$part"
    failed=1
    continue
  fi

  mv "$part" "$out"
  echo "  ok (${size} bytes, verified)"
done

# ── Cluster globals: roles and their password hashes ─────────────────────────
#
# NOT in any pg_dump: roles are cluster-wide, so the per-database dumps above only REFERENCE
# them (`ALTER ... OWNER TO auth_user`, GRANTs). Restoring a dump into a fresh cluster without
# the roles fails on the first ownership statement ("role auth_user does not exist") — which
# is what scripts/restore-test.sh hit on its first real run (2026-11-26), and what a real
# disaster restore would hit. pg_dumpall --globals-only captures the roles; it contains
# password HASHES, so it goes through the same encryption as everything else.
globals_out="$OUT_DIR/globals-${TS}.sql.enc"
globals_part="$globals_out.part"
echo "backing up cluster globals (roles) -> $globals_out"
if ! compose exec -T postgres pg_dumpall -U "$PG_USER" --globals-only \
    | openssl enc -aes-256-cbc -pbkdf2 -salt -pass env:BACKUP_ENCRYPTION_KEY \
    > "$globals_part"; then
  echo "  FAILED: pg_dumpall --globals-only/openssl pipeline returned non-zero" >&2
  rm -f "$globals_part"
  failed=1
else
  gsize=$(wc -c < "$globals_part")
  gheader=$( { openssl enc -d -aes-256-cbc -pbkdf2 -pass env:BACKUP_ENCRYPTION_KEY \
                 -in "$globals_part" 2>/dev/null || true; } | head -c 4096 || true )
  # A globals dump is a few KB (ten roles), so the 2 KB database floor would be too tight.
  if [ "$gsize" -lt 512 ] || ! printf '%s' "$gheader" | grep -q "PostgreSQL database cluster dump"; then
    echo "  FAILED: globals dump is ${gsize} bytes or does not decrypt to a pg_dumpall cluster dump" >&2
    rm -f "$globals_part"
    failed=1
  else
    mv "$globals_part" "$globals_out"
    echo "  ok (${gsize} bytes, verified)"
  fi
fi

# ── Chat attachment blobs ─────────────────────────────────────────────────────
#
# NOT in any pg_dump: attachment BYTES live on the `media_blobs` volume, and only
# their metadata is in messagingdb. Restoring the databases alone would bring
# back every chat message with its attachments 404ing — history that looks
# intact and isn't. So the volume gets its own leg through the same encryption
# pipeline.
#
# Streamed as a tar, so this scales with however much media the workspace holds
# rather than with anything we can bound here. Unlike the dumps there is no
# minimum size: a deployment that has never had an upload legitimately produces
# an almost-empty archive, and failing the whole backup over that would be wrong.
media_out="$OUT_DIR/media-${TS}.tar.enc"
media_part="$media_out.part"

# A deployment from before chat media existed has no volume to archive, and
# failing every backup over that would be wrong. Probe first and skip loudly.
# Note this only skips when the path is genuinely ABSENT — an empty but present
# blobs/ still gets archived, so "media vanished" is not silently tolerated.
#
# BUT "the probe failed" must not be confused with "there is no media": if messaging-svc is not even running, `exec` fails the same way
# and the old behaviour silently skipped the media of a deployment that HAS it. That is now a FAILED backup (no manifest), never "not applicable".
if ! compose ps --status running --services 2>/dev/null | grep -qx messaging-svc; then
  echo "  FAILED: messaging-svc is not running, so the chat media volume cannot be archived (this is NOT treated as 'no media')" >&2
  failed=1
elif ! compose exec -T messaging-svc test -d /var/lib/blisswork/media/blobs 2>/dev/null; then
  echo "skipping chat media: /var/lib/blisswork/media/blobs not present (pre-media deployment?)"
  media_status="not_applicable"
elif ! compose exec -T messaging-svc \
      tar -C /var/lib/blisswork/media -cf - blobs \
    | openssl enc -aes-256-cbc -pbkdf2 -salt -pass env:BACKUP_ENCRYPTION_KEY \
    > "$media_part"; then
  echo "  FAILED: media tar/openssl pipeline returned non-zero" >&2
  rm -f "$media_part"
  failed=1
else
  # Prove it decrypts into a real tar. `tar -t` on the first blocks is enough;
  # as with the dumps, the expected SIGPIPE must not fail the run under pipefail.
  if { openssl enc -d -aes-256-cbc -pbkdf2 -pass env:BACKUP_ENCRYPTION_KEY \
         -in "$media_part" 2>/dev/null || true; } | tar -tf - >/dev/null 2>&1; then
    mv "$media_part" "$media_out"
    media_status="included"
    echo "  ok ($(wc -c < "$media_out") bytes, verified)"
  else
    echo "  FAILED: decrypted output is not a readable tar archive" >&2
    rm -f "$media_part"
    failed=1
  fi
fi

if [ "$failed" -ne 0 ]; then
  echo "BACKUP FAILED — at least one database or the media volume did not produce a verified archive (ts=$TS)" >&2
  exit 1
fi

# ── Manifest: only after every leg verified (failed == 0 above), never for a partial run ─────────────────────
COMPLETED_AT="$(date -u +%Y-%m-%dT%H:%M:%S.000Z)"
manifest="$OUT_DIR/${BACKUP_ID}.manifest.json"
write_manifest() {
  python3 "$SCRIPT_DIR/lib/backup_evidence.py" manifest --dir "$OUT_DIR" --ts "$TS" --backup-id "$BACKUP_ID" --created "$STARTED_AT" \
      --completed "$COMPLETED_AT" --databases "$DATABASES" --media "$media_status" \
      --pg-dump-version "$(compose exec -T postgres pg_dump --version 2>/dev/null | tr -d '\r' | head -1 || echo unknown)" \
      --openssl-version "$(openssl version | head -1)" --retention-days "$KEEP_DAYS" --out "$manifest.part" || return 1
  sign_file "$manifest.part" "$MANIFEST_KEY" || return 1
  verify_sig "$manifest.part" "$MANIFEST_KEY" "$manifest.part.sig.part" || { echo "self-check of the new signature failed" >&2; return 1; }
  mv "$manifest.part.sig.part" "$manifest.sig"       # signature first: a manifest never appears without its signature
  mv "$manifest.part" "$manifest"
}
if ! write_manifest; then
  find "$OUT_DIR" -maxdepth 1 -type f -name "${BACKUP_ID}.manifest.json*" -delete 2>/dev/null || true
  echo "BACKUP MANIFEST FAILED — the dumps are intact but this set has NO evidence, so permanent deletion stays blocked (backup_id=$BACKUP_ID)" >&2
  exit 3
fi
manifest_ok=1
echo "manifest: $manifest (signed, backup_id=$BACKUP_ID, media=$media_status)"

# Group-readable ONLY when a read group is configured: auth-svc mounts this directory read-only and verifies, it never writes.
if [ -n "$READ_GID" ]; then
  find "$OUT_DIR" -maxdepth 1 -type f \( -name "*-${TS}.*.enc" -o -name "${BACKUP_ID}.manifest.json*" \) -exec chgrp "$READ_GID" {} + -exec chmod 0640 {} + \
    || echo "  warning: could not apply read group $READ_GID (auth-svc will not be able to verify this set)" >&2
  chgrp "$READ_GID" "$OUT_DIR" && chmod 0750 "$OUT_DIR" || true
fi

# Prune only AFTER a fully successful run: never delete the last known-good
# backups because today's attempt failed.
if [ "$KEEP_DAYS" -gt 0 ]; then
  pruned=$(find "$OUT_DIR" -maxdepth 1 \( -name '*.sql.enc' -o -name '*.tar.enc' \) -type f -mtime "+$KEEP_DAYS" -print -delete | wc -l)
  [ "$pruned" -gt 0 ] && echo "pruned $pruned dump(s) older than ${KEEP_DAYS} days"
fi

# Evidence follows its artifacts: a manifest (and its restore evidence) is pruned only when the set it describes is older than KEEP_DAYS.
if [ "$KEEP_DAYS" -gt 0 ]; then
  find "$OUT_DIR" -maxdepth 1 -type f -name 'bk-*.manifest.json' -mtime "+$KEEP_DAYS" | while read -r m; do
    id="$(basename "$m" .manifest.json)"
    find "$OUT_DIR" -maxdepth 1 -type f -name "${id}.*" -delete
  done
fi

echo "done: encrypted dumps written to $OUT_DIR/ (ts=$TS, backup_id=$BACKUP_ID)"
