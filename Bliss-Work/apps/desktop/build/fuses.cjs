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

exports.default = async function afterPack(context) {
  const { electronPlatformName, appOutDir } = context;
  const execName = context.packager.executableName;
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
    [FuseV1Options.GrantFileProtocolExtraPrivileges]: false,
  });
};
