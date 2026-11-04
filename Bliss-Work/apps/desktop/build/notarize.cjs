/**
 * electron-builder `afterSign` hook — submits the signed macOS .app to Apple's
 * notarization service so Gatekeeper lets it open WITHOUT the "unidentified
 * developer / cannot be opened" block on end-user machines.
 *
 * It is a NO-OP unless the Apple credentials are present in the environment, so
 * Windows/Linux builds and un-notarized local mac builds keep working unchanged:
 *
 *   APPLE_ID                    – your Apple Developer account email
 *   APPLE_APP_SPECIFIC_PASSWORD – an app-specific password (appleid.apple.com)
 *   APPLE_TEAM_ID               – your 10-char Developer Team ID
 *
 * (Alternatively set APPLE_API_KEY / APPLE_API_KEY_ID / APPLE_API_ISSUER to
 * notarize with an App Store Connect API key.)
 *
 * Signing itself is handled by electron-builder from CSC_LINK/CSC_KEY_PASSWORD
 * (a Developer ID Application cert). Notarization only runs AFTER a real
 * Developer ID signature exists — an ad-hoc/unsigned build is skipped here.
 *
 * MAC_NOTARIZE_REQUIRED=true (matched case-insensitively, exact string
 * "true" only — "1"/"yes"/etc. do NOT arm it) distinguishes a CI production
 * release build from a local/dev `electron-builder` run. It is set ONLY by
 * the mac leg of .github/workflows/release.yml's real (non build_only)
 * release job. When it is armed:
 *   - every credential this hook needs (MAC_CSC_LINK, MAC_CSC_KEY_PASSWORD,
 *     APPLE_ID, APPLE_APP_SPECIFIC_PASSWORD, APPLE_TEAM_ID) is validated
 *     up front, before any signing/notarization-dependent work, and any
 *     missing variable is named (never its value) in the thrown error;
 *   - missing/invalid Apple credentials are a hard failure (this hook
 *     throws, which fails the afterSign step and the whole job) instead of
 *     a silent skip — a real release must never ship an unsigned/
 *     unnotarized macOS artifact while reporting success.
 * Local/dev builds leave MAC_NOTARIZE_REQUIRED unset and keep the original
 * graceful skip so devs don't need Apple credentials.
 *
 * The APPLE_API_KEY / APPLE_API_KEY_ID / APPLE_API_ISSUER alternate
 * notarization path is supported below for local/manual use, but is not
 * wired up anywhere in .github/workflows/release.yml (no matching secrets
 * are referenced there), so it is intentionally NOT part of the required
 * set validated when MAC_NOTARIZE_REQUIRED is armed.
 */
const { notarize } = require("@electron/notarize");

// The full set of credentials a CI release build needs: MAC_CSC_LINK /
// MAC_CSC_KEY_PASSWORD for Developer ID signing, and APPLE_ID /
// APPLE_APP_SPECIFIC_PASSWORD / APPLE_TEAM_ID for notarization.
const REQUIRED_RELEASE_VARS = [
  "MAC_CSC_LINK",
  "MAC_CSC_KEY_PASSWORD",
  "APPLE_ID",
  "APPLE_APP_SPECIFIC_PASSWORD",
  "APPLE_TEAM_ID",
];

// Case-insensitive, exact-string match on "true" only — "1", "yes", "TRUE "
// (trailing space), etc. must NOT arm the gate, and an unset/empty value
// must never arm it either (dev behavior stays unchanged).
function isNotarizeRequired() {
  return /^true$/i.test(process.env.MAC_NOTARIZE_REQUIRED || "");
}

exports.default = async function notarizing(context) {
  const { electronPlatformName, appOutDir } = context;
  if (electronPlatformName !== "darwin") return;

  const notarizeRequired = isNotarizeRequired();

  if (notarizeRequired) {
    const missing = REQUIRED_RELEASE_VARS.filter((name) => !process.env[name]);
    if (missing.length > 0) {
      throw new Error(
        `[notarize] MAC_NOTARIZE_REQUIRED is set but required credential variable(s) are missing: ${missing.join(", ")}. ` +
          "Refusing to ship an unsigned/unnotarized macOS release artifact.",
      );
    }
  }

  const hasPassword = process.env.APPLE_ID && process.env.APPLE_APP_SPECIFIC_PASSWORD && process.env.APPLE_TEAM_ID;
  const hasApiKey = process.env.APPLE_API_KEY && process.env.APPLE_API_KEY_ID && process.env.APPLE_API_ISSUER;
  if (!hasPassword && !hasApiKey) {
    if (notarizeRequired) {
      // Unreachable in practice: the up-front check above already requires
      // APPLE_ID/APPLE_APP_SPECIFIC_PASSWORD/APPLE_TEAM_ID when armed, so
      // hasPassword is always true here. Kept as a defensive fallback.
      throw new Error(
        "[notarize] MAC_NOTARIZE_REQUIRED is set but no Apple credentials are set " +
          "(need APPLE_ID+APPLE_APP_SPECIFIC_PASSWORD+APPLE_TEAM_ID, or " +
          "APPLE_API_KEY+APPLE_API_KEY_ID+APPLE_API_ISSUER). Refusing to ship an " +
          "unsigned/unnotarized macOS release artifact.",
      );
    }
    console.log("[notarize] Apple credentials not set — skipping notarization (build stays ad-hoc/unsigned).");
    return;
  }

  const appName = context.packager.appInfo.productFilename;
  const appPath = `${appOutDir}/${appName}.app`;
  console.log(`[notarize] submitting ${appPath} to Apple — this can take several minutes…`);

  const opts = hasApiKey
    ? {
        appPath,
        appleApiKey: process.env.APPLE_API_KEY,
        appleApiKeyId: process.env.APPLE_API_KEY_ID,
        appleApiIssuer: process.env.APPLE_API_ISSUER,
      }
    : {
        appPath,
        appleId: process.env.APPLE_ID,
        appleIdPassword: process.env.APPLE_APP_SPECIFIC_PASSWORD,
        teamId: process.env.APPLE_TEAM_ID,
      };

  await notarize(opts);
  console.log("[notarize] done — Gatekeeper will now accept the app.");
};
