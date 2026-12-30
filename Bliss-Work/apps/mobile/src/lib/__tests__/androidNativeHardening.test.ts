import * as fs from 'node:fs';
import * as path from 'node:path';

/**
 * Source-assertion tests for the Android hardening of security findings F-11, F-12 and F-13 (Phase F2).
 * Android cannot be built or run in CI here, so these pin the shape of the Kotlin that implements the fixes:
 * a regression that removes a check fails this file. They are NOT a substitute for a device test.
 */
const KT_DIR = path.join(__dirname, '../../../android/app/src/main/java/com/mayank2109/blissworkmobile');
const read = (f: string) => fs.readFileSync(path.join(KT_DIR, f), 'utf8');
/** Source with block and line comments removed, so a word in a comment cannot satisfy or break an assertion. */
const code = (f: string) => read(f).replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '').replace(/\s\/\/ .*$/gm, '');
const fn = (src: string, header: string): string => {
  const start = src.indexOf(header);
  expect(start).toBeGreaterThanOrEqual(0);
  // The function body: to the next top-level-ish "\n    @JvmStatic" / "\n    fun " / end of file.
  const rest = src.slice(start + header.length);
  const end = rest.search(/\n {2,4}(@JvmStatic|private fun|fun |\/\*\*)/);
  return end === -1 ? rest : rest.slice(0, end);
};

describe('F-12: AttachmentDownloadModule only fetches https and bounds the size', () => {
  const kt = code('AttachmentDownloadModule.kt');

  it('rejects every scheme but https (http is no longer accepted)', () => {
    expect(kt).toMatch(/parsed\.protocol\.equals\("https", ignoreCase = true\)/);
    expect(kt).not.toMatch(/protocol\s*!=\s*"http"/);
    expect(kt).not.toMatch(/"http"/);
  });

  it('refuses a declared Content-Length over the bound before writing, and aborts a body that runs past it', () => {
    expect(kt).toMatch(/if \(headerLength > maxBytes\) throw DownloadFailure\("TOO_LARGE"/);
    expect(kt).toMatch(/written \+= n\s*\n\s*if \(written > maxBytes\) throw DownloadFailure\("TOO_LARGE"/);
    // The check is inside the read loop, ahead of the progress/flush work, and the cleanup in `finally` still deletes the partial file.
    expect(kt.indexOf('written > maxBytes')).toBeLessThan(kt.indexOf('emitProgress(id, written, total)'));
    expect(kt).toMatch(/uri\?\.let \{ try \{ reactContext\.contentResolver\.delete/);
  });

  it('derives the bound from the expected size, capped at an absolute ceiling above the server upload limit', () => {
    expect(kt).toMatch(/val maxBytes = maxAllowedBytes\(expectedBytes\)/);
    const abs = /const val ABSOLUTE_MAX_BYTES = (\d+)L \* (\d+)L \* (\d+)L/.exec(kt);
    expect(abs).not.toBeNull();
    const ceiling = Number(abs![1]) * Number(abs![2]) * Number(abs![3]);
    const MEDIA_MAX_BYTES_DEFAULT = 100 * 1024 * 1024; // packages/app chatEnvelope.ts MEDIA_MAX_BYTES / messaging-svc default
    expect(ceiling).toBeGreaterThanOrEqual(MEDIA_MAX_BYTES_DEFAULT * 2);
    // A known size gets at least double, and at least +8 MiB of slack; an unknown or absurd size falls back to the ceiling.
    expect(kt).toMatch(/maxOf\(expectedBytes \* 2, expectedBytes \+ MIN_SLACK_BYTES\)/);
    expect(kt).toMatch(/expectedBytes <= 0L \|\| expectedBytes >= ABSOLUTE_MAX_BYTES \/ 2\) return ABSOLUTE_MAX_BYTES/);
    expect(kt).toMatch(/MIN_SLACK_BYTES = 8L \* 1024L \* 1024L/);
  });

  it('the JS error mapper words the new code', () => {
    const ts = fs.readFileSync(path.join(__dirname, '../downloadErrors.ts'), 'utf8');
    expect(ts).toContain("case 'TOO_LARGE':");
  });
});

describe('F-11 / F-13: the exported MainActivity only acts on intents this app built', () => {
  it('IntentTrust is an HMAC-SHA256 over the intent fields with a random private persisted key, compared in constant time', () => {
    const trust = code('IntentTrust.kt');
    expect(trust).toContain('HmacSHA256');
    expect(trust).toContain('SecureRandom()');
    expect(trust).toMatch(/getSharedPreferences\(PREFS, Context\.MODE_PRIVATE\)/);
    expect(trust).toMatch(/\.commit\(\)/); // key on disk before any PendingIntent is signed with it
    expect(trust).toMatch(/MessageDigest\.isEqual/);
    expect(trust).toMatch(/if \(token\.isNullOrEmpty\(\)\) return false/); // missing token fails closed
    expect(trust).toMatch(/catch \(_: Exception\) \{\s*false/); // any error fails closed
  });

  it('incoming call: every PendingIntent activity intent is signed, and onActivityIntent verifies BEFORE any lock-screen/JS effect', () => {
    const kt = code('IncomingCallModule.kt');
    expect(kt).toMatch(/putExtra\(IntentTrust\.EXTRA_TOKEN, IntentTrust\.sign\(ctx, "call", callId, kind, action\)\)/);
    const body = fn(kt, 'fun onActivityIntent(activity: Activity, intent: Intent?) {');
    const verify = body.indexOf('IntentTrust.verify(activity');
    expect(verify).toBeGreaterThan(-1);
    expect(body).toMatch(/IntentTrust\.verify\(activity, intent\.getStringExtra\(IntentTrust\.EXTRA_TOKEN\), "call", callId, kind, action\)\) return/);
    for (const effect of ['setShowOverLockScreen(activity, true)', 'cancelNotification(activity, callId)', 'deliver(action, callId, kind)']) {
      expect(body.indexOf(effect)).toBeGreaterThan(verify);
    }
    // No other caller turns the lock-screen bypass on.
    expect(kt.match(/setShowOverLockScreen\([^)]*true\)/g)).toHaveLength(1);
  });

  it('chat tap: the tap PendingIntent is signed, and onActivityIntent verifies BEFORE emitting chatNotificationTap or holding the tap', () => {
    expect(code('ChatNotifications.kt')).toMatch(/putExtra\(IntentTrust\.EXTRA_TOKEN, IntentTrust\.sign\(ctx, "chat", thread\.kind, thread\.id\)\)/);
    const kt = code('ChatNotificationModule.kt');
    const body = fn(kt, 'fun onActivityIntent(activity: Activity, intent: Intent?) {');
    const verify = body.indexOf('IntentTrust.verify(activity');
    expect(verify).toBeGreaterThan(-1);
    expect(body).toMatch(/"chat", thread\.kind, thread\.id\)\) return/);
    expect(body.indexOf('emit("chatNotificationTap"')).toBeGreaterThan(verify);
    expect(body.indexOf('pending = tap')).toBeGreaterThan(verify);
  });

  it('MainActivity still hands both kinds of launch to these handlers (flows keep working)', () => {
    const main = code('MainActivity.kt');
    expect(main.match(/IncomingCallModule\.onActivityIntent\(this, intent\)/g)).toHaveLength(2);
    expect(main.match(/ChatNotificationModule\.onActivityIntent\(this, intent\)/g)).toHaveLength(2);
  });
});
