#!/usr/bin/env bash
# Shared helpers for backup-db.sh and restore-test.sh: sign/verify evidence with the backup host's Ed25519 key, push metrics.
#
# TRUST MODEL. The private key (BACKUP_MANIFEST_SIGNING_KEY, root-only, 0600) exists only on the backup host. auth-svc holds only the
# PUBLIC key and a read-only view of the backup directory, so it can verify evidence but cannot create or alter it. Keys: scripts/backup-keygen.sh.
# Source this file; it defines functions only.

# sign_file FILE KEY  -> writes FILE.sig.part (base64 of the raw Ed25519 signature over FILE's exact bytes). Fails loudly.
sign_file() {
  local f="$1" key="$2"
  [ -r "$key" ] || { echo "signing key $key is missing or unreadable" >&2; return 1; }
  openssl pkeyutl -sign -rawin -inkey "$key" -in "$f" | base64 -w0 > "$f.sig.part" || return 1
  [ -s "$f.sig.part" ] || { echo "empty signature for $f" >&2; return 1; }
}

# verify_sig FILE KEY SIGFILE  -> exit 0 only if SIGFILE (base64) is a valid signature over FILE by the public half of KEY.
verify_sig() {
  local f="$1" key="$2" sigfile="$3" tmp pub rc
  tmp="$(mktemp -d)"; pub="$tmp/pub.pem"
  openssl pkey -in "$key" -pubout -out "$pub" 2>/dev/null || { rm -rf "$tmp"; return 1; }
  base64 -d < "$sigfile" > "$tmp/sig.bin" 2>/dev/null || { rm -rf "$tmp"; return 1; }
  openssl pkeyutl -verify -pubin -inkey "$pub" -rawin -in "$f" -sigfile "$tmp/sig.bin" >/dev/null 2>&1; rc=$?
  rm -rf "$tmp"
  return $rc
}

# push_metrics JOB < lines   POSTs Prometheus text lines to the Pushgateway (POST: replaces only the named series, so a
# last_success timestamp survives a failing run). Best effort: metrics must never turn a good run into a failed one.
push_metrics() {
  local job="$1" url="${PUSHGATEWAY_URL:-http://127.0.0.1:9099}"
  command -v curl >/dev/null 2>&1 || { cat >/dev/null; return 0; }
  curl -fsS --max-time 3 --data-binary @- "$url/metrics/job/$job" >/dev/null 2>&1 || echo "  (metrics push to $url failed; ignored)" >&2
  return 0
}
