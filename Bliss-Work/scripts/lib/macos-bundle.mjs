/**
 * Pure inspectors for a packaged macOS app and its update manifest. Nothing here
 * needs Apple tooling, so it runs (and is unit-tested) on any host; the checks
 * that DO need codesign/spctl/stapler live in scripts/verify-macos-release.mjs.
 */
import { createHash } from "node:crypto";
import { closeSync, openSync, readFileSync, readSync, readdirSync, statSync, lstatSync } from "node:fs";
import { join } from "node:path";

const CPU = { 0x01000007: "x86_64", 0x0100000c: "arm64" };

/** Architectures named by a Mach-O header, or null if the bytes are not a Mach-O. */
export function machoArchs(head) {
  if (head.length < 8) return null;
  if (head.readUInt32LE(0) === 0xfeedfacf) {
    const cpu = head.readUInt32LE(4);
    return [CPU[cpu] ?? `cpu-0x${cpu.toString(16)}`];
  }
  if (head.readUInt32BE(0) === 0xcafebabe) return ["fat"]; // universal: never expected in an arm64-only bundle
  return null;
}

/** Every Mach-O under `root` → [{ path (relative), archs }]. Symlinks are skipped (they alias a real file). */
export function scanMachO(root) {
  const found = [];
  const head = Buffer.alloc(8);
  const walk = (dir) => {
    for (const name of readdirSync(dir)) {
      const full = join(dir, name);
      const st = lstatSync(full);
      if (st.isSymbolicLink()) continue;
      if (st.isDirectory()) {
        walk(full);
        continue;
      }
      if (!st.isFile() || st.size < 8) continue;
      const fd = openSync(full, "r");
      try {
        readSync(fd, head, 0, 8, 0);
      } finally {
        closeSync(fd);
      }
      const archs = machoArchs(head);
      if (archs) found.push({ path: full.slice(root.length + 1), archs });
    }
  };
  walk(root);
  return found;
}

/** A top-level `<key>K</key><string>V</string>` value from an XML Info.plist, or null. */
export function plistString(xml, key) {
  const m = xml.match(new RegExp(`<key>${key}</key>\\s*<string>([^<]*)</string>`));
  return m ? m[1] : null;
}

/** The ElectronAsarIntegrity hash recorded for Resources/app.asar, or null. */
export function plistAsarHash(xml) {
  const m = xml.match(/<key>ElectronAsarIntegrity<\/key>[\s\S]*?<key>hash<\/key>\s*<string>([0-9a-f]+)<\/string>/);
  return m ? m[1] : null;
}

/** sha256 of the app.asar header string — what ElectronAsarIntegrity must equal. */
export function asarHeaderHash(asarModule, asarPath) {
  const { headerString } = asarModule.getRawHeader(asarPath);
  return createHash("sha256").update(headerString).digest("hex");
}

/**
 * Parse the subset of latest-mac.yml electron-builder emits (a flat `files:` list
 * of url/sha512/size). Deliberately not a YAML parser: scripts/regen-update-manifest.mjs
 * and update-integrity.ts make the same choice to avoid a parser dependency.
 */
export function parseUpdateManifest(text) {
  const version = text.match(/^version:\s*['"]?([^'"\s]+)['"]?/m)?.[1] ?? null;
  const files = [];
  let cur = null;
  for (const line of text.split("\n")) {
    const url = line.match(/^\s*-\s*url:\s*(\S+)/);
    if (url) {
      cur = { url: url[1] };
      files.push(cur);
      continue;
    }
    const kv = cur && line.match(/^\s+(sha512|size):\s*(\S+)/);
    if (kv) cur[kv[1]] = kv[1] === "size" ? Number(kv[2]) : kv[2];
  }
  return { version, files };
}

/** base64 sha512 of a file, the form electron-builder writes into latest*.yml. */
export function sha512Base64(path) {
  return createHash("sha512").update(readFileSync(path)).digest("base64");
}

/** Problems with a manifest relative to the artifacts beside it; [] means consistent. */
export function manifestProblems(manifest, dir, { version, arch = "arm64" } = {}) {
  const problems = [];
  if (!manifest.version) problems.push("manifest has no version");
  else if (version && manifest.version !== version) problems.push(`manifest version ${manifest.version} != ${version}`);
  if (manifest.files.length === 0) problems.push("manifest lists no files");
  const urls = manifest.files.map((f) => f.url);
  if (!urls.some((u) => u === `BlissWork-mac-${arch}.zip`)) problems.push(`no BlissWork-mac-${arch}.zip entry (auto-update installs the zip)`);
  for (const f of manifest.files) {
    if (/x64|x86_64|ia32/i.test(f.url)) problems.push(`${f.url}: non-${arch} artifact in an ${arch}-only manifest`);
    let st;
    try {
      st = statSync(join(dir, f.url));
    } catch {
      problems.push(`${f.url}: listed but not present beside the manifest`);
      continue;
    }
    if (f.size !== undefined && f.size !== st.size) problems.push(`${f.url}: size ${f.size} != actual ${st.size}`);
    if (f.sha512 && f.sha512 !== sha512Base64(join(dir, f.url))) problems.push(`${f.url}: sha512 does not match the file`);
  }
  return problems;
}
