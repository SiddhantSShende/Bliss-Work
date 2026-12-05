#!/usr/bin/env bash
# One-time: create the Ed25519 key pair that signs backup manifests and restore-test evidence.
#
#   sudo scripts/backup-keygen.sh [DIR]          # DIR defaults to /etc/blisswork/backup-signing
#
# Writes DIR/manifest-ed25519.pem (PRIVATE, root-only 0600: stays on the backup host, never mounted into any container) and
# DIR/manifest-ed25519.pub.pem (PUBLIC, 0644: copy it to ./keys/backup-manifest-ed25519.pub.pem, which auth-svc already mounts read-only).
# Refuses to overwrite an existing key: rotating the key invalidates all existing evidence on purpose (it must be re-signed or regenerated).
set -Eeuo pipefail
DIR="${1:-/etc/blisswork/backup-signing}"
PRIV="$DIR/manifest-ed25519.pem"; PUB="$DIR/manifest-ed25519.pub.pem"
[ ! -e "$PRIV" ] || { echo "refusing to overwrite $PRIV" >&2; exit 1; }
mkdir -p "$DIR"; chmod 0700 "$DIR"
( umask 077; openssl genpkey -algorithm ed25519 -out "$PRIV" )
openssl pkey -in "$PRIV" -pubout -out "$PUB"
chmod 0600 "$PRIV"; chmod 0644 "$PUB"
echo "private key: $PRIV (keep on this host only)"; echo "public key:  $PUB"
echo "next: install the PUBLIC key as ./keys/backup-manifest-ed25519.pub.pem for auth-svc (BILLING_BACKUP_MANIFEST_PUBKEY_FILE)"
