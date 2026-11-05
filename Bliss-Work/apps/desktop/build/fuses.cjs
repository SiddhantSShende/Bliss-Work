/**
 * electron-builder `afterPack` hook — flips Electron fuses on the packaged
 * binary so a signed BlissWork build can't be repurposed as a generic Node/
 * Electron interpreter, and so asar tampering is actually detected at launch.
 *
 * RunAsNode / NODE_OPTIONS / --inspect are Electron escape hatches meant for
 * development; left on in a shipped binary they let anyone holding it run
 * arbitrary Node code under BlissWork's code-signing identity. Enabling
 * EnableEmbeddedAsarIntegrityValidation + OnlyLoadAppFromAsar makes a
 * modified app.asar refuse to load instead of silently running.
 */
const { flipFuses, FuseVersion, FuseV1Options } = require("@electron/fuses");
const { LinuxPackager } = require("app-builder-lib");

/**
 * macOS arm64 only. Apple Silicon kills a Mach-O whose page hashes no longer
 * match its embedded signature. Electron ships its arm64 binaries ad-hoc
 * (linker) signed, and flipping a fuse rewrites a page of the Electron
 * Framework, so that signature is stale the moment this hook finishes. A
 * Developer ID signing pass runs after this hook and re-seals the whole bundle,
 * but a build with no signing identity has no such pass and would ship an app
 * that dies at launch (verified on a real macos-26-arm64 CI artifact: one
 * mismatched page, exactly where the fuse wire sits).
 *
 * @electron/fuses can re-apply the ad-hoc signature itself, but only through
 * `codesign`, which exists on macOS alone.
 *
 *   "reset"            → ask @electron/fuses to re-sign ad hoc (macOS host)
 *   "unsupported-host" → arm64 mac target built off a Mac: cannot be repaired here
 *   "none"             → every other target; behaviour is exactly what it was
 */
function adHocResetDecision(isDarwinArm64, hostPlatform) {
  if (!isDarwinArm64) return "none";
  return hostPlatform === "darwin" ? "reset" : "unsupported-host";
}
exports.adHocResetDecision = adHocResetDecision;

exports.default = async function afterPack(context) {
  const { electronPlatformName, appOutDir } = context;
  // electron-builder only puts `executableName` on LinuxPackager instances;
  // Windows/macOS packagers expose the same name via appInfo.productFilename
  // instead (mirrors app-builder-lib's own platformPackager.js). Reading
  // .executableName unconditionally silently resolved to `undefined` on
  // win32, producing a request to flip fuses on a file named "undefined.exe"
  // that was never packaged.
  const execName = context.packager instanceof LinuxPackager
    ? context.packager.executableName
    : context.packager.appInfo.productFilename;
  const ext = electronPlatformName === "win32" ? ".exe" : "";
  const executablePath =
    electronPlatformName === "darwin"
      ? require("path").join(appOutDir, `${execName}.app`, "Contents", "MacOS", execName)
      : require("path").join(appOutDir, `${execName}${ext}`);

  // Lazy: builder-util is only needed to name the arm64 arch, and only a mac
  // target asks the question, so win32/linux packaging never loads it here.
  const isDarwinArm64 =
    electronPlatformName === "darwin" && context.arch === require("builder-util").Arch.arm64;
  const adHoc = adHocResetDecision(isDarwinArm64, process.platform);
  if (adHoc === "unsupported-host") {
    console.warn(
      "[fuses] WARNING: macOS arm64 package built on a non-macOS host — flipping fuses invalidates " +
        "the Electron Framework's ad-hoc signature and it cannot be re-signed here. This build will " +
        "NOT launch on Apple Silicon unless it is Developer ID signed on a Mac afterwards.",
    );
  }

  await flipFuses(executablePath, {
    version: FuseVersion.V1,
    resetAdHocDarwinSignature: adHoc === "reset",
    [FuseV1Options.RunAsNode]: false,
    [FuseV1Options.EnableCookieEncryption]: true,
    [FuseV1Options.EnableNodeOptionsEnvironmentVariable]: false,
    [FuseV1Options.EnableNodeCliInspectArguments]: false,
    [FuseV1Options.EnableEmbeddedAsarIntegrityValidation]: true,
    [FuseV1Options.OnlyLoadAppFromAsar]: true,
    [FuseV1Options.LoadBrowserProcessSpecificV8Snapshot]: false,
    // MUST stay true. The packaged renderer is loaded with win.loadFile() and
    // its entry is `<script type="module" crossorigin>`; with this fuse off,
    // Chromium refuses the top-level file:// navigation into app.asar
    // (net::ERR_FILE_NOT_FOUND) and the window stays black with an empty
    // console. That is exactly what 0.3.26 shipped. Reproduced on the real
    // 0.3.26 binary: identical app.asar, only this one byte flipped. Going
    // false later requires serving the renderer from a registered custom
    // protocol first. Guarded by fuses.test.ts and
    // scripts/check-packaged-fuses.mjs.
    [FuseV1Options.GrantFileProtocolExtraPrivileges]: true,
  });
};
