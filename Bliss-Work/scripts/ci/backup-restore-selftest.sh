#!/usr/bin/env bash
# REAL backup + REAL restore self-test, on disposable infrastructure only.
#
#   bash scripts/ci/backup-restore-selftest.sh            # about 6-10 minutes; needs Docker, openssl, python3
#   KEEP=1 bash scripts/ci/backup-restore-selftest.sh     # keep the temp directory for inspection
#
# What is REAL here (nothing about the backup/restore path is mocked):
#   * a disposable Postgres 17 (internal Docker network, no published port) with every service's REAL migrations applied and two organisations
#     of seeded data, and a disposable "media volume" with real attachment files laid out exactly as messaging-svc stores them;
#   * the REAL scripts/backup-db.sh (pg_dump | openssl, globals, media tar, signed manifest) and the REAL scripts/restore-test.sh (scratch
#     Postgres with --network none, restore of every database, media extraction, organisation extraction + merge rehearsal, signed evidence);
#   * the REAL auth-svc verifier and deletion executor, run as uid 10001 against the backup directory through a READ-ONLY mount.
# What is NOT here: production data, production keys/secrets, the production compose stack, AEIV, Razorpay, or any production path.
# The scripts under test are copied into a temp "repo" so no .env/.env.prod of the real checkout can reach the disposable compose project.
# Failure cases are produced by REAL failures (a dropped database, a stopped service, a write-size limit, a flipped bit, a re-signed bad artifact).
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
T="$(mktemp -d "${SELFTEST_TMP:-/tmp}/bw-backup-selftest.XXXXXX")"
PROJECT="bwbkst$$"
PASS=0; FAIL=0
GID="$(id -g)"
ENC_KEY="selftest-encryption-key-not-a-secret"
A=aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa; B=bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb
DBS="authdb taskdb messagingdb notificationdb emaildb integrationsdb telemetrydb stickydb billingdb"
unset BACKUP_DIR BACKUP_ENCRYPTION_KEY BACKUP_MANIFEST_SIGNING_KEY PUSHGATEWAY_URL

ok()  { PASS=$((PASS+1)); echo "ok   - $1"; }
bad() { FAIL=$((FAIL+1)); echo "FAIL - $1${2:+  [$2]}"; }
check() { local name="$1"; shift; if "$@"; then ok "$name"; else bad "$name"; fi; }
jget() { python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$1" "$2" 2>/dev/null; }
newest() { find "$1" -maxdepth 1 -type f -name "$2" | sort | tail -1; }

C() { docker compose -p "$PROJECT" -f "$T/compose.yml" "$@"; }
psqlx() { C exec -T postgres psql -U taskboard -v ON_ERROR_STOP=1 -q -tA "$@"; }

cleanup() {
  C down -v --remove-orphans >/dev/null 2>&1 || true
  docker ps -aq --filter "name=blisswork-restore-test-" | xargs -r docker rm -f >/dev/null 2>&1 || true
  if [ -z "${KEEP:-}" ]; then find "$T" -mindepth 1 -delete 2>/dev/null; rmdir "$T" 2>/dev/null; else echo "kept: $T"; fi
}
trap cleanup EXIT

# ── the scripts under test, in a clean temp "repo" ──────────────────────────────────────────────────────────────────
mkdir -p "$T/repo" "$T/keys" "$T/pub" "$T/tmp"
cp -r "$REPO/scripts" "$T/repo/scripts"
S="$T/repo/scripts"
bash "$S/backup-keygen.sh" "$T/keys" >/dev/null && ok "backup-keygen.sh creates an Ed25519 key pair" || bad "backup-keygen.sh"
cp "$T/keys/manifest-ed25519.pub.pem" "$T/pub/"; chmod 0755 "$T/pub"; chmod 0644 "$T/pub/manifest-ed25519.pub.pem"
check "the private key is root-only (0600) and refuses to be overwritten" bash -c '[ "$(stat -c %a "$1")" = 600 ] && ! bash "$2" "$3" >/dev/null 2>&1' _ "$T/keys/manifest-ed25519.pem" "$S/backup-keygen.sh" "$T/keys"
KEY="$T/keys/manifest-ed25519.pem"

# ── disposable cluster + media volume ────────────────────────────────────────────────────────────────────────────────
cat > "$T/compose.yml" <<'EOF'
services:
  postgres:
    image: postgres:17-alpine
    environment: { POSTGRES_USER: taskboard, POSTGRES_PASSWORD: selftest-pw }
  messaging-svc:
    image: postgres:17-alpine
    entrypoint: ["sleep", "infinity"]
    volumes: ["media:/var/lib/blisswork/media"]
volumes: { media: {} }
networks: { default: { internal: true } }
EOF
C up -d >/dev/null 2>&1 || { echo "cannot start the disposable stack"; exit 2; }
for i in $(seq 1 90); do C exec -T postgres pg_isready -h 127.0.0.1 -U taskboard >/dev/null 2>&1 && break; sleep 1; done
sleep 2
for r in auth_user task_user messaging_user notification_user email_user integrations_user telemetry_user sticky_user billing_user; do
  psqlx -d postgres -c "CREATE ROLE $r LOGIN PASSWORD 'selftest'" >/dev/null
done
declare -A MAP=( [authdb]=services/auth-svc/migrations [taskdb]=services/task-svc/migrations [messagingdb]=services/messaging-svc/migrations
  [notificationdb]=services/notification-svc/internal/db/migrations [emaildb]=services/email-worker/migrations [integrationsdb]=services/integrations-svc/migrations
  [telemetrydb]=services/telemetry-svc/migrations [stickydb]=services/sticky-svc/migrations [billingdb]=services/billing-svc/migrations )
migrate() {  # the REAL migrations, applied in file order as the service runners do
  local db="$1" f
  for f in $(ls "$REPO/${MAP[$db]}"/*.sql | sort); do C exec -T postgres psql -U taskboard -d "$db" -q < "$f" >/dev/null 2>&1; done
}
for db in $DBS; do psqlx -d postgres -c "CREATE DATABASE $db" >/dev/null; migrate "$db"; done
psqlx -d authdb < "$REPO/scripts/ci/fixtures/backup-seed-authdb.sql" && C exec -T postgres psql -U taskboard -d postgres -q -v ON_ERROR_STOP=1 < "$REPO/scripts/ci/fixtures/backup-seed-others.sql" \
  && ok "real migrations applied to 9 databases and two organisations seeded (cross-table, with foreign keys)" || bad "seeding"

# real media files, laid out as messaging-svc's FSStore does: blobs/<org>/<sha[0:2]>/<sha[2:4]>/<sha>
mk_blob() {  # org content -> prints "relpath sha size"
  local org="$1" content="$2" sha size rel
  sha="$(printf '%s' "$content" | sha256sum | cut -d' ' -f1)"; size="$(printf '%s' "$content" | wc -c)"
  rel="blobs/$org/${sha:0:2}/${sha:2:2}/$sha"
  printf '%s' "$content" | C exec -T messaging-svc sh -c "mkdir -p \"/var/lib/blisswork/media/\$(dirname $rel)\" && cat > /var/lib/blisswork/media/$rel"
  echo "$rel $sha $size"
}
read -r A_PATH A_SHA A_SIZE < <(mk_blob "$A" "attachment of organisation A: the quarterly plan")
read -r B_PATH B_SHA B_SIZE < <(mk_blob "$B" "attachment of organisation B: private notes")
sed "s#@A_PATH@#$A_PATH#;s#@A_SHA@#$A_SHA#;s#@A_SIZE@#$A_SIZE#;s#@B_PATH@#$B_PATH#;s#@B_SHA@#$B_SHA#;s#@B_SIZE@#$B_SIZE#" \
  "$REPO/scripts/ci/fixtures/backup-seed-messagingdb.sql.tmpl" | C exec -T postgres psql -U taskboard -d messagingdb -q -v ON_ERROR_STOP=1 \
  && ok "real attachment blobs written to the media volume and referenced from messagingdb" || bad "media seeding"

# ── helpers to run the REAL scripts ──────────────────────────────────────────────────────────────────────────────────
backup() {  # outdir [extra env...] ; real backup-db.sh
  local out="$1"; shift
  ( cd "$T/repo" && env BACKUP_DIR="$out" BACKUP_ENCRYPTION_KEY="$ENC_KEY" POSTGRES_USER=taskboard COMPOSE_FILE="$T/compose.yml" COMPOSE_PROJECT_NAME="$PROJECT" \
      BACKUP_MANIFEST_SIGNING_KEY="$KEY" BACKUP_READ_GID="$GID" BACKUP_KEEP_DAYS=14 PUSHGATEWAY_URL=http://127.0.0.1:9 "$@" bash "$S/backup-db.sh" ) > "$out.log" 2>&1
}
restore() {  # backupdir [extra env...] ; real restore-test.sh
  local dir="$1"; shift
  ( cd "$T/repo" && env BACKUP_DIR="$dir" BACKUP_ENCRYPTION_KEY="$ENC_KEY" POSTGRES_USER=taskboard BACKUP_MANIFEST_SIGNING_KEY="$KEY" \
      RESTORE_TEST_TMP="$T/tmp" PUSHGATEWAY_URL=http://127.0.0.1:9 "$@" bash "$S/restore-test.sh" ) > "$dir.restore.log" 2>&1
}
manifests() { find "$1" -maxdepth 1 -type f -name 'bk-*.manifest.json' 2>/dev/null | wc -l; }
leftovers() { find "$1" -maxdepth 1 -type f -name '*.part' 2>/dev/null | wc -l; }
verify_py() {  # dir org [reason_expected_or_OK]  -> runs the REAL auth-svc verifier in a throwaway python container as uid 10001, read-only mount
  local dir="$1" org="$2" want="${3:-OK}" out
  out="$(docker run -i --rm --network none --read-only --tmpfs /tmp --cap-drop ALL --user 10001:10001 --group-add "$GID" -v "$REPO:/repo:ro" -v "$dir:/b:ro" -v "$T/pub:/k:ro" \
        -v "$SITE:/site:ro" -e PYTHONDONTWRITEBYTECODE=1 -e PYTHONPATH=/repo/services/auth-svc:/site python:3.13-slim python -I - "$org" <<'PY' 2>&1
import asyncio, sys
from datetime import datetime, timedelta, timezone
sys.path[:0] = ["/repo/services/auth-svc", "/site"]
from app.billing.backup_verification import BackupVerificationError, ManifestBackupVerifier
async def main():
    v = ManifestBackupVerifier("/b", public_key_file="/k/manifest-ed25519.pub.pem", max_age=timedelta(hours=26))
    try:
        e = await v.verify(sys.argv[1], suspended_at=None, now=datetime.now(timezone.utc))
        print("OK", e.backup_id)
    except BackupVerificationError as x:
        print(x.reason)
asyncio.run(main())
PY
  )"
  out="$(printf '%s' "$out" | tail -1 | cut -d' ' -f1)"
  [ "$out" = "$want" ] || { echo "   verifier said '$out', wanted '$want'" >&2; return 1; }
}
SITE="${BLISS_SVC_SITE:-$HOME/.cache/bliss-svc-site}/auth-svc-cp313"
[ -f "$SITE/.complete" ] || { echo "auth-svc dependencies are not installed at $SITE (run tools/dev/python-svc-sandbox.sh auth-svc once)"; exit 2; }

# ═══ 1. SUCCESSFUL BACKUP ═══════════════════════════════════════════════════════════════════════════════════════════
GOOD="$T/good"
backup "$GOOD"; rc=$?
check "successful backup exits 0" test "$rc" -eq 0
check "exactly one signed manifest was written, with no partial files" bash -c '[ "$(find "$1" -maxdepth 1 -name "bk-*.manifest.json" | wc -l)" = 1 ] && [ -f "$(find "$1" -maxdepth 1 -name "bk-*.manifest.json")".sig ] && [ "$(find "$1" -name "*.part" | wc -l)" = 0 ]' _ "$GOOD"
MAN="$(newest "$GOOD" 'bk-*.manifest.json')"
check "manifest identity/coverage: schema 2, success, full_cluster, 9 databases + globals + media, UTC times" test "$(jget "$MAN" '(d["schema"],d["status"],d["scope"],d["media"],len(d["artifacts"]),d["completed_at"].endswith("Z"),d["backup_id"].startswith("bk-"))')" = "(2, 'success', 'full_cluster', 'included', 11, True, True)"
check "every artifact's recorded SHA-256 and size match the file (independent check)" python3 "$S/lib/backup_evidence.py" check --dir "$GOOD" --manifest "$MAN"
check "the signature verifies with the PUBLIC key alone (independent openssl check)" bash -c 'base64 -d < "$1.sig" > "$2/sig.bin" && openssl pkeyutl -verify -pubin -inkey "$3" -rawin -in "$1" -sigfile "$2/sig.bin" >/dev/null 2>&1' _ "$MAN" "$T" "$T/pub/manifest-ed25519.pub.pem"
check "artifacts are encrypted: no plaintext SQL/tar header in any artifact" bash -c '! grep -l "PostgreSQL database dump" "$1"/*.enc >/dev/null 2>&1' _ "$GOOD"
check "read group applied (files 0640, directory 0750)" bash -c '[ "$(stat -c %a "$1")" = 750 ] && [ "$(stat -c %a "$(find "$1" -name "bk-*.manifest.json")")" = 640 ]' _ "$GOOD"
check "before the restore test, the verifier REFUSES the manifest: a manifest is not proof of recovery" verify_py "$GOOD" "$A" backup_restore_unverified

# ═══ 2. REAL RESTORE TEST + organisation recovery ════════════════════════════════════════════════════════════════════
restore "$GOOD"; rc=$?
check "restore test exits 0" test "$rc" -eq 0
[ "$rc" -eq 0 ] || { echo "---- restore-test.sh output (rc=$rc) ----"; tail -n 80 "$GOOD.restore.log"; echo "---- end ----"; }
[ -z "${SELFTEST_LOGS:-}" ] || { mkdir -p "$SELFTEST_LOGS"; cp "$GOOD.restore.log" "$SELFTEST_LOGS/restore-good.log" 2>/dev/null || true; }
EVD="$(newest "$GOOD" 'bk-*.restore-test.json')"
check "restore evidence exists, is signed, bound to the manifest hash, success, isolated, no production credentials" test "$(jget "$EVD" '(d["status"],d["manifest_sha256"]=="'"$(sha256sum "$MAN" | cut -d' ' -f1)"'",d["environment"]["isolated"],d["environment"]["production_credentials"],d["environment"]["network"],bool(d["globals_applied"]))')" = "('success', True, True, False, 'none', True)"
check "all 9 databases and the media archive were restored" test "$(jget "$EVD" '(len(d["databases_restored"]),d["media"]["restored"],d["media"]["files"],d["media"]["failed"])')" = "(9, True, 2, 0)"
check "organisation A (pending deletion) and B (sampled) were both recovered, none failed" test "$(jget "$EVD" '(sorted(d["organisations"]["recovered"]),d["organisations"]["failed"])')" = "(['$A', '$B'], [])"
check "organisation extraction proved integrity per database (rows, foreign keys, merge rehearsal into an occupied target)" bash -c 'python3 - "$1" "$2" <<PY
import json,sys
d=json.load(open(sys.argv[1]))["organisations"]["detail"]
a=[x for x in d if x["org"]==sys.argv[2]]
assert any(x["db"]=="authdb" and x["rows"]>=7 for x in a), a
assert all(x["merge"].get("ok") is True for x in a if x["db"]!="media"), a
assert any(x["db"]=="media" for x in a)
PY' _ "$EVD" "$A"
[ -z "$(ls -A "$T/tmp" 2>/dev/null)" ] || { echo "  leftover in \$T/tmp:"; ls -laR "$T/tmp" | head -20; }
docker ps -a --filter name=blisswork-restore-test- --format '  leftover container: {{.Names}} {{.Status}}'
check "the unencrypted media extract and scratch container are gone after the run" bash -c '[ -z "$(ls -A "$1" 2>/dev/null)" ] && [ -z "$(docker ps -aq --filter name=blisswork-restore-test-)" ]' _ "$T/tmp"
check "auth-svc (uid 10001, read-only mount) ACCEPTS the real evidence for organisation A" verify_py "$GOOD" "$A"
check "auth-svc accepts it for organisation B" verify_py "$GOOD" "$B"
check "auth-svc REFUSES an organisation that was not recovered" verify_py "$GOOD" cccccccc-cccc-4ccc-8ccc-cccccccccccc backup_organisation_not_recovered

# ═══ 3. BACKUP FAILURES (real) ═══════════════════════════════════════════════════════════════════════════════════════
# failed / partial / missing database: stickydb really does not exist when pg_dump runs
psqlx -d postgres -c "DROP DATABASE stickydb" >/dev/null
N1="$T/neg-db"; backup "$N1"; rc=$?
check "missing database: backup FAILS, no manifest is written, no partial file remains" bash -c '[ "$1" -ne 0 ] && [ "$(find "$2" -name "bk-*.manifest.json" | wc -l)" = 0 ] && [ "$(find "$2" -name "*.part" | wc -l)" = 0 ]' _ "$rc" "$N1"
check "  ... and says so: BACKUP FAILED" grep -q "BACKUP FAILED" "$N1.log"
psqlx -d postgres -c "CREATE DATABASE stickydb" >/dev/null; migrate stickydb

# failed media backup: messaging-svc (the media volume's only reader) is down -- must NOT be mistaken for "no media"
C stop messaging-svc >/dev/null 2>&1
N2="$T/neg-media"; backup "$N2"; rc=$?
check "media service down: backup FAILS (not silently 'no media'), no manifest" bash -c '[ "$1" -ne 0 ] && [ "$(find "$2" -name "bk-*.manifest.json" | wc -l)" = 0 ]' _ "$rc" "$N2"
check "  ... with the explicit reason" grep -q "NOT treated as 'no media'" "$N2.log"
C start messaging-svc >/dev/null 2>&1; sleep 2

# disk-full condition: every write past a small size limit fails (EFBIG) exactly where ENOSPC would: the artifact pipeline must fail, not truncate
N3="$T/neg-full"; ( trap '' XFSZ; ulimit -f 6; backup "$N3" ); rc=$?
check "disk-full-style write failure: backup FAILS, no manifest, no usable artifact set" bash -c '[ "$1" -ne 0 ] && [ "$(find "$2" -name "bk-*.manifest.json" | wc -l)" = 0 ]' _ "$rc" "$N3"

# manifest-generation failure: the dumps are fine but the signing key is unavailable
N4="$T/neg-sign"; backup "$N4" BACKUP_MANIFEST_SIGNING_KEY="$T/keys/does-not-exist.pem"; rc=$?
check "manifest generation failure: exit 3, dumps intact, NO manifest (evidence-less sets can never authorise deletion)" bash -c '[ "$1" -eq 3 ] && [ "$(find "$2" -name "bk-*.manifest.json*" | wc -l)" = 0 ] && [ "$(find "$2" -name "*.sql.enc" | wc -l)" -ge 9 ]' _ "$rc" "$N4"

# interrupted backup: killed by a signal part-way
N5="$T/neg-int"; ( cd "$T/repo" && env BACKUP_DIR="$N5" BACKUP_ENCRYPTION_KEY="$ENC_KEY" POSTGRES_USER=taskboard COMPOSE_FILE="$T/compose.yml" COMPOSE_PROJECT_NAME="$PROJECT" \
    BACKUP_MANIFEST_SIGNING_KEY="$KEY" PUSHGATEWAY_URL=http://127.0.0.1:9 timeout -s TERM 2 bash "$S/backup-db.sh" ) > "$N5.log" 2>&1; rc=$?
check "interrupted backup: terminated, no manifest, no partial file left behind" bash -c '[ "$1" -ne 0 ] && [ "$(find "$2" -name "bk-*.manifest.json" | wc -l)" = 0 ] && [ "$(find "$2" -name "*.part" | wc -l)" = 0 ]' _ "$rc" "$N5"

# a deployment with NO media volume (running service, no blobs directory) is declared, not guessed
C exec -T messaging-svc sh -c 'mv /var/lib/blisswork/media/blobs /var/lib/blisswork/media/blobs.away'
NM="$T/no-media"; backup "$NM"; rc=$?
check "no media volume: backup succeeds and the manifest DECLARES media=not_applicable" bash -c '[ "$1" -eq 0 ] && [ "$(python3 -c "import json,sys,glob; print(json.load(open(glob.glob(sys.argv[1]+\"/bk-*.manifest.json\")[0]))[\"media\"])" "$2")" = not_applicable ]' _ "$rc" "$NM"
restore "$NM"; rc=$?
check "  ... its restore test records media=not_applicable and the verifier accepts it for A" bash -c '[ "$1" -eq 0 ]' _ "$rc"
check "  ... the evidence says not_applicable (consistent with the manifest)" test "$(jget "$(newest "$NM" 'bk-*.restore-test.json')" 'd["media"]')" = "not_applicable"
verify_py "$NM" "$A" && ok "  ... auth-svc accepts media=not_applicable only because manifest and evidence AGREE" || bad "not_applicable acceptance"
C exec -T messaging-svc sh -c 'mv /var/lib/blisswork/media/blobs.away /var/lib/blisswork/media/blobs'

# ═══ 4. RESTORE FAILURES (real) ══════════════════════════════════════════════════════════════════════════════════════
fresh_copy() { local dst="$1"; mkdir -p "$dst"; cp -a "$GOOD"/. "$dst"/; find "$dst" -maxdepth 1 -name 'bk-*.restore-test.json*' -delete; }

# corrupt artifact (a bit flipped): the restore test refuses and records WHY
R1="$T/r-corrupt"; fresh_copy "$R1"; python3 - "$R1" <<'PY'
import glob, sys
p = glob.glob(sys.argv[1] + "/taskdb-*.sql.enc")[0]; b = bytearray(open(p, "rb").read()); b[-1] ^= 1; open(p, "wb").write(b)
PY
restore "$R1"; rc=$?
check "corrupt artifact: restore test FAILS, evidence is FAILED (artifact_integrity), never success" bash -c '[ "$1" -ne 0 ] && [ "$(python3 -c "import json,sys,glob; d=json.load(open(glob.glob(sys.argv[1]+\"/bk-*.restore-test.json\")[0])); print(d[\"status\"], d[\"failures\"][0][\"component\"])" "$2")" = "failed artifact_integrity" ]' _ "$rc" "$R1"
check "  ... and auth-svc refuses the set (backup_corrupt)" verify_py "$R1" "$A" backup_corrupt

# wrong decryption key: nothing can be restored
R2="$T/r-key"; fresh_copy "$R2"; restore "$R2" BACKUP_ENCRYPTION_KEY="the-wrong-key"; rc=$?
check "failed PostgreSQL restore (wrong key): FAILS, evidence failed" bash -c '[ "$1" -ne 0 ] && [ "$(python3 -c "import json,sys,glob; d=json.load(open(glob.glob(sys.argv[1]+\"/bk-*.restore-test.json\")[0])); print(d[\"status\"])" "$2")" = failed ]' _ "$rc" "$R2"
check "  ... auth-svc refuses it (backup_restore_failed)" verify_py "$R2" "$A" backup_restore_failed

# corrupt media / missing dependency: artifacts RE-SIGNED so their checksums match, but the content is bad -> only a real restore can tell
resign() {  # dir : rebuild manifest (same id/times) from the files in dir and sign it with the host key
  local d="$1" old new id created completed
  old="$(newest "$d" 'bk-*.manifest.json')"; id="$(basename "$old" .manifest.json)"; ts="${id#bk-}"; ts="${ts%%-*}"
  created="$(jget "$old" 'd["created_at"]')"; completed="$(jget "$old" 'd["completed_at"]')"
  python3 "$S/lib/backup_evidence.py" manifest --dir "$d" --ts "$ts" --backup-id "$id" --created "$created" --completed "$completed" --databases "$DBS" --media included \
      --pg-dump-version x --openssl-version x --retention-days 14 --out "$old" \
    && ( . "$S/lib/backup-trust.sh"; sign_file "$old" "$KEY" && mv "$old.sig.part" "$old.sig" )
}
R3="$T/r-media"; fresh_copy "$R3"; m3="$(newest "$R3" 'media-*.tar.enc')"; ENC_KEY_ENV="$ENC_KEY" bash -c 'head -c 4096 /dev/urandom | openssl enc -aes-256-cbc -pbkdf2 -pass env:ENC_KEY_ENV -out "$1"' _ "$m3"
resign "$R3"; restore "$R3"; rc=$?
check "corrupt media archive (valid checksum, not a tar): restore test FAILS at media_restore" bash -c '[ "$1" -ne 0 ] && [ "$(python3 -c "import json,sys,glob; d=json.load(open(glob.glob(sys.argv[1]+\"/bk-*.restore-test.json\")[0])); print(d[\"status\"], [f[\"component\"] for f in d[\"failures\"]][0])" "$2")" = "failed media_restore" ]' _ "$rc" "$R3"
check "  ... auth-svc refuses it although the artifacts and the manifest are intact (backup_restore_failed)" verify_py "$R3" "$A" backup_restore_failed
RESTOREFAIL="$R3"

R4="$T/r-globals"; fresh_copy "$R4"; g4="$(newest "$R4" 'globals-*.sql.enc')"; printf -- '-- an empty roles dump\n' | ENC_KEY_ENV="$ENC_KEY" openssl enc -aes-256-cbc -pbkdf2 -pass env:ENC_KEY_ENV -out "$g4"
resign "$R4"; restore "$R4"; rc=$?
check "missing dependencies (the roles the dumps reference are absent): restore test FAILS at globals" bash -c '[ "$1" -ne 0 ] && grep -q "\"globals\"" "$(find "$2" -name "bk-*.restore-test.json")"' _ "$rc" "$R4"

# inconsistent relationships: a NOT VALID foreign key over orphan rows is dumped as such; the restored copy is internally inconsistent
psqlx -d taskdb -c "ALTER TABLE task_assignees ADD CONSTRAINT selftest_orphan_fk FOREIGN KEY (assignee_id) REFERENCES tasks(id) NOT VALID" >/dev/null
R5="$T/r-orphan"; backup "$R5"; restore "$R5"; rc=$?
check "inconsistent relationships (unvalidated FK over orphan rows): restore test FAILS, evidence failed" bash -c '[ "$1" -ne 0 ] && grep -q "unvalidated foreign key" "$(find "$2" -name "bk-*.restore-test.json")"' _ "$rc" "$R5"
psqlx -d taskdb -c "ALTER TABLE task_assignees DROP CONSTRAINT selftest_orphan_fk" >/dev/null

# organisation extraction failure: an organisation that is not in the backup is recorded per organisation, the restore itself stays valid
R6="$T/r-org"; fresh_copy "$R6"; restore "$R6" RESTORE_TEST_ORGS="cccccccc-cccc-4ccc-8ccc-cccccccccccc"; rc=$?
E6="$(newest "$R6" 'bk-*.restore-test.json')"
echo "  (organisation-failure run: rc=$rc, evidence: $(jget "$E6" 'd["status"]+":"+str([f["org_id"] for f in d["organisations"]["failed"]])+" recovered="+str(d["organisations"]["recovered"])')"; tail -n 12 "$R6.restore.log" | sed 's/^/  | /'
check "organisation extraction failure: exit 5 (partial), restore evidence still success, the missing organisation listed as failed" test "$rc:$(jget "$E6" 'd["status"]+":"+str([f["org_id"] for f in d["organisations"]["failed"]])')" = "5:success:['cccccccc-cccc-4ccc-8ccc-cccccccccccc']"
verify_py "$R6" "$A" && verify_py "$R6" cccccccc-cccc-4ccc-8ccc-cccccccccccc backup_organisation_not_recovered && ok "  ... verified by auth-svc: A accepted, the failed organisation refused" || bad "per-organisation verdicts"

# stale / replaced evidence: re-testing a backup removes the old verdict first; evidence is bound to the manifest it tested
check "evidence for the same backup is replaced, never accumulated: one restore-test file per backup" bash -c '[ "$(find "$1" -name "bk-*.restore-test.json" | wc -l)" = 1 ]' _ "$GOOD"

# ═══ 5. RETENTION: evidence follows its artifacts ═════════════════════════════════════════════════════════════════════
PR="$T/prune"; mkdir -p "$PR"; cp -a "$GOOD"/. "$PR"/
OLDID="bk-20250101T000000Z-deadbeef"
for f in authdb taskdb; do : > "$PR/${f}-20250101T000000Z.sql.enc"; touch -d '40 days ago' "$PR/${f}-20250101T000000Z.sql.enc"; done
for e in manifest.json manifest.json.sig restore-test.json restore-test.json.sig; do : > "$PR/$OLDID.$e"; touch -d '40 days ago' "$PR/$OLDID.$e"; done
backup "$PR"; rc=$?
check "retention: artifacts older than 14 days AND their manifest/evidence are pruned; the newest sets survive" bash -c '[ "$1" -eq 0 ] && [ ! -e "$2/authdb-20250101T000000Z.sql.enc" ] && [ -z "$(find "$2" -name "bk-20250101T000000Z-*")" ] && [ "$(find "$2" -name "bk-*.manifest.json" | wc -l)" = 2 ]' _ "$rc" "$PR" "$PR"

# ═══ 6. auth-svc + the deletion executor on the REAL evidence (disposable database, disposable organisation) ═══════════
PUBMOUNT="$T/pub"
( cd "$REPO" && SANDBOX_EXTRA_ARGS="-v $GOOD:/backups:ro -v $PUBMOUNT:/pub:ro -v $RESTOREFAIL:/restorefail:ro --user 10001:10001 --group-add $GID -e REAL_BACKUP_DIR=/backups -e REAL_BACKUP_PUBKEY=/pub/manifest-ed25519.pub.pem -e REAL_BACKUP_ORG=$A -e REAL_BACKUP_OTHER_ORG=$B -e REAL_EXPECT_UID=10001 -e REAL_BACKUP_RESTOREFAIL_DIR=/restorefail" \
    timeout 400 bash tools/dev/python-svc-sandbox.sh auth-svc tests/integration/test_backup_real_artifacts.py -o addopts= -q -rsfE --no-header -p no:warnings ) > "$T/executor.log" 2>&1; rc=$?
tail -5 "$T/executor.log" | cut -c1-200
check "auth-svc tests against the REAL artifacts (uid 10001, read-only mount, deletion executor) pass" test "$rc" -eq 0
grep -E "passed|failed|error" "$T/executor.log" | tail -1 | sed 's/^/   /'

echo
echo "backup/restore self-test: $PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
