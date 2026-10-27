#!/usr/bin/env bash
# Build and validate the Windows x64 NSIS installer on the release VM.
set -Eeuo pipefail

VERSION="${1:?usage: build-desktop-container.sh <release-version> <commit-sha>}"
COMMIT_SHA="${2:?usage: build-desktop-container.sh <release-version> <commit-sha>}"

[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || {
  echo "invalid release version: $VERSION" >&2
  exit 2
}
[[ "$COMMIT_SHA" =~ ^[0-9a-f]{40}$ ]] || {
  echo "invalid release commit SHA: $COMMIT_SHA" >&2
  exit 2
}

CHECKED_OUT_SHA="$(git rev-parse HEAD)"
[[ "$CHECKED_OUT_SHA" == "$COMMIT_SHA" ]] || {
  echo "checkout SHA $CHECKED_OUT_SHA does not match release SHA $COMMIT_SHA" >&2
  exit 1
}

node -e '
  const [major, minor] = process.versions.node.split(".").map(Number);
  if (major < 22 || (major === 22 && minor < 13)) {
    console.error(`Node.js >=22.13.0 is required; found ${process.versions.node}`);
    process.exit(1);
  }
'

echo "Building Windows x64 NSIS release $VERSION from $COMMIT_SHA"
npm ci

# The Windows build must carry koffi's Windows x64 native binding, not one
# accidentally installed for a different platform or architecture.
node_file="node_modules/koffi/build/koffi/win32_x64/koffi.node"
[ -f "$node_file" ] || { echo "✗ $node_file missing after npm ci" >&2; exit 1; }
got="$(head -c 2 "$node_file" | od -An -tx1 | tr -d ' \n')"
[ "$got" = "4d5a" ] || {
  echo "✗ $node_file has magic bytes $got, expected 4d5a (wrong-platform binary)" >&2
  exit 1
}
echo "  ✓ koffi/win32_x64/koffi.node verified (4d5a)"

PKG=apps/desktop/package.json
LOCK=package-lock.json
SNAPSHOT_DIR="$(mktemp -d)"
cp "$PKG" "$SNAPSHOT_DIR/package.json"
cp "$LOCK" "$SNAPSHOT_DIR/package-lock.json"
cleanup() {
  cp "$SNAPSHOT_DIR/package.json" "$PKG"
  cp "$SNAPSHOT_DIR/package-lock.json" "$LOCK"
  rm -rf "$SNAPSHOT_DIR"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

node scripts/set-desktop-version.mjs "$VERSION"
npm run build -w @taskboard/desktop
( cd apps/desktop && npx --no-install electron-builder --win nsis --x64 --publish never )

node scripts/check-release-artifacts.mjs apps/desktop/release

INSTALLER=apps/desktop/release/BlissWork-windows-x64.exe
MANIFEST=apps/desktop/release/latest.yml
[ -f "$INSTALLER" ] || { echo "expected installer missing: $INSTALLER" >&2; exit 1; }
[ -f "$MANIFEST" ] || { echo "expected updater manifest missing: $MANIFEST" >&2; exit 1; }

node --input-type=module - "$VERSION" "$INSTALLER" "$MANIFEST" <<'NODE'
import { createHash } from "node:crypto";
import { createReadStream, readFileSync, statSync } from "node:fs";

const [version, installer, manifest] = process.argv.slice(2);
const minimumBytes = 5 * 1024 * 1024;
if (statSync(installer).size < minimumBytes) {
  throw new Error(`${installer} is smaller than ${minimumBytes} bytes`);
}

const yml = readFileSync(manifest, "utf8");
const actualVersion = /^version:\s*(\S+)/m.exec(yml)?.[1];
const path = /^path:\s*["']?([^"'#\s]+)["']?\s*$/m.exec(yml)?.[1];
const urls = [...yml.matchAll(/^\s*-\s*url:\s*["']?([^"'#\s]+)["']?/gm)].map((m) => m[1]);
const hashes = [...yml.matchAll(/^\s*sha512:\s*(\S+)/gm)].map((m) => m[1]);
const digest = createHash("sha512");
for await (const chunk of createReadStream(installer)) digest.update(chunk);
const actualHash = digest.digest("base64");

if (actualVersion !== version) {
  throw new Error(`${manifest} advertises version ${actualVersion ?? "missing"}, expected ${version}`);
}
if (path !== "BlissWork-windows-x64.exe" || !urls.includes(path)) {
  throw new Error(`${manifest} does not point to BlissWork-windows-x64.exe`);
}
if (!hashes.includes(actualHash)) {
  throw new Error(`${manifest} sha512 does not match ${installer}`);
}
console.log(`✓ ${installer} and ${manifest} verified for ${version}`);
NODE
