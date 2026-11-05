#!/usr/bin/env node
/**
 * Release gate for the Apple Silicon macOS build. Inspects what was actually
 * produced, not what the config says.
 *
 *   node scripts/verify-macos-release.mjs <release-dir> --mode release|validate [--version X.Y.Z] [--allow-blocked]
 *
 *   release   a Developer-ID signed, notarized, stapled build. Everything must pass.
 *   validate  an unsigned/credential-less build (build_only dispatch). Must still be
 *             arm64-only, correctly fused, and carry a VALID signature (the ad-hoc one
 *             is re-applied after the fuse flip — see build/fuses.cjs), because an
 *             arm64 app with a stale signature is killed at launch.
 *
 * Each check is PASS, FAIL, SKIP (not applicable to the mode) or BLOCKED (needs
 * macOS tooling this host lacks). BLOCKED is never reported as success: the exit
 * code is 1 for any FAIL, 3 for BLOCKED with no FAIL, 0 only when nothing failed
 * and nothing was blocked. Secrets are never read or printed.
 */
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  asarHeaderHash,
  manifestProblems,
  parseUpdateManifest,
  plistAsarHash,
  plistString,
  scanMachO,
} from "./lib/macos-bundle.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);

const BUNDLE_ID = "com.blisswork.desktop";
const MIN_OS = "12.0";
const REQUIRED_ENTITLEMENTS = ["com.apple.security.device.camera", "com.apple.security.device.audio-input"];
const FORBIDDEN_ENTITLEMENTS = ["com.apple.security.get-task-allow"]; // debuggable build

const args = process.argv.slice(2);
const flag = (name) => args.includes(name);
const opt = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
const dir = args.find((a) => !a.startsWith("--") && a !== opt("--mode") && a !== opt("--version"));
const mode = opt("--mode");
const expectedVersion = opt("--version");
if (!dir || (mode !== "release" && mode !== "validate")) {
  console.error("usage: verify-macos-release.mjs <release-dir> --mode release|validate [--version X.Y.Z] [--allow-blocked]");
  process.exit(2);
}

const onMac = process.platform === "darwin";
const results = [];
const record = (id, status, detail = "") => results.push({ id, status, detail });
const pass = (id, detail) => record(id, "PASS", detail);
const fail = (id, detail) => record(id, "FAIL", detail);
const check = (id, ok, detail) => (ok ? pass(id, detail) : fail(id, detail));
/** Apple-tool check: BLOCKED (never PASS) when this host is not a Mac. */
const needsMac = (id, run) => (onMac ? run() : record(id, "BLOCKED", "requires macOS (codesign/spctl/stapler/hdiutil)"));

const sh = (cmd, cmdArgs) => spawnSync(cmd, cmdArgs, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
const out = (r) => `${r.stdout ?? ""}${r.stderr ?? ""}`;

const app = join(dir, "mac-arm64", "BlissWork.app");
const contents = join(app, "Contents");

// ── Layout: arm64 artifacts present, no Intel leftovers ─────────────────────
for (const f of ["BlissWork-mac-arm64.dmg", "BlissWork-mac-arm64.zip", "latest-mac.yml"]) {
  check(`artifact ${f}`, existsSync(join(dir, f)), existsSync(join(dir, f)) ? "present" : "missing");
}
check("app bundle", existsSync(app), app);
check("no Intel build", !existsSync(join(dir, "mac")) && !existsSync(join(dir, "BlissWork-mac-x64.zip")), "no x64 artifact in an arm64-only release");
if (!existsSync(app)) finish();

// ── Every Mach-O is arm64 ───────────────────────────────────────────────────
const macho = scanMachO(app);
const wrongArch = macho.filter((m) => m.archs.length !== 1 || m.archs[0] !== "arm64");
check("all Mach-O are arm64", macho.length > 0 && wrongArch.length === 0, wrongArch.length ? wrongArch.map((m) => `${m.path}: ${m.archs}`).join("; ") : `${macho.length} binaries`);
const koffi = macho.filter((m) => m.path.includes("koffi/build/koffi/")).map((m) => m.path);
check("koffi prebuilds", koffi.length === 1 && koffi[0].includes("darwin_arm64"), koffi.join(", ") || "none");

// ── Info.plist ──────────────────────────────────────────────────────────────
const plist = readFileSync(join(contents, "Info.plist"), "utf8");
check("bundle identifier", plistString(plist, "CFBundleIdentifier") === BUNDLE_ID, String(plistString(plist, "CFBundleIdentifier")));
check("minimum macOS", plistString(plist, "LSMinimumSystemVersion") === MIN_OS, String(plistString(plist, "LSMinimumSystemVersion")));
if (expectedVersion) check("bundle version", plistString(plist, "CFBundleShortVersionString") === expectedVersion, String(plistString(plist, "CFBundleShortVersionString")));
for (const k of ["NSCameraUsageDescription", "NSMicrophoneUsageDescription"]) check(k, Boolean(plistString(plist, k)), "usage string present");
try {
  const want = plistAsarHash(plist);
  const got = asarHeaderHash(require("@electron/asar"), join(contents, "Resources", "app.asar"));
  check("ASAR integrity hash", want === got, want === got ? "Info.plist matches app.asar" : "Info.plist hash != app.asar header");
} catch (err) {
  fail("ASAR integrity hash", `could not compute: ${err.message}`);
}

// ── Security fuses (reuses the existing release gate) ───────────────────────
const fuses = sh(process.execPath, [join(here, "check-packaged-fuses.mjs"), dir]);
check("Electron fuses", fuses.status === 0, fuses.status === 0 ? "all required fuses as configured" : out(fuses).split("\n").filter((l) => l.startsWith("✗")).join("; "));

// ── Update manifest agrees with the files it points at ──────────────────────
const manifestPath = join(dir, "latest-mac.yml");
if (existsSync(manifestPath)) {
  const problems = manifestProblems(parseUpdateManifest(readFileSync(manifestPath, "utf8")), dir, { version: expectedVersion });
  check("latest-mac.yml", problems.length === 0, problems.join("; ") || "version, sizes and sha512 match the artifacts");
}

// ── Signing, notarization, Gatekeeper (macOS only) ──────────────────────────
needsMac("signature valid (deep, strict)", () => {
  const r = sh("codesign", ["--verify", "--deep", "--strict", "--verbose=2", app]);
  check("signature valid (deep, strict)", r.status === 0, r.status === 0 ? "bundle and nested code verify" : out(r).trim().split("\n").slice(-3).join(" | "));
});

if (mode === "validate") {
  record("Developer ID / notarization / Gatekeeper", "SKIP", "validate mode: unsigned build by design");
} else {
  needsMac("Developer ID signature + hardened runtime", () => {
    const info = out(sh("codesign", ["-dvvv", app]));
    const adhoc = /Signature=adhoc/.test(info);
    const devId = /Authority=Developer ID Application:/.test(info);
    const hardened = /flags=0x[0-9a-f]+\([^)]*runtime/.test(info);
    const team = info.match(/TeamIdentifier=(\S+)/)?.[1];
    const wantTeam = process.env.APPLE_TEAM_ID;
    check("Developer ID signature + hardened runtime", !adhoc && devId && hardened && Boolean(team) && (!wantTeam || team === wantTeam), `devId=${devId} hardened=${hardened} adhoc=${adhoc} team=${team ? "set" : "missing"}${wantTeam ? ` matches=${team === wantTeam}` : ""}`);
  });
  needsMac("entitlements", () => {
    const ents = out(sh("codesign", ["-d", "--entitlements", ":-", app]));
    const missing = REQUIRED_ENTITLEMENTS.filter((e) => !ents.includes(e));
    const forbidden = FORBIDDEN_ENTITLEMENTS.filter((e) => ents.includes(e));
    check("entitlements", missing.length === 0 && forbidden.length === 0, missing.length || forbidden.length ? `missing=${missing} forbidden=${forbidden}` : "required present, none forbidden");
  });
  needsMac("every Mach-O signed with hardened runtime", () => {
    const bad = macho.map((m) => m.path).filter((p) => {
      const f = join(app, p);
      return sh("codesign", ["--verify", "--strict", f]).status !== 0 || !/runtime/.test(out(sh("codesign", ["-dv", f])));
    });
    check("every Mach-O signed with hardened runtime", bad.length === 0, bad.length ? bad.join("; ") : `${macho.length} binaries`);
  });
  needsMac("notarization ticket stapled", () => {
    const r = sh("xcrun", ["stapler", "validate", app]);
    check("notarization ticket stapled", r.status === 0, r.status === 0 ? "stapler validate passed" : out(r).trim().split("\n").slice(-2).join(" | "));
  });
  needsMac("Gatekeeper accepts (spctl)", () => {
    const r = sh("spctl", ["--assess", "--type", "execute", "--verbose=4", app]);
    check("Gatekeeper accepts (spctl)", r.status === 0 && /Notarized Developer ID/.test(out(r)), out(r).trim().replace(/\n/g, " | "));
  });
  needsMac("zip artifact verifies", () => verifyExtracted("zip"));
  needsMac("dmg artifact verifies", () => verifyExtracted("dmg"));
}

/** The shipped containers, not just the unpacked app, must hold a signed, stapled app. */
function verifyExtracted(kind) {
  const id = `${kind} artifact verifies`;
  const file = join(dir, `BlissWork-mac-arm64.${kind}`);
  const scratch = mkdtempSync(join(tmpdir(), "bw-verify-"));
  let mount = null;
  try {
    let root = scratch;
    if (kind === "zip") {
      const x = sh("ditto", ["-x", "-k", file, scratch]);
      if (x.status !== 0) return fail(id, `ditto failed: ${out(x).trim()}`);
    } else {
      const v = sh("hdiutil", ["verify", file]);
      if (v.status !== 0) return fail(id, `hdiutil verify failed: ${out(v).trim().split("\n").slice(-1)}`);
      mount = join(scratch, "mnt");
      const a = sh("hdiutil", ["attach", "-nobrowse", "-readonly", "-mountpoint", mount, file]);
      if (a.status !== 0) return fail(id, `hdiutil attach failed: ${out(a).trim()}`);
      root = mount;
    }
    const inner = join(root, "BlissWork.app");
    const c = sh("codesign", ["--verify", "--deep", "--strict", inner]);
    const s = sh("xcrun", ["stapler", "validate", inner]);
    const g = sh("spctl", ["--assess", "--type", "execute", inner]);
    check(id, c.status === 0 && s.status === 0 && g.status === 0, `codesign=${c.status === 0} stapled=${s.status === 0} gatekeeper=${g.status === 0}`);
  } finally {
    if (mount) sh("hdiutil", ["detach", mount, "-force"]);
    rmSync(scratch, { recursive: true, force: true });
  }
}

function finish() {
  const icon = { PASS: "✓", FAIL: "✗", SKIP: "-", BLOCKED: "?" };
  for (const r of results) console.log(`${icon[r.status]} ${r.status.padEnd(7)} ${r.id}${r.detail ? ` — ${r.detail}` : ""}`);
  const count = (s) => results.filter((r) => r.status === s).length;
  console.log(`\n${count("PASS")} passed, ${count("FAIL")} failed, ${count("BLOCKED")} blocked, ${count("SKIP")} skipped (mode=${mode}, host=${process.platform})`);
  if (count("FAIL")) process.exit(1);
  if (count("BLOCKED")) {
    console.log("NOT RELEASE-READY: blocked checks were not verified.");
    process.exit(flag("--allow-blocked") ? 0 : 3);
  }
  process.exit(0);
}
finish();
