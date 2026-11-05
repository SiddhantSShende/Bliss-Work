/**
 * Which entry of a `latest*.yml` `files[]` list electron-updater actually
 * downloads on this machine.
 *
 * `latest-mac.yml` lists a zip AND a dmg for each of x64 and arm64, so the
 * first entry is routinely not the installer that is fetched. The second-source
 * integrity check (updater.ts → update-integrity.ts) has to compare the hash of
 * the file that really gets installed, so it needs the same pick. Returns null
 * when the list has no unambiguous match; the caller must then refuse the
 * update rather than check some other file's hash.
 *
 * Mirrors electron-updater's own choice: Windows installs the NSIS `.exe`,
 * macOS the `.zip` (never the `.dmg`), Linux the `.AppImage`. Naming follows
 * this app's electron-builder `artifactName` (`BlissWork-<os>-<arch>.<ext>`).
 */

const EXTENSION: Partial<Record<NodeJS.Platform, string>> = {
  win32: ".exe",
  darwin: ".zip",
  linux: ".appimage",
};

/** The architecture a file name declares, or null when it declares none. */
function archOf(url: string): string | null {
  const name = url.toLowerCase();
  if (/arm64|aarch64/.test(name)) return "arm64";
  if (/x64|x86[_-]64|amd64/.test(name)) return "x64";
  if (/ia32|i386|x86/.test(name)) return "ia32";
  return null;
}

export function pickDownloadedFile<T extends { url: string }>(
  files: readonly T[],
  platform: NodeJS.Platform,
  arch: string,
): T | null {
  const extension = EXTENSION[platform];
  if (!extension) return null;
  const candidates = files.filter((f) => f.url.toLowerCase().split(/[?#]/)[0]!.endsWith(extension));
  const forThisArch = candidates.filter((f) => archOf(f.url) === arch);
  if (forThisArch.length > 0) return forThisArch.length === 1 ? forThisArch[0]! : null;
  // No file names an architecture at all: a single universal installer.
  const universal = candidates.filter((f) => archOf(f.url) === null);
  return universal.length === 1 ? universal[0]! : null;
}

/** What the running process reports about the machine it is on. */
export interface UpdateTarget {
  platform: NodeJS.Platform;
  /** `process.arch` — the architecture of this PROCESS, not necessarily of the Mac. */
  arch: string;
  /** `app.runningUnderARM64Translation`: an x64 process on an Apple Silicon Mac (Rosetta). */
  underArm64Translation: boolean;
}

/**
 * `pickDownloadedFile` for the machine we are really on.
 *
 * Under Rosetta `process.arch` is "x64" even though the Mac is arm64, and
 * electron-updater's MacUpdater downloads the arm64 zip there whenever the
 * manifest has one (it asks `sysctl proc_translated` / `uname`, see
 * MacUpdater.filterFilesForArch). Picking by `process.arch` alone would compare
 * the integrity hash of the x64 zip while the arm64 zip is what installs — and
 * is also what migrates a Rosetta user to a native build.
 *
 * macOS only: on Windows the same flag means x64-on-ARM64, but electron-updater
 * keeps installing the x64 build there, so the pick must stay on `process.arch`.
 */
export function pickDownloadedFileFor<T extends { url: string }>(
  files: readonly T[],
  target: UpdateTarget,
): T | null {
  if (target.platform === "darwin" && target.arch === "x64" && target.underArm64Translation) {
    const hasArm64 = files.some(
      (f) => archOf(f.url) === "arm64" && f.url.toLowerCase().split(/[?#]/)[0]!.endsWith(EXTENSION.darwin!),
    );
    // An arm64 zip exists, so that is what electron-updater installs: use it, or
    // (if the manifest is ambiguous about it) fail closed — never fall back to x64.
    if (hasArm64) return pickDownloadedFile(files, target.platform, "arm64");
  }
  return pickDownloadedFile(files, target.platform, target.arch);
}
