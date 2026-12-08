/**
 * Static consistency tests for the EAS Update / expo-updates native configuration.
 * These parse the committed files only. They prove the CONFIGURATION is internally consistent
 * (same runtime version in Android, iOS and app.json; channels isolated; no secrets).
 * They do NOT prove that expo-updates serves/applies an update on a device: that needs a real
 * native build + an EAS preview update (see docs/mobile-ota/RELEASE_CHECKLIST.md).
 */
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const guard = require('../../scripts/otaRuntimeGuard');

const MOBILE = path.resolve(__dirname, '../..');
const read = (rel) => fs.readFileSync(path.join(MOBILE, rel), 'utf8');
const eas = JSON.parse(read('eas.json'));
const app = JSON.parse(read('app.json')).expo;
const manifest = read('android/app/src/main/AndroidManifest.xml');
const plist = read('ios/BlissWorkMobile/Supporting/Expo.plist');

const androidMeta = (name) => {
  const m = manifest.match(new RegExp(`android:name="expo\\.modules\\.updates\\.${name}"\\s+android:value="([^"]*)"`));
  return m ? m[1] : null;
};
const plistValue = (key, type = 'string') => {
  const m = plist.match(new RegExp(`<key>${key}</key>\\s*<${type}>([^<]*)</${type}>`));
  return m ? m[1] : null;
};
const plistBool = (key) => {
  const m = plist.match(new RegExp(`<key>${key}</key>\\s*<(true|false)/>`));
  return m ? m[1] === 'true' : null;
};

const PROJECT_ID = 'd93cbbcf-ef6c-48cc-8b6b-bc990373ebe2';
// Mirrors services/auth-svc/app/feature_control/versions.py _RUNTIME_RE, so the string the app sends
// as ?runtime= is one the backend accepts.
const BACKEND_RUNTIME_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$/;

describe('expo-updates native configuration', () => {
  it('is enabled on both platforms', () => {
    expect(androidMeta('ENABLED')).toBe('true');
    expect(plistBool('EXUpdatesEnabled')).toBe(true);
  });

  it('points both platforms at this project’s EAS Update URL', () => {
    const url = `https://u.expo.dev/${PROJECT_ID}`;
    expect(androidMeta('EXPO_UPDATE_URL')).toBe(url);
    expect(plistValue('EXUpdatesURL')).toBe(url);
    expect(app.updates.url).toBe(url);
    expect(app.extra.eas.projectId).toBe(PROJECT_ID);
  });

  it('uses one explicit literal runtime version everywhere (no policy object, no "fingerprint" sentinel)', () => {
    const declared = guard.declaredRuntimeVersions();
    expect(declared.android).toBeTruthy();
    expect(new Set(Object.values(declared)).size).toBe(1);
    expect(typeof app.runtimeVersion).toBe('string');
    expect(declared.android).not.toMatch(/fingerprint|file:/i);
    expect(declared.android).toMatch(BACKEND_RUNTIME_RE);
  });

  it('writes the Android runtime version with the string: prefix so "1" is not parsed as a number', () => {
    expect(manifest).toMatch(/EXPO_RUNTIME_VERSION" android:value="string:/);
  });

  it('never loads an update at launch in a way that blocks start-up or restarts the app', () => {
    // launchWaitMs 0: the embedded/last-good bundle starts immediately; a downloaded update applies on the NEXT cold start.
    expect(androidMeta('EXPO_UPDATES_LAUNCH_WAIT_MS')).toBe('0');
    expect(plistValue('EXUpdatesLaunchWaitMs', 'integer')).toBe('0');
    expect(app.updates.fallbackToCacheTimeout).toBe(0);
    expect(['ALWAYS', 'WIFI_ONLY', 'NEVER', 'ERROR_RECOVERY_ONLY']).toContain(androidMeta('EXPO_UPDATES_CHECK_ON_LAUNCH'));
    expect(androidMeta('EXPO_UPDATES_CHECK_ON_LAUNCH')).toBe(plistValue('EXUpdatesCheckOnLaunch'));
  });

  it('does not hardcode a channel or request headers in native files (the EAS build profile injects the channel)', () => {
    expect(manifest).not.toMatch(/UPDATES_CONFIGURATION_REQUEST_HEADERS_KEY/);
    expect(plist).not.toMatch(/EXUpdatesRequestHeaders/);
  });

  it('does not enable the anti-bricking override or unsigned-manifest relaxations', () => {
    expect(manifest).not.toMatch(/DISABLE_ANTI_BRICKING_MEASURES/);
    expect(manifest).not.toMatch(/CODE_SIGNING_ALLOW_UNSIGNED_MANIFESTS/);
    expect(plist).not.toMatch(/EXUpdatesDisableAntiBrickingMeasures/);
  });
});

describe('eas.json channels', () => {
  const profiles = eas.build;

  it('maps each build profile to its own channel', () => {
    expect(profiles.development.channel).toBe('development');
    expect(profiles.preview.channel).toBe('preview');
    expect(profiles.production.channel).toBe('production');
  });

  it('keeps production isolated from development and preview', () => {
    const channels = ['development', 'preview', 'production'].map((p) => profiles[p].channel);
    expect(new Set(channels).size).toBe(3);
  });

  it('keeps production builds off the internal distribution track used for testers', () => {
    expect(profiles.production.distribution).not.toBe('internal');
    expect(profiles.preview.distribution).toBe('internal');
  });

  it('uses remote app-version source (store version is not derived from the OTA runtime)', () => {
    expect(eas.cli.appVersionSource).toBe('remote');
  });
});

describe('secrets hygiene', () => {
  const files = ['eas.json', 'app.json', 'android/app/src/main/AndroidManifest.xml', 'ios/BlissWorkMobile/Supporting/Expo.plist'];
  it.each(files)('%s contains no credentials', (rel) => {
    const body = read(rel);
    expect(body).not.toMatch(/EXPO_TOKEN|EAS_TOKEN|expo-token|robot|ascAppId|serviceAccountKey|keystore|privateKey|BEGIN (RSA |EC )?PRIVATE KEY|Bearer\s+[A-Za-z0-9._-]{20,}/i);
  });
  it('has no EXPO_TOKEN-style value in the committed submit profile', () => {
    expect(JSON.stringify(eas.submit)).not.toMatch(/token|key|secret/i);
  });
});

describe('native-change guard (ota/runtime-baseline.json)', () => {
  it('matches the tree — a native-impacting change without a runtime decision fails here', () => {
    expect(guard.check()).toEqual([]);
  });

  it('classifies every dependency of apps/mobile', () => {
    const b = guard.loadBaseline();
    const classified = new Set([...b.dependencies.native, ...b.dependencies.jsOnly]);
    for (const d of guard.mobileDependencies()) expect(classified.has(d)).toBe(true);
  });

  it('detects an unclassified new dependency and a changed native version (guard is not vacuous)', () => {
    const b = JSON.parse(JSON.stringify(guard.loadBaseline()));
    b.dependencies.native = b.dependencies.native.filter((d) => d !== 'react-native-webview');
    expect(guard.check(b).some((p) => /react-native-webview.*not classified/.test(p))).toBe(true);

    const c = JSON.parse(JSON.stringify(guard.loadBaseline()));
    c.nativeDependencyVersions['react-native'] = '0.0.1';
    expect(guard.check(c).some((p) => /react-native: baseline 0\.0\.1/.test(p))).toBe(true);

    const d = JSON.parse(JSON.stringify(guard.loadBaseline()));
    d.nativeFilesSha256 = '0'.repeat(64);
    expect(guard.check(d).some((p) => /native project files changed/.test(p))).toBe(true);

    const e = JSON.parse(JSON.stringify(guard.loadBaseline()));
    e.runtimeVersion = '2';
    expect(guard.check(e).some((p) => /runtime version in android is "1" but the baseline is for "2"/.test(p))).toBe(true);
  });
});
