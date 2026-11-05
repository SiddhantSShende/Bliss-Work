import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  machoArchs,
  manifestProblems,
  parseUpdateManifest,
  plistAsarHash,
  plistString,
  scanMachO,
} from "../lib/macos-bundle.mjs";

const header = (magicLE, cpu) => {
  const b = Buffer.alloc(8);
  b.writeUInt32LE(magicLE, 0);
  b.writeUInt32LE(cpu, 4);
  return b;
};
const ARM64 = header(0xfeedfacf, 0x0100000c);
const X86 = header(0xfeedfacf, 0x01000007);

test("machoArchs names arm64 and x86_64 thin binaries", () => {
  assert.deepEqual(machoArchs(ARM64), ["arm64"]);
  assert.deepEqual(machoArchs(X86), ["x86_64"]);
});

test("machoArchs flags a fat (universal) binary and ignores non-Mach-O bytes", () => {
  const fat = Buffer.alloc(8);
  fat.writeUInt32BE(0xcafebabe, 0);
  assert.deepEqual(machoArchs(fat), ["fat"]);
  assert.equal(machoArchs(Buffer.from("#!/bin/sh\n")), null);
  assert.equal(machoArchs(Buffer.alloc(3)), null);
});

test("scanMachO finds binaries at any depth, skips symlinks, ignores text", () => {
  const root = mkdtempSync(join(tmpdir(), "bw-macho-"));
  try {
    mkdirSync(join(root, "A", "B"), { recursive: true });
    writeFileSync(join(root, "A", "B", "native"), ARM64);
    writeFileSync(join(root, "stray-intel"), X86);
    writeFileSync(join(root, "README.md"), "hello world, not a binary");
    symlinkSync(join(root, "A", "B", "native"), join(root, "alias"));
    const found = scanMachO(root).sort((a, b) => a.path.localeCompare(b.path));
    assert.deepEqual(found, [
      { path: "A/B/native", archs: ["arm64"] },
      { path: "stray-intel", archs: ["x86_64"] },
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

const PLIST = `<dict>
  <key>CFBundleIdentifier</key>
  <string>com.blisswork.desktop</string>
  <key>ElectronAsarIntegrity</key>
  <dict><key>Resources/app.asar</key><dict>
    <key>algorithm</key><string>SHA256</string>
    <key>hash</key><string>abc123def</string>
  </dict></dict>
</dict>`;

test("plist readers pull a string and the asar integrity hash", () => {
  assert.equal(plistString(PLIST, "CFBundleIdentifier"), "com.blisswork.desktop");
  assert.equal(plistString(PLIST, "LSMinimumSystemVersion"), null);
  assert.equal(plistAsarHash(PLIST), "abc123def");
});

const sha512 = (buf) => createHash("sha512").update(buf).digest("base64");

function manifestFixture(overrides = {}) {
  const dir = mkdtempSync(join(tmpdir(), "bw-manifest-"));
  const zip = Buffer.from("zip-bytes");
  const dmg = Buffer.from("dmg-bytes!");
  writeFileSync(join(dir, "BlissWork-mac-arm64.zip"), zip);
  writeFileSync(join(dir, "BlissWork-mac-arm64.dmg"), dmg);
  const text = `version: ${overrides.version ?? "1.2.3"}
files:
  - url: BlissWork-mac-arm64.zip
    sha512: ${overrides.zipHash ?? sha512(zip)}
    size: ${zip.length}
  - url: BlissWork-mac-arm64.dmg
    sha512: ${sha512(dmg)}
    size: ${dmg.length}
${overrides.extra ?? ""}path: BlissWork-mac-arm64.zip
`;
  return { dir, manifest: parseUpdateManifest(text) };
}

test("parseUpdateManifest reads version and the per-file url/sha512/size", () => {
  const { dir, manifest } = manifestFixture();
  try {
    assert.equal(manifest.version, "1.2.3");
    assert.deepEqual(manifest.files.map((f) => f.url), ["BlissWork-mac-arm64.zip", "BlissWork-mac-arm64.dmg"]);
    assert.equal(manifest.files[0].size, 9);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a consistent arm64-only manifest has no problems", () => {
  const { dir, manifest } = manifestFixture();
  try {
    assert.deepEqual(manifestProblems(manifest, dir, { version: "1.2.3" }), []);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a wrong version, a tampered hash and an Intel entry are all reported", () => {
  const { dir, manifest } = manifestFixture({
    version: "9.9.9",
    zipHash: "AAAA",
    extra: "  - url: BlissWork-mac-x64.zip\n    sha512: BBBB\n    size: 1\n",
  });
  try {
    const problems = manifestProblems(manifest, dir, { version: "1.2.3" }).join("\n");
    assert.match(problems, /9\.9\.9 != 1\.2\.3/);
    assert.match(problems, /BlissWork-mac-arm64\.zip: sha512 does not match/);
    assert.match(problems, /BlissWork-mac-x64\.zip: non-arm64 artifact/);
    assert.match(problems, /BlissWork-mac-x64\.zip: listed but not present/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a manifest without the arm64 zip is rejected: the updater installs the zip, never the dmg", () => {
  const dir = mkdtempSync(join(tmpdir(), "bw-manifest-"));
  try {
    writeFileSync(join(dir, "BlissWork-mac-arm64.dmg"), "x");
    const manifest = parseUpdateManifest("version: 1.0.0\nfiles:\n  - url: BlissWork-mac-arm64.dmg\n    size: 1\n");
    assert.match(manifestProblems(manifest, dir).join("\n"), /no BlissWork-mac-arm64\.zip entry/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
