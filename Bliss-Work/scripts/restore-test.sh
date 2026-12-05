#!/usr/bin/env bash
# Prove the most recent backup set actually RESTORES -- and that individual organisations can be recovered from it -- and leave signed,
# durable evidence of exactly what was proven. Runs nightly (after backup-db.sh) and on demand.
#
#   BACKUP_ENCRYPTION_KEY=... BACKUP_MANIFEST_SIGNING_KEY=/etc/blisswork/backup-signing/manifest-ed25519.pem scripts/restore-test.sh
#
# WHAT IT DOES (every step is real; none is simulated)
#   1. Selects the newest backup MANIFEST, verifies its Ed25519 signature and every artifact's size + SHA-256.
#   2. Starts a DISPOSABLE Postgres container with NO network (`--network none`), a scratch password and no host mounts: no production
#      credential or volume is ever exposed to it.
#   3. Applies the cluster globals, restores all nine databases, checks tables / rows / validated constraints.
#   4. Restores the chat media archive into an isolated temp directory (0700, removed on exit) and counts files and bytes.
#   5. ORGANISATION RECOVERY (Option B, BLISSWORK_ORGANISATION_RECOVERY_DESIGN.md): for every organisation at risk (pending billing deletion
#      jobs in the restored authdb, RESTORE_TEST_ORGS, plus a small sample of live ones) it extracts that organisation's rows from every
#      restored database, proves the extract is self-consistent (unique keys, satisfied foreign keys), proves every attachment row has its
#      blob in the restored media tree, and rehearses merging it into a target ALREADY occupied by another organisation (never overwrites).
#   6. Writes <backup_id>.restore-test.json (+ .sig): bound to the manifest's SHA-256, status success|failed, what was restored, which
#      organisations were recovered, every failed component. A failed or inconclusive test NEVER produces a success record; stale evidence
#      for the same backup is removed first, so "no evidence" is the worst case, never a leftover pass.
# auth-svc verifies that evidence (read-only mount, public key) before permanent organisation deletion is allowed.
#
# Env: BACKUP_DIR (/var/backups/blisswork)  BACKUP_MANIFEST_SIGNING_KEY  RESTORE_TEST_ORGS="uuid uuid"  RESTORE_TEST_SAMPLE (2)
#      RESTORE_TEST_MAX_ORGS (50)  RESTORE_TEST_PG_IMAGE  RESTORE_TEST_TMP (/var/tmp)  PUSHGATEWAY_URL  SMTP_*/ALERT_EMAIL_TO (failure mail)
set -Eeuo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
source "$SCRIPT_DIR/lib/backup-trust.sh"
EVID="$SCRIPT_DIR/lib/backup_evidence.py"

: "${BACKUP_ENCRYPTION_KEY:?set BACKUP_ENCRYPTION_KEY (the dump encryption passphrase)}"
BACKUP_DIR="${BACKUP_DIR:-/var/backups/blisswork}"
PG_USER="${POSTGRES_USER:-taskboard}"
PG_IMAGE="${RESTORE_TEST_PG_IMAGE:-postgres:17-alpine}"
SCRATCH_PASSWORD="${RESTORE_TEST_PG_PASSWORD:-restore-test-scratch-only}"
MANIFEST_KEY="${BACKUP_MANIFEST_SIGNING_KEY:-/etc/blisswork/backup-signing/manifest-ed25519.pem}"
SAMPLE="${RESTORE_TEST_SAMPLE:-2}"
MAX_ORGS="${RESTORE_TEST_MAX_ORGS:-50}"
CONTAINER="blisswork-restore-test-$$"
TEST_ID="rt-$(date -u +%Y%m%dT%H%M%SZ)-$(openssl rand -hex 3)"
STARTED_AT="$(date -u +%Y-%m-%dT%H:%M:%S.000Z)"
STARTED_EPOCH="$(date +%s)"
DBS="authdb taskdb messagingdb notificationdb emaildb integrationsdb telemetrydb stickydb billingdb"
SERVICE_ROLES="auth_user task_user messaging_user notification_user email_user integrations_user telemetry_user sticky_user billing_user"

if docker info >/dev/null 2>&1; then DOCKER="docker"
elif sudo -n docker info >/dev/null 2>&1; then DOCKER="sudo docker"
else echo "cannot reach the Docker daemon (with or without passwordless sudo)" >&2; exit 1; fi

WORK="$(mktemp -d "${RESTORE_TEST_TMP:-/var/tmp}/restore-test.XXXXXX")"; chmod 0700 "$WORK"
mkdir -p "$WORK/media"
: > "$WORK/failures.jsonl"; : > "$WORK/checks.jsonl"; : > "$WORK/dbs_restored.txt"; : > "$WORK/org_results.jsonl"
BACKUP_ID=""; MANIFEST=""; ORGS_OK=0; ORGS_BAD=0; EVIDENCE_WRITTEN=0; total_tables=0; total_rows=0; UNVALIDATED_CHECKS=0

jstr() { python3 -c 'import json,sys; print(json.dumps(sys.argv[1]))' "$1"; }
record_failure() {  # component reason -- accumulated, never swallowed
  printf '{"component": %s, "reason": %s}\n' "$(jstr "$1")" "$(jstr "$2")" >> "$WORK/failures.jsonl"
  echo "  FAILED[$1]: $2" >&2
}
check_ok()  { printf '{"name": %s, "ok": true, "detail": %s}\n' "$(jstr "$1")" "$(jstr "${2:-}")" >> "$WORK/checks.jsonl"; }
check_bad() { printf '{"name": %s, "ok": false, "detail": %s}\n' "$(jstr "$1")" "$(jstr "${2:-}")" >> "$WORK/checks.jsonl"; record_failure "$1" "${2:-check failed}"; }
fail() { record_failure "$1" "$2"; echo "RESTORE-TEST FAILED: $1: $2" >&2; exit 1; }

pq()  { $DOCKER exec -i "$CONTAINER" psql -U "$PG_USER" -d "$1" -tAq -v ON_ERROR_STOP=1 -c "$2"; }
pqf() { $DOCKER exec -i "$CONTAINER" psql -U "$PG_USER" -d "$1" -tAq -v ON_ERROR_STOP=1 -f -; }

finalize() {
  local rc=$? now ok=0
  trap - EXIT
  set +e   # nothing below may abort the cleanup or change the exit status (an `A && B` that is false under pipefail used to)
  $DOCKER rm -f "$CONTAINER" >/dev/null 2>&1 || true
  if [ "$rc" -ne 0 ] && [ "$rc" -ne 5 ] && [ ! -s "$WORK/failures.jsonl" ]; then record_failure "unexpected" "the restore test aborted (exit $rc) before recording a cause"; fi
  if [ -n "$BACKUP_ID" ] && [ -f "$MANIFEST" ]; then
    local ev="$BACKUP_DIR/${BACKUP_ID}.restore-test.json"
    local completed; completed="$(date -u +%Y-%m-%dT%H:%M:%S.000Z)"
    if python3 "$EVID" orgs --work "$WORK" \
       && python3 "$EVID" evidence --work "$WORK" --manifest "$MANIFEST" --test-id "$TEST_ID" --started "$STARTED_AT" --completed "$completed" \
            --image "$PG_IMAGE" --out "$ev.part" \
       && sign_file "$ev.part" "$MANIFEST_KEY" && verify_sig "$ev.part" "$MANIFEST_KEY" "$ev.part.sig.part" \
       && mv "$ev.part.sig.part" "$ev.sig" && mv "$ev.part" "$ev"; then
      EVIDENCE_WRITTEN=1
      echo "restore evidence: $ev ($(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["status"])' "$ev"))"
    else
      find "$BACKUP_DIR" -maxdepth 1 -type f -name "${BACKUP_ID}.restore-test.json*" -delete 2>/dev/null || true
      echo "RESTORE EVIDENCE NOT WRITTEN (signing/IO failure): deletion stays blocked for ${BACKUP_ID}" >&2
      [ "$rc" -eq 0 ] && rc=4
    fi
  fi
  [ "$rc" -eq 0 ] && ok=1
  now="$(date +%s)"
  {
    echo "blisswork_restore_test_last_run_timestamp_seconds $now"
    echo "blisswork_restore_test_last_run_ok $ok"
    echo "blisswork_restore_test_evidence_written $EVIDENCE_WRITTEN"
    echo "blisswork_restore_test_duration_seconds $((now - STARTED_EPOCH))"
    echo "blisswork_restore_test_organisations_recovered $ORGS_OK"
    echo "blisswork_restore_test_organisation_recovery_failures $ORGS_BAD"
    [ "$ok" -eq 1 ] && echo "blisswork_restore_test_last_success_timestamp_seconds $now"
  } | push_metrics blisswork_restore_test
  if [ "$rc" -ne 0 ] && [ -n "${SMTP_HOST:-}" ] && [ -n "${SMTP_FROM:-}" ]; then
    SUBJECT="[BlissWork] restore-test FAILED (${BACKUP_ID:-no backup})" \
      BODY="The restore-test failed. The backup set has NOT been proven restorable, so permanent organisation deletion stays blocked. See: sudo journalctl -u blisswork-restore-test.service" \
      ALERT_TO="${ALERT_EMAIL_TO:-$SMTP_FROM}" python3 "$REPO_DIR/scripts/send-alert.py" || true
  fi
  find "$WORK" -mindepth 1 -delete 2>/dev/null || true      # includes the unencrypted media extract: never left behind
  rmdir "$WORK" 2>/dev/null || true
  exit "$rc"
}
trap finalize EXIT

# ── 1. The backup set: newest manifest, trusted, artifacts intact ──────────────────────────────────────────────────
[ -r "$MANIFEST_KEY" ] || { echo "signing key $MANIFEST_KEY is missing or unreadable: cannot produce trusted evidence" >&2; exit 4; }
MANIFEST="$(find "$BACKUP_DIR" -maxdepth 1 -type f -name 'bk-*.manifest.json' | sort | tail -1)"
[ -n "$MANIFEST" ] || { echo "RESTORE-TEST FAILED: no backup manifest under $BACKUP_DIR (a backup made before manifests exist cannot be verified)" >&2; exit 1; }
BACKUP_ID="$(basename "$MANIFEST" .manifest.json)"
ts="${BACKUP_ID#bk-}"; ts="${ts%%-*}"
echo "testing backup $BACKUP_ID (ts=$ts), test $TEST_ID"
find "$BACKUP_DIR" -maxdepth 1 -type f -name "${BACKUP_ID}.restore-test.json*" -delete   # never leave a stale verdict for a backup we are re-testing

[ -f "$MANIFEST.sig" ] && verify_sig "$MANIFEST" "$MANIFEST_KEY" "$MANIFEST.sig" || fail "manifest_untrusted" "the manifest has no valid signature from the backup host key"
python3 "$EVID" check --dir "$BACKUP_DIR" --manifest "$MANIFEST" 2> "$WORK/check.err" || fail "artifact_integrity" "$(tr '\n' ';' < "$WORK/check.err" | cut -c1-300)"
check_ok "manifest_signature_and_artifact_checksums" "$BACKUP_ID"
media_mode="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["media"])' "$MANIFEST")"
for db in $DBS; do [ -f "$BACKUP_DIR/${db}-${ts}.sql.enc" ] || fail "artifact_missing" "${db}-${ts}.sql.enc is not in the backup directory"; done
[ -f "$BACKUP_DIR/globals-${ts}.sql.enc" ] || fail "artifact_missing" "globals-${ts}.sql.enc is not in the backup directory"
if [ "$media_mode" = "included" ]; then
  [ -f "$BACKUP_DIR/media-${ts}.tar.enc" ] || fail "media_missing" "media-${ts}.tar.enc is declared included but missing"
fi

# ── 2. Scratch Postgres: no network, scratch password, no host mounts ────────────────────────────────────────────────
$DOCKER run -d --rm --name "$CONTAINER" --network none --memory 2g -e "POSTGRES_PASSWORD=${SCRATCH_PASSWORD}" -e "POSTGRES_USER=${PG_USER}" "$PG_IMAGE" >/dev/null \
  || fail "scratch_postgres" "could not start the disposable Postgres container"
# Probe over TCP (-h 127.0.0.1), NOT the unix socket: the image's temporary init server listens on the socket only (found 2026-11-26).
for i in $(seq 1 90); do
  $DOCKER exec "$CONTAINER" pg_isready -h 127.0.0.1 -U "$PG_USER" >/dev/null 2>&1 && break
  sleep 1; [ "$i" -eq 90 ] && fail "scratch_postgres" "the disposable Postgres never became ready"
done

# ── 3. Globals, then every database ──────────────────────────────────────────────────────────────────────────────────
if ! openssl enc -d -aes-256-cbc -pbkdf2 -pass env:BACKUP_ENCRYPTION_KEY -in "$BACKUP_DIR/globals-${ts}.sql.enc" \
    | $DOCKER exec -i "$CONTAINER" psql -U "$PG_USER" -d postgres -q >/dev/null 2>&1; then
  fail "globals" "globals-${ts}.sql.enc did not decrypt/apply"
fi
touch "$WORK/globals_applied"
for r in $SERVICE_ROLES; do
  [ "$(pq postgres "SELECT 1 FROM pg_roles WHERE rolname='${r}'")" = "1" ] || fail "globals" "service role ${r} is absent after applying the globals"
done
check_ok "cluster_globals_applied" "all service roles present"

for db in $DBS; do
  echo "restoring $db..."
  $DOCKER exec "$CONTAINER" createdb -U "$PG_USER" "$db" || fail "restore_$db" "could not create the scratch database (already exists?)"
  if ! openssl enc -d -aes-256-cbc -pbkdf2 -pass env:BACKUP_ENCRYPTION_KEY -in "$BACKUP_DIR/${db}-${ts}.sql.enc" \
      | $DOCKER exec -i "$CONTAINER" psql -U "$PG_USER" -d "$db" -v ON_ERROR_STOP=1 -q >/dev/null 2>&1; then
    fail "restore_$db" "$db did not restore cleanly (decrypt / psql failed)"
  fi
  tables="$(pq "$db" "SELECT count(*) FROM information_schema.tables WHERE table_schema='public'")"
  [ "${tables:-0}" -gt 0 ] || fail "restore_$db" "$db restored with ZERO tables (schema-less or empty dump)"
  rows="$(pq "$db" "SELECT COALESCE(sum((xpath('/row/c/text()', query_to_xml(format('select count(*) as c from %I.%I', schemaname, relname), false, true, '')))[1]::text::bigint), 0) FROM pg_stat_user_tables")"
  # An unvalidated FOREIGN KEY means the dump carried orphan rows the source tolerated: the restored copy is internally inconsistent -> FAIL.
  # An unvalidated CHECK is a deliberate migration choice (e.g. auth-svc 0041 adds one NOT VALID so legacy rows do not block the deploy); it is
  # reported in the evidence, not failed on (it is the same in the source database).
  badfk="$(pq "$db" "SELECT count(*) FROM pg_constraint WHERE NOT convalidated AND contype = 'f'")"
  [ "${badfk:-1}" = "0" ] || fail "restore_$db" "$db has ${badfk} unvalidated foreign key(s) after restore (orphan rows)"
  notvalid_checks="$(pq "$db" "SELECT count(*) FROM pg_constraint WHERE NOT convalidated AND contype <> 'f'")"
  UNVALIDATED_CHECKS=$((UNVALIDATED_CHECKS + ${notvalid_checks:-0}))
  echo "  ok: $db: ${tables} tables, ${rows} rows"
  echo "$db" >> "$WORK/dbs_restored.txt"
  total_tables=$((total_tables + tables)); total_rows=$((total_rows + rows))
done
echo "$total_tables" > "$WORK/tables.txt"; echo "$total_rows" > "$WORK/rows.txt"
[ "$total_rows" -gt 0 ] || fail "restore_data" "every restored database has zero rows: structurally restored, no data"
check_ok "row_counts" "${total_tables} tables, ${total_rows} rows across all databases"
check_ok "constraints_validated" "no unvalidated foreign key in any restored database (${UNVALIDATED_CHECKS} deliberately NOT VALID check constraint(s) noted)"

# ── 4. Media volume ──────────────────────────────────────────────────────────────────────────────────────────────────
if [ "$media_mode" = "included" ]; then
  need=$(( $(wc -c < "$BACKUP_DIR/media-${ts}.tar.enc") * 2 ))
  avail=$(df --output=avail -B1 "$WORK" | tail -1)
  [ "$avail" -ge "$need" ] || fail "media_restore" "not enough scratch disk to restore the media archive (need ~${need} bytes, have ${avail})"
  if ! openssl enc -d -aes-256-cbc -pbkdf2 -pass env:BACKUP_ENCRYPTION_KEY -in "$BACKUP_DIR/media-${ts}.tar.enc" | tar -xf - -C "$WORK/media" 2>"$WORK/tar.err"; then
    echo '{"restored": false, "files": 0, "bytes": 0, "failed": 1}' > "$WORK/media.json"
    fail "media_restore" "the media archive did not decrypt/extract: $(head -c 200 "$WORK/tar.err" | tr '\n' ' ')"
  fi
  stats="$(python3 "$EVID" media-stats --root "$WORK/media")"
  python3 -c 'import json,sys; s=json.loads(sys.argv[1]); s.update(restored=True, failed=0); print(json.dumps(s))' "$stats" > "$WORK/media.json"
  check_ok "media_restored" "$stats"
else
  echo '"not_applicable"' > "$WORK/media.json"
  check_ok "media_not_applicable" "manifest declares no media volume"
fi

# ── 5. Organisation recovery ─────────────────────────────────────────────────────────────────────────────────────────
auth_orgs="$(pq authdb "SELECT id FROM orgs WHERE deleted_at IS NULL ORDER BY id" || true)"
pending="$(pq authdb "SELECT DISTINCT org_id FROM organization_deletion_jobs WHERE status IN ('scheduled','failed','running')" || true)"
sample="$(pq authdb "SELECT id FROM orgs WHERE deleted_at IS NULL ORDER BY id LIMIT ${SAMPLE}" || true)"
ORGS="$(printf '%s\n' $pending ${RESTORE_TEST_ORGS:-} $sample | tr 'A-F' 'a-f' | awk 'NF && !seen[$0]++' | head -n "$MAX_ORGS")"
for db in $DBS; do pqf "$db" < "$SCRIPT_DIR/sql/org_recovery.sql" >/dev/null || fail "org_recovery_install" "could not install the recovery functions into $db"; done
echo "organisations to recover: $(printf '%s\n' $ORGS | awk 'NF' | wc -l)"
printf '%s\n' $ORGS | awk 'NF' > "$WORK/orgs_requested.txt"

for org in $ORGS; do
  other="$(printf '%s\n' $auth_orgs | tr 'A-F' 'a-f' | awk -v o="$org" 'NF && $0 != o {print; exit}')"
  org_ok=1
  for db in $DBS; do
    ext="$(pq "$db" "SELECT org_recovery.extract('${org}'::uuid)" 2>"$WORK/q.err")" || { ext='{"ok": false, "errors": ["extract raised"]}'; org_ok=0; }
    if [ -n "$other" ]; then
      mrg="$(pq "$db" "SELECT org_recovery.rehearse_merge('${org}'::uuid, '${other}'::uuid)" 2>"$WORK/q.err")" || { mrg='{"ok": false, "error": "merge rehearsal raised"}'; org_ok=0; }
    else
      mrg='{"ok": true, "skipped": "no other organisation exists in this backup"}'
    fi
    python3 - "$org" "$db" "$ext" "$mrg" >> "$WORK/org_results.jsonl" <<'PY'
import json, sys
org, db, ext, mrg = sys.argv[1:5]
print(json.dumps({"org": org, "db": db, "extract": json.loads(ext), "merge": json.loads(mrg)}))
PY
    # the organisation must exist in authdb's extract, or there is nothing to recover
    if [ "$db" = "authdb" ] && [ "$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("orgs_row",0))' "$ext")" -lt 1 ]; then org_ok=0; fi
  done
  # media references: every attachment of the organisation has its blob in the restored media tree
  if [ "$media_mode" = "included" ]; then
    # `recovered.*` in messagingdb still holds THIS organisation's extract (the merge rehearsal re-extracts it last)
    refs="$(pq messagingdb "SELECT storage_path || E'\t' || size_bytes FROM recovered.attachments")" || { refs=""; org_ok=0; }
    if m="$(printf '%s\n' "$refs" | python3 "$EVID" media-refs --root "$WORK/media" --org "$org")"; then :; else org_ok=0; fi
    python3 -c 'import json,sys; print(json.dumps({"org": sys.argv[1], "db": "media", "extract": {"ok": json.loads(sys.argv[2])["missing"]==0 and json.loads(sys.argv[2])["size_mismatch"]==0 and json.loads(sys.argv[2])["outside_org_tree"]==0, "media": json.loads(sys.argv[2])}, "merge": {"ok": True}}))' "$org" "$m" >> "$WORK/org_results.jsonl"
  fi
  if [ "$org_ok" -eq 1 ]; then ORGS_OK=$((ORGS_OK + 1)); echo "  ok: organisation $org recovered and merge-rehearsed"; else ORGS_BAD=$((ORGS_BAD + 1)); echo "  NOT RECOVERABLE: organisation $org (recorded per organisation; the restore itself is still valid)" >&2; fi
done
python3 "$EVID" orgs --work "$WORK" >/dev/null
check_ok "organisation_recovery" "recovered ${ORGS_OK}, failed ${ORGS_BAD}"

[ ! -s "$WORK/failures.jsonl" ] || { echo "RESTORE-TEST FAILED" >&2; exit 1; }
# A restore that worked but could not recover some organisations is NOT a failed restore: it is recorded per organisation (those organisations
# are refused by the verifier) and signalled by exit 5 + a metric, so it alerts without invalidating the evidence for everyone else.
if [ "$ORGS_BAD" -gt 0 ]; then echo "RESTORE-TEST PARTIAL: ${ORGS_BAD} organisation(s) not recoverable, ${ORGS_OK} recovered" >&2; exit 5; fi
echo "RESTORE-TEST PASSED: backup ${BACKUP_ID}, ${total_tables} tables, ${total_rows} rows, ${ORGS_OK} organisation(s) recovered"
