#!/usr/bin/env bash
# Install the nightly backup + restore-test timers on THIS host. DRY RUN unless --apply.
#
#   infra/systemd/install-backup-timers.sh --local-only
#   infra/systemd/install-backup-timers.sh --offsite-remote backup@host:/srv/blisswork --ssh-key /root/.ssh/blisswork-backup
#   infra/systemd/install-backup-timers.sh --local-only --apply        # actually installs (needs root)
#
# Why this exists: the unit files in this directory were written for a different host
# (/home/ubuntu/BlissWork/Bliss-Work checkout, snap Docker, /home/ubuntu/bliss-backup-key.txt).
# On this host those paths do not exist, so copying them verbatim installs timers that fail. This
# renders host-correct copies from the same templates (the templates stay the source of truth).
#
# Decisions it will NOT make for you:
#   * the encryption key: you create /etc/blisswork/backup.key (root:root 0600, >= 32 bytes) and
#     store a copy somewhere that is NOT this host. Without that key every backup is unreadable.
#   * where backups go: --offsite-remote (recommended: a backup on the same disk does not survive
#     the disk) or --local-only (protects against logical damage only).
#
# The key file is only stat()ed here, never read.
set -Eeuo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
KEY=/etc/blisswork/backup.key
REMOTE=""; SSH_KEY=/root/.ssh/blisswork-backup; LOCAL_ONLY=0; APPLY=0; KEEP_DAYS=14
UNIT_DIR=/etc/systemd/system

usage() { sed -n '2,19p' "$0"; exit "${1:-0}"; }
while (( $# )); do case "$1" in
  --apply) APPLY=1 ;;
  --local-only) LOCAL_ONLY=1 ;;
  --offsite-remote) REMOTE="${2:?--offsite-remote needs user@host:/path}"; shift ;;
  --ssh-key) SSH_KEY="${2:?}"; shift ;;
  --key-file) KEY="${2:?}"; shift ;;
  --repo) REPO="${2:?}"; shift ;;
  --keep-days) KEEP_DAYS="${2:?}"; shift ;;
  --unit-dir) UNIT_DIR="${2:?}"; shift ;;           # for testing against a scratch directory
  -h|--help) usage 0 ;;
  *) echo "unknown option: $1" >&2; usage 64 ;;
esac; shift; done

if (( LOCAL_ONLY )) && [[ -n "$REMOTE" ]]; then echo "choose --local-only OR --offsite-remote, not both" >&2; exit 64; fi
if (( ! LOCAL_ONLY )) && [[ -z "$REMOTE" ]]; then
  echo "refusing to guess: pass --offsite-remote user@host:/path (recommended) or --local-only." >&2
  echo "A backup on the same disk as the database does not survive losing the disk." >&2
  exit 64
fi
[[ "$KEEP_DAYS" =~ ^[0-9]+$ ]] || { echo "--keep-days must be a number" >&2; exit 64; }

problems=0; warns=0
bad()  { echo "  PROBLEM  $*"; problems=$((problems+1)); }
warn() { echo "  warn     $*"; warns=$((warns+1)); }
ok()   { echo "  ok       $*"; }
# In a dry run an unmet prerequisite is a warning (you are previewing); when applying it is fatal.
need() { if (( APPLY )); then bad "$*"; else warn "$* (would block --apply)"; fi; }

echo "== preflight ($( ((APPLY)) && echo APPLY || echo 'dry run' ))"
[[ -x "$REPO/scripts/backup-db.sh" && -x "$REPO/scripts/restore-test.sh" ]] && ok "repo scripts present: $REPO/scripts" || bad "backup-db.sh / restore-test.sh not found under $REPO/scripts"
[[ -f "$REPO/.env.prod" ]] && ok ".env.prod present (compose reads it via scripts/lib/compose-job.sh)" || need "$REPO/.env.prod missing: the backup's compose calls need it"
if [[ -e "$KEY" ]]; then
  read -r kown kmode ksize < <(stat -c '%U %a %s' "$KEY")
  [[ "$kown" == root ]] && ok "key file owner root" || need "$KEY must be owned by root (is $kown)"
  [[ "$kmode" == 600 || "$kmode" == 400 ]] && ok "key file mode $kmode" || need "$KEY must be mode 0600 (is $kmode)"
  (( ksize >= 32 )) && ok "key file is $ksize bytes" || need "$KEY is only $ksize bytes; use a strong passphrase (>= 32 bytes)"
else
  need "$KEY does not exist. Create it (e.g. openssl rand -base64 48 | sudo install -m 0600 -o root -g root /dev/stdin $KEY) and keep a copy OFF this host"
fi
if systemctl cat docker.service >/dev/null 2>&1; then ok "docker.service exists (units will depend on it)"; else bad "docker.service not found (the repo templates assume the snap unit name; adjust before installing)"; fi
if [[ -n "$REMOTE" ]]; then
  [[ -e "$SSH_KEY" ]] && ok "offsite ssh key $SSH_KEY exists" || need "offsite ssh key $SSH_KEY missing (backup-offsite.sh uses it; OFFSITE_REQUIRED=1 fails the unit without it)"
  ok "offsite target: $REMOTE"
else
  warn "local-only: backups live on this host's disk (/var/backups/blisswork). They do not survive losing the disk."
fi

echo "== render host-correct units from the templates"
OUT="$(mktemp -d)"; trap 'rm -rf "$OUT"' EXIT
render() {  # render <template-name>
  local src="$HERE/$1" dst="$OUT/$1"
  sed -e "s#/home/ubuntu/BlissWork/Bliss-Work#$REPO#g" \
      -e "s#/home/ubuntu/bliss-backup-key.txt#$KEY#g" \
      -e 's#snap\.docker\.dockerd\.service#docker.service#g' \
      -e 's#^Environment=PATH=/snap/bin:#Environment=PATH=#' \
      -e "s#^Environment=BACKUP_KEEP_DAYS=.*#Environment=BACKUP_KEEP_DAYS=$KEEP_DAYS#" \
      -e '/^# Docker here is the SNAP/,/^# it that way makes the unit unstartable/d' \
      "$src" > "$dst"
}
for u in blisswork-backup.service blisswork-backup.timer blisswork-restore-test.service blisswork-restore-test.timer; do render "$u"; done
if (( LOCAL_ONLY )); then
  # Drop the offsite step: backup-offsite.sh with the default OFFSITE_REQUIRED=1 would fail the unit.
  sed -i -e '/^ExecStart=.*backup-offsite\.sh/d' "$OUT/blisswork-backup.service"
  sed -i -e '/^# Ships only dumps that already passed local verification/,/^# order and stops on the first failure/d' "$OUT/blisswork-backup.service"
else
  sed -i -e "/^Environment=BACKUP_KEEP_DAYS=/a Environment=BACKUP_REMOTE=$REMOTE\nEnvironment=BACKUP_SSH_KEY=$SSH_KEY" "$OUT/blisswork-backup.service"
fi
# Only live directives matter: comments may legitimately mention the old host or /snap/bin.
live() { grep -hvE '^[[:space:]]*#' "$OUT"/*.service "$OUT"/*.timer; }
live | grep -q '/home/ubuntu' && bad "a /home/ubuntu path survived rendering" || ok "no /home/ubuntu paths remain in live directives"
live | grep -qi 'snap' && bad "a snap reference survived rendering in a live directive" || ok "no snap references remain in live directives"
if systemd-analyze verify "$OUT"/blisswork-backup.service "$OUT"/blisswork-backup.timer "$OUT"/blisswork-restore-test.service "$OUT"/blisswork-restore-test.timer 2>&1 | grep -vE 'CPUAccounting|xfs_scrub' | grep -E 'blisswork' ; then
  bad "systemd-analyze verify reported problems above"
else
  ok "systemd-analyze verify: no problems in the rendered units"
fi

echo "== rendered blisswork-backup.service (live directives, for review)"
grep -hvE '^[[:space:]]*(#|$)' "$OUT/blisswork-backup.service" | grep -E '^(After|Requires|WorkingDirectory|Environment|ExecStart)' | sed -E 's/^/    /' | cut -c1-190

echo "== what would be installed to $UNIT_DIR"
for u in blisswork-backup.service blisswork-backup.timer blisswork-restore-test.service blisswork-restore-test.timer; do
  if [[ -f "$UNIT_DIR/$u" ]] && ! cmp -s "$OUT/$u" "$UNIT_DIR/$u"; then echo "  CHANGE   $u (differs from the installed copy)"
  elif [[ -f "$UNIT_DIR/$u" ]]; then echo "  same     $u"
  else echo "  NEW      $u"; fi
done
echo "  then: systemctl daemon-reload && systemctl enable --now blisswork-backup.timer blisswork-restore-test.timer"
echo "  schedule: backup 02:30 UTC (+<=5 min), restore-test 03:30 UTC, both Persistent=true"
echo "  files:    /var/backups/blisswork (encrypted *.sql.enc, globals-*.sql.enc, media-*.tar.enc), keep $KEEP_DAYS days"

if (( ! APPLY )); then
  echo; echo "DRY RUN: nothing was changed. $problems problem(s), $warns warning(s). Re-run with --apply (as root) to install."
  exit $(( problems > 0 ))
fi
(( problems == 0 )) || { echo "not installing: $problems problem(s) above" >&2; exit 1; }
[[ $EUID -eq 0 ]] || { echo "--apply needs root (sudo)" >&2; exit 1; }
install -d -m 0700 /var/backups/blisswork
for u in blisswork-backup.service blisswork-backup.timer blisswork-restore-test.service blisswork-restore-test.timer; do
  install -m 0644 "$OUT/$u" "$UNIT_DIR/$u"
done
systemctl daemon-reload
systemctl enable --now blisswork-backup.timer blisswork-restore-test.timer
systemctl list-timers 'blisswork-*' --no-pager
echo "installed. First run now:  sudo systemctl start blisswork-backup.service && journalctl -u blisswork-backup.service -n 40"
