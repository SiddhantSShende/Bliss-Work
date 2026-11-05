#!/usr/bin/env node
// Reads the Electron fuse bytes straight out of each unpacked executable and
// fails the release if one that matters is wrong. A flipped fuse produces a
// build that packages, hashes and passes every other check, then opens to a
// black window (0.3.26: GrantFileProtocolExtraPrivileges=off).
//   usage: node scripts/check-packaged-fuses.mjs apps/desktop/release
import { readFileSync, existsSync } from "node:fs";
import { join } from "node:path";

const SENTINEL = Buffer.from("dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX");
const FUSES = [
  "RunAsNode",
  "EnableCookieEncryption",
  "EnableNodeOptionsEnvironmentVariable",
  "EnableNodeCliInspectArguments",
  "EnableEmbeddedAsarIntegrityValidation",
  "OnlyLoadAppFromAsar",
  "LoadBrowserProcessSpecificV8Snapshot",
  "GrantFileProtocolExtraPrivileges",
];
// 0x31 = enabled, 0x30 = disabled
// Mirrors apps/desktop/build/fuses.cjs exactly — a deliberate fuse change must
// be made in BOTH places, so the release gate cannot drift from the config.
const REQUIRED = {
  RunAsNode: 0x30,
  EnableCookieEncryption: 0x31,
  EnableNodeOptionsEnvironmentVariable: 0x30,
  EnableNodeCliInspectArguments: 0x30,
  EnableEmbeddedAsarIntegrityValidation: 0x31,
  OnlyLoadAppFromAsar: 0x31,
  LoadBrowserProcessSpecificV8Snapshot: 0x30,
  GrantFileProtocolExtraPrivileges: 0x31,
};

const dir = process.argv[2];
if (!dir) {
  console.error("usage: check-packaged-fuses.mjs <release-dir>");
  process.exit(2);
}
// On macOS the fuse wire lives in the Electron Framework binary, not in the
// launcher executable, and electron-builder names the unpacked dir per arch.
const MAC_FRAMEWORK = "BlissWork.app/Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework";
const exes = [
  join(dir, "win-unpacked", "BlissWork.exe"),
  join(dir, "linux-unpacked", "BlissWork"),
  join(dir, "mac", MAC_FRAMEWORK),
  join(dir, "mac-arm64", MAC_FRAMEWORK),
].filter(existsSync);
if (exes.length === 0) {
  console.error(`✗ no unpacked executable found under ${dir}`);
  process.exit(1);
}

let failed = false;
for (const exe of exes) {
  const data = readFileSync(exe);
  const at = data.indexOf(SENTINEL);
  if (at < 0) {
    console.error(`✗ ${exe}: fuse sentinel not found`);
    failed = true;
    continue;
  }
  const wire = data.subarray(at + SENTINEL.length + 2);
  for (const [name, want] of Object.entries(REQUIRED)) {
    const got = wire[FUSES.indexOf(name)];
    if (got !== want) {
      console.error(`✗ ${exe}: ${name} is ${got === 0x31 ? "ENABLED" : "DISABLED"}, expected ${want === 0x31 ? "ENABLED" : "DISABLED"}`);
      failed = true;
    } else {
      console.log(`  ✓ ${exe}: ${name} ${want === 0x31 ? "enabled" : "disabled"}`);
    }
  }
}
process.exit(failed ? 1 : 0);
