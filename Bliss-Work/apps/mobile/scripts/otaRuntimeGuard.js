#!/usr/bin/env node
/**
 * OTA runtime-version guard (BlissWork mobile).
 *
 * An EAS Update only runs on binaries whose native runtime matches the update's runtime
 * version. BlissWork uses an EXPLICIT runtime version (a literal string in AndroidManifest.xml,
 * Expo.plist and app.json, kept equal by ota/__tests__/otaConfig.test.js). The weakness of a
 * literal is that nobody notices when a native change is made and the string is not bumped:
 * that would serve a JS bundle to a binary that cannot run it.
 *
 * This guard closes that gap. ota/runtime-baseline.json records, for the current runtime version:
 *   - the locked version of every NATIVE-impacting dependency, and
 *   - a SHA-256 over the native project files that define the binary.
 * The test fails when either drifts, naming what changed. The developer then either
 *   (a) bumps the runtime version everywhere (native change => new Store build), or
 *   (b) judges the change JS-only/irrelevant and regenerates the baseline on purpose.
 * Both are visible in review; neither can happen silently.
 *
 * Every dependency of apps/mobile must be classified `native` or `jsOnly` in the baseline,
 * so a newly added package forces a decision (unclassified = failure; native is the safe default).
 *
 * Usage:  node scripts/otaRuntimeGuard.js --check   (exit 1 on drift)
 *         node scripts/otaRuntimeGuard.js --write   (regenerate the baseline; review the diff!)
 * This is a static guard. It does NOT replace `eas fingerprint:generate` / a real build.
 */
'use strict';
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');

const MOBILE = path.resolve(__dirname, '..');
const ROOT_LOCK = path.resolve(MOBILE, '../../package-lock.json');
const BASELINE = path.join(MOBILE, 'ota', 'runtime-baseline.json');

// Files whose content defines the native binary. Paths are relative to apps/mobile.
const NATIVE_FILES = [
  'android/build.gradle',
  'android/settings.gradle',
  'android/gradle.properties',
  'android/app/build.gradle',
  'android/app/src/main/AndroidManifest.xml',
  'android/app/src/main/java/com/mayank2109/blissworkmobile/MainApplication.kt',
  'ios/Podfile',
  'ios/Podfile.properties.json',
  'ios/BlissWorkMobile/Info.plist',
  'ios/BlissWorkMobile/Supporting/Expo.plist',
  'ios/BlissWorkMobile/AppDelegate.swift',
];

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

function mobileDependencies() {
  return Object.keys(readJson(path.join(MOBILE, 'package.json')).dependencies || {}).sort();
}

function lockedVersions(names) {
  const lock = readJson(ROOT_LOCK);
  const out = {};
  for (const name of names) {
    const entry = lock.packages && (lock.packages[`apps/mobile/node_modules/${name}`] || lock.packages[`node_modules/${name}`]);
    out[name] = entry && entry.version ? entry.version : null; // workspace links have no version -> null
  }
  return out;
}

function nativeFilesDigest() {
  const h = crypto.createHash('sha256');
  const missing = [];
  for (const rel of NATIVE_FILES) {
    const file = path.join(MOBILE, rel);
    if (!fs.existsSync(file)) {
      missing.push(rel);
      h.update(`${rel}\0MISSING\0`);
      continue;
    }
    // Normalise line endings so a CRLF checkout does not look like a native change.
    const body = fs.readFileSync(file, 'utf8').replace(/\r\n/g, '\n');
    h.update(`${rel}\0${body}\0`);
  }
  return { sha256: h.digest('hex'), missing };
}

/** The runtime version as declared in each of the three places it must live. */
function declaredRuntimeVersions() {
  const manifest = fs.readFileSync(path.join(MOBILE, 'android/app/src/main/AndroidManifest.xml'), 'utf8');
  const m = manifest.match(/android:name="expo\.modules\.updates\.EXPO_RUNTIME_VERSION"\s+android:value="([^"]*)"/);
  const plist = fs.readFileSync(path.join(MOBILE, 'ios/BlissWorkMobile/Supporting/Expo.plist'), 'utf8');
  const p = plist.match(/<key>EXUpdatesRuntimeVersion<\/key>\s*<string>([^<]*)<\/string>/);
  const app = readJson(path.join(MOBILE, 'app.json')).expo || {};
  return {
    android: m ? m[1].replace(/^string:/, '') : null,
    ios: p ? p[1] : null,
    appJson: typeof app.runtimeVersion === 'string' ? app.runtimeVersion : null,
  };
}

function loadBaseline() {
  return readJson(BASELINE);
}

function compute(baseline) {
  const native = baseline.dependencies.native;
  return {
    nativeDependencyVersions: lockedVersions(native),
    nativeFilesSha256: nativeFilesDigest().sha256,
  };
}

/** Returns a list of human-readable problems; empty = baseline matches the tree. */
function check(baseline = loadBaseline()) {
  const problems = [];
  const deps = mobileDependencies();
  const classified = new Set([...baseline.dependencies.native, ...baseline.dependencies.jsOnly]);
  for (const d of deps) {
    if (!classified.has(d)) problems.push(`dependency "${d}" is not classified native/jsOnly in ota/runtime-baseline.json (native is the safe default)`);
  }
  for (const d of classified) {
    if (!deps.includes(d)) problems.push(`baseline classifies "${d}" but apps/mobile/package.json no longer depends on it`);
  }
  const dup = baseline.dependencies.native.filter((d) => baseline.dependencies.jsOnly.includes(d));
  for (const d of dup) problems.push(`"${d}" is listed as both native and jsOnly`);

  const now = compute(baseline);
  for (const name of Object.keys(now.nativeDependencyVersions)) {
    const was = baseline.nativeDependencyVersions[name];
    const is = now.nativeDependencyVersions[name];
    if (was !== is) problems.push(`native dependency ${name}: baseline ${was ?? 'none'} -> now ${is ?? 'none'}`);
  }
  for (const name of Object.keys(baseline.nativeDependencyVersions)) {
    if (!(name in now.nativeDependencyVersions)) problems.push(`native dependency ${name} removed from the native list`);
  }
  if (now.nativeFilesSha256 !== baseline.nativeFilesSha256) problems.push('native project files changed (android/ios config, Podfile, manifest, plist) since the baseline');

  const declared = declaredRuntimeVersions();
  for (const [where, value] of Object.entries(declared)) {
    if (value !== baseline.runtimeVersion) problems.push(`runtime version in ${where} is ${JSON.stringify(value)} but the baseline is for ${JSON.stringify(baseline.runtimeVersion)}`);
  }
  return problems;
}

function write() {
  const baseline = loadBaseline();
  const declared = declaredRuntimeVersions();
  const distinct = new Set(Object.values(declared));
  if (distinct.size !== 1 || distinct.has(null)) {
    throw new Error(`runtime version must be identical in AndroidManifest.xml, Expo.plist and app.json: ${JSON.stringify(declared)}`);
  }
  baseline.runtimeVersion = [...distinct][0];
  const now = compute(baseline);
  baseline.nativeDependencyVersions = now.nativeDependencyVersions;
  baseline.nativeFilesSha256 = now.nativeFilesSha256;
  fs.writeFileSync(BASELINE, `${JSON.stringify(baseline, null, 2)}\n`);
  return baseline;
}

module.exports = { NATIVE_FILES, BASELINE, mobileDependencies, lockedVersions, nativeFilesDigest, declaredRuntimeVersions, loadBaseline, check, write };

if (require.main === module) {
  const arg = process.argv[2];
  if (arg === '--write') {
    const b = write();
    console.log(`baseline written for runtime ${JSON.stringify(b.runtimeVersion)} — review the diff before committing`);
  } else if (arg === '--check') {
    const problems = check();
    if (problems.length) {
      console.error('OTA runtime baseline drift:\n - ' + problems.join('\n - '));
      console.error('\nIf the change affects native code: bump the runtime version (AndroidManifest.xml, Expo.plist, app.json) and ship a new Store build.\nThen run: node scripts/otaRuntimeGuard.js --write');
      process.exit(1);
    }
    console.log('OTA runtime baseline OK');
  } else {
    console.error('usage: otaRuntimeGuard.js --check | --write');
    process.exit(2);
  }
}
