import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createRequire } from "node:module";

/**
 * Guards the fix for the macOS release-security-hardening finding: missing
 * Apple credentials must only be a silent skip in local/dev builds. When
 * MAC_NOTARIZE_REQUIRED=true (set by the mac leg of .github/workflows/
 * release.yml for a real, non build_only release — see
 * docs/macos/MACOS_RELEASE_DECISION.md (section "Merged record: macOS Release Security Hardening — 2026-11-03")), the same missing
 * credentials must make the afterSign hook throw so the release fails loudly
 * instead of shipping an unsigned/unnotarized artifact while reporting
 * success.
 */

const require = createRequire(import.meta.url);

// notarize.cjs loads @electron/notarize via Node's own `require`, which
// bypasses Vitest's ESM mock interception — so stub it directly in Node's
// CJS module cache instead of using vi.mock (which has no effect here).
const notarizeMock = vi.fn().mockResolvedValue(undefined);
const notarizeModulePath = require.resolve("@electron/notarize");
require.cache[notarizeModulePath] = {
  id: notarizeModulePath,
  filename: notarizeModulePath,
  loaded: true,
  exports: { notarize: notarizeMock },
};

const ENV_KEYS = [
  "MAC_NOTARIZE_REQUIRED",
  "MAC_CSC_LINK",
  "MAC_CSC_KEY_PASSWORD",
  "APPLE_ID",
  "APPLE_APP_SPECIFIC_PASSWORD",
  "APPLE_TEAM_ID",
  "APPLE_API_KEY",
  "APPLE_API_KEY_ID",
  "APPLE_API_ISSUER",
];
let savedEnv;

beforeEach(() => {
  savedEnv = {};
  for (const k of ENV_KEYS) {
    savedEnv[k] = process.env[k];
    delete process.env[k];
  }
  notarizeMock.mockClear();
  vi.resetModules();
});

afterEach(() => {
  for (const k of ENV_KEYS) {
    if (savedEnv[k] === undefined) delete process.env[k];
    else process.env[k] = savedEnv[k];
  }
});

function fakeContext() {
  return {
    electronPlatformName: "darwin",
    appOutDir: "/tmp/out",
    packager: { appInfo: { productFilename: "BlissWork" } },
  };
}

function loadNotarizing() {
  delete require.cache[require.resolve("./notarize.cjs")];
  return require("./notarize.cjs").default;
}

describe("notarize.cjs afterSign hook", () => {
  it("local/dev mode (MAC_NOTARIZE_REQUIRED unset): skips gracefully without Apple creds", async () => {
    const notarizing = loadNotarizing();
    await expect(notarizing(fakeContext())).resolves.toBeUndefined();
    expect(notarizeMock).not.toHaveBeenCalled();
  });

  it("production release mode (MAC_NOTARIZE_REQUIRED=true): throws without Apple creds", async () => {
    process.env.MAC_NOTARIZE_REQUIRED = "true";
    const notarizing = loadNotarizing();
    await expect(notarizing(fakeContext())).rejects.toThrow(/MAC_NOTARIZE_REQUIRED/);
    expect(notarizeMock).not.toHaveBeenCalled();
  });

  it("production release mode with valid creds: notarizes and does not throw", async () => {
    process.env.MAC_NOTARIZE_REQUIRED = "true";
    process.env.MAC_CSC_LINK = "base64cert";
    process.env.MAC_CSC_KEY_PASSWORD = "certpw";
    process.env.APPLE_ID = "dev@example.com";
    process.env.APPLE_APP_SPECIFIC_PASSWORD = "x";
    process.env.APPLE_TEAM_ID = "TEAMID1234";
    const notarizing = loadNotarizing();
    await expect(notarizing(fakeContext())).resolves.toBeUndefined();
    expect(notarizeMock).toHaveBeenCalledTimes(1);
  });

  it("non-darwin platform: no-ops regardless of MAC_NOTARIZE_REQUIRED", async () => {
    process.env.MAC_NOTARIZE_REQUIRED = "true";
    const notarizing = loadNotarizing();
    const ctx = { ...fakeContext(), electronPlatformName: "win32" };
    await expect(notarizing(ctx)).resolves.toBeUndefined();
    expect(notarizeMock).not.toHaveBeenCalled();
  });

  describe("M-1: MAC_NOTARIZE_REQUIRED case-insensitive exact-string matching", () => {
    for (const armedValue of ["true", "TRUE", "True"]) {
      it(`"${armedValue}" arms the gate (throws without creds)`, async () => {
        process.env.MAC_NOTARIZE_REQUIRED = armedValue;
        const notarizing = loadNotarizing();
        await expect(notarizing(fakeContext())).rejects.toThrow(/MAC_NOTARIZE_REQUIRED/);
        expect(notarizeMock).not.toHaveBeenCalled();
      });
    }

    for (const unarmedValue of ["false", "", undefined]) {
      it(`${JSON.stringify(unarmedValue)} does NOT arm the gate (skips gracefully)`, async () => {
        if (unarmedValue === undefined) {
          delete process.env.MAC_NOTARIZE_REQUIRED;
        } else {
          process.env.MAC_NOTARIZE_REQUIRED = unarmedValue;
        }
        const notarizing = loadNotarizing();
        await expect(notarizing(fakeContext())).resolves.toBeUndefined();
        expect(notarizeMock).not.toHaveBeenCalled();
      });
    }

    for (const invalidValue of ["1", "yes"]) {
      it(`"${invalidValue}" is truthy-ish but must NOT arm the gate`, async () => {
        process.env.MAC_NOTARIZE_REQUIRED = invalidValue;
        const notarizing = loadNotarizing();
        // Not armed: missing creds must be a graceful skip, not a throw.
        await expect(notarizing(fakeContext())).resolves.toBeUndefined();
        expect(notarizeMock).not.toHaveBeenCalled();
      });
    }
  });

  describe("M-2: fail-fast validation of all required credential variables", () => {
    it("armed with some vars missing: throws naming only the missing variable names", async () => {
      process.env.MAC_NOTARIZE_REQUIRED = "true";
      process.env.APPLE_ID = "dev@example.com";
      // MAC_CSC_LINK, MAC_CSC_KEY_PASSWORD, APPLE_APP_SPECIFIC_PASSWORD,
      // APPLE_TEAM_ID are left unset.
      const notarizing = loadNotarizing();
      let error;
      try {
        await notarizing(fakeContext());
      } catch (e) {
        error = e;
      }
      expect(error).toBeDefined();
      expect(error.message).toContain("MAC_CSC_LINK");
      expect(error.message).toContain("MAC_CSC_KEY_PASSWORD");
      expect(error.message).toContain("APPLE_APP_SPECIFIC_PASSWORD");
      expect(error.message).toContain("APPLE_TEAM_ID");
      // The present variable must not be reported as missing, and no value
      // (secret) ever appears in the message.
      expect(error.message).not.toContain("dev@example.com");
      expect(notarizeMock).not.toHaveBeenCalled();
    });

    it("armed with all 5 required vars present: succeeds and notarizes", async () => {
      process.env.MAC_NOTARIZE_REQUIRED = "true";
      process.env.MAC_CSC_LINK = "base64cert";
      process.env.MAC_CSC_KEY_PASSWORD = "certpw";
      process.env.APPLE_ID = "dev@example.com";
      process.env.APPLE_APP_SPECIFIC_PASSWORD = "x";
      process.env.APPLE_TEAM_ID = "TEAMID1234";
      const notarizing = loadNotarizing();
      await expect(notarizing(fakeContext())).resolves.toBeUndefined();
      expect(notarizeMock).toHaveBeenCalledTimes(1);
    });
  });
});
