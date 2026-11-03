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

  await flipFuses(executablePath, {
    version: FuseVersion.V1,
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
