#!/usr/bin/env bash
# Install the billing-sync timer on THIS host. DRY RUN unless --apply.
#
#   infra/systemd/install-reconcile-timers.sh                 # show what would be installed, change nothing
#   sudo infra/systemd/install-reconcile-timers.sh --apply    # render, install, daemon-reload and ENABLE the timers
#   sudo infra/systemd/install-reconcile-timers.sh --apply --no-enable   # install the files only
#
# Why this exists: the units in this directory were written for another host (/home/ubuntu/BlissWork checkout). Copied
# verbatim to this host they install timers that fail on every run. This renders host-correct copies from the same
# templates (the templates stay the source of truth): `@REPO@` becomes this checkout's absolute path.
#
#   blisswork-billing-sync.{service,timer}             every 15 min  AEIV subscription events/pull + lifecycle tick
#
# Installing and enabling a timer STARTS recurring production jobs: do it only with the owner's authorisation and after
# the matching release (auth-svc with migration 0041+) is deployed. The job does not enable payments by itself.
set -Eeuo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
UNIT_DIR=/etc/systemd/system
APPLY=0; ENABLE=1
for a in "$@"; do case "$a" in
  --apply) APPLY=1 ;; --no-enable) ENABLE=0 ;;
  -h|--help) sed -n '2,17p' "$0"; exit 0 ;;
  *) echo "unknown option: $a" >&2; exit 2 ;;
esac; done

units=(blisswork-billing-sync.service blisswork-billing-sync.timer)
scripts=("$REPO/scripts/billing-sync.sh")

for s in "${scripts[@]}"; do [ -x "$s" ] || { echo "missing or not executable: $s" >&2; exit 1; }; done
render() {  # template -> stdout with this host's checkout path (the billing-sync template still carries the old one)
  sed -e "s#@REPO@#$REPO#g" -e "s#/home/ubuntu/BlissWork/Bliss-Work#$REPO#g" \
      -e 's#^After=snap.docker.dockerd.service#After=network-online.target#' \
      -e 's#^Requires=snap.docker.dockerd.service#Wants=network-online.target#' "$HERE/$1"
}

echo "host checkout : $REPO"
echo "target dir    : $UNIT_DIR"
for u in "${units[@]}"; do
  [ -f "$HERE/$u" ] || { echo "template missing: $u" >&2; exit 1; }
  echo "--- $u"; render "$u" | grep -E '^(WorkingDirectory|ExecStart|OnCalendar|Environment=PATH)' || true
done

if [ "$APPLY" -ne 1 ]; then
  echo; echo "DRY RUN: nothing was installed. Re-run with --apply (as root) to install."; exit 0
fi
[ "$(id -u)" -eq 0 ] || { echo "--apply needs root" >&2; exit 1; }
for u in "${units[@]}"; do render "$u" > "$UNIT_DIR/$u"; chmod 644 "$UNIT_DIR/$u"; done
systemctl daemon-reload
if [ "$ENABLE" -eq 1 ]; then
  systemctl enable --now blisswork-billing-sync.timer
fi
systemctl list-timers 'blisswork-billing-sync.timer' --no-pager || true
