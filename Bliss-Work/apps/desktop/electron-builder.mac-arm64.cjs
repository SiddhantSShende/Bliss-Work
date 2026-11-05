/**
 * electron-builder config for the Apple Silicon (arm64-only) macOS release.
 *
 *   cd apps/desktop && npx --no-install electron-builder --config electron-builder.mac-arm64.cjs --mac --publish never
 *
 * It is the `build` block of package.json with TWO macOS-only overrides, so the
 * Windows and Linux packaging (which never reads this file) is untouched and
 * there is no second copy of the shared settings to drift:
 *
 *   1. mac.target → arm64 only. package.json lists `arch: ["x64","arm64"]` on
 *      each mac target, and an explicit per-target arch beats the `--arm64` CLI
 *      flag (targetFactory.computeArchToTargetNamesMap), so the flag alone
 *      would still build Intel too.
 *   2. mac.files → drop koffi's non-arm64 prebuilds. koffi is a Windows-only
 *      dependency (loaded solely by foreground-win32.ts / desktop-layer.ts,
 *      both win32-gated) but electron-builder unpacks every prebuild it ships,
 *      which left an x86_64 Mach-O (darwin_x64/koffi.node) and Windows/Linux
 *      binaries inside the Apple Silicon bundle. Only darwin_arm64 is kept.
 *
 * mac.files is ADDED to the top-level `files` (fileMatcher.js), so the existing
 * exclusions still apply.
 */
const pkg = require("./package.json");

const base = pkg.build;

module.exports = {
  ...base,
  mac: {
    ...base.mac,
    target: [
      { target: "dmg", arch: ["arm64"] },
      { target: "zip", arch: ["arm64"] },
    ],
    files: [
      ...(base.mac.files ?? []),
      "!node_modules/koffi/build/koffi/darwin_x64/**",
      "!node_modules/koffi/build/koffi/{win32_x64,linux_x64,linux_arm64}/**",
    ],
  },
};
